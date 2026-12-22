//! One placed mod module: its graph, its PipeWire node and its players and recorders.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use apricott_mod::dsp::engine::{compile, Block, BlockDesc, Cells, Graph, GraphDesc, ParamSrc, MAX_QUANTUM};
use apricott_mod::hostproto::{node_name, FromHost, InstanceSpec, StatusValue};
use apricott_mod::manifest::{Manifest, ParamKind};
use apricott_mod::state::InstanceState;
use apricott_mod::{Context, LoadedMod};
use rtrb::{Consumer, Producer, RingBuffer};

use crate::player::Player;
use crate::pwfilter::{Filter, Io, Process, State};
use crate::recorder::{self, Format, Recorder};
use crate::Cmd;

// level meters fall this fast between reads (dB per second)
const METER_FALL: f32 = 30.0;

// ---- audio thread side ----

/// The node's process: commands in, then the graph over the ports.
pub struct Rt {
    graph: Graph,
    cmds: Consumer<Cmd>,
}

impl Process for Rt {
    fn process(&mut self, io: &mut Io) {
        while let Ok(c) = self.cmds.pop() {
            self.graph.action(c.block as usize, c.verb as usize, c.arg);
        }
        let (total, rate) = (io.frames(), io.rate() as f32);
        let mut at = 0;
        while at < total {
            let n = (total - at).min(MAX_QUANTUM);
            for k in 0..self.graph.inputs() {
                let src = io.input(k).map(|s| &s[at..at + n]);
                if let Some(dst) = self.graph.input_mut(k) {
                    match src {
                        Some(s) => dst[..n].copy_from_slice(s),
                        // nothing linked: silence
                        None => dst[..n].fill(0.0),
                    }
                }
            }
            self.graph.run(n, rate);
            for k in 0..self.graph.outputs() {
                if let (Some(o), Some(g)) = (io.output(k), self.graph.output(k)) {
                    o[at..at + n].copy_from_slice(&g[..n]);
                }
            }
            at += n;
        }
    }
}

// ---- main thread side ----

/// A running mod module.
pub struct Instance {
    // dropped in this order: recorders save their files while the node still runs
    recorders: Vec<Recorder>,
    filter: Filter<Rt>,
    players: Vec<Player>,
    pub spec: InstanceSpec,
    manifest: Manifest,
    desc: GraphDesc,
    cells: Arc<Cells>,
    stored: Vec<f64>,
    overrides: Vec<Option<f64>>,
    settings: BTreeMap<String, String>,
    cmds: Producer<Cmd>,
    status: Arc<Cells>,
    status_keys: Vec<String>,
    meters: BTreeMap<usize, f32>,
    // pulse counters of built-in blocks as last read
    counted: BTreeMap<usize, f32>,
    sent: BTreeMap<String, StatusValue>,
    sent_gates: BTreeMap<String, bool>,
    node_told: Option<bool>,
}

impl Instance {
    /// Load the mod, build its graph and make its node.
    pub fn new(core: &pipewire::core::Core, spec: InstanceSpec) -> Result<Instance, String> {
        let lm: LoadedMod = apricott_mod::load_dir(&spec.dir, &Context::loader()).map_err(|b| b.notice())?;
        if lm.id() != spec.id {
            return Err(format!("{} holds {}, not {}", spec.dir.display(), lm.id(), spec.id));
        }
        let manifest = lm.manifest;
        let desc = compile(&manifest)
            .map_err(|p| p.first().map(ToString::to_string).unwrap_or_default())?
            .ok_or("the mod has no DSP blocks")?;
        let state = InstanceState::parse(&spec.state, &manifest);
        let stored: Vec<f64> = desc.params.iter().map(|id| state.param(id).unwrap_or(0.0)).collect();
        let cells = Cells::new(stored.iter().map(|v| *v as f32));

        let (graph, players, recorders) = build(&desc, cells.clone());
        let status = graph.status();
        let status_keys = graph.status_keys().to_vec();
        let (cmds, rx) = RingBuffer::new(64);

        let name = node_name(spec.uid);
        let title = manifest.info.title.clone();
        let props: Vec<(&str, String)> = vec![
            ("node.name", name.clone()),
            ("node.description", title.clone()),
            ("node.nick", title),
            ("media.type", "Audio".into()),
            ("media.category", "Filter".into()),
            ("media.role", "DSP".into()),
            ("media.class", apricott_mod::hostproto::DSP_CLASS.into()),
            ("node.group", "apricott".into()),
            ("node.autoconnect", "false".into()),
            ("node.dont-reconnect", "true".into()),
            ("node.passive", "false".into()),
            // players and recorders keep time with nothing linked
            ("node.always-process", "true".into()),
            ("object.linger", "false".into()),
            ("apricott.dsp", "true".into()),
            ("apricott.uid", spec.uid.to_string()),
        ];
        let port = |dir: &str, jack: u32, k: usize| -> Vec<(&str, String)> {
            vec![
                ("format.dsp", "32 bit float mono audio".into()),
                ("port.name", format!("{dir}_{jack}")),
                ("audio.channel", format!("AUX{k}")),
            ]
        };
        let ins: Vec<_> = desc.inputs.iter().enumerate().map(|(k, j)| port("in", *j, k)).collect();
        let outs: Vec<_> = desc.outputs.iter().enumerate().map(|(k, j)| port("out", *j, k)).collect();
        let filter = Filter::new(core, &name, &props, &ins, &outs, Rt { graph, cmds: rx })?;

        let mut inst = Instance {
            recorders,
            filter,
            players,
            spec,
            desc,
            cells,
            overrides: vec![None; stored.len()],
            stored,
            settings: BTreeMap::new(),
            cmds,
            status,
            status_keys,
            meters: BTreeMap::new(),
            counted: BTreeMap::new(),
            sent: BTreeMap::new(),
            sent_gates: BTreeMap::new(),
            node_told: None,
            manifest,
        };
        let settings: Vec<String> = inst.manifest.params.iter().filter(|p| matches!(p.kind(), ParamKind::Setting(_))).map(|p| p.id.clone()).collect();
        for id in settings {
            let v = state.setting(&id).unwrap_or_default().to_string();
            inst.apply_setting(&id, v);
        }
        Ok(inst)
    }

    pub fn same_mod(&self, spec: &InstanceSpec) -> bool {
        self.spec.dir == spec.dir && self.spec.id == spec.id && self.spec.version == spec.version
    }

    /// Take a newer saved state (params and settings).
    pub fn set_state(&mut self, state: &str) {
        let st = InstanceState::parse(state, &self.manifest);
        for (i, id) in self.desc.params.clone().iter().enumerate() {
            if let Some(v) = st.param(id) {
                if v != self.stored[i] && !(v.is_nan() && self.stored[i].is_nan()) {
                    self.stored[i] = v;
                    self.push_param(i);
                }
            }
        }
        for (id, v) in st.settings.clone() {
            self.apply_setting(&id, v);
        }
        self.spec.state = state.to_string();
    }

    fn push_param(&mut self, i: usize) {
        let v = self.overrides[i].unwrap_or(self.stored[i]);
        self.cells.set(i, v as f32);
    }

    /// A saved param changed.
    pub fn set_param(&mut self, id: &str, v: f64) {
        let (Some(i), Some(p)) = (self.desc.param_index(id), self.manifest.param(id)) else { return };
        self.stored[i] = p.clamp(v);
        self.push_param(i);
    }

    /// A control cable drives a param (None: back to the saved value).
    pub fn set_override(&mut self, id: &str, v: Option<f64>) {
        let (Some(i), Some(p)) = (self.desc.param_index(id), self.manifest.param(id)) else { return };
        self.overrides[i] = v.map(|v| p.clamp(v));
        self.push_param(i);
    }

    /// A setting changed: a player loads its file, a recorder shows its folder.
    pub fn apply_setting(&mut self, id: &str, v: String) {
        if self.settings.get(id) == Some(&v) {
            return;
        }
        self.settings.insert(id.to_string(), v.clone());
        for p in &mut self.players {
            if p.setting.as_deref() == Some(id) {
                p.load(&v, &self.spec.dir, &mut self.cmds);
            }
        }
        for r in &self.recorders {
            if r.folder_setting.as_deref() == Some(id) {
                r.folder_changed(folder_of(&v));
            }
        }
    }

    fn setting(&self, id: Option<&str>) -> String {
        id.and_then(|id| self.settings.get(id)).cloned().unwrap_or_default()
    }

    // the value a block param reads right now
    fn block_param(&self, block: usize, name: &str) -> f32 {
        let b = &self.desc.blocks[block];
        let Some(p) = b.param_index(name).map(|i| &b.params[i]) else { return 0.0 };
        match p.src {
            ParamSrc::Bound(k) => self.cells.get(k),
            ParamSrc::Fixed(v) => v,
            ParamSrc::Default => p.default,
        }
    }

    /// Run `<block>.<verb>[:<arg>]`.
    pub fn action(&mut self, action: &str) {
        let (name, arg) = match action.split_once(':') {
            Some((n, a)) => (n, a.trim().parse::<f64>().ok().filter(|v| v.is_finite())),
            None => (action, None),
        };
        let Some((block, verb)) = name.split_once('.') else { return };
        if let Some(p) = self.players.iter_mut().find(|p| p.id == block) {
            p.action(verb, arg, &mut self.cmds);
            return;
        }
        if let Some(i) = self.recorders.iter().position(|r| r.id == block) {
            let r = &self.recorders[i];
            let folder = folder_of(&self.setting(r.folder_setting.as_deref()));
            let prefix = self.setting(r.prefix_setting.as_deref());
            let format = Format::from_index(self.block_param(r.block, "format"));
            self.recorders[i].action(verb, folder, &prefix, format);
        }
    }

    /// Messages for the service since the last call: node state, status changes, notices.
    pub fn poll(&mut self, dt: f32) -> Vec<FromHost> {
        let uid = self.spec.uid;
        let mut out = Vec::new();
        let shared = self.filter.shared();
        let state = shared.state();
        let ok = match state {
            _ if shared.failed.load(std::sync::atomic::Ordering::Relaxed) => Some(false),
            State::Error => Some(false),
            State::Paused | State::Streaming => Some(true),
            State::Connecting => None,
        };
        if ok.is_some() && ok != self.node_told {
            self.node_told = ok;
            out.push(match ok {
                Some(true) => FromHost::Node { uid, name: Some(node_name(uid)), ok: true, error: None },
                _ => {
                    let e = if shared.failed.load(std::sync::atomic::Ordering::Relaxed) {
                        "the DSP stopped after an internal error; the module is silent".to_string()
                    } else {
                        shared.error()
                    };
                    FromHost::Node { uid, name: None, ok: false, error: Some(e) }
                }
            });
        }

        let mut values = BTreeMap::new();
        let mut gates = BTreeMap::new();
        let mut pulses = Vec::new();
        let mut notices = Vec::new();
        for p in &mut self.players {
            p.poll(&mut self.cmds, &mut pulses, &mut notices);
            p.status(&mut values, &mut gates);
            if let Some(e) = p.untold_error() {
                notices.push(format!("File Player: {} {e}", p.file()));
            }
        }
        for r in &self.recorders {
            r.status(&mut values, &mut gates);
            notices.extend(r.notices());
        }
        // built-in blocks; players and recorders reported above
        for (k, key) in self.status_keys.iter().enumerate() {
            let Some((block, name)) = key.split_once('.') else { continue };
            let Some(b) = self.desc.block_index(block) else { continue };
            let spec = self.desc.blocks[b].spec;
            let v = self.status.get(k);
            match spec.name {
                "player" | "recorder" => {}
                // peak since the last read with a falling hold, rms; 0..1 over -60..0 dB
                "meter" => {
                    let db = if name == "level" {
                        let held = self.meters.get(&k).map_or(-120.0, |h| h - METER_FALL * dt);
                        let db = to_db(self.status.take(k)).max(held);
                        self.meters.insert(k, db);
                        db
                    } else {
                        to_db(v)
                    };
                    values.insert(key.clone(), StatusValue::Num((((db + 60.0) / 60.0).clamp(0.0, 1.0) * 100.0).round() as f64 / 100.0));
                }
                _ if spec.gates.contains(&name) => {
                    gates.insert(key.clone(), v >= 0.5);
                }
                _ if spec.pulses.contains(&name) => {
                    if self.counted.insert(k, v).is_some_and(|last| last != v) {
                        pulses.push(key.clone());
                    }
                }
                // the most reduction since the last read, to 0.1 dB
                "dynamics" if name == "gr" => {
                    values.insert(key.clone(), StatusValue::Num((self.status.take(k) as f64 * 10.0).round() / 10.0));
                }
                "dynamics" if name == "reduction" => {
                    values.insert(key.clone(), StatusValue::Num((self.status.take(k) as f64 * 100.0).round() / 100.0));
                }
                _ => {
                    values.insert(key.clone(), StatusValue::Num((v as f64 * 100.0).round() / 100.0));
                }
            }
        }
        values.retain(|k, v| self.sent.get(k) != Some(v));
        gates.retain(|k, v| self.sent_gates.get(k) != Some(v));
        self.sent.extend(values.clone());
        self.sent_gates.extend(gates.clone());
        if !values.is_empty() || !gates.is_empty() || !pulses.is_empty() {
            out.push(FromHost::Status { uid, values, gates, pulses });
        }
        out.extend(notices.into_iter().map(|text| FromHost::Notice { uid, text }));
        out
    }

    /// Send every status value again with the next poll.
    pub fn resend(&mut self) {
        self.sent.clear();
        self.sent_gates.clear();
    }
}

/// The graph of a compiled mod, with players and recorders for its blocks.
pub fn build(desc: &GraphDesc, cells: Arc<Cells>) -> (Graph, Vec<Player>, Vec<Recorder>) {
    let mut players = Vec::new();
    let mut recorders = Vec::new();
    let setting = |b: &BlockDesc, key: &str| b.set.get(key).and_then(|v| v.as_str()).map(str::to_string);
    let graph = Graph::new(desc, 48_000.0, cells, &mut |init| {
        let b = init.desc;
        let index = desc.block_index(&b.id)?;
        match b.spec.name {
            "player" => {
                let level_ms = b.param_index("level").map_or(20.0, |i| b.params[i].smooth_ms);
                let (p, block) = Player::new(index, &b.id, setting(b, "file"), init.rate, level_ms);
                players.push(p);
                Some(Box::new(block) as Box<dyn Block>)
            }
            "recorder" => {
                let (r, block) = Recorder::new(index, &b.id, b.inputs.len() as u16, setting(b, "folder"), setting(b, "prefix"));
                recorders.push(r);
                Some(Box::new(block) as Box<dyn Block>)
            }
            _ => None,
        }
    });
    (graph, players, recorders)
}

fn to_db(v: f32) -> f32 {
    if v > 1e-6 { 20.0 * v.log10() } else { -120.0 }
}

// a recorder's folder setting as a path; empty is the default folder
fn folder_of(v: &str) -> PathBuf {
    if v.trim().is_empty() { recorder::default_folder() } else { apricott_common::paths::expand_home(v.trim()) }
}
