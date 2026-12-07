//! Canvas geometry: positions are in base pixels, `scale` maps them to screen.

use apricott_common::module::{MODULE_H, MODULE_W};

pub struct RackGrid {
    /// Screen pixels per base pixel (the zoom).
    pub scale: f32,
}

/// Default zoom.
pub const BASE_SCALE: f32 = 2.4;

impl RackGrid {
    pub fn new() -> Self {
        Self { scale: BASE_SCALE }
    }

    pub fn module_size_px(&self) -> egui::Vec2 {
        egui::vec2(MODULE_W as f32 * self.scale, MODULE_H as f32 * self.scale)
    }

    /// Screen size of a module of `size` base pixels.
    pub fn size_px(&self, size: [i32; 2]) -> egui::Vec2 {
        egui::vec2(size[0] as f32 * self.scale, size[1] as f32 * self.scale)
    }

    /// Screen rect of a module (base-pixel `size`) at canvas position `pos`.
    pub fn module_rect(&self, pos: [i32; 2], size: [i32; 2], origin: egui::Pos2) -> egui::Rect {
        egui::Rect::from_min_size(
            egui::pos2(origin.x + pos[0] as f32 * self.scale, origin.y + pos[1] as f32 * self.scale),
            self.size_px(size),
        )
    }

    /// Canvas position (base pixels, unsnapped) of a screen point.
    pub fn to_canvas(&self, screen: egui::Pos2, origin: egui::Pos2) -> [f32; 2] {
        [(screen.x - origin.x) / self.scale, (screen.y - origin.y) / self.scale]
    }
}
