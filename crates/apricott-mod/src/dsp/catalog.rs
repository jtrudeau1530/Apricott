//! The DSP blocks a mod can use: ports, params, settings, status and verbs.

/// A block param's range or choices.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BlockParam {
    Number { min: f64, max: f64 },
    Enum(&'static [&'static str]),
    Toggle,
}

/// What a `set` key of a block holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetKind {
    /// A whole number in min..=max.
    Count { min: i64, max: i64, default: i64 },
    /// The id of a mod setting param of this kind.
    Setting(crate::manifest::SettingKind),
}

/// One block type. Names with `#` repeat 1..=N, N being the `set` key in `count`.
#[derive(Debug)]
pub struct BlockSpec {
    pub name: &'static str,
    pub inputs: &'static [&'static str],
    pub outputs: &'static [&'static str],
    /// Params with the value used when a block neither binds nor fixes one.
    pub params: &'static [(&'static str, BlockParam, f32)],
    /// The `set` key that numbers `#` ports and params.
    pub count: Option<&'static str>,
    pub sets: &'static [(&'static str, SetKind)],
    /// Text or number status, for LCD templates and DATA.
    pub status: &'static [&'static str],
    /// On/off status, for LEDs and control outputs.
    pub gates: &'static [&'static str],
    /// Short gate pulses, for control outputs.
    pub pulses: &'static [&'static str],
    /// 0..1 status, for scrub bars, meters and control outputs.
    pub values: &'static [&'static str],
    pub actions: &'static [&'static str],
    /// Hold verbs and the verb sent when the hold ends.
    pub holds: &'static [(&'static str, &'static str)],
}

const DB: BlockParam = BlockParam::Number { min: f64::NEG_INFINITY, max: 24.0 };
const LEVEL: BlockParam = BlockParam::Number { min: f64::NEG_INFINITY, max: 0.0 };
const TIME_MS: BlockParam = BlockParam::Number { min: 0.0, max: 5000.0 };
const MULT: BlockParam = BlockParam::Number { min: -4.0, max: 4.0 };

const fn count(min: i64, max: i64, default: i64) -> SetKind {
    SetKind::Count { min, max, default }
}

const NONE: &[&str] = &[];

const fn spec(name: &'static str, inputs: &'static [&'static str], outputs: &'static [&'static str]) -> BlockSpec {
    BlockSpec {
        name,
        inputs,
        outputs,
        params: &[],
        count: None,
        sets: &[],
        status: NONE,
        gates: NONE,
        pulses: NONE,
        values: NONE,
        actions: NONE,
        holds: &[],
    }
}

/// Every block type.
pub static BLOCKS: &[BlockSpec] = &[
    BlockSpec {
        params: &[("gain_db", DB, 0.0), ("mute", BlockParam::Toggle, 0.0), ("invert", BlockParam::Toggle, 0.0)],
        ..spec("gain", &["in"], &["out"])
    },
    BlockSpec { params: &[("offset", MULT, 1.0), ("depth", MULT, 0.0)], ..spec("vca", &["in", "cv"], &["out"]) },
    BlockSpec {
        params: &[("g#", DB, 0.0), ("master", DB, 0.0)],
        count: Some("inputs"),
        sets: &[("inputs", count(2, 16, 2))],
        ..spec("mix", &["in#"], &["out"])
    },
    BlockSpec { params: &[("pan", BlockParam::Number { min: -1.0, max: 1.0 }, 0.0)], ..spec("pan", &["in"], &["l", "r"]) },
    BlockSpec {
        params: &[("pos", BlockParam::Number { min: 0.0, max: 1.0 }, 0.0), ("time_ms", TIME_MS, 10.0)],
        ..spec("xfade", &["a", "b"], &["out"])
    },
    BlockSpec { params: &[("select", BlockParam::Toggle, 0.0), ("time_ms", TIME_MS, 10.0)], ..spec("switch", &["a", "b"], &["out"]) },
    BlockSpec { count: Some("outputs"), sets: &[("outputs", count(2, 16, 2))], ..spec("split", &["in"], &["out#"]) },
    BlockSpec {
        params: &[
            ("wave", BlockParam::Enum(&["sine", "square", "saw", "tri", "white", "pink"]), 0.0),
            ("freq", BlockParam::Number { min: 1.0, max: 24000.0 }, 440.0),
            ("level", LEVEL, -18.0),
            ("on", BlockParam::Toggle, 1.0),
        ],
        ..spec("tone", &[], &["out"])
    },
    BlockSpec {
        params: &[
            ("mode", BlockParam::Enum(&["lowpass", "highpass", "bandpass", "notch", "peak", "lowshelf", "highshelf", "allpass"]), 0.0),
            ("freq", BlockParam::Number { min: 10.0, max: 24000.0 }, 1000.0),
            ("q", BlockParam::Number { min: 0.1, max: 18.0 }, std::f32::consts::FRAC_1_SQRT_2),
            ("gain_db", BlockParam::Number { min: -24.0, max: 24.0 }, 0.0),
        ],
        ..spec("biquad", &["in"], &["out"])
    },
    BlockSpec {
        params: &[
            ("time_ms", BlockParam::Number { min: 0.0, max: 2000.0 }, 250.0),
            ("feedback", BlockParam::Number { min: 0.0, max: 0.95 }, 0.0),
            ("mix", BlockParam::Number { min: 0.0, max: 1.0 }, 0.5),
        ],
        sets: &[("max_ms", count(1, 2000, 1000))],
        ..spec("delay", &["in"], &["out", "dry", "wet"])
    },
    BlockSpec { status: &["level", "rms"], values: &["level", "rms"], ..spec("meter", &["in"], NONE) },
    BlockSpec {
        params: &[("mode", BlockParam::Enum(&["peak", "rms"]), 0.0), ("attack_ms", TIME_MS, 10.0), ("release_ms", TIME_MS, 150.0)],
        values: &["level"],
        ..spec("env", &["in"], &["out"])
    },
    BlockSpec {
        params: &[
            ("mode", BlockParam::Enum(&["compressor", "limiter", "expander", "gate", "ducker"]), 0.0),
            ("threshold", BlockParam::Number { min: -100.0, max: 0.0 }, -18.0),
            ("ratio", BlockParam::Number { min: 1.0, max: 100.0 }, 4.0),
            ("knee", BlockParam::Number { min: 0.0, max: 48.0 }, 0.0),
            ("attack_ms", TIME_MS, 10.0),
            ("release_ms", TIME_MS, 150.0),
            ("makeup", BlockParam::Number { min: -24.0, max: 48.0 }, 0.0),
            ("range", BlockParam::Number { min: -120.0, max: 0.0 }, -80.0),
            ("sidechain", BlockParam::Toggle, 0.0),
            ("link", BlockParam::Toggle, 0.0),
            ("hold_ms", TIME_MS, 0.0),
            ("true_peak", BlockParam::Toggle, 0.0),
        ],
        status: &["gr"],
        gates: &["open"],
        values: &["reduction"],
        ..spec("dynamics", &["in", "side"], &["out", "gain"])
    },
    BlockSpec {
        params: &[("bpm", BlockParam::Number { min: 1.0, max: 999.0 }, 120.0), ("beats", BlockParam::Number { min: 1.0, max: 32.0 }, 4.0), ("run", BlockParam::Toggle, 1.0)],
        status: &["count"],
        gates: &["light"],
        pulses: &["beat", "bar"],
        actions: &["reset"],
        ..spec("clock", NONE, &["bar", "other"])
    },
    BlockSpec {
        params: &[("rate", BlockParam::Number { min: 0.01, max: 100.0 }, 1.0), ("wave", BlockParam::Enum(&["sine", "tri", "square", "saw"]), 0.0)],
        actions: &["reset"],
        ..spec("lfo", NONE, &["out"])
    },
    BlockSpec { params: &[("attack_ms", TIME_MS, 1.0), ("decay_ms", BlockParam::Number { min: 0.0, max: 10000.0 }, 50.0)], ..spec("ad", &["in", "trig"], &["out", "env"]) },
    BlockSpec {
        params: &[("level", DB, 0.0), ("loop", BlockParam::Toggle, 0.0)],
        count: Some("channels"),
        sets: &[("channels", count(1, 2, 2)), ("file", SetKind::Setting(crate::manifest::SettingKind::File))],
        status: &["state", "time", "pos", "len", "frac", "file", "underruns"],
        gates: &["playing"],
        pulses: &["ended"],
        values: &["frac"],
        actions: &["play", "pause", "toggle", "stop", "rewind", "seek"],
        holds: &[("play", "stop")],
        ..spec("player", NONE, &["out#"])
    },
    BlockSpec {
        params: &[("format", BlockParam::Enum(&["wav16", "wav24", "wav32f"]), 1.0)],
        count: Some("channels"),
        sets: &[
            ("channels", count(1, 2, 2)),
            ("folder", SetKind::Setting(crate::manifest::SettingKind::Folder)),
            ("prefix", SetKind::Setting(crate::manifest::SettingKind::Text)),
        ],
        status: &["state", "elapsed", "file", "free", "dropped"],
        gates: &["recording"],
        actions: &["record", "stop", "toggle"],
        holds: &[("record", "stop")],
        ..spec("recorder", &["in#"], NONE)
    },
];

/// The spec of a block type.
pub fn block(name: &str) -> Option<&'static BlockSpec> {
    BLOCKS.iter().find(|b| b.name == name)
}

/// Verbs that take an argument after a colon (`seek:0.25`).
pub const ARG_ACTIONS: &[&str] = &["seek"];

impl BlockSpec {
    // `#` names expanded for a block whose count is `n`.
    fn expand(names: &[&str], n: i64) -> Vec<String> {
        names
            .iter()
            .flat_map(|p| match p.strip_suffix('#') {
                Some(stem) => (1..=n).map(|i| format!("{stem}{i}")).collect(),
                None => vec![p.to_string()],
            })
            .collect()
    }

    /// The count of a block given its `set` table (the default if unset).
    pub fn count_of(&self, set: &std::collections::BTreeMap<String, toml::Value>) -> i64 {
        let Some(key) = self.count else { return 1 };
        let default = self.sets.iter().find_map(|(k, s)| match s {
            SetKind::Count { default, .. } if *k == key => Some(*default),
            _ => None,
        });
        set.get(key).and_then(toml::Value::as_integer).or(default).unwrap_or(1)
    }

    pub fn input_names(&self, n: i64) -> Vec<String> {
        Self::expand(self.inputs, n)
    }

    pub fn output_names(&self, n: i64) -> Vec<String> {
        Self::expand(self.outputs, n)
    }

    /// Params with `#` expanded: (name, kind, default).
    pub fn param_names(&self, n: i64) -> Vec<(String, BlockParam, f32)> {
        self.params
            .iter()
            .flat_map(|(name, kind, default)| Self::expand(&[name], n).into_iter().map(move |p| (p, *kind, *default)))
            .collect()
    }

    /// Every status key (text, gate, pulse and value).
    pub fn all_status(&self) -> impl Iterator<Item = &'static str> {
        self.status.iter().chain(self.gates).chain(self.pulses).chain(self.values).copied()
    }
}
