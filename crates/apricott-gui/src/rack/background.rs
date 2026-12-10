//! Canvas background: snap dots plus faint lines every module width, tiled from the art.

use apricott_common::module::MODULE_W;

use crate::art;

pub fn draw_canvas_background(painter: &egui::Painter, rect: egui::Rect, origin: egui::Pos2, scale: f32) {
    art::tile(painter, "canvas/background-tile", rect, origin, MODULE_W as f32 * scale, egui::Color32::WHITE);
}
