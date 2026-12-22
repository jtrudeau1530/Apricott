//! Panels of mod modules: faceplate, LCD and controls, as the mod's manifest lays them out.

use apricott_common::ipc::ModValue;
use apricott_mod::dsp::catalog;
use apricott_mod::layout::{builtin_art, ControlLayout, PanelLayout, FACEPLATE, FACEPLATE_INSETS};
use apricott_mod::manifest::{Align, ControlKind, Manifest, Param, ParamKind, SettingKind};
use apricott_mod::template;
use egui::{Color32, Pos2, Rect, Vec2};

use super::{lcd, panel};
use crate::art;

// knob travel per dragged px, Shift for fine
const KNOB_DRAG: f32 = 0.006;
const FINE: f32 = 0.1;
// labels under controls, like jack labels
const LABEL_PX: f32 = 6.0;
const LABEL_GREY: u8 = 200;

/// What a mod panel reads and changes.
pub trait ModPanelHost {
    /// Live value, a control cable's while one drives it.
    fn param(&self, id: &str) -> f64;
    /// Is a control cable driving this param?
    fn controlled(&self, id: &str) -> bool;
    /// A change made on the panel.
    fn set_param(&mut self, id: &str, v: f64);
    fn setting(&self, id: &str) -> String;
    fn status(&self, key: &str) -> Option<ModValue>;
    /// A transport verb like `player.toggle` or `player.seek:0.25`.
    fn action(&mut self, action: &str);
    /// Open the file or folder picker for a `file` control.
    fn pick(&mut self, control: &str, folder: bool);
}

/// A mod's manifest and its laid-out panel.
#[derive(Clone, Copy)]
pub struct ModView<'a> {
    pub manifest: &'a Manifest,
    pub layout: &'a PanelLayout,
}

impl<'a> From<&'a apricott_mod::LoadedMod> for ModView<'a> {
    fn from(m: &'a apricott_mod::LoadedMod) -> Self {
        Self { manifest: &m.manifest, layout: &m.layout }
    }
}

// ---- drawing ----

/// Draw and run a mod's panel in `rect`. `scale` is screen px per base px, `salt` keeps ids apart per module.
pub fn draw(ui: &mut egui::Ui, painter: &egui::Painter, m: ModView, rect: Rect, scale: f32, host: &mut dyn ModPanelHost, salt: egui::Id) {
    let pen = Pen { p: painter, s: scale, tint: Color32::WHITE, time: ui.ctx().input(|i| i.time) };
    paint_face(&pen, m, rect, &*host);
    for c in &m.layout.controls {
        let r = control_rect(rect, scale, c);
        let pressed = interact(ui, m, c, r, scale, host, salt.with(c.id.as_str()));
        paint_control(&pen, m, c, r, &*host, pressed);
    }
}

/// The panel at its default values, for catalog previews.
pub fn draw_preview(painter: &egui::Painter, m: ModView, rect: Rect, scale: f32, tint: Color32) {
    let host = Defaults(m.manifest);
    let pen = Pen { p: painter, s: scale, tint, time: 0.0 };
    paint_face(&pen, m, rect, &host);
    for c in &m.layout.controls {
        paint_control(&pen, m, c, control_rect(rect, scale, c), &host, false);
    }
}

/// The standard LCD window of a mod panel drawn in `rect`.
pub fn lcd_rect(rect: Rect, scale: f32) -> Rect {
    // same margins as the 144 px wide modules, on any width
    let margin = lcd::LCD_ART[0] * apricott_common::module::MODULE_W as f32 / apricott_common::module::PANEL_ART_W;
    Rect::from_min_max(
        Pos2::new(rect.min.x + margin * scale, rect.min.y + lcd::LCD_ART[1] * scale),
        Pos2::new(rect.max.x - margin * scale, rect.min.y + lcd::LCD_ART[3] * scale),
    )
}

/// Text of an LCD template with the module's current values.
pub fn render_text(m: &Manifest, host: &dyn ModPanelHost, t: &str) -> String {
    template::render(t, |f| Some(field(m, host, f)))
}

fn field(m: &Manifest, host: &dyn ModPanelHost, f: &str) -> String {
    if f == "title" {
        return m.info.title.clone();
    }
    if let Some(p) = m.param(f) {
        return match p.kind() {
            ParamKind::Setting(_) => file_name(&host.setting(f)),
            _ => template::format_value(p, host.param(f)),
        };
    }
    match host.status(f) {
        Some(ModValue::Text(t)) => t,
        Some(ModValue::Num(v)) if v.fract() == 0.0 => format!("{v:.0}"),
        // up to two decimals, no trailing zeros: 6.2, 0.25
        Some(ModValue::Num(v)) => format!("{v:.2}").trim_end_matches('0').trim_end_matches('.').to_string(),
        Some(ModValue::Gate(on)) => if on { "ON" } else { "OFF" }.into(),
        // no status until the mod host reports
        None => "--".into(),
    }
}

// last part of a path, or the setting as it is
fn file_name(s: &str) -> String {
    let s = s.strip_prefix("pkg:").unwrap_or(s);
    std::path::Path::new(s).file_name().map_or_else(|| s.to_string(), |n| n.to_string_lossy().into_owned())
}

fn control_rect(rect: Rect, scale: f32, c: &ControlLayout) -> Rect {
    let [x, y, w, h] = c.rect;
    Rect::from_min_size(rect.min + Vec2::new(x, y) * scale, Vec2::new(w, h) * scale)
}

// painter, screen px per base px, tint and the time (scrolling LCDs)
#[derive(Clone, Copy)]
struct Pen<'a> {
    p: &'a egui::Painter,
    s: f32,
    tint: Color32,
    time: f64,
}

// faceplate and the standard LCD
fn paint_face(pen: &Pen, m: ModView, rect: Rect, host: &dyn ModPanelHost) {
    let Pen { p, s: scale, tint, time } = *pen;
    let l = m.layout;
    if !art::has(&l.faceplate) {
        art::draw9(p, FACEPLATE, rect, scale, FACEPLATE_INSETS, tint);
    } else if let Some(inset) = l.nine_slice {
        art::draw9(p, &l.faceplate, rect, scale, inset, tint);
    } else {
        art::draw(p, &l.faceplate, rect, tint);
    }
    if let Some(t) = &l.lcd {
        let r = lcd_rect(rect, scale);
        panel::draw_lcd_window(p, r, scale, tint);
        lcd::draw(p, r, &render_text(m.manifest, host, t), time);
    }
}

// a part's art, the built-in one when the mod's is missing
fn art_of<'a>(c: &'a ControlLayout, part: &str) -> &'a str {
    match c.art.get(part) {
        Some(name) if art::has(name) => name,
        _ => builtin_art(c.kind, part, c.red),
    }
}

fn label_under(pen: &Pen, at: Pos2, text: &str) {
    pen.p.text(at, egui::Align2::CENTER_TOP, text, egui::FontId::proportional(LABEL_PX * pen.s), panel::tinted(Color32::from_gray(LABEL_GREY), pen.tint));
}

fn knob_radius(r: Rect) -> f32 {
    r.width() / 2.0
}

// slot ends: top (or right) = 1, bottom (or left) = 0
fn fader_track(r: Rect, scale: f32) -> [Pos2; 2] {
    let c = r.center();
    if r.height() >= r.width() {
        [Pos2::new(c.x, r.min.y + 6.0 * scale), Pos2::new(c.x, r.max.y - 6.0 * scale)]
    } else {
        [Pos2::new(r.max.x - 6.0 * scale, c.y), Pos2::new(r.min.x + 6.0 * scale, c.y)]
    }
}

fn paint_control(pen: &Pen, m: ModView, c: &ControlLayout, r: Rect, host: &dyn ModPanelHost, pressed: bool) {
    let Pen { p, s: scale, tint, .. } = *pen;
    let param = c.param.as_deref().and_then(|id| m.manifest.param(id));
    let frac = param.map_or(0.0, |p| p.to_frac(host.param(&p.id)) as f32);
    let label = c.label.as_deref().unwrap_or("");
    let under = Pos2::new(r.center().x, r.max.y + 2.0 * scale);
    match c.kind {
        ControlKind::Knob => {
            let rad = knob_radius(r);
            let knob = panel::KnobArt {
                body: art_of(c, "body"),
                pointer: art_of(c, "pointer"),
                ticks: [art_of(c, "tick_major_on"), art_of(c, "tick_major_off"), art_of(c, "tick_minor_on"), art_of(c, "tick_minor_off")],
            };
            panel::draw_knob_with(p, &knob, r.center(), rad, frac, param.is_some_and(center_zero), scale, tint);
            // ticks reach 6 px past the body
            label_under(pen, Pos2::new(r.center().x, r.center().y + rad + 7.0 * scale), label);
        }
        ControlKind::Fader => {
            let track = fader_track(r, scale);
            if r.height() >= r.width() {
                for i in 0..=10 {
                    let major = i % 5 == 0;
                    let (name, len) = if major { ("fader/tick-unity", 9.0) } else { ("fader/tick", 5.0) };
                    let y = track[1].y + (track[0].y - track[1].y) * i as f32 / 10.0;
                    let t = Rect::from_min_size(Pos2::new(track[0].x - (4.0 + len) * scale, y - 0.5 * scale), Vec2::new(len, 1.0) * scale);
                    art::draw(p, name, t, tint);
                }
            }
            panel::draw_fader(p, track, frac, art_of(c, "slot"), art_of(c, "cap"), scale, tint);
            label_under(pen, under, label);
        }
        ControlKind::Button => {
            let (down, lit) = if let Some(p) = param {
                let on = host.param(&p.id) >= 0.5;
                (on || pressed, on)
            } else if let Some(a) = &c.action {
                let on = action_lit(m.manifest, host, a);
                (on || pressed, on)
            } else {
                (pressed, pressed)
            };
            let art = [art_of(c, "up"), art_of(c, "down"), art_of(c, "latched")];
            panel::draw_button_with(p, art, r, scale, down, lit, c.red, label, tint);
        }
        ControlKind::Selector => {
            let text = param.map_or_else(String::new, |p| template::format_value(p, host.param(&p.id)));
            lcd_box(pen, c, r, &text);
            label_under(pen, under, label);
        }
        ControlKind::Lcd => {
            let text = c.text.as_deref().map(|t| render_text(m.manifest, host, t)).unwrap_or_default();
            lcd_box(pen, c, r, &text);
            label_under(pen, under, label);
        }
        ControlKind::File => {
            let id = c.param.as_deref().unwrap_or("");
            let chosen = file_name(&host.setting(id));
            let text = match chosen.as_str() {
                "" if param.is_some_and(|p| p.kind() == ParamKind::Setting(SettingKind::Folder)) => "DEFAULT".to_string(),
                "" => "NO FILE".to_string(),
                _ => chosen,
            };
            lcd_box(pen, c, r, &text);
            label_under(pen, under, label);
        }
        ControlKind::Led => {
            let on = c.source.as_deref().is_some_and(|s| gate_on(m.manifest, host, s));
            art::draw_centered(p, art_of(c, if on { "on" } else { "off" }), r.center(), r.width() / 8.0, tint);
            label_under(pen, under, label);
        }
        ControlKind::Label => {
            let text = c.text.as_deref().unwrap_or("");
            let align = match c.align {
                Align::Left => egui::Align2::LEFT_CENTER,
                Align::Center => egui::Align2::CENTER_CENTER,
                Align::Right => egui::Align2::RIGHT_CENTER,
            };
            p.text(r.min, align, text, egui::FontId::proportional(c.text_size * scale), panel::tinted(Color32::from_gray(LABEL_GREY), tint));
        }
        ControlKind::Meter => {
            let level = c.source.as_deref().map_or(0.0, |s| value_of(host, s));
            let n = c.segments.max(1);
            segments(pen, c, r, n, level, r.height() >= r.width());
            label_under(pen, under, label);
        }
        ControlKind::Scrub => {
            let pos = c.source.as_deref().map_or(0.0, |s| value_of(host, s));
            let n = if c.segments > 0 { c.segments } else { (c.rect[2] / 8.0).round().clamp(4.0, 64.0) as u32 };
            segments(pen, c, r, n, pos, false);
            label_under(pen, under, label);
        }
    }
}

// LCD window with dot-matrix text, for lcd, selector and file controls
fn lcd_box(pen: &Pen, c: &ControlLayout, r: Rect, text: &str) {
    art::draw9(pen.p, art_of(c, "window"), r, pen.s, [2.0; 4], pen.tint);
    lcd::draw(pen.p, r, text, pen.time);
}

// a row (or column, from the bottom) of `n` lights, lit up to `level` (0..1)
fn segments(pen: &Pen, c: &ControlLayout, r: Rect, n: u32, level: f32, vertical: bool) {
    let along = if vertical { r.height() } else { r.width() } / n as f32;
    let across = if vertical { r.width() } else { r.height() };
    let k = along.min(across) * 0.85 / 8.0;
    for i in 0..n {
        let lit = level * n as f32 >= i as f32 + 0.5;
        let at = if vertical {
            Pos2::new(r.center().x, r.max.y - along * (i as f32 + 0.5))
        } else {
            Pos2::new(r.min.x + along * (i as f32 + 0.5), r.center().y)
        };
        art::draw_centered(pen.p, art_of(c, if lit { "on" } else { "off" }), at, k, pen.tint);
    }
}

// symmetric ranges (pan, balance) light their ticks from 12 o'clock
fn center_zero(p: &Param) -> bool {
    let (lo, hi) = p.range();
    p.kind() == ParamKind::Number && lo < 0.0 && (lo + hi).abs() < 1e-9
}

// a gate source: a toggle param (`param:on` or `on`) or a block gate
fn gate_on(m: &Manifest, host: &dyn ModPanelHost, src: &str) -> bool {
    let id = src.strip_prefix("param:").unwrap_or(src);
    if m.param(id).is_some() {
        return host.param(id) >= 0.5;
    }
    match host.status(src) {
        Some(ModValue::Gate(on)) => on,
        Some(ModValue::Num(v)) => v >= 0.5,
        _ => false,
    }
}

// a 0..1 value from the status
fn value_of(host: &dyn ModPanelHost, src: &str) -> f32 {
    match host.status(src) {
        Some(ModValue::Num(v)) if v.is_finite() => v.clamp(0.0, 1.0),
        _ => 0.0,
    }
}

// transport buttons show the block's state: PLAY / REC lit while it runs,
// STOP lit while it's stopped, not paused (nothing lit until the host reports)
fn action_lit(m: &Manifest, host: &dyn ModPanelHost, action: &str) -> bool {
    let Some((block, verb)) = action.split_once('.') else { return false };
    let verb = verb.split(':').next().unwrap_or(verb);
    let Some(spec) = m.block(block).and_then(|b| catalog::block(&b.kind)) else { return false };
    let Some(running) = spec.gates.first().and_then(|g| match host.status(&format!("{block}.{g}")) {
        Some(ModValue::Gate(on)) => Some(on),
        _ => None,
    }) else {
        return false;
    };
    let starts = verb == "toggle" || spec.holds.iter().any(|(start, _)| *start == verb);
    let stops = spec.holds.iter().any(|(_, end)| *end == verb);
    let stopped = match host.status(&format!("{block}.state")) {
        Some(ModValue::Text(t)) => t == "STOPPED" || t == "READY",
        _ => !running,
    };
    (starts && running) || (stops && !running && stopped)
}

// ---- interaction ----

// a control's clicks and drags; true while it's held down
fn interact(ui: &mut egui::Ui, m: ModView, c: &ControlLayout, r: Rect, scale: f32, host: &mut dyn ModPanelHost, id: egui::Id) -> bool {
    let param = c.param.as_deref().and_then(|p| m.manifest.param(p));
    match c.kind {
        ControlKind::Knob | ControlKind::Fader => {
            let Some(p) = param else { return false };
            let hit = if c.kind == ControlKind::Knob { Rect::from_center_size(r.center(), Vec2::splat(knob_radius(r) * 2.4)) } else { r.expand(2.0 * scale) };
            let resp = ui.interact(hit, id, egui::Sense::click_and_drag());
            let controlled = host.controlled(&p.id);
            if !controlled {
                // a fader's whole travel in screen px; knobs go by KNOB_DRAG
                let travel = (c.kind == ControlKind::Fader).then(|| {
                    let [hi, lo] = fader_track(r, scale);
                    ((hi - lo).length().max(1.0), r.width() > r.height())
                });
                drag_param(ui, &resp, p, travel, host, id);
            }
            let hint = if controlled {
                format!("Set by the control cable at {}", cable_jack(m.manifest, &p.id))
            } else {
                let how = if c.kind == ControlKind::Fader && r.width() > r.height() { "left/right" } else { "up/down" };
                format!("Drag {how}; double-click for {}", template::format_value(p, p.default_value()))
            };
            resp.on_hover_text(format!("{}: {}\n{hint}", p.label(), template::format_value(p, host.param(&p.id))));
            false
        }
        ControlKind::Button => {
            let resp = ui.interact(r, id, egui::Sense::click_and_drag());
            let down = resp.is_pointer_button_down_on();
            if let Some(p) = param {
                if host.controlled(&p.id) {
                    resp.on_hover_text(format!("{}: set by the control cable at {}", p.label(), cable_jack(m.manifest, &p.id)));
                    return false;
                }
                if resp.clicked() {
                    let on = host.param(&p.id) >= 0.5;
                    host.set_param(&p.id, if on { 0.0 } else { 1.0 });
                }
            } else if let Some(a) = &c.action {
                if resp.clicked() {
                    host.action(a);
                }
            } else if let Some(h) = &c.hold {
                hold(ui, m.manifest, h, down, host, id);
            }
            down
        }
        ControlKind::Selector => {
            let Some(p) = param else { return false };
            let resp = ui.interact(r, id, egui::Sense::click());
            let controlled = host.controlled(&p.id);
            let n = p.choices.as_ref().map_or(1, Vec::len).max(1) as f64;
            let v = host.param(&p.id);
            if !controlled && resp.clicked() {
                host.set_param(&p.id, (v + 1.0).rem_euclid(n));
            } else if !controlled && resp.secondary_clicked() {
                host.set_param(&p.id, (v - 1.0).rem_euclid(n));
            }
            let hint = if controlled { format!("Set by the control cable at {}", cable_jack(m.manifest, &p.id)) } else { "Click for the next, right-click for the previous".into() };
            resp.on_hover_text(format!("{}: {}\n{hint}", p.label(), template::format_value(p, host.param(&p.id))));
            false
        }
        ControlKind::File => {
            let Some(p) = param else { return false };
            let resp = ui.interact(r, id, egui::Sense::click());
            let folder = p.kind() == ParamKind::Setting(SettingKind::Folder);
            if resp.clicked() {
                host.pick(&c.id, folder);
            }
            let shown = host.setting(&p.id);
            let what = if shown.is_empty() { if folder { "the default folder".into() } else { "none".into() } } else { shown };
            resp.on_hover_text(format!("{}: {what}\nClick to choose", p.label()));
            false
        }
        ControlKind::Scrub => {
            let resp = ui.interact(r, id, egui::Sense::click());
            if resp.clicked() {
                if let (Some(a), Some(at)) = (&c.action, resp.interact_pointer_pos()) {
                    let f = ((at.x - r.min.x) / r.width().max(1.0)).clamp(0.0, 1.0);
                    host.action(&format!("{a}:{f:.3}"));
                }
            }
            resp.on_hover_text("Click to jump there");
            false
        }
        ControlKind::Lcd | ControlKind::Led | ControlKind::Label | ControlKind::Meter => false,
    }
}

// drag a knob or fader, double-click for the default
fn drag_param(ui: &egui::Ui, resp: &egui::Response, p: &Param, travel: Option<(f32, bool)>, host: &mut dyn ModPanelHost, id: egui::Id) {
    let now = host.param(&p.id);
    if resp.drag_started() {
        // travel is kept unsnapped while dragging, so stepped values still move
        ui.data_mut(|d| d.insert_temp(id, p.to_frac(now) as f32));
    }
    let mut want = None;
    if resp.dragged() {
        let fine = if ui.input(|i| i.modifiers.shift) { FINE } else { 1.0 };
        let d = resp.drag_delta();
        let step = match travel {
            None => -d.y * KNOB_DRAG,
            Some((len, true)) => d.x / len,
            Some((len, false)) => -d.y / len,
        } * fine;
        let f = ui.data(|d| d.get_temp::<f32>(id)).unwrap_or(p.to_frac(now) as f32);
        let f = (f + step).clamp(0.0, 1.0);
        ui.data_mut(|d| d.insert_temp(id, f));
        want = Some(p.from_frac(f as f64));
    }
    if resp.double_clicked() {
        want = Some(p.clamp(p.default_value()));
    }
    if let Some(v) = want.filter(|v| *v != now) {
        host.set_param(&p.id, v);
    }
}

// a hold button: on while pressed (a toggle param goes back to what it was)
fn hold(ui: &egui::Ui, m: &Manifest, target: &str, down: bool, host: &mut dyn ModPanelHost, id: egui::Id) {
    let was: Option<f64> = ui.data(|d| d.get_temp(id));
    match (was, down) {
        (None, true) => {
            let before = m.param(target).map_or(0.0, |p| host.param(&p.id));
            ui.data_mut(|d| d.insert_temp(id, before));
            if m.param(target).is_some() {
                host.set_param(target, 1.0);
            } else {
                host.action(target);
            }
        }
        (Some(before), false) => {
            ui.data_mut(|d| d.remove::<f64>(id));
            if m.param(target).is_some() {
                host.set_param(target, before);
            } else if let Some(end) = apricott_mod::dsp::hold_end(m, target) {
                host.action(&end);
            }
        }
        _ => {}
    }
}

// label of the control input that drives `param`
fn cable_jack(m: &Manifest, param: &str) -> String {
    m.jacks
        .iter()
        .find(|j| j.on.as_ref().is_some_and(|b| b.param.as_deref() == Some(param) || b.hold.as_deref() == Some(param)))
        .map_or_else(|| "a control input".into(), |j| if j.label.is_empty() { format!("jack {}", j.id) } else { j.label.clone() })
}

// ---- preview ----

// a module just placed: defaults, no status
struct Defaults<'a>(&'a Manifest);

impl ModPanelHost for Defaults<'_> {
    fn param(&self, id: &str) -> f64 {
        self.0.param(id).map_or(0.0, |p| p.clamp(p.default_value()))
    }
    fn controlled(&self, _: &str) -> bool {
        false
    }
    fn set_param(&mut self, _: &str, _: f64) {}
    fn setting(&self, id: &str) -> String {
        self.0.param(id).map(Param::default_text).unwrap_or_default()
    }
    fn status(&self, _: &str) -> Option<ModValue> {
        None
    }
    fn action(&mut self, _: &str) {}
    fn pick(&mut self, _: &str, _: bool) {}
}

#[cfg(test)]
mod tests;
