//! Control cables on mod modules: actions, holds and live params in, status out.

use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};

use apricott_common::ipc::ModValue;
use apricott_common::module::AudioKind;
use apricott_mod::dsp::{hold_end, is_value};
use apricott_mod::hostproto::ToHost;
use apricott_mod::manifest::{Curve, Dir, Param, ParamKind, Signal as JackSignal};

use crate::control::Signal;
use crate::service_state::ServiceState;

/// A pulse output stays on this long.
pub const PULSE: Duration = Duration::from_millis(100);

/// Param value at knob position `pos` (0..1) along its curve.
pub fn from_pos(p: &Param, pos: f64) -> f64 {
    let pos = pos.clamp(0.0, 1.0);
    let (lo, hi) = p.range();
    let v = match p.kind() {
        ParamKind::Toggle => (pos >= 0.5) as u8 as f64,
        ParamKind::Enum => (pos * hi).round(),
        _ if p.curve() == Curve::Log && lo > 0.0 => lo * (hi / lo).powf(pos),
        _ => lo + pos * (hi - lo),
    };
    p.clamp(v)
}

/// Knob position (0..1) of a param value.
pub fn to_pos(p: &Param, v: f64) -> f64 {
    let (lo, hi) = p.range();
    if !v.is_finite() || hi <= lo {
        return 0.0;
    }
    let pos = match p.kind() {
        _ if p.curve() == Curve::Log && lo > 0.0 && v <= 0.0 => 0.0,
        _ if p.curve() == Curve::Log && lo > 0.0 => (v / lo).ln() / (hi / lo).ln(),
        _ => (v - lo) / (hi - lo),
    };
    pos.clamp(0.0, 1.0)
}

// a control signal as a knob position: Value -1..+1, gate off/on
fn signal_pos(s: Signal) -> f64 {
    match s {
        Signal::Gate { on, .. } => on as u8 as f64,
        Signal::Value(v) => ((v as f64 + 1.0) / 2.0).clamp(0.0, 1.0),
    }
}

/// Edge memory and live values of the control inputs of mod modules.
#[derive(Default)]
pub struct ModControl {
    loads: u64,
    last: HashMap<(u64, u8), bool>,
    /// Params a control cable drives right now: (uid, param) -> value.
    pub overrides: BTreeMap<(u64, String), f64>,
}

impl ModControl {
    /// A new mod host knows nothing: send every live value again, no edges now.
    pub fn reset(&mut self) {
        self.overrides.clear();
        self.last.clear();
    }

    /// Turn this tick's control inputs into messages for the host.
    pub fn inputs(&mut self, state: &ServiceState) -> Vec<ToHost> {
        let mut out = Vec::new();
        // a loaded rack (or undo) is never an on edge; a hold whose cable it
        // took away still ends
        let loaded = self.loads != state.loads;
        self.loads = state.loads;
        let mut want: BTreeMap<(u64, String), f64> = BTreeMap::new();
        let mut seen: HashMap<(u64, u8), bool> = HashMap::new();
        for m in state.modules.values().filter(|m| m.audio_kind == AudioKind::Mod) {
            let Some(lm) = apricott_mod::registry::find(&m.type_name) else { continue };
            let man = &lm.manifest;
            for j in man.jacks.iter().filter(|j| j.dir == Dir::In && j.signal == JackSignal::Control) {
                let (Some(b), Ok(num)) = (&j.on, u8::try_from(j.id)) else { continue };
                let key = (m.uid, num);
                if !state.mod_ctl_plugged.contains(&key) {
                    // unplugged while on: a hold ends
                    if let (Some(true), Some(h)) = (self.last.get(&key), &b.hold) {
                        if let Some(stop) = hold_end(man, h) {
                            out.push(ToHost::Action { uid: m.uid, action: stop });
                        }
                    }
                    continue;
                }
                let sig = state.mod_ctl_inputs.get(&key).copied();
                let on = sig.is_some_and(|s| match s {
                    Signal::Gate { on, .. } => on,
                    Signal::Value(v) => v > 0.0,
                });
                let prev = self.last.get(&key).copied();
                seen.insert(key, on);
                let rising = prev == Some(false) && on && !loaded;
                let falling = prev == Some(true) && !on;
                if let Some(a) = &b.action {
                    if rising {
                        out.push(ToHost::Action { uid: m.uid, action: a.clone() });
                    }
                } else if let Some(h) = &b.hold {
                    match man.param(h) {
                        // a toggle is on while the signal is
                        Some(p) if p.kind() == ParamKind::Toggle => {
                            if on {
                                want.insert((m.uid, h.clone()), 1.0);
                            }
                        }
                        _ if rising => out.push(ToHost::Action { uid: m.uid, action: h.clone() }),
                        _ if falling => {
                            if let Some(stop) = hold_end(man, h) {
                                out.push(ToHost::Action { uid: m.uid, action: stop });
                            }
                        }
                        _ => {}
                    }
                } else if let (Some(id), Some(s)) = (&b.param, sig) {
                    if let Some(p) = man.param(id) {
                        want.insert((m.uid, id.clone()), from_pos(p, signal_pos(s)));
                    }
                }
            }
        }
        self.last = seen;
        for (k, v) in &want {
            if self.overrides.get(k) != Some(v) {
                out.push(ToHost::Override { uid: k.0, id: k.1.clone(), value: Some(*v) });
            }
        }
        for k in self.overrides.keys().filter(|k| !want.contains_key(*k)) {
            out.push(ToHost::Override { uid: k.0, id: k.1.clone(), value: None });
        }
        self.overrides = want;
        out
    }

    /// Signals on mod control outputs from status, gates and recent pulses.
    pub fn outputs(
        &self,
        state: &ServiceState,
        status: &HashMap<u64, BTreeMap<String, ModValue>>,
        pulses: &HashMap<(u64, String), Instant>,
        now: Instant,
    ) -> HashMap<(u64, u8), Signal> {
        let mut out = HashMap::new();
        for m in state.modules.values().filter(|m| m.audio_kind == AudioKind::Mod) {
            let Some(lm) = apricott_mod::registry::find(&m.type_name) else { continue };
            let man = &lm.manifest;
            let st = status.get(&m.uid);
            for j in man.jacks.iter().filter(|j| j.dir == Dir::Out && j.signal == JackSignal::Control) {
                let (Some(from), Ok(num)) = (&j.from, u8::try_from(j.id)) else { continue };
                let sig = if let Some(id) = from.strip_prefix("param:") {
                    let Some(p) = man.param(id) else { continue };
                    let v = self.overrides.get(&(m.uid, id.to_string())).copied().or_else(|| {
                        apricott_mod::state::InstanceState::parse(&m.device_name, man).param(id)
                    });
                    Signal::Value((to_pos(p, v.unwrap_or(0.0)) * 2.0 - 1.0) as f32)
                } else if pulses.get(&(m.uid, from.clone())).is_some_and(|t| now.duration_since(*t) < PULSE) {
                    Signal::Gate { on: true, fade_ms: 0.0 }
                } else {
                    match st.and_then(|s| s.get(from)) {
                        Some(ModValue::Gate(on)) => Signal::Gate { on: *on, fade_ms: 0.0 },
                        // 0..1 values go out as -1..+1
                        Some(ModValue::Num(v)) if is_value(man, from) => Signal::Value(v.clamp(0.0, 1.0) * 2.0 - 1.0),
                        _ => Signal::Gate { on: false, fade_ms: 0.0 },
                    }
                };
                out.insert((m.uid, num), sig);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::ControlEngine;
    use apricott_common::module::new_uid;

    fn setup() -> ServiceState {
        crate::registry::load_modules(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/modules"));
        let dir = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../mods"));
        let load = |id: &str| apricott_mod::load_dir(&dir.join(id), &apricott_mod::Context::loader()).ok().unwrap();
        apricott_mod::registry::set_thread_mods(vec![load("apricott.tone-generator"), load("apricott.file-player")]);
        ServiceState::new()
    }

    fn add(s: &mut ServiceState, ty: &str, x: i32) -> u64 {
        let uid = new_uid();
        s.add_module_placed(ty, uid, [x, 0]).unwrap_or_else(|e| panic!("{ty}: {e}"));
        uid
    }

    fn cable(s: &mut ServiceState, from: (u64, u8), to: (u64, u8)) {
        let (f, t) = (s.jack_at(from).unwrap(), s.jack_at(to).unwrap());
        s.connect(f, t, 0).unwrap();
    }

    #[test]
    fn positions_follow_the_curve() {
        setup();
        let m = apricott_mod::registry::find("mod:apricott.tone-generator").unwrap().manifest.clone();
        let freq = m.param("freq").unwrap();
        assert_eq!(from_pos(freq, 0.0), 20.0);
        assert!((from_pos(freq, 0.5) - 632.46).abs() < 0.01);
        assert_eq!(from_pos(freq, 1.0), 20000.0);
        assert!((to_pos(freq, 632.4555) - 0.5).abs() < 1e-6);
        let level = m.param("level").unwrap();
        assert_eq!(from_pos(level, 0.5), -30.0);
        let on = m.param("on").unwrap();
        assert_eq!(from_pos(on, 0.4), 0.0);
        assert_eq!(from_pos(on, 0.6), 1.0);
    }

    #[test]
    fn composite_drives_level_live_without_saving() {
        let mut s = setup();
        let (mut eng, mut mc) = (ControlEngine::default(), ModControl::default());
        let comp = add(&mut s, "Composite Controller", 0);
        let tone = add(&mut s, "mod:apricott.tone-generator", 400);
        let saved = s.modules[s.module_by_uid(tone).unwrap()].device_name.clone();
        let comp_out = s.modules[s.module_by_uid(comp).unwrap()]
            .jacks
            .iter()
            .find(|j| j.kind == apricott_common::jack::JackKind::Output && j.signal == apricott_common::jack::SignalKind::Control)
            .unwrap()
            .jack_id_num;
        cable(&mut s, (comp, comp_out), (tone, 11));
        let undo = s.undo.len();
        // composite at -1: LEVEL at its bottom
        s.set_module_state(comp, apricott_common::control::CompositeConfig { value: -1.0, step: 0.1 }.to_json());
        eng.tick(&mut s);
        let msgs = mc.inputs(&s);
        assert_eq!(msgs, vec![ToHost::Override { uid: tone, id: "level".into(), value: Some(-60.0) }]);
        // the middle of the knob
        s.set_module_state(comp, apricott_common::control::CompositeConfig { value: 0.0, step: 0.1 }.to_json());
        eng.tick(&mut s);
        assert_eq!(mc.inputs(&s), vec![ToHost::Override { uid: tone, id: "level".into(), value: Some(-30.0) }]);
        // unchanged: nothing new
        eng.tick(&mut s);
        assert!(mc.inputs(&s).is_empty());
        // saved state and undo untouched
        assert_eq!(s.modules[s.module_by_uid(tone).unwrap()].device_name, saved);
        assert_eq!(s.undo.len(), undo);
        // unplugged: back to the saved value
        let c = s.cables.keys().next().unwrap();
        s.disconnect(c);
        eng.tick(&mut s);
        assert_eq!(mc.inputs(&s), vec![ToHost::Override { uid: tone, id: "level".into(), value: None }]);
    }

    #[test]
    fn a_gate_fires_play_once_per_rising_edge_and_never_on_load() {
        let mut s = setup();
        let (mut eng, mut mc) = (ControlEngine::default(), ModControl::default());
        let key = add(&mut s, "Hotkey Detector", 0);
        let player = add(&mut s, "mod:apricott.file-player", 400);
        let out = s.modules[s.module_by_uid(key).unwrap()]
            .jacks
            .iter()
            .find(|j| j.kind == apricott_common::jack::JackKind::Output && j.signal == apricott_common::jack::SignalKind::Control)
            .unwrap()
            .jack_id_num;
        cable(&mut s, (key, out), (player, 9));
        let actions = |s: &mut ServiceState, eng: &mut ControlEngine, mc: &mut ModControl| {
            eng.tick(s);
            mc.inputs(s).into_iter().filter(|m| matches!(m, ToHost::Action { .. })).count()
        };
        assert_eq!(actions(&mut s, &mut eng, &mut mc), 0);
        // toggle on: one action, held: none more
        eng.key(&mut s, (key, 0, true));
        eng.key(&mut s, (key, 0, false));
        assert_eq!(actions(&mut s, &mut eng, &mut mc), 1);
        assert_eq!(actions(&mut s, &mut eng, &mut mc), 0);
        // off is no edge, on again is
        eng.key(&mut s, (key, 0, true));
        eng.key(&mut s, (key, 0, false));
        assert_eq!(actions(&mut s, &mut eng, &mut mc), 0);
        eng.key(&mut s, (key, 0, true));
        eng.key(&mut s, (key, 0, false));
        assert_eq!(actions(&mut s, &mut eng, &mut mc), 1);
        // a rack load with the gate on: not an edge
        let p = s.to_profile();
        s.apply_profile(&p);
        assert_eq!(actions(&mut s, &mut eng, &mut mc), 0);
        assert_eq!(actions(&mut s, &mut eng, &mut mc), 0);
    }

    #[test]
    fn status_drives_control_outputs() {
        let mut s = setup();
        let mc = ModControl::default();
        let player = add(&mut s, "mod:apricott.file-player", 0);
        let mut status = HashMap::new();
        status.insert(player, BTreeMap::from([("player.playing".to_string(), ModValue::Gate(true))]));
        let now = Instant::now();
        let mut pulses = HashMap::new();
        pulses.insert((player, "player.ended".to_string()), now);
        let out = mc.outputs(&s, &status, &pulses, now);
        assert_eq!(out[&(player, 13)], Signal::Gate { on: true, fade_ms: 0.0 });
        assert_eq!(out[&(player, 14)], Signal::Gate { on: true, fade_ms: 0.0 });
        let later = mc.outputs(&s, &status, &pulses, now + Duration::from_millis(150));
        assert_eq!(later[&(player, 14)], Signal::Gate { on: false, fade_ms: 0.0 });
    }

    #[test]
    fn a_hold_ends_when_undo_takes_its_cable_away() {
        let mut s = setup();
        // a recorder whose REC input is a hold
        let rec = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../mods/apricott.recorder/mod.toml"));
        let text = std::fs::read_to_string(rec).unwrap().replace("id = \"apricott.recorder\"", "id = \"test.hold-rec\"").replace(
            "on = { action = \"rec.toggle\" }",
            "on = { hold = \"rec.record\" }",
        );
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("test.hold-rec");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("mod.toml"), text).unwrap();
        let lm = apricott_mod::load_dir(&folder, &apricott_mod::Context::loader()).ok().unwrap();
        apricott_mod::registry::set_thread_mods(vec![lm]);
        let (mut eng, mut mc) = (ControlEngine::default(), ModControl::default());
        let key = add(&mut s, "Hotkey Detector", 0);
        let recm = add(&mut s, "mod:test.hold-rec", 400);
        let before_cable = s.to_profile();
        let out = s.modules[s.module_by_uid(key).unwrap()]
            .jacks
            .iter()
            .find(|j| j.kind == apricott_common::jack::JackKind::Output && j.signal == apricott_common::jack::SignalKind::Control)
            .unwrap()
            .jack_id_num;
        cable(&mut s, (key, out), (recm, 9));
        let actions = |s: &mut ServiceState, eng: &mut ControlEngine, mc: &mut ModControl| -> Vec<String> {
            eng.tick(s);
            mc.inputs(s).into_iter().filter_map(|m| if let ToHost::Action { action, .. } = m { Some(action) } else { None }).collect()
        };
        assert!(actions(&mut s, &mut eng, &mut mc).is_empty());
        eng.key(&mut s, (key, 0, true));
        eng.key(&mut s, (key, 0, false));
        assert_eq!(actions(&mut s, &mut eng, &mut mc), ["rec.record"]);
        // undo back to before the cable: the take stops
        s.apply_profile(&before_cable);
        assert_eq!(actions(&mut s, &mut eng, &mut mc), ["rec.stop"]);
        assert!(actions(&mut s, &mut eng, &mut mc).is_empty());
        // and a load that brings a cable with the gate on starts nothing
        cable(&mut s, (key, out), (recm, 9));
        let p = s.to_profile();
        s.apply_profile(&p);
        assert!(actions(&mut s, &mut eng, &mut mc).is_empty());
    }
}
