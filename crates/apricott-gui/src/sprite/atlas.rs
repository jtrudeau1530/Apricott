use egui::Rect;
use crate::sprite::{SpriteCache, SpriteRegion};

// pixel rect -> normalised UV rect on a sheet
fn px_to_uv(x: f32, y: f32, w: f32, h: f32, sheet_w: f32, sheet_h: f32) -> Rect {
    Rect::from_min_max(
        egui::pos2(x / sheet_w, y / sheet_h),
        egui::pos2((x + w) / sheet_w, (y + h) / sheet_h),
    )
}

fn region(sheet: &str, x: f32, y: f32, w: f32, h: f32, sheet_w: f32, sheet_h: f32) -> SpriteRegion {
    SpriteRegion {
        sheet_name: sheet.to_string(),
        uv: px_to_uv(x, y, w, h, sheet_w, sheet_h),
    }
}

pub fn register_regions(cache: &mut SpriteCache) {
    let s = "logo";
    cache.regions.insert("logo".into(), region(s, 0.0, 0.0, 64.0, 16.0, 64.0, 16.0));
}
