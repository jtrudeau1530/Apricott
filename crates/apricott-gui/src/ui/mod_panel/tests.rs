use std::collections::{HashMap, HashSet};

use apricott_mod::art::ArtIndex;
use apricott_mod::layout::PanelLayout;

use super::*;

const TONE: &str = include_str!("../../../../../mods/apricott.tone-generator/mod.toml");
const PLAYER: &str = include_str!("../../../../../mods/apricott.file-player/mod.toml");
const RECORDER: &str = include_str!("../../../../../mods/apricott.recorder/mod.toml");
const ALL: &str = include_str!("../../../../../modkit-tests/fixtures/good/test.all-controls/mod.toml");

const SCALE: f32 = 2.0;

// a host that records what the panel asks for
#[derive(Default)]
struct Fake {
    params: HashMap<String, f64>,
    settings: HashMap<String, String>,
    status: HashMap<String, ModValue>,
    controlled: HashSet<String>,
    sets: Vec<(String, f64)>,
    actions: Vec<String>,
    picks: Vec<(String, bool)>,
}

impl Fake {
    fn new(m: &Manifest) -> Self {
        let d = Defaults(m);
        let params = m.params.iter().map(|p| (p.id.clone(), d.param(&p.id))).collect();
        Self { params, ..Default::default() }
    }
}

impl ModPanelHost for Fake {
    fn param(&self, id: &str) -> f64 {
        self.params.get(id).copied().unwrap_or(0.0)
    }
    fn controlled(&self, id: &str) -> bool {
        self.controlled.contains(id)
    }
    fn set_param(&mut self, id: &str, v: f64) {
        self.params.insert(id.into(), v);
        self.sets.push((id.into(), v));
    }
    fn setting(&self, id: &str) -> String {
        self.settings.get(id).cloned().unwrap_or_default()
    }
    fn status(&self, key: &str) -> Option<ModValue> {
        self.status.get(key).cloned()
    }
    fn action(&mut self, action: &str) {
        self.actions.push(action.into());
    }
    fn pick(&mut self, control: &str, folder: bool) {
        self.picks.push((control.into(), folder));
    }
}

struct Panel {
    manifest: Manifest,
    layout: PanelLayout,
    origin: Pos2,
}

impl Panel {
    fn new(toml: &str, origin: Pos2) -> Self {
        let manifest = Manifest::parse(toml).unwrap();
        let layout = PanelLayout::new(&manifest, &ArtIndex::default());
        Self { manifest, layout, origin }
    }

    fn rect(&self) -> Rect {
        Rect::from_min_size(self.origin, Vec2::new(self.layout.size[0] as f32, self.layout.size[1] as f32) * SCALE)
    }

    // screen point of a base px position
    fn at(&self, x: f32, y: f32) -> Pos2 {
        self.origin + Vec2::new(x, y) * SCALE
    }
}

struct Harness {
    ctx: egui::Context,
    time: f64,
}

impl Harness {
    fn new() -> Self {
        Self { ctx: egui::Context::default(), time: 0.0 }
    }

    // one frame drawing every panel with its host
    fn frame(&mut self, panels: &mut [(&Panel, &mut Fake)], events: Vec<egui::Event>) -> egui::FullOutput {
        self.time += 1.0 / 60.0;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1600.0, 1000.0))),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        self.ctx.run(input, |ctx| {
            egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| {
                let painter = ui.painter().clone();
                for (i, (p, host)) in panels.iter_mut().enumerate() {
                    let view = ModView { manifest: &p.manifest, layout: &p.layout };
                    draw(ui, &painter, view, p.rect(), SCALE, *host, egui::Id::new(("mod", i)));
                }
            });
        })
    }

    fn press(&mut self, panels: &mut [(&Panel, &mut Fake)], at: Pos2, button: egui::PointerButton, pressed: bool) {
        let ev = egui::Event::PointerButton { pos: at, button, pressed, modifiers: egui::Modifiers::default() };
        self.frame(panels, vec![egui::Event::PointerMoved(at), ev]);
    }

    fn click(&mut self, panels: &mut [(&Panel, &mut Fake)], at: Pos2, button: egui::PointerButton) {
        self.press(panels, at, button, true);
        self.press(panels, at, button, false);
    }

    // press at `from`, move `dy` px in steps, let go
    fn drag(&mut self, panels: &mut [(&Panel, &mut Fake)], from: Pos2, delta: Vec2, steps: usize) {
        self.press(panels, from, egui::PointerButton::Primary, true);
        for i in 1..=steps {
            let p = from + delta * (i as f32 / steps as f32);
            self.frame(panels, vec![egui::Event::PointerMoved(p)]);
        }
        self.press(panels, from + delta, egui::PointerButton::Primary, false);
        self.frame(panels, vec![]);
    }
}

#[test]
fn draws_the_tone_generator() {
    let tone = Panel::new(TONE, Pos2::new(20.0, 20.0));
    let mut host = Fake::new(&tone.manifest);
    let mut h = Harness::new();
    let out = h.frame(&mut [(&tone, &mut host)], vec![]);
    assert!(!out.shapes.is_empty());
    // a panel that only draws changes nothing
    assert!(host.sets.is_empty() && host.actions.is_empty());
    let text = render_text(&tone.manifest, &host, tone.layout.lcd.as_deref().unwrap());
    assert_eq!(text, "SINE 440 Hz");
}

#[test]
fn dragging_the_freq_knob_follows_the_log_curve() {
    let tone = Panel::new(TONE, Pos2::new(20.0, 20.0));
    let mut host = Fake::new(&tone.manifest);
    let mut h = Harness::new();
    h.frame(&mut [(&tone, &mut host)], vec![]);
    h.drag(&mut [(&tone, &mut host)], tone.at(44.0, 100.0), Vec2::new(0.0, -50.0), 10);
    let freq = tone.manifest.param("freq").unwrap();
    let got = host.param("freq");
    assert!(host.sets.iter().all(|(id, v)| id == "freq" && (20.0..=20000.0).contains(v)), "{:?}", host.sets);
    // 50 px up is up to 0.3 of the travel (egui keeps the first few px to tell a drag from a click)
    let moved = freq.to_frac(got) - freq.to_frac(440.0);
    assert!((0.25..=0.3001).contains(&moved), "{moved}");
    // on a log knob that's 440 Hz * 1000^moved; a linear one would be past 5000 Hz
    let want = 440.0 * 1000f64.powf(moved);
    assert!((got / want - 1.0).abs() < 1e-6, "{got} vs {want}");
    assert!(got < 4000.0);
    // and down past the end stops at the bottom
    h.drag(&mut [(&tone, &mut host)], tone.at(44.0, 100.0), Vec2::new(0.0, 400.0), 8);
    assert_eq!(host.param("freq"), 20.0);
}

#[test]
fn double_click_resets_a_knob() {
    let tone = Panel::new(TONE, Pos2::new(20.0, 20.0));
    let mut host = Fake::new(&tone.manifest);
    host.params.insert("level".into(), -3.0);
    let mut h = Harness::new();
    h.frame(&mut [(&tone, &mut host)], vec![]);
    let at = tone.at(100.0, 100.0);
    h.click(&mut [(&tone, &mut host)], at, egui::PointerButton::Primary);
    h.click(&mut [(&tone, &mut host)], at, egui::PointerButton::Primary);
    assert_eq!(host.param("level"), -18.0);
}

#[test]
fn a_controlled_param_cannot_be_dragged() {
    let tone = Panel::new(TONE, Pos2::new(20.0, 20.0));
    let mut host = Fake::new(&tone.manifest);
    host.controlled.insert("freq".into());
    host.controlled.insert("on".into());
    let mut h = Harness::new();
    h.frame(&mut [(&tone, &mut host)], vec![]);
    h.drag(&mut [(&tone, &mut host)], tone.at(44.0, 100.0), Vec2::new(0.0, -50.0), 10);
    h.click(&mut [(&tone, &mut host)], tone.at(72.0, 146.0), egui::PointerButton::Primary);
    assert!(host.sets.is_empty(), "{:?}", host.sets);
    assert_eq!(cable_jack(&tone.manifest, "freq"), "FREQ");
}

#[test]
fn two_modules_keep_their_own_controls() {
    let a = Panel::new(TONE, Pos2::new(20.0, 20.0));
    let b = Panel::new(TONE, Pos2::new(400.0, 20.0));
    let (mut ha, mut hb) = (Fake::new(&a.manifest), Fake::new(&b.manifest));
    let mut h = Harness::new();
    h.frame(&mut [(&a, &mut ha), (&b, &mut hb)], vec![]);
    h.drag(&mut [(&a, &mut ha), (&b, &mut hb)], b.at(44.0, 100.0), Vec2::new(0.0, -30.0), 6);
    assert!(ha.sets.is_empty());
    assert!(hb.param("freq") > 440.0);
    // and the same drag on the other one
    h.drag(&mut [(&a, &mut ha), (&b, &mut hb)], a.at(100.0, 100.0), Vec2::new(0.0, 30.0), 6);
    assert!(ha.param("level") < -18.0);
    assert_eq!(hb.param("level"), -18.0);
}

#[test]
fn buttons_and_selectors() {
    let tone = Panel::new(TONE, Pos2::new(20.0, 20.0));
    let mut host = Fake::new(&tone.manifest);
    let mut h = Harness::new();
    h.frame(&mut [(&tone, &mut host)], vec![]);
    // ON is a latched toggle
    h.click(&mut [(&tone, &mut host)], tone.at(72.0, 146.0), egui::PointerButton::Primary);
    assert_eq!(host.param("on"), 1.0);
    // the wave selector cycles both ways and wraps
    let wave = tone.at(72.0, 48.0);
    h.click(&mut [(&tone, &mut host)], wave, egui::PointerButton::Secondary);
    assert_eq!(host.param("wave"), 5.0);
    h.click(&mut [(&tone, &mut host)], wave, egui::PointerButton::Primary);
    h.click(&mut [(&tone, &mut host)], wave, egui::PointerButton::Primary);
    assert_eq!(host.param("wave"), 1.0);
}

#[test]
fn transport_buttons_send_actions() {
    let player = Panel::new(PLAYER, Pos2::new(20.0, 20.0));
    let mut host = Fake::new(&player.manifest);
    let mut h = Harness::new();
    h.frame(&mut [(&player, &mut host)], vec![]);
    h.click(&mut [(&player, &mut host)], player.at(48.0, 72.0), egui::PointerButton::Primary);
    h.click(&mut [(&player, &mut host)], player.at(104.0, 72.0), egui::PointerButton::Primary);
    // a quarter of the scrub bar
    h.click(&mut [(&player, &mut host)], player.at(24.0 + 60.0, 106.0), egui::PointerButton::Primary);
    assert_eq!(host.actions, ["player.toggle", "player.stop", "player.seek:0.250"]);
    h.click(&mut [(&player, &mut host)], player.at(228.0, 72.0), egui::PointerButton::Primary);
    assert_eq!(host.picks, [("load".to_string(), false)]);
    // nothing lit before the host reports; then STOP while stopped, PLAY while playing
    assert!(!action_lit(&player.manifest, &host, "player.toggle") && !action_lit(&player.manifest, &host, "player.stop"));
    host.status.insert("player.playing".into(), ModValue::Gate(false));
    assert!(!action_lit(&player.manifest, &host, "player.toggle") && action_lit(&player.manifest, &host, "player.stop"));
    host.status.insert("player.playing".into(), ModValue::Gate(true));
    assert!(action_lit(&player.manifest, &host, "player.toggle"));
    assert!(!action_lit(&player.manifest, &host, "player.stop"));
    // paused is neither playing nor stopped
    host.status.insert("player.playing".into(), ModValue::Gate(false));
    host.status.insert("player.state".into(), ModValue::Text("PAUSED".into()));
    assert!(!action_lit(&player.manifest, &host, "player.toggle") && !action_lit(&player.manifest, &host, "player.stop"));
    host.status.insert("player.state".into(), ModValue::Text("STOPPED".into()));
    assert!(action_lit(&player.manifest, &host, "player.stop"));
    assert_eq!(apricott_mod::dsp::hold_end(&player.manifest, "player.play").as_deref(), Some("player.stop"));

    let rec = Panel::new(RECORDER, Pos2::new(20.0, 20.0));
    let mut host = Fake::new(&rec.manifest);
    h.frame(&mut [(&rec, &mut host)], vec![]);
    h.click(&mut [(&rec, &mut host)], rec.at(70.0, 68.0), egui::PointerButton::Primary);
    assert_eq!(host.picks, [("folder".to_string(), true)]);
}

#[test]
fn lcd_text_from_params_settings_and_status() {
    let player = Panel::new(PLAYER, Pos2::ZERO);
    let mut host = Fake::new(&player.manifest);
    let m = &player.manifest;
    // nothing from the mod host yet
    assert_eq!(render_text(m, &host, "{player.time}"), "--");
    host.status.insert("player.time".into(), ModValue::Text("01:23 / 04:56".into()));
    host.status.insert("player.frac".into(), ModValue::Num(0.25));
    host.status.insert("player.playing".into(), ModValue::Gate(true));
    assert_eq!(render_text(m, &host, "{player.time}"), "01:23 / 04:56");
    assert_eq!(render_text(m, &host, "{player.frac} {player.playing}"), "0.25 ON");
    host.settings.insert("file".into(), "/music/Some Song.flac".into());
    assert_eq!(render_text(m, &host, "{title}: {file} {level}"), "File Player: Some Song.flac 0.0 dB");
    host.params.insert("level".into(), f64::NEG_INFINITY);
    assert_eq!(render_text(m, &host, "{level}"), "-INF dB");
    assert_eq!(file_name("pkg:samples/click.wav"), "click.wav");
    assert_eq!(value_of(&host, "player.frac"), 0.25);
    assert!(gate_on(m, &host, "player.playing"));
    assert!(!gate_on(m, &host, "param:loop"));
}

#[test]
fn standard_lcd_keeps_its_margins_on_any_width() {
    let narrow = lcd_rect(Rect::from_min_size(Pos2::ZERO, Vec2::new(144.0, 256.0)), 1.0);
    assert_eq!(narrow, lcd::lcd_rect(Rect::from_min_size(Pos2::ZERO, Vec2::new(144.0, 256.0))));
    let wide = lcd_rect(Rect::from_min_size(Pos2::ZERO, Vec2::new(576.0, 512.0)), 2.0);
    assert_eq!(wide.height(), narrow.height() * 2.0);
    assert_eq!(wide.min.x, narrow.min.x * 2.0);
    assert_eq!(576.0 - wide.max.x, (144.0 - narrow.max.x) * 2.0);
}

#[test]
fn faders_both_ways_and_every_other_kind() {
    let all = Panel::new(ALL, Pos2::new(20.0, 20.0));
    let mut host = Fake::new(&all.manifest);
    host.status.insert("meter.level".into(), ModValue::Num(0.6));
    let mut h = Harness::new();
    let out = h.frame(&mut [(&all, &mut host)], vec![]);
    assert!(!out.shapes.is_empty());
    // vertical: up raises the gain; its cap sits at 0 dB, 60/66 of the way up
    let gain = all.manifest.param("gain").unwrap();
    let track = fader_track(control_rect(all.rect(), SCALE, &all.layout.controls[0]), SCALE);
    let cap = track[1] + (track[0] - track[1]) * gain.to_frac(0.0) as f32;
    h.drag(&mut [(&all, &mut host)], cap, Vec2::new(0.0, 40.0), 8);
    assert!(host.param("gain") < -5.0, "{}", host.param("gain"));
    // horizontal: right is up
    h.drag(&mut [(&all, &mut host)], all.at(104.0, 196.0), Vec2::new(60.0, 0.0), 8);
    assert!(host.param("pan") > 0.3, "{}", host.param("pan"));
    h.click(&mut [(&all, &mut host)], all.at(168.0, 48.0), egui::PointerButton::Primary);
    assert!(gate_on(&all.manifest, &host, "param:mute"));
    assert!(center_zero(all.manifest.param("pan").unwrap()) && !center_zero(gain));
}
