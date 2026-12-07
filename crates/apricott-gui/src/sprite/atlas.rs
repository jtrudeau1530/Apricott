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
    // rack_sheet.png: 256x256, rack section with the rails baked in
    let (sw, sh) = (256.0, 256.0);
    let s = "rack_sheet";
    cache.regions.insert("rack_tile".into(), region(s, 0.0, 0.0, 256.0, 256.0, sw, sh));

    // apricott_logo_16_64.png: standalone 64x16 sprite loaded as its own sheet
    let s = "logo";
    cache.regions.insert("logo".into(), region(s, 0.0, 0.0, 64.0, 16.0, 64.0, 16.0));

    // widgets_sheet.png: 128x128
    let (sw, sh) = (128.0, 128.0);
    let s = "widgets_sheet";
    cache.regions.insert("led_off".into(), region(s, 0.0, 0.0, 8.0, 8.0, sw, sh));
    cache.regions.insert("led_green".into(), region(s, 8.0, 0.0, 8.0, 8.0, sw, sh));
    cache.regions.insert("led_red".into(), region(s, 16.0, 0.0, 8.0, 8.0, sw, sh));
    cache.regions.insert("button_up".into(), region(s, 0.0, 8.0, 16.0, 12.0, sw, sh));
    cache.regions.insert("button_down".into(), region(s, 16.0, 8.0, 16.0, 12.0, sw, sh));

    // cable_sheet.png: 64x64
    let (sw, sh) = (64.0, 64.0);
    let s = "cable_sheet";
    cache.regions.insert("cable_connector".into(), region(s, 0.0, 0.0, 16.0, 16.0, sw, sh));

    // module panels and jacks are loaded per module in load_module_sprites()
}
