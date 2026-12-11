use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;

use apricott_common::ipc::{ClientMessage, ServerMessage};
use apricott_common::wire::{self, FrameReader};

/// Connection to the apricott-service daemon.
pub struct IpcClient {
    stream: UnixStream,
    reader: FrameReader,
    closed: bool,
    out: VecDeque<u8>,
}

impl IpcClient {
    /// Connect to the running service.
    pub fn connect() -> Result<Self, String> {
        let runtime_dir =
            std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into());
        let socket_path = format!("{runtime_dir}/apricott/control.sock");

        let stream = UnixStream::connect(&socket_path)
            .map_err(|e| format!("Failed to connect to {socket_path}: {e}"))?;
        stream
            .set_nonblocking(true)
            .map_err(|e| format!("Failed to set non-blocking: {e}"))?;

        log::info!("Connected to service at {socket_path}");

        Ok(Self {
            stream,
            reader: FrameReader::new(),
            closed: false,
            out: VecDeque::new(),
        })
    }

    /// Queue a command and send what the socket can take.
    pub fn send(&mut self, msg: ClientMessage) -> Result<(), String> {
        if self.closed {
            return Err("Service connection is closed".into());
        }
        let frame = wire::encode_message(&msg)?;
        if self.out.len() + frame.len() > 64 << 20 {
            self.closed = true;
            self.out.clear();
            return Err("Service is not reading edits; reconnecting".into());
        }
        self.out.extend(frame);
        self.flush().map_err(|e| format!("Send failed: {e}"))
    }

    fn flush(&mut self) -> io::Result<()> {
        while !self.out.is_empty() {
            match self.stream.write(self.out.as_slices().0) {
                Ok(0) => {
                    self.closed = true;
                    self.out.clear();
                    return Err(io::ErrorKind::WriteZero.into());
                }
                Ok(n) => { self.out.drain(..n); }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(()),
                Err(e) => {
                    self.closed = true;
                    self.out.clear();
                    return Err(e);
                }
            }
        }
        Ok(())
    }

    /// True when the connection needs to be reopened.
    pub fn is_closed(&self) -> bool {
        self.closed
    }

    /// Non-blocking: returns every complete message waiting.
    pub fn poll(&mut self) -> Vec<ServerMessage> {
        let mut messages = Vec::new();
        if self.closed {
            return messages;
        }
        if let Err(e) = self.flush() {
            log::warn!("IPC write error: {e}");
            return messages;
        }

        let mut tmp = [0u8; 65536];
        loop {
            match self.stream.read(&mut tmp) {
                Ok(0) => {
                    log::info!("the service closed the connection");
                    self.closed = true;
                    break;
                }
                Ok(n) => self.reader.feed(&tmp[..n]),
                Err(ref e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(ref e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    log::warn!("IPC read error: {e}");
                    self.closed = true;
                    break;
                }
            }
        }

        loop {
            match self.reader.try_decode::<ServerMessage>() {
                Ok(Some(msg)) => messages.push(msg),
                Ok(None) => break,
                Err(e) => {
                    log::error!("IPC decode error: {e}");
                    if self.reader.broken() {
                        self.closed = true;
                        break;
                    }
                }
            }
        }

        messages
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_writes_preserve_large_edits_and_command_order() {
        let (stream, mut service) = UnixStream::pair().unwrap();
        stream.set_nonblocking(true).unwrap();
        service.set_nonblocking(true).unwrap();
        let mut client = IpcClient { stream, reader: FrameReader::new(), closed: false, out: VecDeque::new() };
        let json = "x".repeat(4 << 20);
        client.send(ClientMessage::SetDecor { json: json.clone() }).unwrap();
        client.send(ClientMessage::Undo).unwrap();
        client.send(ClientMessage::Redo).unwrap();
        assert!(!client.out.is_empty());
        let mut reader = FrameReader::new();
        let mut messages = Vec::new();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while messages.len() < 3 && std::time::Instant::now() < until {
            client.poll();
            let mut buf = [0; 65536];
            match service.read(&mut buf) {
                Ok(n) => reader.feed(&buf[..n]),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => continue,
                Err(e) => panic!("{e}"),
            }
            while let Some(msg) = reader.try_decode::<ClientMessage>().unwrap() {
                messages.push(msg);
            }
        }
        assert_eq!(messages.len(), 3);
        assert!(matches!(&messages[0], ClientMessage::SetDecor { json: got } if *got == json));
        assert!(matches!(messages[1], ClientMessage::Undo));
        assert!(matches!(messages[2], ClientMessage::Redo));
        assert!(!client.is_closed());
        assert!(client.out.is_empty());
    }
}
