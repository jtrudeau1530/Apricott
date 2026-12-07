//! Plugs drawn on the cable ends, seated or loose.

use egui::{Color32, Pos2, Shape, Stroke, Vec2};

use crate::theme;

const METAL: Color32 = Color32::from_rgb(196, 200, 208);
const METAL_DARK: Color32 = Color32::from_rgb(110, 114, 124);
const METAL_LIGHT: Color32 = Color32::from_rgb(240, 242, 246);
const INSULATOR: Color32 = Color32::from_rgb(24, 24, 26);

fn colors(ci: usize) -> (Color32, Color32, Color32) {
    theme::CABLE_COLORS[ci % theme::CABLE_COLORS.len()]
}

// a tapered piece along `d` from `o`: `a`..`b`, `w0` wide at `a`, `w1` at `b`
fn piece(p: &egui::Painter, o: Pos2, d: Vec2, a: f32, b: f32, w0: f32, w1: f32, fill: Color32, edge: Color32, ew: f32) {
    let n = Vec2::new(-d.y, d.x);
    let pts = vec![o + d * a + n * w0 * 0.5, o + d * b + n * w1 * 0.5, o + d * b - n * w1 * 0.5, o + d * a - n * w0 * 0.5];
    p.add(Shape::convex_polygon(pts, fill, Stroke::new(ew, edge)));
}

// rounded body from `a` to `b` along `d`
fn capsule(p: &egui::Painter, o: Pos2, d: Vec2, a: f32, b: f32, w: f32, fill: Color32, edge: Color32, ew: f32) {
    let r = w * 0.5;
    p.circle(o + d * (a + r), r, fill, Stroke::new(ew, edge));
    p.circle(o + d * (b - r), r, fill, Stroke::new(ew, edge));
    piece(p, o, d, a + r, b - r, w, w, fill, Color32::TRANSPARENT, 0.0);
    let n = Vec2::new(-d.y, d.x);
    for s in [1.0, -1.0] {
        p.line_segment([o + d * (a + r) + n * r * s, o + d * (b - r) + n * r * s], Stroke::new(ew, edge));
    }
}

fn ridges(p: &egui::Painter, o: Pos2, d: Vec2, a: f32, b: f32, w: f32, c: Color32) {
    let n = Vec2::new(-d.y, d.x);
    for k in 0..3 {
        let t = a + (b - a) * (k as f32 + 1.0) / 4.0;
        p.line_segment([o + d * t + n * w * 0.36, o + d * t - n * w * 0.36], Stroke::new((w * 0.09).max(0.7), c));
    }
}

// highlight on the side facing the light (up-left)
fn shine(p: &egui::Painter, o: Pos2, d: Vec2, a: f32, b: f32, w: f32, c: Color32) {
    let mut n = Vec2::new(-d.y, d.x);
    if n.dot(Vec2::new(-0.35, -1.0)) < 0.0 {
        n = -n;
    }
    p.line_segment([o + d * a + n * w * 0.24, o + d * b + n * w * 0.24], Stroke::new((w * 0.14).max(0.7), c));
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
        return draw_control_plugged(p, at, d, size);
    }
    if ci == apricott_common::control::DATA_CABLE {
        return draw_data_plug(p, at, d, size);
    }
    let (edge, mid, core) = colors(ci);
    let ew = (size * 0.06).max(0.8);
    let body_w = size * 0.8;
    // shadow
    let sh = at + Vec2::new(1.0, 2.0) * (size / 12.0);
    capsule(p, sh, d, -body_w * 0.5, size * 1.0, body_w + size * 0.1, Color32::from_black_alpha(90), Color32::TRANSPARENT, 0.0);
    piece(p, sh, d, size * 0.95, size * 1.5, body_w * 0.8, size * 0.5, Color32::from_black_alpha(70), Color32::TRANSPARENT, 0.0);
    // metal barrel collar in the socket
    p.circle(at, size * 0.52, METAL, Stroke::new(ew, METAL_DARK));
    // strain relief, then the moulded body over it
    piece(p, at, d, size * 0.9, size * 1.5, body_w * 0.78, size * 0.48, mix(mid, edge, 0.35), edge, ew);
    capsule(p, at, d, -body_w * 0.5, size * 1.0, body_w, mid, edge, ew);
    ridges(p, at, d, size * 0.3, size * 0.9, body_w, mix(mid, edge, 0.6));
    shine(p, at, d, -body_w * 0.1, size * 0.8, body_w, core);
    // the plug's back face over the socket
    p.circle(at, body_w * 0.36, mix(mid, edge, 0.25), Stroke::new(ew * 0.8, mix(mid, edge, 0.6)));
}

/// Loose plug at the cable end, pin pointing along `d`.
pub fn draw_loose(p: &egui::Painter, end: Pos2, d: Vec2, size: f32, ci: usize) {
    if ci == apricott_common::control::RIBBON {
        return draw_control_loose(p, end, d, size);
    }
    if ci == apricott_common::control::DATA_CABLE {
        return draw_data_plug(p, end, d, size);
    }
    let (edge, mid, core) = colors(ci);
    let ew = (size * 0.06).max(0.8);
    let body_w = size * 0.74;
    let pin_w = size * 0.3;
    let sh = end + Vec2::new(1.0, 2.0) * (size / 12.0);
    capsule(p, sh, d, size * 0.2, size * 1.7, body_w, Color32::from_black_alpha(80), Color32::TRANSPARENT, 0.0);
    piece(p, sh, d, size * 1.7, size * 2.7, pin_w, pin_w, Color32::from_black_alpha(70), Color32::TRANSPARENT, 0.0);
    // strain relief and body
    piece(p, end, d, 0.0, size * 0.6, size * 0.45, body_w * 0.8, mix(mid, edge, 0.35), edge, ew);
    capsule(p, end, d, size * 0.45, size * 1.65, body_w, mid, edge, ew);
    ridges(p, end, d, size * 0.6, size * 1.25, body_w, mix(mid, edge, 0.6));
    shine(p, end, d, size * 0.6, size * 1.5, body_w, core);
    // metal pin: sleeve, insulator, ring, insulator, tip
    let segs = [(1.62, 2.12, METAL), (2.12, 2.19, INSULATOR), (2.19, 2.38, METAL), (2.38, 2.45, INSULATOR), (2.45, 2.6, METAL)];
    for (a, b, c) in segs {
        piece(p, end, d, size * a, size * b, pin_w, pin_w, c, METAL_DARK, ew * 0.6);
    }
    p.circle(end + d * size * 2.6, pin_w * 0.5, METAL, Stroke::new(ew * 0.6, METAL_DARK));
    piece(p, end, d, size * 2.45, size * 2.62, pin_w, pin_w, METAL, Color32::TRANSPARENT, 0.0);
    shine(p, end, d, size * 1.66, size * 2.58, pin_w, METAL_LIGHT);
}

fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

const PLUG_BLACK: Color32 = Color32::from_rgb(34, 35, 40);
const PLUG_EDGE: Color32 = Color32::from_rgb(10, 10, 12);
const PLUG_SHINE: Color32 = Color32::from_rgb(86, 90, 100);

// the four strand colours where the ribbon enters the plug
fn strand_marks(p: &egui::Painter, o: Pos2, d: Vec2, at: f32, w: f32, size: f32) {
    let n = Vec2::new(-d.y, d.x);
    for (k, (_, mid, _)) in crate::cable::renderer::RIBBON_STRANDS.iter().enumerate() {
        let c = o + d * at + n * (k as f32 - 1.5) * w / 4.0;
        p.circle_filled(c, (size * 0.07).max(0.8), *mid);
    }
}

/// 4-pin control plug seated in its square socket.
pub fn draw_control_plugged(p: &egui::Painter, at: Pos2, d: Vec2, size: f32) {
    let ew = (size * 0.06).max(0.8);
    let half = size * 0.62;
    let sh = at + Vec2::new(1.0, 2.0) * (size / 12.0);
    p.rect_filled(egui::Rect::from_center_size(sh, Vec2::splat(half * 2.0)), size * 0.14, Color32::from_black_alpha(90));
    piece(p, sh, d, size * 0.6, size * 1.5, size * 0.9, size * 0.6, Color32::from_black_alpha(70), Color32::TRANSPARENT, 0.0);
    // boot, then the housing over the socket
    piece(p, at, d, size * 0.5, size * 1.5, size * 0.92, size * 0.62, PLUG_BLACK, PLUG_EDGE, ew);
    let body = egui::Rect::from_center_size(at, Vec2::splat(half * 2.0));
    p.rect_filled(body, size * 0.14, PLUG_BLACK);
    p.rect_stroke(body, size * 0.14, Stroke::new(ew, PLUG_EDGE), egui::StrokeKind::Outside);
    p.line_segment([body.left_top() + Vec2::new(size * 0.18, size * 0.1), body.right_top() + Vec2::new(-size * 0.18, size * 0.1)], Stroke::new(ew * 1.4, PLUG_SHINE));
    // latch ridge
    p.rect_filled(egui::Rect::from_center_size(at, Vec2::new(half * 1.1, size * 0.16)), size * 0.05, Color32::from_rgb(56, 58, 66));
    strand_marks(p, at, d, size * 1.45, size * 0.62, size);
}

/// Loose 4-pin control plug, pins pointing along `d`.
pub fn draw_control_loose(p: &egui::Painter, end: Pos2, d: Vec2, size: f32) {
    let ew = (size * 0.06).max(0.8);
    let w = size * 1.0;
    let sh = end + Vec2::new(1.0, 2.0) * (size / 12.0);
    piece(p, sh, d, 0.0, size * 1.8, w * 0.7, w, Color32::from_black_alpha(80), Color32::TRANSPARENT, 0.0);
    piece(p, end, d, 0.0, size * 0.6, w * 0.62, w * 0.9, PLUG_BLACK, PLUG_EDGE, ew);
    piece(p, end, d, size * 0.55, size * 1.75, w, w, PLUG_BLACK, PLUG_EDGE, ew);
    shine(p, end, d, size * 0.6, size * 1.7, w, PLUG_SHINE);
    strand_marks(p, end, d, size * 0.1, w * 0.62, size);
    let n = Vec2::new(-d.y, d.x);
    for k in 0..4 {
        let o = end + n * (k as f32 - 1.5) * w * 0.22;
        piece(p, o, d, size * 1.75, size * 2.25, size * 0.1, size * 0.1, METAL, METAL_DARK, ew * 0.5);
    }
}

/// Small grey data clip-plug, boot along the cable.
pub fn draw_data_plug(p: &egui::Painter, at: Pos2, d: Vec2, size: f32) {
    let ew = (size * 0.06).max(0.8);
    let grey = Color32::from_rgb(170, 174, 182);
    let edge = Color32::from_rgb(70, 74, 82);
    piece(p, at, d, size * 0.3, size * 1.2, size * 0.55, size * 0.4, Color32::from_rgb(120, 124, 132), edge, ew);
    let body = egui::Rect::from_center_size(at, Vec2::new(size * 0.95, size * 0.85));
    p.rect_filled(body.translate(Vec2::new(0.0, size * 0.08)), size * 0.1, Color32::from_black_alpha(90));
    p.rect_filled(body, size * 0.1, grey);
    p.rect_stroke(body, size * 0.1, Stroke::new(ew, edge), egui::StrokeKind::Outside);
    p.line_segment([body.left_top() + Vec2::new(size * 0.15, size * 0.12), body.right_top() + Vec2::new(-size * 0.15, size * 0.12)], Stroke::new(ew * 1.2, METAL_LIGHT));
}

/// Data plug in a side-edge port, seen side-on, sticking out along `d`.
pub fn draw_side_plug(p: &egui::Painter, at: Pos2, d: Vec2, size: f32) {
    let ew = (size * 0.06).max(0.8);
    let grey = Color32::from_rgb(170, 174, 182);
    let edge = Color32::from_rgb(70, 74, 82);
    let sh = at + Vec2::new(1.0, 2.0) * (size / 12.0);
    piece(p, sh, d, 0.0, size * 1.6, size * 0.72, size * 0.5, Color32::from_black_alpha(80), Color32::TRANSPARENT, 0.0);
    // boot, body (half of it is inside the port)
    piece(p, at, d, size * 0.85, size * 1.55, size * 0.6, size * 0.42, Color32::from_rgb(120, 124, 132), edge, ew);
    piece(p, at, d, 0.0, size * 0.9, size * 0.72, size * 0.72, grey, edge, ew);
    // latch tab along the top
    let up = Vec2::new(0.0, -1.0);
    let tab0 = at + d * (size * 0.25) + up * (size * 0.36);
    p.line_segment([tab0, tab0 + d * (size * 0.5) + up * (size * 0.1)], Stroke::new(ew * 1.6, edge));
    p.line_segment([at + d * (size * 0.05) + up * (size * 0.22), at + d * (size * 0.8) + up * (size * 0.22)], Stroke::new(ew * 1.2, METAL_LIGHT));
}
