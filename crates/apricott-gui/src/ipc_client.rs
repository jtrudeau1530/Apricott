use std::io::{self, Read};
use std::os::unix::net::UnixStream;

use apricott_common::ipc::{ClientMessage, ServerMessage};
use apricott_common::wire::{self, FrameReader};

/// Connection to the apricott-service daemon.
pub struct IpcClient {
    stream: UnixStream,
    reader: FrameReader,
    closed: bool,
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
        })
    }

    /// Send a command to the service.
    pub fn send(&mut self, msg: ClientMessage) -> Result<(), String> {
        wire::write_message(&mut self.stream, &msg).map_err(|e| {
            if e.kind() != io::ErrorKind::WouldBlock {
                self.closed = true;
            }
            format!("Send failed: {e}")
        })
    }

    /// True once the service has gone away.
    pub fn is_closed(&self) -> bool {
        self.closed
    }

    /// Non-blocking: returns every complete message waiting.
    pub fn poll(&mut self) -> Vec<ServerMessage> {
        let mut messages = Vec::new();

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
