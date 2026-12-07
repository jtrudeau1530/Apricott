use apricott_common::id::ModuleId;
use crate::pulse::stream::PlaybackStreamReader;
use super::graph::GraphSnapshot;

/// Commands from the UI thread to the audio thread.
pub enum EngineCommand {
    /// Replace the whole audio graph.
    RebuildGraph(Box<GraphSnapshot>),
    /// Set one parameter on a module, e.g. a knob.
    SetParameter {
        module_id: ModuleId,
        param_index: u32,
        value: f32,
    },
    /// Register a PulseAudio playback stream; stream_id matches it to AppSource nodes.
    AddStreamReader {
        stream_id: u32,
        reader: PlaybackStreamReader,
    },
    /// Remove a PulseAudio playback stream.
    RemoveStreamReader {
        stream_id: u32,
    },
    /// Stop the audio thread.
    Shutdown,
}

/// Status from the audio thread back to the UI thread.
pub enum EngineStatus {
    /// Audio thread is running, with the real device config.
    Running {
        sample_rate: u32,
        block_size: u32,
    },
    /// Peak levels per module for the meters.
    Levels {
        module_id: ModuleId,
        peaks: [f32; 2],
    },
    /// Buffer underrun or overrun.
    Xrun,
    /// Error on the audio thread.
    Error(String),
}
