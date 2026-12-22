//! SVG art from assets/art (and mods' own art), drawn at the current zoom and cached.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use egui::{Color32, Mesh, Pos2, Rect, Shape, TextureHandle, Vec2};
use resvg::{tiny_skia, usvg};
use serde::Deserialize;

// rasterise at one of this many zooms per doubling
const BUCKETS_PER_OCTAVE: f32 = 8.0;
// how far off a stand-in texture can be while zooming, in buckets
const NEAR: i32 = 2;
// texture memory kept before the least recently used go
const CACHE_BYTES: usize = 256 << 20;
// largest texture side (the GPU's limit if that's smaller)
const MAX_SIDE: usize = 4096;
const MIN_ZOOM: f32 = 1.0 / 16.0;
const FULL_UV: Rect = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));

// ---- manifest ----

// one asset in manifest.json, in art px
#[derive(Deserialize)]
struct Asset {
    w: f32,
    h: f32,
    #[serde(default)]
    ox: f32,
    #[serde(default)]
    oy: f32,
    #[serde(default)]
    vw: f32,
    #[serde(default)]
    vh: f32,
    #[serde(default)]
    strokes: Vec<AssetStroke>,
}

#[derive(Deserialize)]
struct AssetStroke {
    rgb: [u8; 3],
    width: f32,
    opacity: f32,
    y: f32,
}

struct Entry {
    tree: usvg::Tree,
    // the asset's box
    size: Vec2,
    // where that box sits in the SVG view (the art may overflow it)
    origin: Vec2,
    view: Vec2,
    strokes: Vec<StrokeLayer>,
}

/// One stroke of a cable cross-section, `offset` sideways from the centre line in art px.
#[derive(Clone, Copy)]
pub struct StrokeLayer {
    pub color: Color32,
    pub width: f32,
    pub offset: f32,
}

// ---- cache ----

struct Raster {
    tex: TextureHandle,
    bytes: usize,
    used: u64,
}

#[derive(Default)]
struct Rasters {
    by_bucket: HashMap<i32, Raster>,
    // per bucket: first and last frame of its current run of requests
    asked: HashMap<i32, (u64, u64)>,
}

#[derive(Default)]
struct Cache {
    assets: HashMap<String, Rasters>,
    bytes: usize,
}

struct Art {
    entries: HashMap<String, Arc<Entry>>,
    missing: Option<String>,
    cache: Mutex<Cache>,
}

// mods' art, named mod:<id>/<name>, added after startup
static EXTRA: RwLock<Option<HashMap<String, Arc<Entry>>>> = RwLock::new(None);

static ART: OnceLock<Art> = OnceLock::new();

fn art() -> &'static Art {
    ART.get_or_init(load)
}

fn load() -> Art {
    let mut dirs = vec![apricott_common::paths::asset("art")];
    for d in apricott_common::paths::asset_candidates() {
        let d = d.join("art");
        if !dirs.contains(&d) {
            dirs.push(d);
        }
    }
    for dir in &dirs {
        let entries = load_dir(dir);
        if !entries.is_empty() {
            log::info!("art: {} assets from {}", entries.len(), dir.display());
            return Art { entries, missing: None, cache: Mutex::default() };
        }
    }
    let tried = dirs.iter().map(|d| d.join("manifest.json").display().to_string()).collect::<Vec<_>>().join(", ");
    log::error!("art: no manifest.json (looked in: {tried})");
    Art { entries: HashMap::new(), missing: Some(tried), cache: Mutex::default() }
}

fn load_dir(dir: &Path) -> HashMap<String, Arc<Entry>> {
    let mut entries = HashMap::new();
    let Ok(data) = std::fs::read(dir.join("manifest.json")) else { return entries };
    let manifest: HashMap<String, Asset> = match serde_json::from_slice(&data) {
        Ok(m) => m,
        Err(e) => {
            log::warn!("art: bad manifest.json in {}: {e}", dir.display());
            return entries;
        }
    };
    for (name, asset) in manifest {
        let path = dir.join(format!("{name}.svg"));
        let Ok(data) = std::fs::read(&path) else {
            log::warn!("art: missing {}", path.display());
            continue;
        };
        let tree = match usvg::Tree::from_data(&data, &usvg::Options::default()) {
            Ok(t) => t,
            Err(e) => {
                log::warn!("art: bad SVG {name}: {e}");
                continue;
            }
        };
        let mut strokes: Vec<StrokeLayer> = asset
            .strokes
            .iter()
            .map(|s| StrokeLayer {
                color: Color32::from_rgba_unmultiplied(s.rgb[0], s.rgb[1], s.rgb[2], (s.opacity * 255.0).round() as u8),
                width: s.width,
                offset: s.y,
            })
            .collect();
        // offsets from the middle of the layers
        if !strokes.is_empty() {
            let (lo, hi) = strokes.iter().fold((f32::MAX, f32::MIN), |(a, b), s| (a.min(s.offset), b.max(s.offset)));
            let mid = (lo + hi) / 2.0;
            for s in &mut strokes {
                s.offset -= mid;
            }
        }
        let entry = Entry { tree, size: Vec2::new(asset.w, asset.h), origin: Vec2::new(asset.ox, asset.oy), view: Vec2::new(asset.vw, asset.vh), strokes };
        entries.insert(name, Arc::new(entry));
    }
    entries
}

fn entry(name: &str) -> Option<Arc<Entry>> {
    if let Some(e) = art().entries.get(name) {
        return Some(e.clone());
    }
    EXTRA.read().ok()?.as_ref()?.get(name).cloned()
}

// ---- mod art ----

/// Load the art the mod loader accepted as `mod:<id>/<name>`. Returns how many loaded.
#[cfg(feature = "mods")]
pub fn register_mod_art(id: &str, dir: &Path, index: &apricott_mod::art::ArtIndex) -> usize {
    let Ok(files) = std::fs::read_dir(dir.join("art")) else { return 0 };
    let mut found = Vec::new();
    for path in files.flatten().map(|f| f.path()) {
        if path.extension().is_none_or(|x| !x.eq_ignore_ascii_case("svg")) {
            continue;
        }
        let Some((name, b)) = path.file_stem().and_then(|n| n.to_str()).and_then(|n| index.assets.get_key_value(n)) else { continue };
        let Ok(data) = std::fs::read(&path) else { continue };
        found.push((name.clone(), data, *b));
    }
    replace_mod_art(id, found)
}

// replace every asset of mod `id` with these SVGs
#[cfg(feature = "mods")]
fn replace_mod_art(id: &str, assets: Vec<(String, Vec<u8>, apricott_mod::art::AssetBox)>) -> usize {
    let prefix = apricott_mod::layout::mod_art(id, "");
    let mut loaded = HashMap::new();
    for (name, data, b) in assets {
        let tree = match usvg::Tree::from_data(&data, &usvg::Options::default()) {
            Ok(t) => t,
            Err(e) => {
                log::warn!("art: bad SVG {prefix}{name}: {e}");
                continue;
            }
        };
        let own = tree.size();
        let view = Vec2::new(if b.vw > 0.0 { b.vw } else { own.width() }, if b.vh > 0.0 { b.vh } else { own.height() });
        let entry = Entry { tree, size: Vec2::new(b.w, b.h), origin: Vec2::new(b.ox, b.oy), view, strokes: Vec::new() };
        loaded.insert(format!("{prefix}{name}"), Arc::new(entry));
    }
    let n = loaded.len();
    if let Ok(mut extra) = EXTRA.write() {
        let extra = extra.get_or_insert_with(HashMap::new);
        extra.retain(|k, _| !k.starts_with(&prefix));
        extra.extend(loaded);
    }
    // drop the old rasters
    if let Ok(mut cache) = art().cache.lock() {
        let gone: usize = cache.assets.iter().filter(|(k, _)| k.starts_with(&prefix)).flat_map(|(_, r)| r.by_bucket.values()).map(|t| t.bytes).sum();
        cache.assets.retain(|k, _| !k.starts_with(&prefix));
        cache.bytes -= gone;
    }
    n
}

/// Where manifest.json was looked for, if it's missing.
pub fn missing() -> Option<&'static str> {
    art().missing.as_deref()
}

/// Is there art called `name`?
pub fn has(name: &str) -> bool {
    entry(name).is_some()
}

/// Cable layers of a cross-section asset, in drawing order.
pub fn strokes(name: &str) -> &'static [StrokeLayer] {
    // built-in art only
    art().entries.get(name).map_or(&[], |e| e.strokes.as_slice())
}

// texture for `e` at `scale`; a close one stands in while zooming
fn texture(p: &egui::Painter, name: &str, e: &Entry, scale: f32) -> Option<TextureHandle> {
    let ctx = p.ctx();
    let frame = ctx.cumulative_pass_nr();
    let k = (scale * ctx.pixels_per_point()).max(MIN_ZOOM);
    let bucket = (k.log2() * BUCKETS_PER_OCTAVE).round() as i32;
    let mut guard = art().cache.lock().ok()?;
    let cache = &mut *guard;
    let r = cache.assets.entry(name.to_string()).or_default();
    let run = r.asked.entry(bucket).or_insert((frame, frame));
    if run.1 + 1 < frame {
        run.0 = frame;
    }
    run.1 = frame;
    let steady = run.0 < frame;
    let have = if r.by_bucket.contains_key(&bucket) {
        Some(bucket)
    } else if !steady {
        r.by_bucket.keys().copied().filter(|b| (b - bucket).abs() <= NEAR).min_by_key(|b| (b - bucket).abs())
    } else {
        None
    };
    if let Some(t) = have.and_then(|b| r.by_bucket.get_mut(&b)) {
        t.used = frame;
        return Some(t.tex.clone());
    }

    let max_side = ctx.input(|i| i.max_texture_side).min(MAX_SIDE) as f32;
    let fit = (bucket as f32 / BUCKETS_PER_OCTAVE).exp2().min(max_side / e.view.x.max(1.0)).min(max_side / e.view.y.max(1.0));
    let pw = (e.view.x * fit).ceil().clamp(1.0, max_side) as u32;
    let ph = (e.view.y * fit).ceil().clamp(1.0, max_side) as u32;
    let mut pix = tiny_skia::Pixmap::new(pw, ph)?;
    let ts = e.tree.size();
    resvg::render(&e.tree, tiny_skia::Transform::from_scale(pw as f32 / ts.width(), ph as f32 / ts.height()), &mut pix.as_mut());
    let img = egui::ColorImage::from_rgba_premultiplied([pw as usize, ph as usize], pix.data());
    let tex = ctx.load_texture(format!("art:{name}:{bucket}"), img, egui::TextureOptions::LINEAR);
    let bytes = pw as usize * ph as usize * 4;
    r.by_bucket.insert(bucket, Raster { tex: tex.clone(), bytes, used: frame });
    cache.bytes += bytes;

    evict(cache, frame);
    Some(tex)
}

// over budget: drop the least recently used, never one drawn this frame
fn evict(cache: &mut Cache, frame: u64) {
    while cache.bytes > CACHE_BYTES {
        let oldest = cache
            .assets
            .iter()
            .flat_map(|(n, r)| r.by_bucket.iter().map(move |(b, t)| (t.used, n, *b)))
            .filter(|(used, ..)| *used < frame)
            .min_by_key(|(used, ..)| *used)
            .map(|(_, n, b)| (n.clone(), b));
        let Some((n, b)) = oldest else { break };
        if let Some(t) = cache.assets.get_mut(&n).and_then(|r| r.by_bucket.remove(&b)) {
            cache.bytes -= t.bytes;
        }
    }
}

fn quad(mesh: &mut Mesh, pts: [Pos2; 4], uv: Rect, tint: Color32) {
    let i = mesh.vertices.len() as u32;
    let uvs = [uv.left_top(), uv.right_top(), uv.right_bottom(), uv.left_bottom()];
    for (p, t) in pts.iter().zip(uvs) {
        mesh.vertices.push(egui::epaint::Vertex { pos: *p, uv: t, color: tint });
    }
    mesh.indices.extend_from_slice(&[i, i + 1, i + 2, i, i + 2, i + 3]);
}

// ---- drawing ----

/// Draw the asset with its box stretched to `rect`.
pub fn draw(p: &egui::Painter, name: &str, rect: Rect, tint: Color32) {
    let Some(e) = entry(name) else { return };
    let s = rect.size() / e.size.max(Vec2::splat(0.01));
    let Some(t) = texture(p, name, &e, s.max_elem()) else { return };
    let r = Rect::from_min_size(rect.min - e.origin * s, e.view * s);
    let mut mesh = Mesh::with_texture(t.id());
    mesh.add_rect_with_uv(r, FULL_UV, tint);
    p.add(Shape::mesh(mesh));
}

/// Draw at `scale` with the asset's box centred on `c`.
pub fn draw_centered(p: &egui::Painter, name: &str, c: Pos2, scale: f32, tint: Color32) {
    let Some(e) = entry(name) else { return };
    draw(p, name, Rect::from_center_size(c, e.size * scale), tint);
}

/// Draw turned clockwise by `angle` about `pivot` (art px), with `pivot` on `at`.
pub fn draw_rotated(p: &egui::Painter, name: &str, pivot: Vec2, at: Pos2, scale: f32, angle: f32, flip_x: bool, tint: Color32) {
    let Some(e) = entry(name) else { return };
    let Some(t) = texture(p, name, &e, scale) else { return };
    let (s, c) = angle.sin_cos();
    let map = |x: f32, y: f32| {
        let mut v = (Vec2::new(x, y) - pivot) * scale;
        if flip_x {
            v.x = -v.x;
        }
        at + Vec2::new(v.x * c - v.y * s, v.x * s + v.y * c)
    };
    let (lo, hi) = (-e.origin, e.view - e.origin);
    let mut mesh = Mesh::with_texture(t.id());
    quad(&mut mesh, [map(lo.x, lo.y), map(hi.x, lo.y), map(hi.x, hi.y), map(lo.x, hi.y)], FULL_UV, tint);
    p.add(Shape::mesh(mesh));
}

/// Nine-slice into `rect`, `inset` art px (left, top, right, bottom) kept at `scale`.
pub fn draw9(p: &egui::Painter, name: &str, rect: Rect, scale: f32, inset: [f32; 4], tint: Color32) {
    let Some(e) = entry(name) else { return };
    let Some(t) = texture(p, name, &e, scale) else { return };
    let [l, tp, r, b] = inset;
    let (o, sz, v) = (e.origin, e.size, e.view);
    // edges in the SVG view
    let ux = [0.0, o.x + l, o.x + sz.x - r, v.x];
    let uy = [0.0, o.y + tp, o.y + sz.y - b, v.y];
    // and on screen; the insets shrink together if the rect is too small
    let kx = ((rect.width() / scale) / (l + r).max(0.01)).min(1.0);
    let ky = ((rect.height() / scale) / (tp + b).max(0.01)).min(1.0);
    let sx = [rect.min.x - o.x * scale, rect.min.x + l * scale * kx, rect.max.x - r * scale * kx, rect.max.x + (v.x - o.x - sz.x) * scale];
    let sy = [rect.min.y - o.y * scale, rect.min.y + tp * scale * ky, rect.max.y - b * scale * ky, rect.max.y + (v.y - o.y - sz.y) * scale];
    let mut mesh = Mesh::with_texture(t.id());
    for j in 0..3 {
        for i in 0..3 {
            let uv = Rect::from_min_max(Pos2::new(ux[i] / v.x, uy[j] / v.y), Pos2::new(ux[i + 1] / v.x, uy[j + 1] / v.y));
            mesh.add_rect_with_uv(Rect::from_min_max(Pos2::new(sx[i], sy[j]), Pos2::new(sx[i + 1], sy[j + 1])), uv, tint);
        }
    }
    p.add(Shape::mesh(mesh));
}

/// Repeat the asset's box as `step` screen px tiles from `origin`, over `rect`.
pub fn tile(p: &egui::Painter, name: &str, rect: Rect, origin: Pos2, step: f32, tint: Color32) {
    let Some(e) = entry(name) else { return };
    let Some(t) = texture(p, name, &e, step / e.size.x.max(0.01)) else { return };
    // only the box, so tiles meet exactly
    let uv = Rect::from_min_max((e.origin / e.view).to_pos2(), ((e.origin + e.size) / e.view).to_pos2());
    let first = |o: f32, lo: f32| o + ((lo - o) / step).floor() * step;
    let mut mesh = Mesh::with_texture(t.id());
    let mut y = first(origin.y, rect.min.y);
    while y < rect.max.y {
        let mut x = first(origin.x, rect.min.x);
        while x < rect.max.x {
            mesh.add_rect_with_uv(Rect::from_min_size(Pos2::new(x, y), Vec2::splat(step)), uv, tint);
            x += step;
        }
        y += step;
    }
    p.add(Shape::mesh(mesh));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(feature = "mods")]
    fn mod_art_registers_and_is_replaced() {
        use apricott_mod::art::{scan, AssetBox};
        let dir = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../modkit-tests/fixtures/good/test.with-art"));
        assert_eq!(register_mod_art("test.with-art", dir, &scan(dir).0), 2);
        assert!(has("mod:test.with-art/panel") && has("mod:test.with-art/knob-body"));
        let panel = entry("mod:test.with-art/panel").unwrap();
        assert_eq!((panel.size, panel.origin), (Vec2::new(144.0, 256.0), Vec2::new(0.5, 0.5)));
        // a mod without art has none
        let none = dir.with_file_name("test.passthrough");
        assert_eq!(register_mod_art("test.passthrough", &none, &scan(&none).0), 0);
        // registering again replaces the mod's art; old names go
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="20"><rect width="10" height="20"/></svg>"#.to_vec();
        let boxed = AssetBox { w: 8.0, h: 16.0, ox: 1.0, oy: 2.0, vw: 10.0, vh: 20.0 };
        assert_eq!(replace_mod_art("test.with-art", vec![("bar".into(), svg.clone(), boxed), ("bad".into(), b"<nope".to_vec(), boxed)]), 1);
        assert!(!has("mod:test.with-art/panel"));
        let bar = entry("mod:test.with-art/bar").unwrap();
        assert_eq!((bar.size, bar.origin, bar.view), (Vec2::new(8.0, 16.0), Vec2::new(1.0, 2.0), Vec2::new(10.0, 20.0)));
        // no view size: the SVG's own
        replace_mod_art("test.with-art", vec![("own".into(), svg, AssetBox { vw: 0.0, vh: 0.0, ..boxed })]);
        assert_eq!(entry("mod:test.with-art/own").unwrap().view, Vec2::new(10.0, 20.0));
        // only art the loader accepted
        assert_eq!(register_mod_art("test.with-art", dir, &Default::default()), 0);
        assert!(!has("mod:test.with-art/panel"));
    }
}
