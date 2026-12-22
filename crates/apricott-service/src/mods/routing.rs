//! How audio gets through a mod module: passthrough routes and DSP node ports.

use apricott_common::module::{AudioKind, ModuleInstance};
use apricott_mod::hostproto::node_name;

/// Passthrough routes of a mod module as (input jack, output jack).
pub fn routes(m: &ModuleInstance) -> Option<Vec<(u8, u8)>> {
    if m.audio_kind != AudioKind::Mod {
        return None;
    }
    apricott_mod::registry::find(&m.type_name).map(|lm| lm.routes())
}

// DSP input and output jacks of a mod module, each in AUX order
fn dsp_jacks(m: &ModuleInstance) -> Option<(Vec<u32>, Vec<u32>)> {
    if m.audio_kind != AudioKind::Mod {
        return None;
    }
    let lm = apricott_mod::registry::find(&m.type_name).filter(|lm| lm.has_dsp())?;
    let (ins, outs) = apricott_mod::dsp::dsp_jacks(&lm.manifest);
    Some((ins.into_iter().collect(), outs.into_iter().collect()))
}

/// Where audio into input jack `jack` goes: the mod node and its channel.
pub fn dsp_input(m: &ModuleInstance, jack: u8) -> Option<(String, u8)> {
    let (ins, _) = dsp_jacks(m)?;
    let k = ins.iter().position(|j| *j == jack as u32)?;
    Some((node_name(m.uid), k as u8))
}

/// Output jacks fed by the mod node: (jack, node, channel).
pub fn dsp_outputs(m: &ModuleInstance) -> Vec<(u8, String, u8)> {
    let Some((_, outs)) = dsp_jacks(m) else { return Vec::new() };
    outs.iter().enumerate().filter_map(|(k, j)| Some((u8::try_from(*j).ok()?, node_name(m.uid), k as u8))).collect()
}
