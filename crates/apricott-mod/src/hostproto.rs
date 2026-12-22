//! The service <-> mod host protocol: one JSON object per line, tagged by "t".

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Protocol version sent in `hello`.
pub const PROTO: u32 = 1;

/// media.class of mod nodes: not Audio/*, so desktop mixers and pulse leave them alone.
pub const DSP_CLASS: &str = "Apricott/Module";

/// node.name of a mod module's DSP node.
pub fn node_name(uid: u64) -> String {
    format!("apricott_mod_{uid}")
}

/// Service -> host.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "lowercase")]
pub enum ToHost {
    Hello {
        proto: u32,
        #[serde(default)]
        expect_core: Option<String>,
    },
    /// The whole set of instances wanted; the host adds, removes and updates by diff.
    Instances { list: Vec<InstanceSpec> },
    /// A saved param changed. `None` is -inf (an "off" dB value).
    Param { uid: u64, id: String, value: Option<f64> },
    /// A control cable drives a param live; `None` lets go.
    Override { uid: u64, id: String, value: Option<f64> },
    Setting { uid: u64, id: String, value: String },
    /// `<block>.<verb>` or `<block>.<verb>:<arg>`.
    Action { uid: u64, action: String },
    Ping { n: u64 },
    Quit,
}

/// One mod module to run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InstanceSpec {
    pub uid: u64,
    /// The installed mod folder.
    pub dir: PathBuf,
    pub id: String,
    pub version: String,
    /// The module's `device_name` (instance state JSON).
    pub state: String,
}

/// A status value: a number or a text.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum StatusValue {
    Num(f64),
    Text(String),
}

/// Host -> service.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "lowercase")]
pub enum FromHost {
    /// Connected to the PipeWire instance `core`.
    Ready { core: String },
    /// A node came up (`ok`) or failed.
    Node {
        uid: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Changed status of one instance; pulses fired since the last one.
    Status {
        uid: u64,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        values: BTreeMap<String, StatusValue>,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        gates: BTreeMap<String, bool>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pulses: Vec<String>,
    },
    /// Something for the user ("Recorder: saved ...").
    Notice { uid: u64, text: String },
    Pong { n: u64 },
}

/// Encode as one line (with the newline).
pub fn line<T: Serialize>(msg: &T) -> String {
    let mut s = serde_json::to_string(msg).expect("protocol messages serialize");
    s.push('\n');
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_format() {
        let hello: ToHost = serde_json::from_str(r#"{"t":"hello","proto":1,"expect_core":"apricott-sandbox"}"#).unwrap();
        assert_eq!(hello, ToHost::Hello { proto: 1, expect_core: Some("apricott-sandbox".into()) });
        assert_eq!(line(&ToHost::Ping { n: 7 }), "{\"t\":\"ping\",\"n\":7}\n");
        let off: ToHost = serde_json::from_str(r#"{"t":"param","uid":1,"id":"level","value":null}"#).unwrap();
        assert_eq!(off, ToHost::Param { uid: 1, id: "level".into(), value: None });
        let st = FromHost::Status {
            uid: 1,
            values: BTreeMap::from([("player.state".into(), StatusValue::Text("PLAYING".into())), ("player.frac".into(), StatusValue::Num(0.5))]),
            gates: BTreeMap::from([("player.playing".into(), true)]),
            pulses: vec![],
        };
        let back: FromHost = serde_json::from_str(&line(&st)).unwrap();
        assert_eq!(back, st);
    }
}
