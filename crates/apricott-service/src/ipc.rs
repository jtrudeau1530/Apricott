use std::collections::VecDeque;
use std::io::{self, Write};
use std::os::unix::net::{UnixListener, UnixStream};

use apricott_common::id::{CableId, JackId, ModuleId};
use apricott_common::ipc::{ClientMessage, ServerMessage};
use apricott_common::wire::{self, FrameReader};

use crate::service_state::ServiceState;
use crate::updater::Request;

struct IpcClient {
    stream: UnixStream,
    reader: FrameReader,
    // bytes the socket couldn't take yet, sent on the next pass
    out: VecDeque<u8>,
}

// a GUI that falls this far behind (unsent bytes) gets dropped
const MAX_BACKLOG: usize = 64 * 1024 * 1024;

impl IpcClient {
    // send what the socket takes now, keep the rest
    fn flush(&mut self) -> io::Result<()> {
        while !self.out.is_empty() {
            // a deque, so a partial write doesn't move the whole backlog
            match self.stream.write(self.out.as_slices().0) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(n) => {
                    self.out.drain(..n);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        if self.out.len() > MAX_BACKLOG {
            return Err(io::Error::other("GUI not reading"));
        }
        Ok(())
    }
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

/// True once a running service answers a Ping, waiting up to `wait`.
pub fn ping(wait: std::time::Duration) -> bool {
    use std::time::{Duration, Instant};
    let until = Instant::now() + wait;
    let Ok(frame) = wire::encode_message(&ClientMessage::Ping) else { return false };
    while Instant::now() < until {
        if let Ok(mut s) = UnixStream::connect(runtime_dir().join("control.sock")) {
            let _ = s.set_read_timeout(Some(Duration::from_millis(500)));
            if s.write_all(&frame).is_ok() {
                let mut reader = FrameReader::new();
                while Instant::now() < until {
                    match wire::read_message::<ServerMessage>(&mut s, &mut reader) {
                        Ok(Some(ServerMessage::Pong)) => return true,
                        Ok(_) => {}
                        // a bad frame is skipped; lost framing ends this try
                        Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::InvalidData) && !reader.broken() => {}
                        Err(_) => break,
                    }
                }
            }
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    false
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

                    // non-blocking from the start: a big rack's state must not
                    // stall the service while the GUI isn't reading
                    if let Err(e) = stream.set_nonblocking(true) {
                        log::warn!("Failed to set new client non-blocking: {e}");
                        continue;
                    }
                    let mut client = IpcClient {
                        stream,
                        reader: FrameReader::new(),
                        out: VecDeque::new(),
                    };
                    // queued before the client joins, so it comes before any later event
                    let first = [
                        state.full_state_message(),
                        #[cfg(feature = "mods")]
                        state.mod_status_message(),
                        ServerMessage::AppList { apps: state.apps.clone() },
                        ServerMessage::RoutingNotices { lines: state.notices.clone() },
                        ServerMessage::OfflineModules { uids: state.offline.clone() },
                        state.switch_states_msg(),
                        ServerMessage::DeckList { decks: state.deck_list.clone() },
                        ServerMessage::InputPorts { devices: state.input_ports.clone() },
                        state.clock_state_msg(),
                        ServerMessage::Update { status: state.update.clone() },
                    ];
                    let queued = first.iter().try_for_each(|msg| {
                        client.out.extend(wire::encode_message(msg)?);
                        Ok::<(), String>(())
                    });
                    if let Err(e) = queued {
                        log::warn!("Failed to send full state to new client: {e}");
                        continue;
                    }
                    if let Err(e) = client.flush() {
                        log::warn!("Failed to send full state to new client: {e}");
                        continue;
                    }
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
        self.queue(msg);
        self.flush_all();
    }

    /// Send all pending events from the service state, and anything still queued.
    pub fn broadcast_pending(&mut self, state: &mut ServiceState) {
        for event in state.take_events() {
            self.queue(event);
        }
        self.flush_all();
    }

    // add a message to every client's backlog
    fn queue(&mut self, msg: ServerMessage) {
        match wire::encode_message(&msg) {
            Ok(frame) => {
                for client in &mut self.clients {
                    client.out.extend(&frame);
                }
            }
            // a GUI that misses a full state is out of step: drop it, it
            // reconnects and gets a fresh one
            Err(e) if matches!(msg, ServerMessage::FullState { .. }) => {
                log::warn!("full state not sent, dropping GUI clients: {e}");
                self.clients.clear();
            }
            Err(e) => log::warn!("message not sent: {e}"),
        }
    }

    fn flush_all(&mut self) {
        self.clients.retain_mut(|c| match c.flush() {
            Ok(()) => true,
            Err(e) => {
                log::info!("GUI client dropped (closed or not reading): {e}");
                false
            }
        });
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
        | ClientMessage::ConnectAt { .. }
        | ClientMessage::DisconnectAt { .. }
        | ClientMessage::SetCableColor { .. } => state.checkpoint(None),
        ClientMessage::SetDeviceAt { uid, .. } | ClientMessage::SetDevicePort { uid, .. } => state.checkpoint(Some(*uid)),
        // a click on decor sends it back unchanged: not an edit
        ClientMessage::SetDecor { json } if !same_decor(json, &state.decor) => state.checkpoint(Some(0)),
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
            if !same_decor(&json, &state.decor) {
                state.decor = json;
                state.dirty = true;
            }
        }
        ClientMessage::SetClock { pin } => state.set_clock_pin(&pin),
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
        ClientMessage::MoveCanvas { moves, decor } => {
            if let Err(e) = state.move_canvas(&moves, Some(decor)) {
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
        // transport is live state: no undo step, nothing saved
        #[cfg(feature = "mods")]
        ClientMessage::ModAction { uid, action } => {
            if crate::mods::valid_action(state, uid, &action) {
                state.mod_actions.push((uid, action));
            } else {
                log::warn!("mod action {action} on module {uid}: no such verb");
            }
        }
        #[cfg(not(feature = "mods"))]
        ClientMessage::ModAction { .. } => {}
        ClientMessage::CheckForUpdate => state.update_requests.push(Request::Check),
        ClientMessage::SetUpdateChecks { on } => state.update_requests.push(Request::SetChecks(on)),
        ClientMessage::InstallUpdate { version } => state.update_requests.push(Request::Install(version)),
        ClientMessage::SkipUpdate { version } => state.update_requests.push(Request::Skip(version)),
    }
}

// Decor is the same if its JSON says the same: the GUI may write a loaded
// rack's decor out with other spacing or added defaults.
fn same_decor(a: &str, b: &str) -> bool {
    match (serde_json::from_str::<serde_json::Value>(a), serde_json::from_str::<serde_json::Value>(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => a == b,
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn a_big_message_waits_for_a_slow_reader() {
        const N: usize = 4 << 20;
        let (stream, mut gui) = UnixStream::pair().unwrap();
        stream.set_nonblocking(true).unwrap();
        let mut c = IpcClient { stream, reader: FrameReader::new(), out: vec![7; N].into() };
        // more than the socket holds: the rest waits instead of dropping the GUI
        assert!(c.flush().is_ok());
        assert!(!c.out.is_empty());
        let mut got = 0;
        let mut buf = vec![0; 1 << 16];
        while got < N {
            got += gui.read(&mut buf).unwrap();
            assert!(c.flush().is_ok());
        }
        assert_eq!(got, N);
    }

    #[test]
    fn a_gui_too_far_behind_is_dropped() {
        let (stream, _gui) = UnixStream::pair().unwrap();
        stream.set_nonblocking(true).unwrap();
        let mut c = IpcClient { stream, reader: FrameReader::new(), out: vec![7; MAX_BACKLOG + (1 << 20)].into() };
        assert!(c.flush().is_err());
    }

    #[test]
    fn a_new_gui_gets_the_full_state_first() {
        let path = std::env::temp_dir().join(format!("apricott-test-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        listener.set_nonblocking(true).unwrap();
        let mut server = IpcServer { listener, clients: Vec::new(), socket_path: path.to_string_lossy().into_owned() };
        let mut gui = UnixStream::connect(&path).unwrap();
        let mut s = ServiceState::new();
        server.accept_new(&s);
        assert_eq!(server.clients.len(), 1);
        s.pending_events.push(ServerMessage::Pong);
        server.broadcast_pending(&mut s);
        let mut reader = FrameReader::new();
        let mut next = || loop {
            if let Some(msg) = wire::read_message::<ServerMessage>(&mut gui, &mut reader).unwrap() {
                return msg;
            }
        };
        assert!(matches!(next(), ServerMessage::FullState { .. }));
        // the other first messages (mod status too with mods), then the later event
        for _ in 0..if cfg!(feature = "mods") { 9 } else { 8 } {
            assert!(!matches!(next(), ServerMessage::Pong));
        }
        assert!(matches!(next(), ServerMessage::Pong));
    }

    #[test]
    fn unchanged_decor_is_not_an_undo_step() {
        let mut s = ServiceState::new();
        let set = |s: &mut ServiceState, json: &str| handle_client_message(s, ClientMessage::SetDecor { json: json.into() });
        set(&mut s, r#"{"notes":[]}"#);
        assert_eq!(s.undo.len(), 1);
        // clicks send the same decor again; out of the merge window, so only
        // the unchanged check can stop a new step
        s.last_edit = None;
        set(&mut s, r#"{"notes":[]}"#);
        // the same decor written out differently is unchanged too
        set(&mut s, r#"{ "notes": [] }"#);
        assert_eq!(s.undo.len(), 1);
        s.undo_redo(false);
        assert_eq!(s.decor, "");
    }
}
