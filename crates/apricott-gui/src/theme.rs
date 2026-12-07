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

/// Cable colours as (edge, mid, core).
pub const CABLE_COLORS: &[(Color32, Color32, Color32)] = &[
    (Color32::from_rgb(74, 34, 8),    Color32::from_rgb(214, 112, 30), Color32::from_rgb(255, 196, 110)), // copper orange
    (Color32::from_rgb(0, 70, 130),   Color32::from_rgb(0, 120, 200),  Color32::from_rgb(60, 170, 255)),  // blue
    (Color32::from_rgb(100, 20, 20),  Color32::from_rgb(180, 40, 40),  Color32::from_rgb(255, 90, 70)),   // red
    (Color32::from_rgb(20, 90, 30),   Color32::from_rgb(40, 160, 60),  Color32::from_rgb(90, 220, 100)),  // green
    (Color32::from_rgb(90, 30, 100),  Color32::from_rgb(160, 60, 180), Color32::from_rgb(220, 120, 240)), // purple
    (Color32::from_rgb(120, 100, 10), Color32::from_rgb(200, 180, 30), Color32::from_rgb(255, 230, 70)),  // yellow
];
pub const JACK_HIT_RADIUS: f32 = 12.0;
pub const SLOT_GLOW: Color32 = Color32::from_rgba_premultiplied(100, 200, 255, 60);
pub const SLOT_GLOW_OCCUPIED: Color32 = Color32::from_rgba_premultiplied(255, 60, 60, 80);

// ---- trash zone ----
pub const TRASH_ZONE_SIZE: f32 = 64.0;
pub const TRASH_ZONE_HOVER_SIZE: f32 = 96.0;
pub const TRASH_ZONE_COLOR: Color32 = Color32::from_rgba_premultiplied(40, 40, 40, 180);
pub const TRASH_ZONE_HOVER_COLOR: Color32 = Color32::from_rgba_premultiplied(180, 50, 50, 200);
