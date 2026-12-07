//! Canvas background: snap dots plus faint lines every module width.

use apricott_common::module::{GRID, MODULE_W};

pub fn draw_canvas_background(painter: &egui::Painter, rect: egui::Rect, origin: egui::Pos2, scale: f32) {
    let step = GRID as f32 * scale;
    let major = MODULE_W as f32 * scale;
    let line = egui::Color32::from_rgb(40, 43, 48);
    let dot = egui::Color32::from_rgb(58, 62, 68);
    // major lines
    let first = |o: f32, lo: f32, st: f32| o + ((lo - o) / st).floor() * st;
    let mut x = first(origin.x, rect.min.x, major);
    while x <= rect.max.x {
        painter.line_segment([egui::pos2(x, rect.min.y), egui::pos2(x, rect.max.y)], egui::Stroke::new(1.0_f32, line));
        x += major;
    }
    let mut y = first(origin.y, rect.min.y, major);
    while y <= rect.max.y {
        painter.line_segment([egui::pos2(rect.min.x, y), egui::pos2(rect.max.x, y)], egui::Stroke::new(1.0_f32, line));
        y += major;
    }
    // snap dots (skip when zoomed far out)
    if step >= 10.0 {
        let mut y = first(origin.y, rect.min.y, step);
        while y <= rect.max.y {
            let mut x = first(origin.x, rect.min.x, step);
            while x <= rect.max.x {
                painter.circle_filled(egui::pos2(x, y), 1.2, dot);
                x += step;
            }
            y += step;
        }
    }
}
