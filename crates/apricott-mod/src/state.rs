//! A mod module's saved state, kept as JSON in its `device_name`.

use std::collections::BTreeMap;

use serde_json::{json, Map, Value};

use crate::manifest::{Manifest, ParamKind};

/// Params and settings of one placed mod module.
#[derive(Clone, Debug, PartialEq)]
pub struct InstanceState {
    /// Mod version the state was last saved with.
    pub version: String,
    pub params: BTreeMap<String, f64>,
    pub settings: BTreeMap<String, String>,
    // top-level keys this Apricott doesn't know, written back as they were
    extra: Map<String, Value>,
}

impl InstanceState {
    /// Defaults for every param and setting of `m`.
    pub fn defaults(m: &Manifest) -> Self {
        let mut s = Self { version: m.info.version.clone(), params: BTreeMap::new(), settings: BTreeMap::new(), extra: Map::new() };
        for p in &m.params {
            match p.kind() {
                ParamKind::Setting(_) => {
                    s.settings.insert(p.id.clone(), p.default_text());
                }
                _ => {
                    s.params.insert(p.id.clone(), p.clamp(p.default_value()));
                }
            }
        }
        s
    }

    /// Read `device_name`; never fails (bad JSON gives defaults, values are clamped).
    pub fn parse(device_name: &str, m: &Manifest) -> Self {
        let mut s = Self::defaults(m);
        let Ok(Value::Object(mut obj)) = serde_json::from_str::<Value>(device_name) else { return s };
        let params = obj.remove("params");
        let settings = obj.remove("settings");
        obj.remove("version");
        obj.remove("modkit");
        s.extra = obj;
        if let Some(Value::Object(params)) = params {
            for p in &m.params {
                let Some(v) = params.get(&p.id) else { continue };
                if let ParamKind::Setting(_) = p.kind() {
                    continue;
                }
                let v = match v {
                    // -inf is saved as null
                    Value::Null if p.min_off == Some(true) => f64::NEG_INFINITY,
                    v => match v.as_f64() {
                        Some(f) => f,
                        None => continue,
                    },
                };
                s.params.insert(p.id.clone(), p.clamp(v));
            }
        }
        if let Some(Value::Object(settings)) = settings {
            for p in m.params.iter().filter(|p| matches!(p.kind(), ParamKind::Setting(_))) {
                if let Some(Value::String(v)) = settings.get(&p.id) {
                    s.settings.insert(p.id.clone(), v.clone());
                }
            }
        }
        s
    }

    /// The JSON for `device_name`, saved with the mod's current version.
    pub fn to_json(&self, m: &Manifest) -> String {
        let mut obj = self.extra.clone();
        obj.insert("modkit".into(), json!(crate::manifest::FORMAT));
        obj.insert("version".into(), json!(m.info.version));
        let params: Map<String, Value> =
            self.params.iter().map(|(k, v)| (k.clone(), if v.is_finite() { json!(v) } else { Value::Null })).collect();
        obj.insert("params".into(), Value::Object(params));
        if !self.settings.is_empty() {
            obj.insert("settings".into(), json!(self.settings));
        }
        Value::Object(obj).to_string()
    }

    pub fn param(&self, id: &str) -> Option<f64> {
        self.params.get(id).copied()
    }

    pub fn setting(&self, id: &str) -> Option<&str> {
        self.settings.get(id).map(String::as_str)
    }

    /// Set a param (clamped); false if the mod has no such number/choice/toggle.
    pub fn set_param(&mut self, m: &Manifest, id: &str, v: f64) -> bool {
        match m.param(id) {
            Some(p) if !matches!(p.kind(), ParamKind::Setting(_)) => {
                self.params.insert(id.to_string(), p.clamp(v));
                true
            }
            _ => false,
        }
    }

    /// Set a string setting; false if the mod has no such setting.
    pub fn set_setting(&mut self, m: &Manifest, id: &str, v: &str) -> bool {
        match m.param(id) {
            Some(p) if matches!(p.kind(), ParamKind::Setting(_)) => {
                self.settings.insert(id.to_string(), v.to_string());
                true
            }
            _ => false,
        }
    }
}
