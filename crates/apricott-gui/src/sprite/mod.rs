pub mod atlas;
pub mod loader;

use std::collections::HashMap;
use egui::{Color32, Rect, TextureHandle};

use apricott_common::module::ModuleType;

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
    pub fn load(ctx: &egui::Context, modules: &[ModuleType]) -> Self {
        let mut cache = Self {
            sheets: HashMap::new(),
            regions: HashMap::new(),
        };

        // shared sheets from assets/sprites/
        let sheets: &[(&str, &str)] = &[
            ("rack_sheet", "rack_sheet.png"),
            ("widgets_sheet", "widgets_sheet.png"),
            ("cable_sheet", "cable_sheet.png"),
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

        for module_type in modules {
            Self::load_module_sprites(ctx, &mut cache, module_type);
        }

        atlas::register_regions(&mut cache);

        cache
    }

    fn load_module_sprites(ctx: &egui::Context, cache: &mut SpriteCache, module_type: &ModuleType) {
        let dir = &module_type.asset_dir;

        let panel_path = format!("{}/panel.png", dir);
        let panel_sheet_name = &module_type.panel_sprite;
        if let Some(texture) = loader::load_sprite_sheet(ctx, panel_sheet_name, &panel_path) {
            let size = texture.size();
            cache.sheets.insert(panel_sheet_name.clone(), texture);
            // the panel is the whole image
            cache.regions.insert(
                panel_sheet_name.clone(),
                SpriteRegion {
                    sheet_name: panel_sheet_name.clone(),
                    uv: Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                },
            );
            let _ = size; // unused, full UV
        } else {
            log::warn!("Missing panel texture: {}", panel_path);
        }

        // jack styles this module uses
        let mut loaded_styles = std::collections::HashSet::new();
        for jack_def in &module_type.jack_defs {
            if loaded_styles.contains(&jack_def.jack_style) {
                continue;
            }
            loaded_styles.insert(jack_def.jack_style);

            let jack_filename = format!("jack_{:02}.png", jack_def.jack_style);
            let jack_path = format!("{}/{}", dir, jack_filename);
            let dir_name = std::path::Path::new(dir)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("unknown");
            let jack_sheet_name = format!("mod_{}_jack_{:02}", dir_name, jack_def.jack_style);

            if let Some(texture) = loader::load_sprite_sheet(ctx, &jack_sheet_name, &jack_path) {
                cache.sheets.insert(jack_sheet_name.clone(), texture);
                cache.regions.insert(
                    jack_sheet_name.clone(),
                    SpriteRegion {
                        sheet_name: jack_sheet_name.clone(),
                        uv: Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                    },
                );
            } else {
                log::warn!("Missing jack texture: {}", jack_path);
            }
        }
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
