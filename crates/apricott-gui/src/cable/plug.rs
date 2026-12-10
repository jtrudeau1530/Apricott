//! Plugs on the cable ends, seated or loose, turned to follow the cable.

use egui::{Color32, Pos2, Vec2};

use crate::art;
use crate::theme;
use crate::ui::panel::ART_JACK;

// angle that turns the art's +y onto `d`
fn down_to(d: Vec2) -> f32 {
    d.y.atan2(d.x) - std::f32::consts::FRAC_PI_2
}

/// Direction the cable leaves `pts[0]`, towards the first point `dist` away.
pub fn leave_dir(pts: &[Pos2], dist: f32) -> Vec2 {
    let o = pts[0];
    let q = pts.iter().find(|q| (**q - o).length() >= dist).or(pts.last()).copied().unwrap_or(o);
    let d = (q - o).normalized();
    if d.is_finite() && d.length() > 0.5 { d } else { Vec2::new(0.0, 1.0) }
}

/// Plug seated at `at`, body leaning out along `d`. `size` is the jack's screen size.
pub fn draw_plugged(p: &egui::Painter, at: Pos2, d: Vec2, size: f32, ci: usize) {
    if ci == apricott_common::control::RIBBON {
        return draw_control_plugged(p, at, size);
    }
    if ci == apricott_common::control::DATA_CABLE {
        return draw_data_plug(p, at, size);
    }
    // collar centre at (12, 7.2) in the art, body down
    let name = format!("plug/seated-{}", theme::color_name(ci));
    art::draw_rotated(p, &name, Vec2::new(12.0, 7.2), at, size / ART_JACK, down_to(d), false, Color32::WHITE);
}

/// Loose plug at the cable end, the cable arriving from `-d`.
pub fn draw_loose(p: &egui::Painter, end: Pos2, d: Vec2, size: f32, ci: usize) {
    if ci == apricott_common::control::RIBBON {
        return draw_control_loose(p, end, d, size);
    }
    if ci == apricott_common::control::DATA_CABLE {
        return draw_data_loose(p, end, d, size);
    }
    // right-angle plug on its side, cable leaving the strain relief at (16.5, 22.2), down
    let name = format!("plug/loose-{}", theme::color_name(ci));
    art::draw_rotated(p, &name, Vec2::new(16.5, 22.2), end, size / ART_JACK, down_to(-d), false, Color32::WHITE);
}

/// 4-pin control plug seated in its socket.
pub fn draw_control_plugged(p: &egui::Painter, at: Pos2, size: f32) {
    // housing centre at (12, 8.4) in the art
    art::draw_rotated(p, "plug/control-seated", Vec2::new(12.0, 8.4), at, size / ART_JACK, 0.0, false, Color32::WHITE);
}

/// Loose 4-pin control plug, pins pointing along `d`.
pub fn draw_control_loose(p: &egui::Painter, end: Pos2, d: Vec2, size: f32) {
    // cable end at (12, 31.2) in the art, pins up
    art::draw_rotated(p, "plug/control-loose", Vec2::new(12.0, 31.2), end, size / ART_JACK, down_to(-d), false, Color32::WHITE);
}

/// Small grey data clip-plug seated in its port.
pub fn draw_data_plug(p: &egui::Painter, at: Pos2, size: f32) {
    // body centre at (12, 7.2) in the art
    art::draw_rotated(p, "plug/data-seated", Vec2::new(12.0, 7.2), at, size / ART_JACK, 0.0, false, Color32::WHITE);
}

/// Loose data plug, boot towards the cable, body along `d`.
pub fn draw_data_loose(p: &egui::Painter, end: Pos2, d: Vec2, size: f32) {
    // same art as seated, boot end at (12, 21.6)
    art::draw_rotated(p, "plug/data-seated", Vec2::new(12.0, 21.6), end, size / ART_JACK, down_to(-d), false, Color32::WHITE);
}

/// Data plug in a side-edge port, seen side-on, sticking out along `d`.
pub fn draw_side_plug(p: &egui::Painter, at: Pos2, d: Vec2, size: f32) {
    // port end at (2, 11) in the art, plug pointing right
    art::draw_rotated(p, "plug/data-side-edge-port", Vec2::new(2.0, 11.0), at, size / ART_JACK, 0.0, d.x < 0.0, Color32::WHITE);
}
