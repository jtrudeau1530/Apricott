use std::os::unix::net::UnixListener;
use std::sync::mpsc;
use std::thread::{self, JoinHandle};

use super::client::{ClientEvent, PulseClient};

/// Events from the PulseAudio server to the UI thread.
pub enum PulseEvent {
    ClientConnected {
        id: u32,
        name: String,
    },
    ClientDisconnected {
        id: u32,
    },
    PlaybackStreamCreated {
        client_id: u32,
        stream_index: u32,
        name: String,
        reader: super::stream::PlaybackStreamReader,
    },
    PlaybackStreamRemoved {
        client_id: u32,
        stream_index: u32,
    },
}

/// The PulseAudio protocol server on a Unix socket.
pub struct PulseServer {
    _thread: JoinHandle<()>,
    pub event_rx: mpsc::Receiver<PulseEvent>,
    socket_path: String,
}

impl PulseServer {
    /// Start the server on `path`, usually `$XDG_RUNTIME_DIR/pulse/native`.
    pub fn start(socket_path: &str) -> Result<Self, String> {
        if let Some(parent) = std::path::Path::new(socket_path).parent() {
            std::fs::create_dir_all(parent).ok();
        }

        let _ = std::fs::remove_file(socket_path);

        let listener = UnixListener::bind(socket_path)
            .map_err(|e| format!("Failed to bind PA socket at {socket_path}: {e}"))?;

        let (event_tx, event_rx) = mpsc::channel();
        let path = socket_path.to_string();

        let thread = thread::Builder::new()
            .name("apricott-pulse".into())
            .spawn(move || {
                pulse_server_main(listener, event_tx);
            })
            .map_err(|e| format!("Failed to spawn pulse thread: {e}"))?;

        log::info!("PulseAudio server listening on {socket_path}");

        Ok(Self {
            _thread: thread,
            event_rx,
            socket_path: path,
        })
    }

    /// Poll the server for events without blocking.
    pub fn poll_events(&self) -> impl Iterator<Item = PulseEvent> + '_ {
        std::iter::from_fn(move || self.event_rx.try_recv().ok())
    }

    pub fn socket_path(&self) -> &str {
        &self.socket_path
    }
}

impl Drop for PulseServer {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.socket_path);
    }
}

// Server loop: accept connections, one handler thread each.
fn pulse_server_main(listener: UnixListener, event_tx: mpsc::Sender<PulseEvent>) {
    let mut next_client_id: u32 = 0;

    for stream in listener.incoming() {
        match stream {
            Ok(socket) => {
                let client_id = next_client_id;
                next_client_id += 1;

                log::info!("PA client connected: id={client_id}");
                let tx = event_tx.clone();
                let _ = tx.send(PulseEvent::ClientConnected {
                    id: client_id,
                    name: format!("client-{client_id}"),
                });

                thread::Builder::new()
                    .name(format!("apricott-pa-client-{client_id}"))
                    .spawn(move || {
                        let mut client = PulseClient::new(client_id, socket);
                        let events = client.handle_connection();

                        for event in events {
                            match event {
                                ClientEvent::StreamCreated {
                                    client_id,
                                    stream_index,
                                    name,
                                    reader,
                                } => {
                                    let _ = tx.send(PulseEvent::PlaybackStreamCreated {
                                        client_id,
                                        stream_index,
                                        name,
                                        reader,
                                    });
                                }
                                ClientEvent::StreamRemoved {
                                    client_id,
                                    stream_index,
                                } => {
                                    let _ = tx.send(PulseEvent::PlaybackStreamRemoved {
                                        client_id,
                                        stream_index,
                                    });
                                }
                                ClientEvent::Disconnected { client_id } => {
                                    let _ = tx.send(PulseEvent::ClientDisconnected {
                                        id: client_id,
                                    });
                                }
                            }
                        }
                    })
                    .ok();
            }
            Err(e) => {
                log::warn!("PA accept error: {e}");
            }
        }
    }
}
