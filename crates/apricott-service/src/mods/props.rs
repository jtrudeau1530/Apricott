//! What a mod module publishes on its DATA output: its params and its live status.

use apricott_common::data::Prop;
use apricott_common::ipc::ModValue;
use apricott_common::module::ModuleInstance;
use apricott_mod::manifest::ParamKind;
use apricott_mod::state::InstanceState;
use apricott_mod::template::format_value;

use super::control::to_pos;
use crate::service_state::ServiceState;

/// Props of a mod module: one per param, then each status value.
pub fn props(state: &ServiceState, m: &ModuleInstance) -> Vec<Prop> {
    let Some(lm) = apricott_mod::registry::find(&m.type_name) else { return Vec::new() };
    let man = &lm.manifest;
    let saved = InstanceState::parse(&m.device_name, man);
    let status = state.mod_status.get(&m.uid);
    let title = man.info.title.clone();
    let mut v = Vec::new();
    for p in &man.params {
        let prop = |value: String| Prop { id: p.id.clone(), label: p.label().to_string(), value, level: None, on: None, marker: None, short: title.clone() };
        match p.kind() {
            ParamKind::Setting(_) => {
                let s = saved.setting(&p.id).unwrap_or_default();
                let name = std::path::Path::new(s).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| s.to_string());
                v.push(prop(if name.is_empty() { "--".into() } else { name }));
            }
            kind => {
                // a control cable's live value wins over the saved one
                let live = match status.and_then(|s| s.get(&format!("ctl.{}", p.id))) {
                    Some(ModValue::Num(x)) => Some(*x as f64),
                    _ => None,
                };
                let x = live.or_else(|| saved.param(&p.id)).unwrap_or_else(|| p.default_value());
                let mut pr = prop(format_value(p, x));
                match kind {
                    ParamKind::Toggle => pr.on = Some(x >= 0.5),
                    ParamKind::Number => pr.level = Some(to_pos(p, x) as f32),
                    _ => {}
                }
                v.push(pr);
            }
        }
    }
    for (key, val) in status.into_iter().flatten().filter(|(k, _)| !k.starts_with("ctl.")) {
        let mut pr = Prop { id: key.clone(), label: key.clone(), value: String::new(), level: None, on: None, marker: None, short: title.clone() };
        match val {
            ModValue::Text(t) => pr.value = t.clone(),
            ModValue::Num(x) => {
                pr.value = if x.fract() == 0.0 { format!("{x}") } else { format!("{x:.2}") };
                // meters and positions are 0..1
                if key.ends_with(".level") || key.ends_with(".rms") || key.ends_with(".frac") {
                    pr.level = Some(x.clamp(0.0, 1.0));
                }
            }
            ModValue::Gate(on) => {
                pr.value = if *on { "ON" } else { "OFF" }.into();
                pr.on = Some(*on);
            }
        }
        v.push(pr);
    }
    v
}
