//! Faceplates, sockets, buttons, knobs and LCD bezels. Positions are in 64x256 panel-art units.

use apricott_common::jack::JackKind;
use egui::{Color32, Pos2, Rect, Vec2};

use crate::art;

// legend colours of a latched button
const AMBER: Color32 = Color32::from_rgb(255, 176, 72);
const RED: Color32 = Color32::from_rgb(255, 96, 80);
/// Jack size in the art.
pub const ART_JACK: f32 = 12.0;

/// Multiply a colour by a tint. White leaves it unchanged.
pub fn tinted(c: Color32, tint: Color32) -> Color32 {
    if tint == Color32::WHITE {
        return c;
    }
    let m = |a: u8, b: u8| ((a as u16 * b as u16) / 255) as u8;
    Color32::from_rgba_unmultiplied(m(c.r(), tint.r()), m(c.g(), tint.g()), m(c.b(), tint.b()), m(c.a(), tint.a()))
}

/// Screen point of a panel-art position in a module drawn in `rect`.
pub fn art_pos(rect: Rect, x: f32, y: f32) -> Pos2 {
    Pos2::new(rect.min.x + x * rect.width() / 64.0, rect.min.y + y * rect.height() / 256.0)
}

/// Faceplate of any size. `s` is screen px per base px, `lcd` adds the standard top LCD.
pub fn draw_panel_sized(p: &egui::Painter, rect: Rect, s: f32, tint: Color32, lcd: bool) {
    // corners (screws, rounding) keep their size, the rest stretches
    art::draw9(p, "panel/faceplate-no-lcd", rect, s, [16.0, 10.0, 16.0, 10.0], tint);
    if lcd {
        draw_lcd_window(p, super::lcd::lcd_rect(rect), s, tint);
    }
}

/// LCD window with its bezel.
pub fn draw_lcd_window(p: &egui::Painter, lcd: Rect, s: f32, tint: Color32) {
    art::draw9(p, "lcd/window", lcd, s, [2.0; 4], tint);
}

/// 4-pin control socket. `size` is the jack's screen size.
pub fn draw_control_socket(p: &egui::Painter, c: Pos2, size: f32, kind: JackKind, tint: Color32) {
    let name = match kind {
        JackKind::Input => "socket/control-in",
        JackKind::Output => "socket/control-out",
    };
    art::draw_centered(p, name, c, size / ART_JACK, tint);
}

/// Micro-USB style DATA port. `size` is the jack's screen size.
pub fn draw_data_socket(p: &egui::Painter, c: Pos2, size: f32, kind: JackKind, tint: Color32) {
    let name = match kind {
        JackKind::Input => "socket/data-in",
        JackKind::Output => "socket/data-out",
    };
    art::draw_centered(p, name, c, size / ART_JACK, tint);
}

/// DATA port set into the panel's side edge. `side` is +1 right, -1 left.
pub fn draw_edge_socket(p: &egui::Painter, c: Pos2, size: f32, side: i8, kind: JackKind, tint: Color32) {
    // the in-port art sits on a right edge, the out-port art on a left edge
    let (name, art_side, tag) = match kind {
        JackKind::Input => ("socket/edge-in-right-edge", 1, "IN"),
        JackKind::Output => ("socket/edge-out-left-edge", -1, "OUT"),
    };
    let s = size / ART_JACK;
    let pivot = Vec2::new(if art_side > 0 { 12.0 } else { 0.0 }, 6.0);
    art::draw_rotated(p, name, pivot, c, s, 0.0, art_side != side, tint);
    let align = if side > 0 { egui::Align2::RIGHT_CENTER } else { egui::Align2::LEFT_CENTER };
    p.text(Pos2::new(c.x - side as f32 * size * 0.77, c.y), align, tag, egui::FontId::proportional(size * 0.42), tinted(socket_color(kind), tint));
}

/// Push button. `down` = pressed or latched, `lit` = legend glows, red or amber.
pub fn draw_button(p: &egui::Painter, r: Rect, s: f32, down: bool, lit: bool, red: bool, legend: &str, tint: Color32) {
    let latched = if red { "button/latched-red" } else { "button/latched-amber" };
    draw_button_with(p, ["button/up", "button/down", latched], r, s, down, lit, red, legend, tint);
}

/// [`draw_button`] with other art: up, down and latched.
#[allow(clippy::too_many_arguments)]
pub fn draw_button_with(p: &egui::Painter, art: [&str; 3], r: Rect, s: f32, down: bool, lit: bool, red: bool, legend: &str, tint: Color32) {
    let glow = if red { RED } else { AMBER };
    let name = if lit {
        art[2]
    } else if down {
        art[1]
    } else {
        art[0]
    };
    art::draw9(p, name, r, s, [3.0; 4], tint);
    let cap = r.translate(Vec2::new(0.0, if down { 1.4 * s } else { 0.0 })).shrink(if down { 0.6 * s } else { 0.0 });
    let col = if lit { glow } else { Color32::from_gray(170) };
    p.text(cap.center(), egui::Align2::CENTER_CENTER, legend, egui::FontId::proportional((cap.height() * 0.5).min(cap.width() * 0.32)), tinted(col, tint));
}

/// Art names of a knob's parts.
pub struct KnobArt<'a> {
    pub body: &'a str,
    pub pointer: &'a str,
    /// Major lit, major unlit, minor lit, minor unlit.
    pub ticks: [&'a str; 4],
}

/// The built-in knob.
pub const KNOB_ART: KnobArt<'static> = KnobArt {
    body: "knob/body",
    pointer: "knob/pointer",
    ticks: ["knob/tick-major-lit", "knob/tick-major-unlit", "knob/tick-minor-lit", "knob/tick-minor-unlit"],
};

/// Knob with its pointer at `frac` (0..1 = 7 to 5 o'clock).
/// `center_zero` lights ticks from 12 o'clock.
pub fn draw_knob(p: &egui::Painter, c: Pos2, r: f32, frac: f32, center_zero: bool, s: f32, tint: Color32) {
    draw_knob_with(p, &KNOB_ART, c, r, frac, center_zero, s, tint);
}

/// [`draw_knob`] with other art.
#[allow(clippy::too_many_arguments)]
pub fn draw_knob_with(p: &egui::Painter, art: &KnobArt, c: Pos2, r: f32, frac: f32, center_zero: bool, s: f32, tint: Color32) {
    let angle = |v: f32| KNOB_A0 + (KNOB_A1 - KNOB_A0) * v;
    for i in 0..=10 {
        let v = i as f32 / 10.0;
        let lit = if center_zero { (v - 0.5) * (frac - 0.5) >= 0.0 && (v - 0.5).abs() <= (frac - 0.5).abs() + 0.001 } else { v <= frac + 0.001 };
        let major = i == 0 || i == 5 || i == 10;
        let name = art.ticks[match (major, lit) {
            (true, true) => 0,
            (true, false) => 1,
            (false, true) => 2,
            (false, false) => 3,
        }];
        tick_at(p, name, c, r, angle(v), s, tint);
    }
    art::draw_centered(p, art.body, c, r / 20.0, tint);
    art::draw_rotated(p, art.pointer, Vec2::new(20.0, 20.0), c, r / 20.0, angle(frac), false, tint);
}

/// Knob travel, 7 to 5 o'clock.
pub const KNOB_A0: f32 = -225.0 * std::f32::consts::PI / 180.0;
pub const KNOB_A1: f32 = 45.0 * std::f32::consts::PI / 180.0;

fn tick_at(p: &egui::Painter, name: &str, c: Pos2, r: f32, angle: f32, s: f32, tint: Color32) {
    // knob centre at (26, 26) in the art, radius 20, tick pointing right
    let at = c + Vec2::new(angle.cos(), angle.sin()) * r;
    art::draw_rotated(p, name, Vec2::new(46.0, 26.0), at, s, angle, false, tint);
}

/// Fader slot along `track` (top or right end = 1, other end = 0) and its cap at `frac`.
/// A horizontal track turns the cap on its side.
pub fn draw_fader(p: &egui::Painter, track: [Pos2; 2], frac: f32, slot: &str, cap: &str, s: f32, tint: Color32) {
    let [hi, lo] = track;
    let horizontal = (hi.y - lo.y).abs() < (hi.x - lo.x).abs();
    if horizontal {
        let r = Rect::from_min_max(Pos2::new(lo.x.min(hi.x) - 4.0 * s, lo.y - 2.0 * s), Pos2::new(lo.x.max(hi.x) + 4.0 * s, lo.y + 2.0 * s));
        art::draw9(p, slot, r, s, [2.0, 0.0, 2.0, 0.0], tint);
    } else {
        let r = Rect::from_min_max(Pos2::new(hi.x - 2.0 * s, hi.y.min(lo.y) - 4.0 * s), Pos2::new(hi.x + 2.0 * s, hi.y.max(lo.y) + 4.0 * s));
        art::draw9(p, slot, r, s, [0.0, 2.0, 0.0, 2.0], tint);
    }
    let at = lo + (hi - lo) * frac.clamp(0.0, 1.0);
    if horizontal {
        art::draw_rotated(p, cap, Vec2::new(13.0, 6.0), at, s, std::f32::consts::FRAC_PI_2, false, tint);
    } else {
        art::draw(p, cap, Rect::from_center_size(at, Vec2::new(26.0, 12.0) * s), tint);
    }
}

/// 3.5 mm socket. `size` is the jack's screen size.
pub fn draw_socket(p: &egui::Painter, c: Pos2, size: f32, kind: JackKind, tint: Color32) {
    let name = match kind {
        JackKind::Input => "socket/audio-in",
        JackKind::Output => "socket/audio-out",
    };
    art::draw_centered(p, name, c, size / ART_JACK, tint);
}

/// Ring colour by direction, orange = in, purple = out.
pub fn socket_color(kind: JackKind) -> Color32 {
    match kind {
        JackKind::Input => Color32::from_rgb(232, 140, 52),
        JackKind::Output => Color32::from_rgb(140, 96, 222),
    }
}

/// Bar linking the two jacks of a stereo pair.
pub fn draw_pair_mark(p: &egui::Painter, a: Pos2, b: Pos2, size: f32, tint: Color32) {
    art::draw_centered(p, "socket/stereo-pair-mark", a + (b - a) * 0.5, size / ART_JACK, tint);
}
