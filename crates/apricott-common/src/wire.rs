use std::io::{self, Read, Write};

use serde::{de::DeserializeOwned, Serialize};

/// Largest frame either side sends or accepts.
pub const MAX_FRAME: usize = 16 * 1024 * 1024;

/// Encode a message as a length-prefixed JSON frame.
/// Format: 4-byte big-endian length + JSON payload.
pub fn encode_message<T: Serialize>(msg: &T) -> Result<Vec<u8>, String> {
    let json = serde_json::to_vec(msg).map_err(|e| format!("Serialize error: {e}"))?;
    if json.len() > MAX_FRAME {
        return Err(format!("message too large ({} bytes, max {MAX_FRAME})", json.len()));
    }
    let len = json.len() as u32;
    let mut frame = Vec::with_capacity(4 + json.len());
    frame.extend_from_slice(&len.to_be_bytes());
    frame.extend_from_slice(&json);
    Ok(frame)
}

/// Decode a JSON message from bytes.
pub fn decode_message<T: DeserializeOwned>(data: &[u8]) -> Result<T, String> {
    serde_json::from_slice(data).map_err(|e| format!("Deserialize error: {e}"))
}

/// Buffers stream bytes and yields complete length-prefixed JSON messages.
pub struct FrameReader {
    buf: Vec<u8>,
    start: usize,
    broken: bool,
}

impl Default for FrameReader {
    fn default() -> Self {
        Self::new()
    }
}

impl FrameReader {
    pub fn new() -> Self {
        Self {
            buf: Vec::with_capacity(4096),
            start: 0,
            broken: false,
        }
    }

    /// Impossible frame length: framing is lost, drop the connection.
    pub fn broken(&self) -> bool {
        self.broken
    }

    /// Feed raw bytes into the buffer (from a socket read).
    pub fn feed(&mut self, data: &[u8]) {
        if self.start > 0 && self.buf.len() + data.len() > self.buf.capacity() {
            self.buf.drain(..self.start);
            self.start = 0;
        }
        self.buf.extend_from_slice(data);
    }

    /// Next complete message, or None if not enough data yet.
    /// A frame that doesn't parse is skipped.
    pub fn try_decode<T: DeserializeOwned>(&mut self) -> Result<Option<T>, String> {
        let buf = &self.buf[self.start..];
        if self.broken || buf.len() < 4 {
            return Ok(None);
        }

        let len = u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
        if len > MAX_FRAME {
            self.buf.clear();
            self.start = 0;
            self.broken = true;
            return Err(format!("frame too large ({len} bytes, max {MAX_FRAME})"));
        }

        if buf.len() < 4 + len {
            return Ok(None);
        }

        let parsed = serde_json::from_slice(&buf[4..4 + len]);
        // the frame is consumed either way, so one bad frame can't jam the stream
        self.start += 4 + len;
        if self.start == self.buf.len() {
            self.buf.clear();
            self.start = 0;
        }
        parsed.map(Some).map_err(|e| format!("skipped a bad frame: {e}"))
    }
}

/// Write a framed message to a writer.
pub fn write_message<T: Serialize>(writer: &mut impl Write, msg: &T) -> io::Result<()> {
    let frame = encode_message(msg).map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
    writer.write_all(&frame)?;
    writer.flush()?;
    Ok(())
}

/// Read a framed message if one is ready; Ok(None) = not enough data yet.
/// InvalidData = bad frame skipped, keep reading; ConnectionAborted = framing lost.
pub fn read_message<T: DeserializeOwned>(
    reader: &mut impl Read,
    frame_reader: &mut FrameReader,
) -> io::Result<Option<T>> {
    // hand out already buffered frames first, or back-to-back messages get stuck
    let decode = |fr: &mut FrameReader| {
        fr.try_decode().map_err(|e| {
            let kind = if fr.broken() { io::ErrorKind::ConnectionAborted } else { io::ErrorKind::InvalidData };
            io::Error::new(kind, e)
        })
    };
    if let Some(msg) = decode(frame_reader)? {
        return Ok(Some(msg));
    }
    let mut tmp = [0u8; 65536];
    loop {
        match reader.read(&mut tmp) {
            Ok(0) => return Err(io::Error::new(io::ErrorKind::ConnectionReset, "EOF")),
            Ok(n) => {
                frame_reader.feed(&tmp[..n]);
                if let Some(msg) = decode(frame_reader)? {
                    return Ok(Some(msg));
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(None),
            Err(e) => return Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn back_to_back_frames_are_all_delivered() {
        let mut bytes = encode_message(&"one").unwrap();
        bytes.extend(encode_message(&"two").unwrap());
        let mut src = std::io::Cursor::new(bytes);
        let mut fr = FrameReader::new();
        let a: Option<String> = read_message(&mut src, &mut fr).unwrap();
        let b: Option<String> = read_message(&mut src, &mut fr).unwrap();
        assert_eq!((a.as_deref(), b.as_deref()), (Some("one"), Some("two")));
    }

    #[test]
    fn available_large_frame_is_read_in_one_pass() {
        let text = "x".repeat(100_000);
        let mut bytes = io::Cursor::new(encode_message(&text).unwrap());
        let mut reader = FrameReader::new();
        assert_eq!(read_message::<String>(&mut bytes, &mut reader).unwrap(), Some(text));
    }

    #[test]
    fn fragmented_frames_survive_buffer_compaction() {
        let mut reader = FrameReader::new();
        let frames: Vec<_> = (0..500).flat_map(|i| encode_message(&i).unwrap()).collect();
        let mut got = Vec::new();
        for chunk in frames.chunks(13) {
            reader.feed(chunk);
            while let Some(n) = reader.try_decode::<usize>().unwrap() {
                got.push(n);
            }
        }
        assert_eq!(got, (0..500).collect::<Vec<_>>());
        assert!(!reader.broken());
    }

    #[test]
    fn bad_frame_is_skipped() {
        let mut fr = FrameReader::new();
        fr.feed(&encode_message(&"one").unwrap());
        fr.feed(&[0, 0, 0, 3, b'{', b'x', b'}']);
        fr.feed(&encode_message(&"two").unwrap());
        assert_eq!(fr.try_decode::<String>().unwrap().as_deref(), Some("one"));
        assert!(fr.try_decode::<String>().is_err());
        assert!(!fr.broken());
        assert_eq!(fr.try_decode::<String>().unwrap().as_deref(), Some("two"));
    }

    #[test]
    fn oversized_frame_breaks_the_stream() {
        let mut fr = FrameReader::new();
        fr.feed(&((MAX_FRAME as u32) + 1).to_be_bytes());
        assert!(fr.try_decode::<String>().is_err());
        assert!(fr.broken());
        let mut fr = FrameReader::new();
        let mut src = std::io::Cursor::new(((MAX_FRAME as u32) + 1).to_be_bytes().to_vec());
        let e = read_message::<String>(&mut src, &mut fr).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::ConnectionAborted);
    }
}
