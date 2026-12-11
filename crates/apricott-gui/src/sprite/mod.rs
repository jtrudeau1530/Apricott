pub mod atlas;
pub mod loader;

use std::collections::HashMap;
use egui::{Color32, Rect, TextureHandle};


/// A named region of a sprite sheet.
#[derive(Clone)]
pub struct SpriteRegion {
    pub sheet_name: String,
    pub uv: Rect,
}

/// Loaded sprite sheets and their named regions.
pub struct SpriteCache {
    pub sheets: HashMap<String, TextureHandle>,
    pub regions: HashMap<String, SpriteRegion>,
}

impl SpriteCache {
    pub fn load(ctx: &egui::Context) -> Self {
        let mut cache = Self {
            sheets: HashMap::new(),
            regions: HashMap::new(),
        };

        // shared sheets from assets/sprites/
        let sheets: &[(&str, &str)] = &[
            ("logo", "apricott_logo_16_64.png"),
        ];
        for (name, filename) in sheets {
            let path = apricott_common::paths::asset("sprites").join(filename).to_string_lossy().into_owned();
            if let Some(texture) = loader::load_sprite_sheet(ctx, name, &path) {
                cache.sheets.insert(name.to_string(), texture);
            } else {
                log::warn!("Failed to load sprite sheet: {}", path);
            }
        }

        atlas::register_regions(&mut cache);

        cache
    }

    /// Draw a named sprite into a screen rect.
    pub fn draw(&self, painter: &egui::Painter, sprite_name: &str, screen_rect: Rect, tint: Color32) {
        if let Some(region) = self.regions.get(sprite_name) {
            if let Some(texture) = self.sheets.get(&region.sheet_name) {
                let mut mesh = egui::Mesh::with_texture(texture.id());
                mesh.add_rect_with_uv(screen_rect, region.uv, tint);
                painter.add(egui::Shape::mesh(mesh));
                return;
            }
        }

        // missing sprite: magenta box
        painter.rect_filled(screen_rect, 0.0, Color32::from_rgb(255, 0, 255));
    }

    pub fn has_sprite(&self, name: &str) -> bool {
        self.regions.contains_key(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore]
    fn startup_texture_timing() {
        crate::registry::load_modules(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/modules"));
        let ctx = egui::Context::default();
        let start = std::time::Instant::now();
        let cache = SpriteCache::load(&ctx);
        eprintln!("startup PNGs: {:?}, {} textures", start.elapsed(), cache.sheets.len());
        assert!(cache.has_sprite("logo"));
    }
}
