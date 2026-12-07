//! PulseAudio native protocol: "tagstruct" values (a type tag byte, then the
//! value in network byte order) and the 20-byte packet header.

use std::io::{self, Read, Write};

/// Size of the packet header.
pub const HEADER_SIZE: usize = 20;

/// Channel value for control packets.
pub const COMMAND_CHANNEL: u32 = 0xFFFFFFFF;

/// Descriptor frame size, sent before the header in the handshake.
pub const DESCRIPTOR_SIZE: usize = 16;

/// Native protocol commands (values from pulsecore/native-common.h).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum Command {
    Error = 0,
    Reply = 2,
    CreatePlaybackStream = 3,
    DeletePlaybackStream = 4,
    Auth = 8,
    SetClientName = 9,
    LookupSink = 10,
    LookupSource = 11,
    DrainPlaybackStream = 12,
    GetPlaybackLatency = 14,
    GetServerInfo = 20,
    GetSinkInfo = 21,
    GetSinkInfoList = 22,
    GetSourceInfo = 23,
    GetSourceInfoList = 24,
    GetClientInfoList = 28,
    GetSinkInputInfoList = 30,
    Subscribe = 35,
    SetSinkVolume = 36,
    SetSinkInputVolume = 37,
    SetSinkMute = 39,
    CorkPlaybackStream = 41,
    FlushPlaybackStream = 42,
    TriggerPlaybackStream = 43,
    Request = 61,
    Underflow = 63,
    SubscribeEvent = 66,
    Unknown = 0xFFFF_FFFF,
}

impl Command {
    pub fn from_u32(val: u32) -> Self {
        match val {
            0 => Command::Error,
            2 => Command::Reply,
            3 => Command::CreatePlaybackStream,
            4 => Command::DeletePlaybackStream,
            8 => Command::Auth,
            9 => Command::SetClientName,
            10 => Command::LookupSink,
            11 => Command::LookupSource,
            12 => Command::DrainPlaybackStream,
            14 => Command::GetPlaybackLatency,
            20 => Command::GetServerInfo,
            21 => Command::GetSinkInfo,
            22 => Command::GetSinkInfoList,
            23 => Command::GetSourceInfo,
            24 => Command::GetSourceInfoList,
            28 => Command::GetClientInfoList,
            30 => Command::GetSinkInputInfoList,
            35 => Command::Subscribe,
            36 => Command::SetSinkVolume,
            37 => Command::SetSinkInputVolume,
            39 => Command::SetSinkMute,
            41 => Command::CorkPlaybackStream,
            42 => Command::FlushPlaybackStream,
            43 => Command::TriggerPlaybackStream,
            61 => Command::Request,
            63 => Command::Underflow,
            66 => Command::SubscribeEvent,
            _ => Command::Unknown,
        }
    }
}

// tagstruct type tags
const TAG_STRING: u8 = b't';
const TAG_U32: u8 = b'L';
const TAG_S64: u8 = b'R';
const TAG_ARBITRARY: u8 = b'x';
const TAG_BOOLEAN_TRUE: u8 = b'1';
const TAG_BOOLEAN_FALSE: u8 = b'0';
const TAG_SAMPLE_SPEC: u8 = b'a';
const TAG_CHANNEL_MAP: u8 = b'm';
const TAG_CVOLUME: u8 = b'v';
const TAG_USEC: u8 = b'U';
const TAG_STRING_NULL: u8 = b'N';
const TAG_PROPLIST: u8 = b'P';

/// PulseAudio sample formats.
#[derive(Debug, Clone, Copy)]
#[repr(u8)]
pub enum SampleFormat {
    U8 = 0,
    S16Le = 3,
    S16Be = 4,
    Float32Le = 5,
    Float32Be = 6,
    S32Le = 7,
    S32Be = 8,
    S24Le = 9,
    S24Be = 10,
}

impl SampleFormat {
    pub fn from_u8(val: u8) -> Option<Self> {
        match val {
            0 => Some(SampleFormat::U8),
            3 => Some(SampleFormat::S16Le),
            4 => Some(SampleFormat::S16Be),
            5 => Some(SampleFormat::Float32Le),
            6 => Some(SampleFormat::Float32Be),
            7 => Some(SampleFormat::S32Le),
            8 => Some(SampleFormat::S32Be),
            9 => Some(SampleFormat::S24Le),
            10 => Some(SampleFormat::S24Be),
            _ => None,
        }
    }

    /// Bytes per sample.
    pub fn frame_size(self, channels: u8) -> usize {
        let sample_size = match self {
            SampleFormat::U8 => 1,
            SampleFormat::S16Le | SampleFormat::S16Be => 2,
            SampleFormat::S24Le | SampleFormat::S24Be => 3,
            SampleFormat::Float32Le | SampleFormat::Float32Be
            | SampleFormat::S32Le | SampleFormat::S32Be => 4,
        };
        sample_size * channels as usize
    }
}

/// Sample spec.
#[derive(Debug, Clone, Copy)]
pub struct SampleSpec {
    pub format: SampleFormat,
    pub channels: u8,
    pub rate: u32,
}

/// Builds tagstruct data.
pub struct TagStructWriter {
    data: Vec<u8>,
}

impl TagStructWriter {
    pub fn new() -> Self {
        Self { data: Vec::with_capacity(256) }
    }

    pub fn put_u32(&mut self, cmd: u32) {
        self.data.push(TAG_U32);
        self.data.extend_from_slice(&cmd.to_be_bytes());
    }

    pub fn put_s64(&mut self, val: i64) {
        self.data.push(TAG_S64);
        self.data.extend_from_slice(&val.to_be_bytes());
    }

    pub fn put_string(&mut self, s: &str) {
        self.data.push(TAG_STRING);
        self.data.extend_from_slice(s.as_bytes());
        self.data.push(0); // null terminator
    }

    pub fn put_string_null(&mut self) {
        self.data.push(TAG_STRING_NULL);
    }

    pub fn put_boolean(&mut self, val: bool) {
        self.data.push(if val { TAG_BOOLEAN_TRUE } else { TAG_BOOLEAN_FALSE });
    }

    pub fn put_arbitrary(&mut self, data: &[u8]) {
        self.data.push(TAG_ARBITRARY);
        self.data.extend_from_slice(&(data.len() as u32).to_be_bytes());
        self.data.extend_from_slice(data);
    }

    pub fn put_sample_spec(&mut self, spec: &SampleSpec) {
        self.data.push(TAG_SAMPLE_SPEC);
        self.data.push(spec.format as u8);
        self.data.push(spec.channels);
        self.data.extend_from_slice(&spec.rate.to_be_bytes());
    }

    pub fn put_channel_map(&mut self, channels: u8) {
        self.data.push(TAG_CHANNEL_MAP);
        self.data.push(channels);
        // channel positions: FRONT_LEFT = 1, FRONT_RIGHT = 2, ...
        for i in 0..channels {
            self.data.push(i + 1);
        }
    }

    pub fn put_cvolume(&mut self, channels: u8, volume: u32) {
        self.data.push(TAG_CVOLUME);
        self.data.push(channels);
        for _ in 0..channels {
            self.data.extend_from_slice(&volume.to_be_bytes());
        }
    }

    pub fn put_usec(&mut self, usec: u64) {
        self.data.push(TAG_USEC);
        self.data.extend_from_slice(&usec.to_be_bytes());
    }

    pub fn put_proplist_empty(&mut self) {
        self.data.push(TAG_PROPLIST);
        self.data.push(TAG_STRING_NULL); // end of proplist
    }

    pub fn finish(self) -> Vec<u8> {
        self.data
    }
}

/// Reads tagstruct data.
pub struct TagStructReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> TagStructReader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    pub fn get_u32(&mut self) -> Option<u32> {
        if self.remaining() < 5 {
            return None;
        }
        if self.data[self.pos] != TAG_U32 {
            return None;
        }
        self.pos += 1;
        let val = u32::from_be_bytes([
            self.data[self.pos],
            self.data[self.pos + 1],
            self.data[self.pos + 2],
            self.data[self.pos + 3],
        ]);
        self.pos += 4;
        Some(val)
    }

    pub fn get_string(&mut self) -> Option<String> {
        if self.remaining() < 2 {
            return None;
        }
        match self.data[self.pos] {
            TAG_STRING => {
                self.pos += 1;
                let start = self.pos;
                while self.pos < self.data.len() && self.data[self.pos] != 0 {
                    self.pos += 1;
                }
                let s = std::str::from_utf8(&self.data[start..self.pos])
                    .unwrap_or("?")
                    .to_string();
                self.pos += 1; // skip null terminator
                Some(s)
            }
            TAG_STRING_NULL => {
                self.pos += 1;
                Some(String::new())
            }
            _ => None,
        }
    }

    pub fn get_boolean(&mut self) -> Option<bool> {
        if self.remaining() < 1 {
            return None;
        }
        match self.data[self.pos] {
            TAG_BOOLEAN_TRUE => {
                self.pos += 1;
                Some(true)
            }
            TAG_BOOLEAN_FALSE => {
                self.pos += 1;
                Some(false)
            }
            _ => None,
        }
    }

    pub fn get_arbitrary(&mut self) -> Option<Vec<u8>> {
        if self.remaining() < 5 {
            return None;
        }
        if self.data[self.pos] != TAG_ARBITRARY {
            return None;
        }
        self.pos += 1;
        let len = u32::from_be_bytes([
            self.data[self.pos],
            self.data[self.pos + 1],
            self.data[self.pos + 2],
            self.data[self.pos + 3],
        ]) as usize;
        self.pos += 4;
        if self.remaining() < len {
            return None;
        }
        let val = self.data[self.pos..self.pos + len].to_vec();
        self.pos += len;
        Some(val)
    }

    pub fn get_sample_spec(&mut self) -> Option<SampleSpec> {
        if self.remaining() < 7 {
            return None;
        }
        if self.data[self.pos] != TAG_SAMPLE_SPEC {
            return None;
        }
        self.pos += 1;
        let format = SampleFormat::from_u8(self.data[self.pos])?;
        self.pos += 1;
        let channels = self.data[self.pos];
        self.pos += 1;
        let rate = u32::from_be_bytes([
            self.data[self.pos],
            self.data[self.pos + 1],
            self.data[self.pos + 2],
            self.data[self.pos + 3],
        ]);
        self.pos += 4;
        Some(SampleSpec {
            format,
            channels,
            rate,
        })
    }

    /// Skip past a channel map tag.
    pub fn skip_channel_map(&mut self) -> bool {
        if self.remaining() < 2 || self.data[self.pos] != TAG_CHANNEL_MAP {
            return false;
        }
        self.pos += 1;
        let channels = self.data[self.pos] as usize;
        self.pos += 1;
        if self.remaining() < channels {
            return false;
        }
        self.pos += channels;
        true
    }

    /// Skip past a cvolume tag.
    pub fn skip_cvolume(&mut self) -> bool {
        if self.remaining() < 2 || self.data[self.pos] != TAG_CVOLUME {
            return false;
        }
        self.pos += 1;
        let channels = self.data[self.pos] as usize;
        self.pos += 1;
        if self.remaining() < channels * 4 {
            return false;
        }
        self.pos += channels * 4;
        true
    }

    /// Skip past a proplist tag.
    pub fn skip_proplist(&mut self) -> bool {
        if self.remaining() < 1 || self.data[self.pos] != TAG_PROPLIST {
            return false;
        }
        self.pos += 1;
        // a proplist is (key string, TAG_U32 length, TAG_ARBITRARY data) entries
        // ending in TAG_STRING_NULL
        loop {
            if self.remaining() < 1 {
                return false;
            }
            if self.data[self.pos] == TAG_STRING_NULL {
                self.pos += 1;
                return true;
            }
            if self.get_string().is_none() {
                return false;
            }
            if self.get_u32().is_none() {
                return false;
            }
            if self.get_arbitrary().is_none() {
                return false;
            }
        }
    }

    /// Skip one tag of any type, best effort.
    pub fn skip_one(&mut self) -> bool {
        if self.remaining() < 1 {
            return false;
        }
        match self.data[self.pos] {
            TAG_U32 => {
                self.pos += 5;
                true
            }
            TAG_S64 | TAG_USEC => {
                self.pos += 9;
                true
            }
            TAG_STRING => {
                self.get_string();
                true
            }
            TAG_STRING_NULL => {
                self.pos += 1;
                true
            }
            TAG_BOOLEAN_TRUE | TAG_BOOLEAN_FALSE => {
                self.pos += 1;
                true
            }
            TAG_SAMPLE_SPEC => {
                self.pos += 7;
                true
            }
            TAG_CHANNEL_MAP => self.skip_channel_map(),
            TAG_CVOLUME => self.skip_cvolume(),
            TAG_ARBITRARY => {
                self.get_arbitrary();
                true
            }
            TAG_PROPLIST => self.skip_proplist(),
            _ => {
                // unknown tag: can't tell its size, skip a byte
                self.pos += 1;
                false
            }
        }
    }
}

/// Read a packet header from a stream.
pub fn read_header(reader: &mut impl Read) -> io::Result<(u32, u32, u32, u32, u32)> {
    let mut buf = [0u8; HEADER_SIZE];
    reader.read_exact(&mut buf)?;
    let length = u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]);
    let channel = u32::from_be_bytes([buf[4], buf[5], buf[6], buf[7]]);
    let offset_hi = u32::from_be_bytes([buf[8], buf[9], buf[10], buf[11]]);
    let offset_lo = u32::from_be_bytes([buf[12], buf[13], buf[14], buf[15]]);
    let flags = u32::from_be_bytes([buf[16], buf[17], buf[18], buf[19]]);
    Ok((length, channel, offset_hi, offset_lo, flags))
}

/// Write a packet header to a stream.
pub fn write_header(
    writer: &mut impl Write,
    length: u32,
    channel: u32,
    offset_hi: u32,
    offset_lo: u32,
    flags: u32,
) -> io::Result<()> {
    writer.write_all(&length.to_be_bytes())?;
    writer.write_all(&channel.to_be_bytes())?;
    writer.write_all(&offset_hi.to_be_bytes())?;
    writer.write_all(&offset_lo.to_be_bytes())?;
    writer.write_all(&flags.to_be_bytes())?;
    Ok(())
}
