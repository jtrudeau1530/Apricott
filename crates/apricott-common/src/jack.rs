use serde::{Deserialize, Serialize};

use crate::id::{JackId, ModuleId};

/// Audio or control signal; cables only join jacks of the same signal.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum SignalKind {
    #[default]
    Audio,
    Control,
    /// Info a module publishes on its DATA port. Thin flat grey cable.
    Data,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum JackKind {
    Input,
    Output,
}

/// Definition of a jack on a module type (template loaded from TOML).
#[derive(Clone, Serialize, Deserialize)]
pub struct JackDef {
    pub kind: JackKind,
    pub label: String,
    /// Offset from module top-left in base pixels (64x256 space).
    pub offset: [f32; 2],
    /// Scripting/reference ID for this jack within its module.
    pub jack_id: u8,
    /// Jack style (1-99), maps to jack_01.png through jack_99.png.
    pub jack_style: u8,
    #[serde(default)]
    pub signal: SignalKind,
}

/// A live jack instance placed on a module.
#[derive(Clone, Serialize, Deserialize)]
pub struct Jack {
    pub id: JackId,
    pub module_id: ModuleId,
    pub kind: JackKind,
    pub label: String,
    pub offset: [f32; 2],
    pub jack_id_num: u8,
    pub jack_style: u8,
    #[serde(default)]
    pub signal: SignalKind,
}
