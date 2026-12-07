use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;

use super::protocol::*;
use super::stream::{self, PlaybackStream, PlaybackStreamReader};

/// A connected PulseAudio client (Firefox, mpv, ...).
pub struct PulseClient {
    pub id: u32,
    pub name: String,
    pub socket: UnixStream,
    pub protocol_version: u32,
    pub playback_streams: HashMap<u32, PlaybackStream>,
    next_stream_index: u32,
}

/// Events from client handling, for the UI thread.
pub enum ClientEvent {
    StreamCreated {
        client_id: u32,
        stream_index: u32,
        name: String,
        reader: PlaybackStreamReader,
    },
    StreamRemoved {
        client_id: u32,
        stream_index: u32,
    },
    Disconnected {
        client_id: u32,
    },
}

impl PulseClient {
    pub fn new(id: u32, socket: UnixStream) -> Self {
        Self {
            id,
            name: format!("client-{id}"),
            socket,
            protocol_version: 0,
            playback_streams: HashMap::new(),
            next_stream_index: 0,
        }
    }

    /// Run the client loop and return events for the UI/engine. Blocks on the socket.
    pub fn handle_connection(&mut self) -> Vec<ClientEvent> {
        let mut events = Vec::new();
        let mut decode_buf = Vec::new();

        loop {
            let (length, channel, _offset_hi, _offset_lo, _flags) =
                match read_header(&mut self.socket) {
                    Ok(h) => h,
                    Err(_) => {
                        events.push(ClientEvent::Disconnected { client_id: self.id });
                        break;
                    }
                };

            // cap the length so garbled data can't OOM us
            if length > 4 * 1024 * 1024 {
                log::warn!("PA client {}: packet too large ({}), disconnecting", self.id, length);
                events.push(ClientEvent::Disconnected { client_id: self.id });
                break;
            }

            if channel == COMMAND_CHANNEL {
                // control packet: tagstruct payload
                let mut payload = vec![0u8; length as usize];
                if self.socket.read_exact(&mut payload).is_err() {
                    events.push(ClientEvent::Disconnected { client_id: self.id });
                    break;
                }

                if let Some(event) = self.handle_command(&payload) {
                    events.push(event);
                }
            } else {
                // data packet: audio for a playback stream
                let mut audio_data = vec![0u8; length as usize];
                if self.socket.read_exact(&mut audio_data).is_err() {
                    events.push(ClientEvent::Disconnected { client_id: self.id });
                    break;
                }

                if let Some(stream) = self.playback_streams.get_mut(&channel) {
                    stream::decode_audio_to_f32(&audio_data, &stream.sample_spec, &mut decode_buf);
                    for &sample in &decode_buf {
                        let _ = stream.audio_tx.push(sample);
                    }

                    self.send_request(channel, length);
                }
            }
        }

        events
    }

    fn handle_command(&mut self, payload: &[u8]) -> Option<ClientEvent> {
        let mut reader = TagStructReader::new(payload);
        let cmd_val = reader.get_u32()?;
        let tag = reader.get_u32()?;
        let cmd = Command::from_u32(cmd_val);

        log::debug!("PA client {}: command {:?} ({}), tag={}", self.id, cmd, cmd_val, tag);

        match cmd {
            Command::Auth => {
                let raw_version = reader.get_u32().unwrap_or(35);
                // mask off the SHM/memfd flags in the upper bits
                self.protocol_version = raw_version & 0x0000FFFF;
                log::info!(
                    "PA client {}: auth, protocol_version={} (raw=0x{:08X})",
                    self.id, self.protocol_version, raw_version
                );
                // reply with our version, no SHM support
                let version = self.protocol_version;
                self.send_reply(tag, |ts| {
                    ts.put_u32(version); // echo their version
                });
                None
            }

            Command::SetClientName => {
                // protocol >= 13 sends a proplist instead of a plain string
                if self.protocol_version >= 13 {
                    reader.skip_proplist();
                } else {
                    if let Some(name) = reader.get_string() {
                        self.name = name;
                    }
                }
                log::info!("PA client {}: SetClientName -> '{}'", self.id, self.name);
                let client_id = self.id;
                self.send_reply(tag, |ts| {
                    ts.put_u32(client_id); // client index
                });
                None
            }

            Command::GetServerInfo => {
                log::debug!("PA client {}: GetServerInfo", self.id);
                self.send_reply(tag, |ts| {
                    ts.put_string("apricott"); // package name
                    ts.put_string("0.1.0"); // package version
                    ts.put_string("apricott"); // user name
                    ts.put_string("localhost"); // hostname
                    let spec = SampleSpec {
                        format: SampleFormat::Float32Le,
                        channels: 2,
                        rate: 48000,
                    };
                    ts.put_sample_spec(&spec);
                    ts.put_string("apricott-sink"); // default sink
                    ts.put_string("apricott-source"); // default source
                    ts.put_u32(0); // cookie
                    ts.put_channel_map(2);
                });
                None
            }

            Command::GetSinkInfo | Command::LookupSink => {
                log::debug!("PA client {}: GetSinkInfo/LookupSink", self.id);
                self.send_sink_info(tag);
                None
            }

            Command::GetSinkInfoList => {
                log::debug!("PA client {}: GetSinkInfoList", self.id);
                self.send_sink_info(tag);
                None
            }

            Command::GetSourceInfoList | Command::GetSourceInfo | Command::LookupSource => {
                log::debug!("PA client {}: source info (empty reply)", self.id);
                self.send_reply(tag, |_ts| {});
                None
            }

            Command::GetClientInfoList | Command::GetSinkInputInfoList => {
                log::debug!("PA client {}: info list (empty reply)", self.id);
                self.send_reply(tag, |_ts| {});
                None
            }

            Command::Subscribe => {
                log::debug!("PA client {}: Subscribe", self.id);
                self.send_reply(tag, |_ts| {});
                None
            }

            Command::CreatePlaybackStream => {
                log::debug!("PA client {}: CreatePlaybackStream", self.id);
                self.handle_create_playback_stream(tag, &mut reader)
            }

            Command::DeletePlaybackStream => {
                let stream_index = reader.get_u32().unwrap_or(0);
                log::info!("PA client {}: DeletePlaybackStream idx={}", self.id, stream_index);
                self.playback_streams.remove(&stream_index);
                self.send_reply(tag, |_ts| {});
                Some(ClientEvent::StreamRemoved {
                    client_id: self.id,
                    stream_index,
                })
            }

            Command::SetSinkInputVolume | Command::SetSinkVolume | Command::SetSinkMute => {
                log::debug!("PA client {}: volume/mute (ignored)", self.id);
                self.send_reply(tag, |_ts| {});
                None
            }

            Command::CorkPlaybackStream | Command::FlushPlaybackStream
            | Command::TriggerPlaybackStream | Command::DrainPlaybackStream => {
                log::debug!("PA client {}: stream control {:?}", self.id, cmd);
                self.send_reply(tag, |_ts| {});
                None
            }

            Command::GetPlaybackLatency => {
                self.send_reply(tag, |ts| {
                    ts.put_usec(0); // sink usec
                    ts.put_usec(0); // source usec
                    ts.put_boolean(true); // playing
                    ts.put_u32(0); // write index timeval sec
                    ts.put_u32(0); // write index timeval usec
                    ts.put_u32(0); // read index timeval sec
                    ts.put_u32(0); // read index timeval usec
                });
                None
            }

            _ => {
                log::debug!("PA client {}: unhandled command {} tag={}", self.id, cmd_val, tag);
                self.send_reply(tag, |_ts| {});
                None
            }
        }
    }

    fn handle_create_playback_stream(
        &mut self,
        tag: u32,
        reader: &mut TagStructReader,
    ) -> Option<ClientEvent> {
        let stream_name = reader.get_string().unwrap_or_default();
        let sample_spec = reader.get_sample_spec().unwrap_or(SampleSpec {
            format: SampleFormat::Float32Le,
            channels: 2,
            rate: 48000,
        });

        let stream_index = self.next_stream_index;
        self.next_stream_index += 1;

        let (writer, stream_reader) =
            stream::create_playback_stream(stream_index, self.id, sample_spec, stream_name.clone());

        self.playback_streams.insert(stream_index, writer);

        log::info!(
            "PA client {} '{}': created playback stream {} '{}' ({:?} {}ch {}Hz)",
            self.id,
            self.name,
            stream_index,
            stream_name,
            sample_spec.format,
            sample_spec.channels,
            sample_spec.rate,
        );

        let buffer_length: u32 = 65536;
        let maxlength: u32 = 4 * 1024 * 1024;
        let tlength: u32 = buffer_length;
        let prebuf: u32 = 0;
        let minreq: u32 = buffer_length / 4;

        self.send_reply(tag, |ts| {
            ts.put_u32(stream_index); // stream channel (for data packets)
            ts.put_u32(stream_index); // stream index (sink input index)
            ts.put_u32(buffer_length); // missing (bytes the client should send)
            // Protocol >= 9: buffer attributes
            ts.put_u32(maxlength);
            ts.put_u32(tlength);
            ts.put_u32(prebuf);
            ts.put_u32(minreq);
            // Protocol >= 12: sample spec + channel map + sink index + sink name
            ts.put_sample_spec(&sample_spec);
            ts.put_channel_map(sample_spec.channels);
            ts.put_u32(0); // sink index
            ts.put_string("apricott-sink"); // sink name
            ts.put_boolean(false); // sink suspended
            // Protocol >= 13: usec
            ts.put_usec(0); // configured sink latency
            // Protocol >= 21: format info
        });

        Some(ClientEvent::StreamCreated {
            client_id: self.id,
            stream_index,
            name: stream_name,
            reader: stream_reader,
        })
    }

    fn send_sink_info(&mut self, tag: u32) {
        let spec = SampleSpec {
            format: SampleFormat::Float32Le,
            channels: 2,
            rate: 48000,
        };
        self.send_reply(tag, |ts| {
            ts.put_u32(0); // sink index
            ts.put_string("apricott-sink"); // sink name
            ts.put_string("Apricott Audio Sink"); // description
            ts.put_sample_spec(&spec);
            ts.put_channel_map(2);
            ts.put_u32(0); // owner module index
            ts.put_cvolume(2, 0x10000); // volume (100%)
            ts.put_boolean(false); // muted
            ts.put_u32(0); // monitor source index
            ts.put_string("apricott-sink.monitor"); // monitor source name
            ts.put_usec(0); // latency
            ts.put_string("apricott"); // driver
            ts.put_u32(0); // flags
            ts.put_proplist_empty();
            ts.put_usec(0); // configured latency
        });
    }

    fn send_reply(&mut self, tag: u32, build: impl FnOnce(&mut TagStructWriter)) {
        let mut ts = TagStructWriter::new();
        ts.put_u32(Command::Reply as u32);
        ts.put_u32(tag);
        build(&mut ts);
        let payload = ts.finish();

        let mut packet = Vec::new();
        let _ = write_header(
            &mut packet,
            payload.len() as u32,
            COMMAND_CHANNEL,
            0,
            0,
            0,
        );
        packet.extend_from_slice(&payload);
        let _ = self.socket.write_all(&packet);
    }

    fn send_request(&mut self, stream_index: u32, length: u32) {
        let mut ts = TagStructWriter::new();
        ts.put_u32(Command::Request as u32); // PA_COMMAND_REQUEST = 61
        ts.put_u32(0xFFFFFFFF); // tag
        ts.put_u32(stream_index);
        ts.put_u32(length);
        let payload = ts.finish();

        let mut packet = Vec::new();
        let _ = write_header(
            &mut packet,
            payload.len() as u32,
            COMMAND_CHANNEL,
            0,
            0,
            0,
        );
        packet.extend_from_slice(&payload);
        let _ = self.socket.write_all(&packet);
    }
}
