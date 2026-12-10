use egui::Color32;

/// Base unit size in pixels, before zoom.
pub const UNIT_PX: f32 = 64.0;
/// Module width in units.
pub const MODULE_WIDTH_UNITS: usize = 1;
/// Module height in units.
pub const MODULE_HEIGHT_UNITS: usize = 4;
/// Base module width in pixels.
pub const MODULE_BASE_WIDTH: f32 = apricott_common::module::MODULE_W as f32;
/// Base module height in pixels.
pub const MODULE_BASE_HEIGHT: f32 = 256.0;
/// Default rack columns.
pub const DEFAULT_SLOT_COUNT: usize = 8;
/// Default rack rows.
pub const DEFAULT_ROW_COUNT: usize = 2;

// ---- colours ----
pub const RACK_BG: Color32 = Color32::from_rgb(30, 32, 36);
pub const CABLE_WIDTH: f32 = 5.0;

/// Cable colours, named as in assets/art.
pub const COLOR_NAMES: [&str; 6] = ["copper-orange", "blue", "red", "green", "purple", "yellow"];
/// Art name of cable colour `ci`.
pub fn color_name(ci: usize) -> &'static str {
    COLOR_NAMES[ci % COLOR_NAMES.len()]
}

pub const JACK_HIT_RADIUS: f32 = 12.0;

// ---- trash zone ----
pub const TRASH_ZONE_SIZE: f32 = 64.0;
pub const TRASH_ZONE_HOVER_SIZE: f32 = 96.0;
