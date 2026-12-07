//! Stream port setup.
// app streams start with no ports and WirePlumber doesn't route them here, so read the
// stream's channel layout and set a DSP PortConfig ourselves, like WirePlumber's adapter

use pipewire::spa;
use spa::param::audio::{AudioFormat, AudioInfoRaw};
use spa::pod::{deserialize::PodDeserializer, Object, Pod, Property, Value, ValueArray};
use spa::utils::{ChoiceEnum, Id};

/// Channel positions and sample rate found in an EnumFormat pod.
#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    pub positions: Vec<u32>,
    pub rate: u32,
}

// rate used when the stream doesn't name one
const DEFAULT_RATE: u32 = 48000;

fn int_of(v: &Value) -> Option<i32> {
    match v {
        Value::Int(i) => Some(*i),
        Value::Choice(spa::pod::ChoiceValue::Int(c)) => Some(match &c.1 {
            ChoiceEnum::None(x) => *x,
            ChoiceEnum::Range { default, .. } | ChoiceEnum::Step { default, .. } => *default,
            ChoiceEnum::Enum { default, .. } => *default,
            ChoiceEnum::Flags { default, .. } => *default,
        }),
        _ => None,
    }
}

fn ids_of(v: &Value) -> Option<Vec<u32>> {
    match v {
        Value::ValueArray(ValueArray::Id(ids)) => Some(ids.iter().map(|i| i.0).collect()),
        _ => None,
    }
}

// default positions for a channel count when the stream doesn't say
fn default_positions(n: usize) -> Vec<u32> {
    use spa::sys::*;
    match n {
        1 => vec![SPA_AUDIO_CHANNEL_MONO],
        2 => vec![SPA_AUDIO_CHANNEL_FL, SPA_AUDIO_CHANNEL_FR],
        _ => (0..n as u32).map(|i| SPA_AUDIO_CHANNEL_AUX0 + i).collect(),
    }
}

/// Read the stream's preferred channel layout from an EnumFormat param.
pub fn layout_from_enum_format(pod: &Pod) -> Option<Layout> {
    let (_, value) = PodDeserializer::deserialize_any_from(pod.as_bytes()).ok()?;
    let Value::Object(obj) = value else { return None };
    let mut channels = None;
    let mut positions = None;
    let mut rate = None;
    for p in &obj.properties {
        match p.key {
            k if k == spa::sys::SPA_FORMAT_AUDIO_rate => rate = int_of(&p.value),
            k if k == spa::sys::SPA_FORMAT_AUDIO_channels => channels = int_of(&p.value),
            k if k == spa::sys::SPA_FORMAT_AUDIO_position => positions = ids_of(&p.value),
            _ => {}
        }
    }
    let n = channels.filter(|n| *n > 0 && *n <= 64)? as usize;
    let positions = positions.filter(|p| p.len() == n).unwrap_or_else(|| default_positions(n));
    // older PipeWire rejects a PortConfig format without a rate
    let rate = rate.filter(|r| *r > 0).map(|r| r as u32).unwrap_or(DEFAULT_RATE);
    Some(Layout { positions, rate })
}

/// Ports as the canvas sees them: jacks are stereo, so 3+ channels get stereo ports
/// and PipeWire's channel mixer downmixes. Mono and stereo stay as they are.
pub fn rack_layout(l: Layout) -> Layout {
    if l.positions.len() > 2 {
        Layout { positions: default_positions(2), rate: l.rate }
    } else {
        l
    }
}

/// Serialized PortConfig param: DSP mode, one port per channel of `layout`.
/// `output` is true for playback streams (their ports are outputs).
pub fn port_config_pod(layout: &Layout, output: bool) -> Option<Vec<u8>> {
    let mut info = AudioInfoRaw::new();
    info.set_format(AudioFormat::F32P);
    info.set_rate(layout.rate.max(1));
    info.set_channels(layout.positions.len() as u32);
    let mut pos = [0u32; 64];
    pos[..layout.positions.len()].copy_from_slice(&layout.positions);
    info.set_position(pos);
    let format = Object {
        type_: spa::sys::SPA_TYPE_OBJECT_Format,
        id: spa::sys::SPA_PARAM_Format,
        properties: info.into(),
    };
    let dir = if output { spa::sys::SPA_DIRECTION_OUTPUT } else { spa::sys::SPA_DIRECTION_INPUT };
    let obj = Object {
        type_: spa::sys::SPA_TYPE_OBJECT_ParamPortConfig,
        id: spa::sys::SPA_PARAM_PortConfig,
        properties: vec![
            Property::new(spa::sys::SPA_PARAM_PORT_CONFIG_direction, Value::Id(Id(dir))),
            Property::new(spa::sys::SPA_PARAM_PORT_CONFIG_mode, Value::Id(Id(spa::sys::SPA_PARAM_PORT_CONFIG_MODE_dsp))),
            Property::new(spa::sys::SPA_PARAM_PORT_CONFIG_monitor, Value::Bool(false)),
            Property::new(spa::sys::SPA_PARAM_PORT_CONFIG_format, Value::Object(format)),
        ],
    };
    let (cursor, _) =
        spa::pod::serialize::PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &Value::Object(obj)).ok()?;
    Some(cursor.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn surround_streams_get_stereo_ports_mono_and_stereo_kept() {
        assert_eq!(rack_layout(Layout { positions: default_positions(6), rate: 44100 }).positions, default_positions(2));
        assert_eq!(rack_layout(Layout { positions: default_positions(1), rate: 44100 }).positions, default_positions(1));
        assert_eq!(rack_layout(Layout { positions: default_positions(2), rate: 44100 }).positions, default_positions(2));
    }

    #[test]
    fn port_config_round_trips() {
        let l = Layout { positions: default_positions(2), rate: 44100 };
        let bytes = port_config_pod(&l, true).unwrap();
        let pod = Pod::from_bytes(&bytes).unwrap();
        let (_, v) = PodDeserializer::deserialize_any_from(pod.as_bytes()).unwrap();
        let Value::Object(o) = v else { panic!() };
        assert_eq!(o.id, spa::sys::SPA_PARAM_PortConfig);
        assert_eq!(o.properties.len(), 4);
        // the format must be complete: older PipeWire drops it otherwise
        let Value::Object(f) = &o.properties[3].value else { panic!() };
        let get = |k| f.properties.iter().find(|p| p.key == k).map(|p| p.value.clone());
        assert_eq!(get(spa::sys::SPA_FORMAT_mediaType), Some(Value::Id(Id(spa::sys::SPA_MEDIA_TYPE_audio))));
        assert_eq!(get(spa::sys::SPA_FORMAT_AUDIO_format), Some(Value::Id(Id(spa::sys::SPA_AUDIO_FORMAT_F32P))));
        assert_eq!(get(spa::sys::SPA_FORMAT_AUDIO_rate), Some(Value::Int(44100)));
        assert_eq!(get(spa::sys::SPA_FORMAT_AUDIO_channels), Some(Value::Int(2)));
    }

    #[test]
    fn layout_reads_channels_and_positions() {
        let mut info = AudioInfoRaw::new();
        info.set_format(AudioFormat::S16LE);
        info.set_channels(2);
        info.set_rate(44100);
        let mut pos = [0u32; 64];
        pos[0] = spa::sys::SPA_AUDIO_CHANNEL_FL;
        pos[1] = spa::sys::SPA_AUDIO_CHANNEL_FR;
        info.set_position(pos);
        let obj = Object { type_: spa::sys::SPA_TYPE_OBJECT_Format, id: spa::sys::SPA_PARAM_EnumFormat, properties: info.into() };
        let (c, _) =
            spa::pod::serialize::PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &Value::Object(obj)).unwrap();
        let bytes = c.into_inner();
        let l = layout_from_enum_format(Pod::from_bytes(&bytes).unwrap()).unwrap();
        assert_eq!(l.positions, default_positions(2));
        assert_eq!(l.rate, 44100);
    }
}
