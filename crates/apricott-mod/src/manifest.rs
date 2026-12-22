//! mod.toml, the package manifest: serde types, parsing and writing.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// The manifest format this Apricott reads.
pub const FORMAT: u32 = 1;

/// A whole mod.toml.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub modkit: u32,
    #[serde(rename = "mod")]
    pub info: Info,
    #[serde(default)]
    pub panel: Panel,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub params: Vec<Param>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub jacks: Vec<Jack>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub controls: Vec<Control>,
    #[serde(default, skip_serializing_if = "Routes::is_empty")]
    pub routes: Routes,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dsp: Option<Dsp>,
}

/// `[mod]`: identity.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Info {
    pub id: String,
    pub title: String,
    pub version: String,
    pub author: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub category: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_apricott: Option<String>,
}

/// `[panel]`: size, faceplate art and the standard LCD.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Panel {
    #[serde(default = "default_width")]
    pub width: i32,
    #[serde(default = "default_height")]
    pub height: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub art: Option<String>,
    /// Insets [left, top, right, bottom] in art px.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nine_slice: Option<[f32; 4]>,
    #[serde(default = "yes")]
    pub lcd: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lcd_text: Option<String>,
}

impl Default for Panel {
    fn default() -> Self {
        Self { width: default_width(), height: default_height(), art: None, nine_slice: None, lcd: true, lcd_text: None }
    }
}

fn default_width() -> i32 {
    apricott_common::module::MODULE_W
}

fn default_height() -> i32 {
    apricott_common::module::MODULE_H
}

fn yes() -> bool {
    true
}

// ---- params ----

/// `[[params]]`: a number, a choice, a toggle or a string setting (see [`Param::kind`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Param {
    pub id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<toml::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub curve: Option<Curve>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_off: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digits: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choices: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub toggle: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub smooth_ms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setting: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<SettingKind>,
}

/// How a number param's knob travel maps to its value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Curve {
    Lin,
    Log,
    Db,
}

/// What a string setting holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SettingKind {
    File,
    Folder,
    Text,
}

/// The four kinds of param.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParamKind {
    Number,
    Enum,
    Toggle,
    Setting(SettingKind),
}

impl Param {
    pub fn kind(&self) -> ParamKind {
        if self.setting == Some(true) {
            ParamKind::Setting(self.kind.unwrap_or(SettingKind::Text))
        } else if self.toggle == Some(true) {
            ParamKind::Toggle
        } else if self.choices.is_some() {
            ParamKind::Enum
        } else {
            ParamKind::Number
        }
    }

    /// Label for hover text and DATA props (the id when no label is set).
    pub fn label(&self) -> &str {
        if self.label.is_empty() { &self.id } else { &self.label }
    }

    pub fn curve(&self) -> Curve {
        self.curve.unwrap_or(Curve::Lin)
    }

    /// The default as a number (number, enum index, toggle 0/1).
    pub fn default_value(&self) -> f64 {
        let d = self.default.as_ref().and_then(num);
        match self.kind() {
            ParamKind::Number => d.unwrap_or_else(|| self.min.unwrap_or(0.0)),
            ParamKind::Enum | ParamKind::Toggle => d.unwrap_or(0.0),
            ParamKind::Setting(_) => 0.0,
        }
    }

    /// The default of a string setting.
    pub fn default_text(&self) -> String {
        match &self.default {
            Some(toml::Value::String(s)) => s.clone(),
            _ => String::new(),
        }
    }

    /// Smoothing on the DSP side, in ms.
    pub fn smooth_ms(&self) -> f64 {
        self.smooth_ms.unwrap_or(if self.kind() == ParamKind::Number { 20.0 } else { 0.0 })
    }

    /// Lowest and highest value (enum: 0..choices-1, toggle 0..1).
    pub fn range(&self) -> (f64, f64) {
        match self.kind() {
            ParamKind::Number => (self.min.unwrap_or(0.0), self.max.unwrap_or(1.0)),
            ParamKind::Enum => (0.0, self.choices.as_ref().map_or(0, |c| c.len().saturating_sub(1)) as f64),
            ParamKind::Toggle => (0.0, 1.0),
            ParamKind::Setting(_) => (0.0, 0.0),
        }
    }

    /// `v` clamped into range, snapped to `step`, enums and toggles to whole values.
    pub fn clamp(&self, v: f64) -> f64 {
        let (lo, hi) = self.range();
        if !v.is_finite() {
            // -inf is "off" on a dB param that allows it
            if v == f64::NEG_INFINITY && self.min_off == Some(true) {
                return v;
            }
            return self.default_value();
        }
        let mut v = v.clamp(lo, hi);
        match self.kind() {
            ParamKind::Enum | ParamKind::Toggle => v = v.round(),
            ParamKind::Number => {
                if let Some(step) = self.step.filter(|s| *s > 0.0) {
                    v = (lo + ((v - lo) / step).round() * step).clamp(lo, hi);
                }
            }
            ParamKind::Setting(_) => {}
        }
        v
    }

    /// Where `v` sits along the param's travel, 0..1 (knobs, faders, control inputs).
    pub fn to_frac(&self, v: f64) -> f64 {
        let (lo, hi) = self.range();
        if hi <= lo {
            return 0.0;
        }
        if !v.is_finite() {
            return if v > 0.0 { 1.0 } else { 0.0 };
        }
        let f = match (self.kind(), self.curve()) {
            (ParamKind::Number, Curve::Log) if lo > 0.0 => (v.max(lo).ln() - lo.ln()) / (hi.ln() - lo.ln()),
            _ => (v - lo) / (hi - lo),
        };
        f.clamp(0.0, 1.0)
    }

    /// The value at `f` (0..1) along the travel, clamped and snapped like [`Param::clamp`].
    /// A dB param with `min_off` reaches -inf at 0.
    pub fn from_frac(&self, f: f64) -> f64 {
        let (lo, hi) = self.range();
        let f = if f.is_finite() { f.clamp(0.0, 1.0) } else { 0.0 };
        if f <= 0.0 && self.min_off == Some(true) && self.kind() == ParamKind::Number {
            return f64::NEG_INFINITY;
        }
        let v = match (self.kind(), self.curve()) {
            (ParamKind::Number, Curve::Log) if lo > 0.0 => (lo.ln() + (hi.ln() - lo.ln()) * f).exp(),
            _ => lo + (hi - lo) * f,
        };
        self.clamp(v)
    }
}

/// A TOML number as f64 (integers too).
pub fn num(v: &toml::Value) -> Option<f64> {
    match v {
        toml::Value::Integer(i) => Some(*i as f64),
        toml::Value::Float(f) => Some(*f),
        _ => None,
    }
}

// ---- jacks ----

/// `[[jacks]]`: a socket on the panel.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Jack {
    pub id: u32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
    pub dir: Dir,
    #[serde(default)]
    pub signal: Signal,
    pub x: f32,
    pub y: f32,
    /// What a control input drives.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<Binding>,
    /// What a control output carries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Dir {
    In,
    Out,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Signal {
    #[default]
    Audio,
    Control,
    Data,
}

/// A control input's binding; exactly one field is set.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    /// `<block>.<verb>`, fired on each rising edge.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    /// A toggle param or `<block>.<verb>`, on while the signal is on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hold: Option<String>,
    /// A param set absolutely by the signal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub param: Option<String>,
}

// ---- controls ----

/// `[[controls]]`: a knob, button, LCD or other part drawn on the panel.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Control {
    pub id: String,
    pub kind: ControlKind,
    pub x: f32,
    pub y: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub w: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub h: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub param: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hold: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub align: Option<Align>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub segments: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub red: Option<bool>,
    /// Art overrides, part name -> asset in art/.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub art: BTreeMap<String, String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ControlKind {
    Knob,
    Fader,
    Button,
    Selector,
    Lcd,
    Led,
    Label,
    Meter,
    File,
    Scrub,
}

impl ControlKind {
    /// Art parts a control of this kind may override.
    pub fn art_parts(self) -> &'static [&'static str] {
        match self {
            ControlKind::Knob => &["body", "pointer", "tick_major_on", "tick_major_off", "tick_minor_on", "tick_minor_off"],
            ControlKind::Fader => &["slot", "cap"],
            ControlKind::Button => &["up", "down", "latched"],
            ControlKind::Led => &["on", "off"],
            ControlKind::Lcd | ControlKind::Selector | ControlKind::File => &["window"],
            ControlKind::Meter | ControlKind::Scrub => &["on", "off"],
            ControlKind::Label => &[],
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            ControlKind::Knob => "knob",
            ControlKind::Fader => "fader",
            ControlKind::Button => "button",
            ControlKind::Selector => "selector",
            ControlKind::Lcd => "lcd",
            ControlKind::Led => "led",
            ControlKind::Label => "label",
            ControlKind::Meter => "meter",
            ControlKind::File => "file",
            ControlKind::Scrub => "scrub",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Align {
    Left,
    Center,
    Right,
}

// ---- audio ----

/// `[routes]`: audio passed straight through, no DSP.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Routes {
    /// [in jack, out jack] pairs.
    #[serde(default)]
    pub pass: Vec<[u32; 2]>,
}

impl Routes {
    pub fn is_empty(&self) -> bool {
        self.pass.is_empty()
    }
}

/// `[dsp]`: the block graph run by the mod host.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Dsp {
    #[serde(default)]
    pub blocks: Vec<Block>,
    #[serde(default)]
    pub wires: Vec<WireSpec>,
}

/// `[[dsp.blocks]]`
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Block {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    /// Fixed structure: input count, channels, max delay, setting names.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub set: BTreeMap<String, toml::Value>,
    /// Block param -> mod param id.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub bind: BTreeMap<String, String>,
    /// Block param -> fixed value.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub value: BTreeMap<String, f64>,
}

/// `[[dsp.wires]]`: one source to one or more inputs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WireSpec {
    pub from: String,
    pub to: Targets,
}

/// One port name or a list of them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged, expecting = "a port name or a list of port names")]
pub enum Targets {
    One(String),
    Many(Vec<String>),
}

impl Targets {
    pub fn list(&self) -> Vec<&str> {
        match self {
            Targets::One(s) => vec![s.as_str()],
            Targets::Many(v) => v.iter().map(String::as_str).collect(),
        }
    }
}

// ---- parsing ----

/// Why mod.toml couldn't be read.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{}{message}", match .line { Some(l) => format!("line {l}: "), None => String::new() })]
pub struct ParseError {
    pub line: Option<usize>,
    pub column: Option<usize>,
    pub message: String,
}

impl ParseError {
    fn plain(message: impl Into<String>) -> Self {
        Self { line: None, column: None, message: message.into() }
    }

    fn from_toml(text: &str, e: &toml::de::Error) -> Self {
        let (line, column) = match e.span() {
            Some(span) => {
                let (l, c) = line_col(text, span.start);
                (Some(l), Some(c))
            }
            None => (None, None),
        };
        Self { line, column, message: e.message().trim().to_string() }
    }
}

// 1-based line and column of a byte offset
fn line_col(text: &str, at: usize) -> (usize, usize) {
    let before = &text[..at.min(text.len())];
    let line = before.matches('\n').count() + 1;
    let col = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
    (line, col)
}

impl Manifest {
    /// Parse mod.toml. Formats newer than [`FORMAT`] are refused up front.
    pub fn parse(text: &str) -> Result<Manifest, ParseError> {
        let table: toml::Table = text.parse().map_err(|e| ParseError::from_toml(text, &e))?;
        match table.get("modkit") {
            None => return Err(ParseError::plain(format!("modkit = {FORMAT} is missing at the top"))),
            Some(toml::Value::Integer(n)) if *n > FORMAT as i64 => {
                return Err(ParseError::plain(format!("needs a newer Apricott (modkit format {n})")));
            }
            Some(toml::Value::Integer(n)) if *n == FORMAT as i64 => {}
            Some(v) => return Err(ParseError::plain(format!("modkit must be {FORMAT}, not {v}"))),
        }
        toml::from_str(text).map_err(|e| ParseError::from_toml(text, &e))
    }

    /// The manifest as mod.toml text.
    pub fn to_toml(&self) -> String {
        toml::to_string(self).expect("manifest serializes")
    }

    /// Profile type name of this mod, `mod:<id>`.
    pub fn type_name(&self) -> String {
        type_name(&self.info.id)
    }

    pub fn param(&self, id: &str) -> Option<&Param> {
        self.params.iter().find(|p| p.id == id)
    }

    pub fn jack(&self, id: u32) -> Option<&Jack> {
        self.jacks.iter().find(|j| j.id == id)
    }

    pub fn block(&self, id: &str) -> Option<&Block> {
        self.dsp.as_ref()?.blocks.iter().find(|b| b.id == id)
    }
}

/// Prefix of mod type names in profiles.
pub const TYPE_PREFIX: &str = "mod:";

/// Profile type name for a mod id.
pub fn type_name(id: &str) -> String {
    format!("{TYPE_PREFIX}{id}")
}

/// The mod id in a `mod:<id>` type name.
pub fn mod_id(type_name: &str) -> Option<&str> {
    type_name.strip_prefix(TYPE_PREFIX)
}
