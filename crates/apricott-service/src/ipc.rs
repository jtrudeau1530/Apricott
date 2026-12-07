use std::io;
use std::os::unix::net::{UnixListener, UnixStream};

use apricott_common::id::{CableId, JackId, ModuleId};
use apricott_common::ipc::{ClientMessage, ServerMessage};
use apricott_common::wire::{self, FrameReader};

use crate::service_state::ServiceState;

struct IpcClient {
    stream: UnixStream,
    reader: FrameReader,
}

// ---- single instance ----

/// The service's runtime dir ($XDG_RUNTIME_DIR/apricott).
pub fn runtime_dir() -> std::path::PathBuf {
    let base = std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty()).unwrap_or_else(|| "/tmp".into());
    std::path::Path::new(&base).join("apricott")
}

pub enum LockError {
    Running,
    Other(String),
}

/// Exclusive lock held while the service runs; the kernel drops it on exit.
pub struct InstanceLock {
    _file: std::fs::File,
}

impl InstanceLock {
    /// Take the lock next to the IPC socket, or report the instance holding it.
    pub fn acquire() -> Result<Self, LockError> {
        use std::os::fd::AsRawFd;
        let dir = runtime_dir();
        std::fs::create_dir_all(&dir).map_err(|e| LockError::Other(format!("can't create {}: {}", dir.display(), apricott_common::paths::io_cause(&e))))?;
        let path = dir.join("service.lock");
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&path)
            .map_err(|e| LockError::Other(format!("can't open {}: {}", path.display(), apricott_common::paths::io_cause(&e))))?;
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            let e = io::Error::last_os_error();
            return Err(if e.raw_os_error() == Some(libc::EWOULDBLOCK) {
                LockError::Running
            } else {
                LockError::Other(format!("can't lock {}: {}", path.display(), apricott_common::paths::io_cause(&e)))
            });
        }
        // an older service without the lock may still own the socket
        if UnixStream::connect(dir.join("control.sock")).is_ok() {
            return Err(LockError::Running);
        }
        Ok(Self { _file: file })
    }
}

// ---- server ----

pub struct IpcServer {
    listener: UnixListener,
    clients: Vec<IpcClient>,
    socket_path: String,
}

impl IpcServer {
    pub fn bind() -> Result<Self, String> {
        let dir = runtime_dir();
        std::fs::create_dir_all(&dir).ok();
        let socket_path = dir.join("control.sock").to_string_lossy().into_owned();

        // stale socket of a stopped service (the instance lock is held)
        let _ = std::fs::remove_file(&socket_path);

        let listener = UnixListener::bind(&socket_path)
            .map_err(|e| format!("Failed to bind {socket_path}: {e}"))?;
        listener
            .set_nonblocking(true)
            .map_err(|e| format!("Failed to set non-blocking: {e}"))?;

        Ok(Self {
            listener,
            clients: Vec::new(),
            socket_path,
        })
    }

    pub fn socket_path(&self) -> &str {
        &self.socket_path
    }

    /// Accept new GUI connections and send them the full state.
    pub fn accept_new(&mut self, state: &ServiceState) {
        loop {
            match self.listener.accept() {
                Ok((stream, _addr)) => {
                    log::info!("GUI client connected");

                    // send the full state before going non-blocking
                    let mut client = IpcClient {
                        stream,
                        reader: FrameReader::new(),
                    };
                    let full_state = state.full_state_message();
                    let apps = ServerMessage::AppList { apps: state.apps.clone() };
                    let notices = ServerMessage::RoutingNotices { lines: state.notices.clone() };
                    let offline = ServerMessage::OfflineModules { uids: state.offline.clone() };
                    let switches = state.switch_states_msg();
                    let decks = ServerMessage::DeckList { decks: state.deck_list.clone() };
                    let ports = ServerMessage::InputPorts { devices: state.input_ports.clone() };
                    if let Err(e) = wire::write_message(&mut client.stream, &full_state)
                        .and_then(|_| wire::write_message(&mut client.stream, &apps))
                        .and_then(|_| wire::write_message(&mut client.stream, &notices))
                        .and_then(|_| wire::write_message(&mut client.stream, &offline))
                        .and_then(|_| wire::write_message(&mut client.stream, &switches))
                        .and_then(|_| wire::write_message(&mut client.stream, &decks))
                        .and_then(|_| wire::write_message(&mut client.stream, &ports))
                    {
                        log::warn!("Failed to send full state to new client: {e}");
                        continue;
                    }

                    client.stream.set_nonblocking(true).ok();
                    self.clients.push(client);
                }
                Err(ref e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => {
                    log::warn!("Accept error: {e}");
                    break;
                }
            }
        }
    }

    /// Read and process commands from all connected clients.
    pub fn poll_commands(&mut self, state: &mut ServiceState) {
        let mut disconnected = Vec::new();

        for (i, client) in self.clients.iter_mut().enumerate() {
            loop {
                match wire::read_message::<ClientMessage>(&mut client.stream, &mut client.reader)
                {
                    Ok(Some(msg)) => {
                        handle_client_message(state, msg);
                    }
                    Ok(None) => break, // no more data
                    Err(ref e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    // one bad frame: skip it, keep the client
                    Err(ref e) if e.kind() == io::ErrorKind::InvalidData => {
                        log::warn!("GUI client: {e}");
                    }
                    Err(_) => {
                        disconnected.push(i);
                        break;
                    }
                }
            }
        }

        // reverse order keeps the indices valid
        for i in disconnected.into_iter().rev() {
            log::info!("GUI client disconnected");
            self.clients.remove(i);
        }
    }

    /// Send a message to all connected clients.
    pub fn broadcast(&mut self, msg: ServerMessage) {
        let mut disconnected = Vec::new();
        for (i, client) in self.clients.iter_mut().enumerate() {
            if wire::write_message(&mut client.stream, &msg).is_err() {
                disconnected.push(i);
            }
        }
        for i in disconnected.into_iter().rev() {
            log::info!("GUI client disconnected during broadcast");
            self.clients.remove(i);
        }
    }

    /// Send all pending events from the service state.
    pub fn broadcast_pending(&mut self, state: &mut ServiceState) {
        let events = state.take_events();
        for event in events {
            self.broadcast(event);
        }
    }
}

impl Drop for IpcServer {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.socket_path);
    }
}

// Run one client command against the service state.
fn handle_client_message(state: &mut ServiceState, msg: ClientMessage) {
    // canvas edits can be undone (settings drags merge into one step)
    match &msg {
        ClientMessage::AddModuleAt { .. }
        | ClientMessage::RemoveModuleAt { .. }
        | ClientMessage::MoveModuleTo { .. }
        | ClientMessage::MoveModules { .. }
        | ClientMessage::ConnectAt { .. }
        | ClientMessage::DisconnectAt { .. }
        | ClientMessage::SetCableColor { .. } => state.checkpoint(None),
        ClientMessage::SetDeviceAt { uid, .. } | ClientMessage::SetDevicePort { uid, .. } => state.checkpoint(Some(*uid)),
        ClientMessage::SetDecor { .. } => state.checkpoint(Some(0)),
        _ => {}
    }
    match msg {
        ClientMessage::Undo => state.undo_redo(false),
        ClientMessage::Redo => state.undo_redo(true),
        ClientMessage::AddModule { type_name } => {
            if state.add_module(&type_name).is_none() {
                state.pending_events.push(ServerMessage::Error {
                    message: format!("Unknown module type: {type_name}"),
                });
            }
        }
        ClientMessage::RemoveModule { module_id } => {
            state.remove_module(ModuleId::from_ffi(module_id));
        }
        ClientMessage::Connect {
            from_jack,
            to_jack,
            color_index,
        } => {
            if state
                .connect(
                    JackId::from_ffi(from_jack),
                    JackId::from_ffi(to_jack),
                    color_index,
                )
                .is_none()
            {
                state.pending_events.push(ServerMessage::Error {
                    message: "Connection failed".into(),
                });
            }
        }
        ClientMessage::Disconnect { cable_id } => {
            state.disconnect(CableId::from_ffi(cable_id));
        }
        ClientMessage::MoveModule {
            from_slot,
            to_slot,
        } => {
            state.move_module(from_slot, to_slot);
        }
        ClientMessage::SetDeviceName {
            module_id,
            device_name,
        } => {
            state.set_device_name(ModuleId::from_ffi(module_id), device_name);
        }
        ClientMessage::SetParameter {
            module_id,
            param_index,
            value,
        } => {
            state.set_parameter(ModuleId::from_ffi(module_id), param_index, value);
        }
        ClientMessage::SaveProfile { name } => {
            state.profile_name = name;
            match state.save_profile() {
                Ok(()) => {
                    state.dirty = false;
                }
                Err(e) => {
                    state.pending_events.push(ServerMessage::Error {
                        message: format!("Save failed: {e}"),
                    });
                }
            }
        }
        ClientMessage::LoadProfile { name } => {
            let path =
                apricott_common::profile::profiles_dir().join(format!("{name}.toml"));
            match apricott_common::profile::Profile::load_from_file(&path) {
                Ok(prof) => {
                    let missing = state.apply_profile(&prof);
                    state.profile_name = name.clone();
                    state.dirty = false;
                    state.migrate_switch_keys();
                    apricott_common::profile::set_active_profile(&name);
                    state.ensure_default_patch();
                    let full = state.full_state_message();
                    state.pending_events.push(full);
                    if !missing.is_empty() {
                        state.pending_events.push(ServerMessage::ProfileLoaded {
                            name,
                            missing_modules: missing,
                        });
                    }
                }
                Err(e) => {
                    state.pending_events.push(ServerMessage::Error {
                        message: format!("Load failed: {e}"),
                    });
                }
            }
        }
        ClientMessage::NewRack { cols, rows } => {
            state.clear_for_new(cols, rows);
            state.ensure_default_patch();
            let full = state.full_state_message();
            state.pending_events.push(full);
        }
        ClientMessage::ListProfiles => {
            let names = apricott_common::profile::list_profiles();
            state
                .pending_events
                .push(ServerMessage::ProfileList { names });
        }
        ClientMessage::ListDevices => {
            state.pending_events.push(ServerMessage::DeviceLists {
                playback: state.alsa_playback_devices.clone(),
                capture: state.alsa_capture_devices.clone(),
            });
        }
        ClientMessage::Ping => {
            state.pending_events.push(ServerMessage::Pong);
        }
        ClientMessage::SetSwitch { uid, on } => {
            // the module's button: each press flips it
            if on {
                state.set_switch(uid, None);
            }
        }
        ClientMessage::SetCableColor { from, to, color_index } => {
            if let (Some(f), Some(t)) = (state.jack_at(from), state.jack_at(to)) {
                if let Some(c) = state.cables.values_mut().find(|c| c.from_jack == f && c.to_jack == t) {
                    c.color_index = color_index;
                    state.dirty = true;
                }
            }
        }
        ClientMessage::SetDecor { json } => {
            if state.decor != json {
                state.decor = json;
                state.dirty = true;
            }
        }
        ClientMessage::GetState => {
            let full = state.full_state_message();
            state.pending_events.push(full);
        }
        ClientMessage::AddModuleAt { uid, type_name, pos } => {
            if let Err(e) = state.add_module_placed(&type_name, uid, pos) {
                resync(state, format!("Add module failed: {e}"));
            }
        }
        ClientMessage::RemoveModuleAt { uid } => match state.module_by_uid(uid) {
            Some(id) => state.remove_module(id),
            None => resync(state, format!("Remove failed: no module {uid}")),
        },
        ClientMessage::MoveModuleTo { uid, pos } => {
            if let Err(e) = state.move_module_to(uid, pos) {
                resync(state, format!("Move failed: {e}"));
            }
        }
        ClientMessage::MoveModules { moves } => {
            if let Err(e) = state.move_modules(&moves) {
                resync(state, format!("Move failed: {e}"));
            }
        }
        ClientMessage::ConnectAt { from, to, color_index } => {
            let ok = match (state.jack_at(from), state.jack_at(to)) {
                (Some(f), Some(t)) => state.connect(f, t, color_index).is_some(),
                _ => false,
            };
            if !ok {
                resync(state, format!("Connect failed: {from:?} -> {to:?}"));
            }
        }
        ClientMessage::DisconnectAt { from, to } => {
            let cable = match (state.jack_at(from), state.jack_at(to)) {
                (Some(f), Some(t)) => state
                    .cables
                    .iter()
                    .find(|(_, c)| c.from_jack == f && c.to_jack == t)
                    .map(|(id, _)| id),
                _ => None,
            };
            match cable {
                Some(id) => state.disconnect(id),
                None => resync(state, format!("Disconnect failed: no cable {from:?} -> {to:?}")),
            }
        }
        ClientMessage::SetDeviceAt { uid, device_name, device_label } => match state.module_by_uid(uid) {
            Some(id) => {
                state.set_device_label(id, device_label);
                state.set_device_name(id, device_name);
            }
            None => resync(state, format!("Set device failed: no module {uid}")),
        },
        ClientMessage::SetDevicePort { uid, port } => match state.module_by_uid(uid) {
            Some(id) => state.set_device_port(id, port),
            None => resync(state, format!("Set port failed: no module {uid}")),
        },
    }
}

// A GUI command couldn't be applied: log it and send the true state, so the
// GUI never shows something that isn't really happening.
fn resync(state: &mut ServiceState, message: String) {
    log::warn!("{message}; resyncing GUI");
    state.pending_events.push(ServerMessage::Error { message });
    let full = state.full_state_message();
    state.pending_events.push(full);
}
