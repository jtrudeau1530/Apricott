//! A mod's own SVG art in art/: asset boxes and the checks from the art rules.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::validate::Problem;

pub const MAX_FILES: usize = 64;
pub const MAX_FILE_BYTES: u64 = 512 * 1024;
pub const MAX_TOTAL_BYTES: u64 = 4 * 1024 * 1024;
/// Elements in one SVG, as written.
pub const MAX_ELEMENTS: usize = 5000;
/// Elements once every `<use>` is expanded.
pub const MAX_EXPANDED: u64 = 20_000;
/// Nesting of elements and of `<use>` references.
pub const MAX_DEPTH: usize = 64;
/// Largest asset box side and offset, in art px.
pub const MAX_BOX: f32 = 4096.0;

/// Where an asset's box sits in its SVG, in art px (same as assets/art/manifest.json).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct AssetBox {
    pub w: f32,
    pub h: f32,
    #[serde(default)]
    pub ox: f32,
    #[serde(default)]
    pub oy: f32,
    #[serde(default)]
    pub vw: f32,
    #[serde(default)]
    pub vh: f32,
}

/// The assets a mod brings, by name (file stem in art/).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ArtIndex {
    pub assets: BTreeMap<String, AssetBox>,
}

impl ArtIndex {
    pub fn get(&self, name: &str) -> Option<&AssetBox> {
        self.assets.get(name)
    }
}

/// Is `name` a valid asset name (lower case, digits, `-`, `_`)?
pub fn valid_name(name: &str) -> bool {
    let b = name.as_bytes();
    !b.is_empty()
        && b.len() <= 48
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-' || *c == b'_')
}

/// Read and check `dir/art`. A missing art folder is fine (built-in art is used).
pub fn scan(dir: &Path) -> (ArtIndex, Vec<Problem>) {
    let mut index = ArtIndex::default();
    let mut problems = Vec::new();
    let art = dir.join("art");
    let Ok(entries) = std::fs::read_dir(&art) else { return (index, problems) };

    let listed: BTreeMap<String, AssetBox> = match std::fs::read(art.join("manifest.json")) {
        Ok(data) => match serde_json::from_slice(&data) {
            Ok(m) => m,
            Err(e) => {
                problems.push(Problem::error("art/manifest.json", format!("can't read it: {e}")));
                BTreeMap::new()
            }
        },
        Err(_) => BTreeMap::new(),
    };

    let mut svgs: Vec<(String, std::path::PathBuf)> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("svg")))
        .filter_map(|p| Some((p.file_stem()?.to_str()?.to_string(), p)))
        .collect();
    svgs.sort();
    if svgs.len() > MAX_FILES {
        problems.push(Problem::error("art", format!("{} SVG files, at most {MAX_FILES}", svgs.len())));
    }

    let mut total = 0u64;
    for (name, path) in svgs {
        let at = format!("art/{name}.svg");
        if !valid_name(&name) {
            problems.push(Problem::error(&at, "asset names use lower case letters, digits, - and _ (up to 48)"));
            continue;
        }
        let len = std::fs::symlink_metadata(&path).map(|m| m.len()).unwrap_or(0);
        total += len;
        if len > MAX_FILE_BYTES {
            problems.push(Problem::error(&at, format!("{} KB, at most {} KB", len / 1024, MAX_FILE_BYTES / 1024)));
            continue;
        }
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) => {
                problems.push(Problem::error(&at, format!("can't read it: {}", apricott_common::paths::io_cause(&e))));
                continue;
            }
        };
        match check_svg(&text, &at, &mut problems) {
            Some(own_box) => {
                let b = listed.get(&name).copied().unwrap_or(own_box);
                if let Some(e) = check_box(&b) {
                    problems.push(Problem::error(&at, e));
                    continue;
                }
                index.assets.insert(name, b);
            }
            None => continue,
        }
    }
    if total > MAX_TOTAL_BYTES {
        problems.push(Problem::error("art", format!("{} KB of SVG, at most {} KB", total / 1024, MAX_TOTAL_BYTES / 1024)));
    }
    for name in listed.keys().filter(|n| !index.assets.contains_key(*n)) {
        problems.push(Problem::warning("art/manifest.json", format!("lists \"{name}\" but there's no usable art/{name}.svg")));
    }
    (index, problems)
}

/// What's wrong with an asset box, if anything: sizes in 0..4096, offsets and view sizes in range.
pub fn check_box(b: &AssetBox) -> Option<String> {
    let all = [b.w, b.h, b.ox, b.oy, b.vw, b.vh];
    if all.iter().any(|v| !v.is_finite()) {
        return Some("has a size or offset that isn't a number".into());
    }
    if b.w <= 0.0 || b.h <= 0.0 {
        return Some("has no size (width/height or viewBox)".into());
    }
    if b.w > MAX_BOX || b.h > MAX_BOX || b.ox.abs() > MAX_BOX || b.oy.abs() > MAX_BOX || !(0.0..=2.0 * MAX_BOX).contains(&b.vw) || !(0.0..=2.0 * MAX_BOX).contains(&b.vh) {
        return Some(format!("{}x{} is too big; art boxes are at most {MAX_BOX} px a side", b.w, b.h));
    }
    None
}

// Elements under `n` with every `<use>` expanded; None for a `<use>` loop.
fn expanded<'a>(n: roxmltree::Node<'a, 'a>, ids: &BTreeMap<&str, roxmltree::Node<'a, 'a>>, stack: &mut Vec<roxmltree::NodeId>, depth: usize) -> Option<u64> {
    if depth > MAX_DEPTH || stack.contains(&n.id()) {
        return None;
    }
    stack.push(n.id());
    let mut count = 1u64;
    if n.tag_name().name() == "use" {
        let target = n.attributes().find(|a| a.name() == "href").and_then(|a| a.value().strip_prefix('#')).and_then(|id| ids.get(id));
        if let Some(t) = target {
            count = count.saturating_add(expanded(*t, ids, stack, depth + 1)?);
        }
    }
    for c in n.children().filter(|c| c.is_element()) {
        count = count.saturating_add(expanded(c, ids, stack, depth + 1)?);
        if count > MAX_EXPANDED {
            break;
        }
    }
    stack.pop();
    Some(count)
}

/// Check SVG text against the art rules; its own box (width/height, else viewBox) if usable.
pub fn check_svg(text: &str, at: &str, problems: &mut Vec<Problem>) -> Option<AssetBox> {
    let doc = match roxmltree::Document::parse(text) {
        Ok(d) => d,
        Err(e) => {
            problems.push(Problem::error(at, format!("isn't valid SVG: {e}")));
            return None;
        }
    };
    let root = doc.root_element();
    if root.tag_name().name() != "svg" {
        problems.push(Problem::error(at, "isn't an SVG file"));
        return None;
    }
    // keep untrusted files cheap to parse and draw
    let elements: Vec<roxmltree::Node> = doc.descendants().filter(|n| n.is_element()).collect();
    if elements.len() > MAX_ELEMENTS {
        problems.push(Problem::error(at, format!("has {} elements, at most {MAX_ELEMENTS}", elements.len())));
        return None;
    }
    if elements.iter().any(|n| n.ancestors().count() > MAX_DEPTH) {
        problems.push(Problem::error(at, format!("nests deeper than {MAX_DEPTH} levels")));
        return None;
    }
    let ids: BTreeMap<&str, roxmltree::Node> = elements.iter().filter_map(|n| Some((n.attribute("id")?, *n))).collect();
    match expanded(root, &ids, &mut Vec::new(), 0) {
        None => {
            problems.push(Problem::error(at, "has <use> references that loop or nest too deep"));
            return None;
        }
        Some(n) if n > MAX_EXPANDED => {
            problems.push(Problem::error(at, format!("<use> references expand to over {MAX_EXPANDED} elements")));
            return None;
        }
        Some(_) => {}
    }
    let mut ok = true;
    let (mut shadow, mut text_el) = (false, false);
    for n in doc.descendants().filter(|n| n.is_element()) {
        match n.tag_name().name() {
            "filter" | "feDropShadow" | "feGaussianBlur" => shadow = true,
            "text" => text_el = true,
            "image" => {
                problems.push(Problem::error(at, "embeds an image; mod art is SVG shapes only"));
                ok = false;
            }
            _ => {}
        }
        for a in n.attributes().filter(|a| a.name() == "href") {
            if !a.value().starts_with('#') {
                problems.push(Problem::error(at, format!("refers to \"{}\"; art can't load other files or URLs", short(a.value()))));
                ok = false;
            }
        }
    }
    if shadow {
        problems.push(Problem::warning(at, "Apricott art is flat, no shadows or blur"));
    }
    if text_el {
        problems.push(Problem::warning(at, "has text; use real text (a label or the LCD) instead"));
    }
    if !ok {
        return None;
    }
    let num = |name: &str| root.attribute(name).and_then(|v| v.trim().trim_end_matches("px").parse::<f32>().ok());
    let view: Vec<f32> = root
        .attribute("viewBox")
        .map(|v| v.split([' ', ',']).filter(|s| !s.is_empty()).filter_map(|s| s.parse().ok()).collect())
        .unwrap_or_default();
    let (vw, vh) = if view.len() == 4 { (view[2], view[3]) } else { (0.0, 0.0) };
    let w = num("width").unwrap_or(vw);
    let h = num("height").unwrap_or(vh);
    // the whole SVG is the asset, so the view is the box
    Some(AssetBox { w, h, ox: 0.0, oy: 0.0, vw: w, vh: h })
}

// a long attribute value cut for a message
fn short(s: &str) -> String {
    if s.chars().count() > 40 { format!("{}...", s.chars().take(40).collect::<String>()) } else { s.to_string() }
}
