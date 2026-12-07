use rtrb::{Consumer, Producer};

use super::protocol::SampleSpec;

// Ring buffer size between the PA server thread and the audio thread,
// about 1 second at 48 kHz stereo f32.
const STREAM_RING_SIZE: usize = 48000 * 2 * 4;

/// A playback stream from a PulseAudio client. The PA server thread pushes
/// decoded f32 samples into the ring buffer and the audio thread reads them.
pub struct PlaybackStream {
    pub index: u32,
    pub client_id: u32,
    pub sample_spec: SampleSpec,
    pub name: String,
    /// Written by the PA server thread.
    pub audio_tx: Producer<f32>,
}

/// The audio thread's side of a playback stream.
pub struct PlaybackStreamReader {
    pub index: u32,
    pub client_id: u32,
    pub sample_spec: SampleSpec,
    /// Read by the audio thread.
    pub audio_rx: Consumer<f32>,
}

/// A matched writer (PA server) and reader (audio thread) pair.
pub fn create_playback_stream(
    index: u32,
    client_id: u32,
    sample_spec: SampleSpec,
    name: String,
) -> (PlaybackStream, PlaybackStreamReader) {
    let (tx, rx) = rtrb::RingBuffer::new(STREAM_RING_SIZE);

    let writer = PlaybackStream {
        index,
        client_id,
        sample_spec,
        name,
        audio_tx: tx,
    };

    let reader = PlaybackStreamReader {
        index,
        client_id,
        sample_spec,
        audio_rx: rx,
    };

    (writer, reader)
}

/// Convert raw bytes in the stream's format to f32. Returns the sample count.
pub fn decode_audio_to_f32(data: &[u8], spec: &SampleSpec, output: &mut Vec<f32>) {
    output.clear();
    match spec.format as u8 {
        // Float32LE
        5 => {
            for chunk in data.chunks_exact(4) {
                output.push(f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
            }
        }
        // S16LE
        3 => {
            for chunk in data.chunks_exact(2) {
                let sample = i16::from_le_bytes([chunk[0], chunk[1]]);
                output.push(sample as f32 / 32768.0);
            }
        }
        // S32LE
        7 => {
            for chunk in data.chunks_exact(4) {
                let sample = i32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                output.push(sample as f32 / 2147483648.0);
            }
        }
        // U8
        0 => {
            for &byte in data {
                output.push((byte as f32 - 128.0) / 128.0);
            }
        }
        _ => {
            // unsupported format: output silence
            let sample_count = data.len() / 4; // rough estimate
            output.resize(sample_count, 0.0);
        }
    }
}
