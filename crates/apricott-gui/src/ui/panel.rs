//! Flat faceplates, sockets and LCD bezels. Positions are in 64x256 panel-art units.

use egui::{Color32, Pos2, Rect, Stroke, Vec2};

const BODY: Color32 = Color32::from_rgb(58, 62, 74);
const EDGE_LIGHT: Color32 = Color32::from_rgb(92, 98, 114);
const EDGE_DARK: Color32 = Color32::from_rgb(40, 43, 52);
const OUTLINE: Color32 = Color32::from_rgb(16, 17, 21);
const SCREW: Color32 = Color32::from_rgb(112, 116, 128);
const SCREW_SLOT: Color32 = Color32::from_rgb(52, 55, 64);

/// Multiply a colour by a tint. White leaves it unchanged.
pub fn tinted(c: Color32, tint: Color32) -> Color32 {
    if tint == Color32::WHITE {
        return c;
    }
    let m = |a: u8, b: u8| ((a as u16 * b as u16) / 255) as u8;
    Color32::from_rgba_unmultiplied(m(c.r(), tint.r()), m(c.g(), tint.g()), m(c.b(), tint.b()), m(c.a(), tint.a()))
}

/// Screen point of a panel-art position in a module drawn in `rect`.
pub fn art(rect: Rect, x: f32, y: f32) -> Pos2 {
    Pos2::new(rect.min.x + x * rect.width() / 64.0, rect.min.y + y * rect.height() / 256.0)
}

/// Faceplate of any size. `s` is screen px per base px, `lcd` adds the standard top LCD.
pub fn draw_panel_sized(p: &egui::Painter, rect: Rect, s: f32, tint: Color32, lcd: bool) {
    let round = (3.0 * s).max(1.5);
    let t = |c| tinted(c, tint);
    // soft shadow on the canvas
    for (grow, off, a) in [(3.0, 3.0, 26u8), (1.5, 2.0, 46), (0.5, 1.0, 70)] {
        p.rect_filled(rect.translate(Vec2::new(0.0, off * s)).expand(grow * s), round + grow * s, t(Color32::from_black_alpha(a)));
    }
    p.rect_filled(rect, round, t(BODY));
    // light top/left edge, dark bottom/right
    let w = (0.6 * s).max(1.0);
    let inner = rect.shrink(w * 0.5);
    p.line_segment([Pos2::new(inner.min.x + round, inner.min.y), Pos2::new(inner.max.x - round, inner.min.y)], Stroke::new(w, t(EDGE_LIGHT)));
    p.line_segment([Pos2::new(inner.min.x, inner.min.y + round), Pos2::new(inner.min.x, inner.max.y - round)], Stroke::new(w, t(EDGE_LIGHT.gamma_multiply(0.6))));
    p.line_segment([Pos2::new(inner.min.x + round, inner.max.y), Pos2::new(inner.max.x - round, inner.max.y)], Stroke::new(w, t(EDGE_DARK)));
    p.line_segment([Pos2::new(inner.max.x, inner.min.y + round), Pos2::new(inner.max.x, inner.max.y - round)], Stroke::new(w, t(EDGE_DARK)));
    p.rect_stroke(rect, round, Stroke::new((0.5 * s).max(1.0), t(OUTLINE)), egui::StrokeKind::Outside);
    // screws, 11.25 x 4.5 base px in from each corner
    for (x, y) in [(11.25, 4.5), (rect.width() / s - 11.25, 4.5), (11.25, rect.height() / s - 4.5), (rect.width() / s - 11.25, rect.height() / s - 4.5)] {
        screw(p, rect.min + Vec2::new(x, y) * s, 2.0 * s, tint);
    }
    if !lcd {
        return;
    }
    // LCD bezel and window
    draw_lcd_window(p, super::lcd::lcd_rect(rect), s, tint);
}

/// LCD window with its bezel.
pub fn draw_lcd_window(p: &egui::Painter, lcd: Rect, s: f32, tint: Color32) {
    let t = |c| tinted(c, tint);
    let bezel = lcd.expand(1.6 * s);
    p.rect_filled(bezel, 1.5 * s, t(Color32::from_rgb(20, 22, 24)));
    p.rect_stroke(bezel, 1.5 * s, Stroke::new((0.4 * s).max(1.0), t(Color32::from_rgb(78, 83, 96))), egui::StrokeKind::Outside);
    p.rect_filled(lcd, 0.8 * s, t(super::lcd::WINDOW));
}

/// 4-pin control socket. `size` is the jack's screen size.
pub fn draw_control_socket(p: &egui::Painter, c: Pos2, size: f32, ring: Color32, tint: Color32) {
    let t = |col| tinted(col, tint);
    let half = size * 0.55;
    let body = Rect::from_center_size(c, Vec2::splat(half * 2.0));
    p.rect_filled(body.translate(Vec2::new(0.0, size * 0.06)), size * 0.12, t(Color32::from_black_alpha(70)));
    p.rect_filled(body, size * 0.12, t(Color32::from_rgb(150, 155, 166)));
    p.rect_stroke(body, size * 0.12, Stroke::new((size * 0.05).max(0.8), t(Color32::from_rgb(70, 74, 84))), egui::StrokeKind::Inside);
    let inner = body.shrink(size * 0.14);
    p.rect_filled(inner, size * 0.08, t(ring));
    let hole = inner.shrink(size * 0.1);
    p.rect_filled(hole, size * 0.05, t(Color32::from_rgb(12, 12, 14)));
    for (dx, dy) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
        p.circle_filled(c + Vec2::new(dx, dy) * size * 0.14, size * 0.06, t(Color32::from_rgb(200, 170, 90)));
    }
}

/// Network-style DATA port. `size` is the jack's screen size.
pub fn draw_data_socket(p: &egui::Painter, c: Pos2, size: f32, kind: apricott_common::jack::JackKind, tint: Color32) {
    let t = |col| tinted(col, tint);
    let body = Rect::from_center_size(c, Vec2::new(size * 0.9, size * 0.8));
    p.rect_filled(body.translate(Vec2::new(0.0, size * 0.05)), size * 0.08, t(Color32::from_black_alpha(70)));
    p.rect_filled(body, size * 0.08, t(Color32::from_rgb(120, 126, 138)));
    // frame in the direction colour
    p.rect_stroke(body, size * 0.08, Stroke::new((size * 0.1).max(1.0), t(socket_color(kind))), egui::StrokeKind::Inside);
    let slot = body.shrink2(Vec2::new(size * 0.13, size * 0.14));
    p.rect_filled(slot, size * 0.04, t(Color32::from_rgb(14, 15, 18)));
    let notch = Rect::from_center_size(Pos2::new(c.x, slot.max.y), Vec2::new(size * 0.22, size * 0.14));
    p.rect_filled(notch, 0.0, t(Color32::from_rgb(14, 15, 18)));
    for k in 0..4 {
        let x = slot.min.x + slot.width() * (k as f32 + 0.5) / 4.0;
        p.line_segment([Pos2::new(x, slot.min.y + size * 0.04), Pos2::new(x, slot.min.y + size * 0.14)], Stroke::new((size * 0.04).max(0.6), t(Color32::from_rgb(200, 170, 90))));
    }
}

/// DATA port set into the panel's side edge. `side` is +1 right, -1 left.
pub fn draw_edge_socket(p: &egui::Painter, c: Pos2, size: f32, side: i8, kind: apricott_common::jack::JackKind, tint: Color32) {
    let t = |col| tinted(col, tint);
    let s = side as f32;
    let depth = size * 0.62;
    let h = size * 0.95;
    let body = Rect::from_two_pos(Pos2::new(c.x, c.y - h / 2.0), Pos2::new(c.x - s * depth, c.y + h / 2.0));
    p.rect_filled(body.translate(Vec2::new(0.0, size * 0.05)), size * 0.06, t(Color32::from_black_alpha(60)));
    p.rect_filled(body, size * 0.06, t(Color32::from_rgb(150, 154, 162)));
    p.rect_stroke(body, size * 0.06, Stroke::new((size * 0.05).max(0.7), t(Color32::from_rgb(70, 74, 84))), egui::StrokeKind::Inside);
    // opening, a thin dark line on the edge
    p.line_segment([Pos2::new(c.x - s * size * 0.06, c.y - h * 0.3), Pos2::new(c.x - s * size * 0.06, c.y + h * 0.3)], Stroke::new((size * 0.08).max(0.8), t(Color32::from_rgb(40, 42, 48))));
    // direction stripe on the inner side
    let ring = socket_color(kind);
    let x_in = c.x - s * depth;
    p.line_segment([Pos2::new(x_in + s * size * 0.06, body.min.y + size * 0.1), Pos2::new(x_in + s * size * 0.06, body.max.y - size * 0.1)], Stroke::new((size * 0.12).max(1.0), t(ring)));
    let tag = match kind {
        apricott_common::jack::JackKind::Input => "IN",
        apricott_common::jack::JackKind::Output => "OUT",
    };
    let align = if side > 0 { egui::Align2::RIGHT_CENTER } else { egui::Align2::LEFT_CENTER };
    p.text(Pos2::new(x_in - s * size * 0.15, c.y), align, tag, egui::FontId::proportional(size * 0.42), t(ring));
}

/// Push button. `down` = pressed or latched, `lit` = legend glows in `glow`.
pub fn draw_button(p: &egui::Painter, r: Rect, s: f32, down: bool, lit: bool, glow: Color32, legend: &str, tint: Color32) {
    let t = |col| tinted(col, tint);
    let round = 2.5 * s;
    // well in the panel
    p.rect_filled(r.expand(1.2 * s), round + 1.0 * s, t(Color32::from_rgb(28, 30, 36)));
    let travel = if down { 1.4 * s } else { 0.0 };
    if !down {
        p.rect_filled(r.translate(Vec2::new(0.0, 1.6 * s)), round, t(Color32::from_black_alpha(120)));
    }
    let cap = r.translate(Vec2::new(0.0, travel)).shrink(if down { 0.6 * s } else { 0.0 });
    let face = if down { Color32::from_rgb(70, 74, 84) } else { Color32::from_rgb(92, 98, 110) };
    p.rect_filled(cap, round, t(face));
    if !down {
        p.line_segment(
            [cap.left_top() + Vec2::new(round, 0.6 * s), cap.right_top() + Vec2::new(-round, 0.6 * s)],
            Stroke::new((0.6 * s).max(1.0), t(Color32::from_rgb(130, 136, 150))),
        );
    }
    let col = if lit { glow } else { Color32::from_gray(170) };
    p.text(cap.center(), egui::Align2::CENTER_CENTER, legend, egui::FontId::proportional((cap.height() * 0.5).min(cap.width() * 0.32)), t(col));
}

/// Knob with its pointer at `frac` (0..1 = 7 to 5 o'clock).
/// `center_zero` lights ticks from 12 o'clock.
pub fn draw_knob(p: &egui::Painter, c: Pos2, r: f32, frac: f32, center_zero: bool, s: f32, tint: Color32) {
    let t = |col| tinted(col, tint);
    let (a0, a1) = (-225.0_f32.to_radians(), 45.0_f32.to_radians());
    let angle = |v: f32| a0 + (a1 - a0) * v;
    let amber = Color32::from_rgb(255, 176, 72);
    for i in 0..=10 {
        let v = i as f32 / 10.0;
        let lit = if center_zero { (v - 0.5) * (frac - 0.5) >= 0.0 && (v - 0.5).abs() <= (frac - 0.5).abs() + 0.001 } else { v <= frac + 0.001 };
        let d = Vec2::new(angle(v).cos(), angle(v).sin());
        let major = i == 0 || i == 5 || i == 10;
        p.line_segment(
            [c + d * (r + 2.0 * s), c + d * (r + if major { 5.5 } else { 4.0 } * s)],
            Stroke::new(if major { 1.6_f32 } else { 1.0 } * s.max(1.0) / 1.6, t(if lit { amber } else { Color32::from_gray(90) })),
        );
    }
    p.circle_filled(c + Vec2::new(0.0, 1.2 * s), r, t(Color32::from_black_alpha(110)));
    p.circle_filled(c, r, t(Color32::from_rgb(52, 56, 64)));
    p.circle_filled(c, r * 0.82, t(Color32::from_rgb(78, 84, 94)));
    let d = Vec2::new(angle(frac).cos(), angle(frac).sin());
    p.line_segment([c + d * (r * 0.25), c + d * (r * 0.78)], Stroke::new((1.0 * s).max(1.2), t(amber)));
}

fn screw(p: &egui::Painter, c: Pos2, r: f32, tint: Color32) {
    if r < 0.8 {
        return;
    }
    p.circle_filled(c, r, tinted(SCREW, tint));
    p.circle_stroke(c, r, Stroke::new((r * 0.25).max(0.6), tinted(SCREW_SLOT, tint)));
    let d = Vec2::new(0.7, -0.7) * r * 0.75;
    p.line_segment([c - d, c + d], Stroke::new((r * 0.35).max(0.7), tinted(SCREW_SLOT, tint)));
}

/// 3.5 mm socket. `size` is the jack's screen size.
pub fn draw_socket(p: &egui::Painter, c: Pos2, size: f32, ring: Color32, tint: Color32) {
    let t = |col| tinted(col, tint);
    p.circle_filled(c + Vec2::new(0.0, size * 0.06), size * 0.6, t(Color32::from_black_alpha(70)));
    p.circle_filled(c, size * 0.56, t(Color32::from_rgb(150, 155, 166)));
    p.circle_stroke(c, size * 0.56, Stroke::new((size * 0.05).max(0.8), t(Color32::from_rgb(70, 74, 84))));
    p.circle_filled(c, size * 0.42, t(ring));
    p.circle_filled(c, size * 0.26, t(Color32::from_rgb(12, 12, 14)));
}

/// Ring colour by direction, orange = in, purple = out.
pub fn socket_color(kind: apricott_common::jack::JackKind) -> Color32 {
    match kind {
        apricott_common::jack::JackKind::Input => Color32::from_rgb(232, 140, 52),
        apricott_common::jack::JackKind::Output => Color32::from_rgb(140, 96, 222),
    }
}

/// Bar linking the two jacks of a stereo pair.
pub fn draw_pair_mark(p: &egui::Painter, a: Pos2, b: Pos2, size: f32, tint: Color32) {
    let m = a + (b - a) * 0.5;
    let half = Vec2::new(size * 0.22, 0.0);
    p.line_segment([m - half, m + half], Stroke::new((size * 0.12).max(1.0), tinted(Color32::from_rgb(30, 32, 38), tint)));
}
