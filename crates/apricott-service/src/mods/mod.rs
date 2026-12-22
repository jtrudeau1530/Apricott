//! Custom modules from mod packages: loading, the mod host, control and status.

pub mod control;
pub mod host;
pub mod props;
pub mod routing;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use apricott_common::ipc::{ModValue, ServerMessage};
use apricott_common::module::AudioKind;
use apricott_mod::hostproto::{FromHost, InstanceSpec, StatusValue, ToHost};
use apricott_mod::state::InstanceState;

use crate::service_state::ServiceState;

/// Load the installed mods, logging what loaded and what didn't.
pub fn load() {
    let dir = apricott_common::paths::mods_dir();
    let (mods, broken) = apricott_mod::registry::load(&dir);
    log::info!("mods: {} loaded from {}", mods.len(), dir.display());
    for m in mods {
        log::info!("Loaded mod: {} {}", m.id(), m.manifest.info.version);
        for p in &m.problems {
            log::warn!("mod {}: {p}", m.id());
        }
    }
    for b in broken {
        for p in &b.problems {
            log::warn!("mod {}: {p}", b.name);
        }
    }
}

/// Notices for mods that couldn't load.
pub fn notices() -> Vec<String> {
    apricott_mod::registry::broken_notices()
}

/// Whether a ModAction names a verb of the module's mod.
pub fn valid_action(state: &ServiceState, uid: u64, action: &str) -> bool {
    let Some(m) = state.module_by_uid(uid).and_then(|id| state.modules.get(id)) else { return false };
    let Some(lm) = apricott_mod::registry::find(&m.type_name) else { return false };
    let name = action.split_once(':').map_or(action, |(n, _)| n);
    apricott_mod::dsp::is_action(&lm.manifest, name)
}

// at shutdown, how long the service waits for hosts saving recordings
const STOP_WAIT: Duration = Duration::from_secs(15);
// while running, a stopping host gone quiet this long is stuck and killed
const STUCK_AFTER: Duration = Duration::from_secs(30);
// host notices stay this long
const NOTICE_FOR: Duration = Duration::from_secs(30);
// GUIs get status at most this often
const STATUS_EVERY: Duration = Duration::from_millis(100);

/// Runs the mod host for the rack's DSP mods and keeps it in step.
pub struct Mods {
    bin: PathBuf,
    args: Vec<std::ffi::OsString>,
    expect_core: Option<String>,
    proc: Option<host::Proc>,
    backoff: host::Backoff,
    restart_at: Option<Instant>,
    gave_up: bool,
    // the host binary isn't there: tried again on the next rack load
    missing: Option<String>,
    // hosts asked to stop that are still finishing
    stopping: Vec<std::thread::JoinHandle<()>>,
    loads: u64,
    // what the host was told, by uid
    sent: BTreeMap<u64, InstanceSpec>,
    control: control::ModControl,
    pulses: HashMap<(u64, String), Instant>,
    node_errors: BTreeMap<u64, String>,
    host_notices: Vec<(u64, String, Instant)>,
    lines: Vec<String>,
    // uids whose status GUIs haven't seen yet
    changed: BTreeSet<u64>,
    status_at: Option<Instant>,
}

impl Mods {
    pub fn new(expect_core: Option<String>) -> Mods {
        Self::with_binary(host::binary(), expect_core)
    }

    pub fn with_binary(bin: PathBuf, expect_core: Option<String>) -> Mods {
        Mods {
            bin,
            args: Vec::new(),
            expect_core,
            proc: None,
            backoff: host::Backoff::default(),
            restart_at: None,
            gave_up: false,
            missing: None,
            stopping: Vec::new(),
            loads: 0,
            sent: BTreeMap::new(),
            control: control::ModControl::default(),
            pulses: HashMap::new(),
            node_errors: BTreeMap::new(),
            host_notices: Vec::new(),
            lines: Vec::new(),
            changed: BTreeSet::new(),
            status_at: None,
        }
    }

    #[cfg(test)]
    fn running(&self) -> bool {
        self.proc.is_some()
    }

    /// Notice lines for the GUI.
    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    // the DSP mod modules in the rack, as the host wants them
    fn wanted(state: &ServiceState) -> BTreeMap<u64, InstanceSpec> {
        state
            .modules
            .values()
            .filter(|m| m.audio_kind == AudioKind::Mod)
            .filter_map(|m| {
                let lm = apricott_mod::registry::find(&m.type_name).filter(|lm| lm.has_dsp())?;
                Some((
                    m.uid,
                    InstanceSpec { uid: m.uid, dir: lm.dir.clone(), id: lm.id().to_string(), version: lm.manifest.info.version.clone(), state: m.device_name.clone() },
                ))
            })
            .collect()
    }

    /// One service tick. True when the notice lines changed.
    pub fn tick(&mut self, state: &mut ServiceState) -> bool {
        let now = Instant::now();
        let wanted = Self::wanted(state);
        self.run_host(state, &wanted, now);
        if let Some(p) = &mut self.proc {
            for m in p.recv() {
                self.on_message(state, m, now);
            }
        }
        let down = self.proc.as_mut().and_then(|p| p.check());
        if let Some(reason) = down {
            if let Some(mut p) = self.proc.take() {
                p.kill();
            }
            self.crashed(state, &reason, now);
        }

        if let Some(p) = &mut self.proc {
            Self::sync(p, &mut self.sent, &wanted);
            for msg in self.control.inputs(state) {
                p.send(&msg);
            }
            for (uid, action) in std::mem::take(&mut state.mod_actions) {
                if wanted.contains_key(&uid) {
                    p.send(&ToHost::Action { uid, action });
                }
            }
        } else {
            state.mod_actions.clear();
        }

        self.merge_status(state, &wanted);
        self.pulses.retain(|_, t| now.duration_since(*t) < control::PULSE * 2);
        let signals = self.control.outputs(state, &state.mod_status, &self.pulses, now);
        state.mod_signals = signals;
        if !self.changed.is_empty() && self.status_at.is_none_or(|t| now.duration_since(t) >= STATUS_EVERY) {
            self.status_at = Some(now);
            let entries = std::mem::take(&mut self.changed)
                .into_iter()
                .map(|uid| (uid, state.mod_status.get(&uid).cloned().unwrap_or_default()))
                .collect();
            state.pending_events.push(ServerMessage::ModStatus { entries });
        }

        self.node_errors.retain(|uid, _| wanted.contains_key(uid));
        self.host_notices.retain(|(uid, _, t)| wanted.contains_key(uid) && now.duration_since(*t) < NOTICE_FOR);
        let lines = self.notice_lines(&wanted);
        if lines != self.lines {
            self.lines = lines;
            return true;
        }
        false
    }

    // Start, stop or restart the host as the rack needs it.
    fn run_host(&mut self, state: &mut ServiceState, wanted: &BTreeMap<u64, InstanceSpec>, now: Instant) {
        // a reloaded rack gets a fresh try after the host gave up
        if self.loads != state.loads {
            self.loads = state.loads;
            if self.gave_up || self.missing.is_some() {
                self.gave_up = false;
                self.missing = None;
                self.backoff.reset();
                self.restart_at = None;
            }
        }

        self.stopping.retain(|h| !h.is_finished());
        if wanted.is_empty() {
            if let Some(p) = self.proc.take() {
                log::info!("no mod modules with DSP left: stopping the mod host");
                self.stopping.extend(p.stop_in_background(STUCK_AFTER));
            }
            self.sent.clear();
            self.restart_at = None;
            // nothing needs the host: the next mod module tries afresh
            self.missing = None;
            self.gave_up = false;
            self.backoff.reset();
        // a new host waits for the old one to go, so two never share node names
        } else if self.proc.is_none() && self.stopping.is_empty() && !self.gave_up && self.missing.is_none() && self.restart_at.is_none_or(|t| now >= t) {
            self.restart_at = None;
            match host::Proc::spawn(&self.bin, &self.args, self.expect_core.clone()) {
                Ok(p) => {
                    self.proc = Some(p);
                    self.sent.clear();
                    self.control.reset();
                }
                // not installed isn't a crash: say so and wait for the next rack load
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    log::error!("mod host {} isn't installed", self.bin.display());
                    self.missing = Some(self.bin.display().to_string());
                }
                Err(e) => self.crashed(state, &format!("can't be started: {e}"), now),
            }
        }
    }

    // What GUIs see: status plus live control values, gone modules emptied.
    fn merge_status(&mut self, state: &mut ServiceState, wanted: &BTreeMap<u64, InstanceSpec>) {
        let mut ctl: BTreeMap<u64, BTreeMap<String, ModValue>> = BTreeMap::new();
        for ((uid, id), v) in &self.control.overrides {
            ctl.entry(*uid).or_default().insert(format!("ctl.{id}"), ModValue::Num(*v as f32));
        }
        for (uid, st) in state.mod_status.iter_mut() {
            let before = st.len();
            let old_ctl: BTreeMap<String, ModValue> = st.iter().filter(|(k, _)| k.starts_with("ctl.")).map(|(k, v)| (k.clone(), v.clone())).collect();
            let new_ctl = ctl.remove(uid).unwrap_or_default();
            if old_ctl != new_ctl {
                st.retain(|k, _| !k.starts_with("ctl."));
                st.extend(new_ctl);
                self.changed.insert(*uid);
            } else if st.len() != before {
                self.changed.insert(*uid);
            }
        }
        for (uid, c) in ctl {
            state.mod_status.insert(uid, c);
            self.changed.insert(uid);
        }
        let gone: Vec<u64> = state.mod_status.keys().filter(|u| !wanted.contains_key(u)).copied().collect();
        for uid in gone {
            state.mod_status.remove(&uid);
            self.changed.insert(uid);
        }
    }

    // Tell the host about added, removed and changed modules.
    fn sync(p: &mut host::Proc, sent: &mut BTreeMap<u64, InstanceSpec>, wanted: &BTreeMap<u64, InstanceSpec>) {
        let same_set = sent.len() == wanted.len()
            && sent.iter().zip(wanted).all(|((a, x), (b, y))| a == b && x.dir == y.dir && x.id == y.id && x.version == y.version);
        if !same_set {
            p.send(&ToHost::Instances { list: wanted.values().cloned().collect() });
            *sent = wanted.clone();
            return;
        }
        for (uid, w) in wanted {
            let Some(s) = sent.get_mut(uid) else { continue };
            if s.state == w.state {
                continue;
            }
            if let Some(lm) = apricott_mod::registry::find(&apricott_mod::manifest::type_name(&w.id)) {
                let (old, new) = (InstanceState::parse(&s.state, &lm.manifest), InstanceState::parse(&w.state, &lm.manifest));
                for (id, v) in &new.params {
                    if old.param(id) != Some(*v) {
                        p.send(&ToHost::Param { uid: *uid, id: id.clone(), value: v.is_finite().then_some(*v) });
                    }
                }
                for (id, v) in &new.settings {
                    if old.setting(id) != Some(v.as_str()) {
                        p.send(&ToHost::Setting { uid: *uid, id: id.clone(), value: v.clone() });
                    }
                }
            }
            s.state = w.state.clone();
        }
    }

    fn on_message(&mut self, state: &mut ServiceState, m: FromHost, now: Instant) {
        match m {
            FromHost::Ready { core } => log::info!("mod host running on PipeWire '{core}'"),
            FromHost::Node { uid, ok: true, .. } => {
                self.node_errors.remove(&uid);
            }
            FromHost::Node { uid, error, .. } => {
                let e = error.unwrap_or_else(|| "its node failed".into());
                log::warn!("mod module {uid}: {e}");
                self.node_errors.insert(uid, e);
            }
            FromHost::Status { uid, values, gates, pulses } => {
                let st = state.mod_status.entry(uid).or_default();
                for (k, v) in values {
                    st.insert(
                        k,
                        match v {
                            StatusValue::Num(x) => ModValue::Num(x as f32),
                            StatusValue::Text(t) => ModValue::Text(t),
                        },
                    );
                }
                for (k, on) in gates {
                    st.insert(k, ModValue::Gate(on));
                }
                for k in pulses {
                    self.pulses.insert((uid, k), now);
                }
                self.changed.insert(uid);
            }
            FromHost::Notice { uid, text } => {
                log::info!("mod module {uid}: {text}");
                self.host_notices.retain(|(u, t, _)| !(*u == uid && *t == text));
                self.host_notices.push((uid, text, now));
            }
            FromHost::Pong { .. } => {}
        }
    }

    fn crashed(&mut self, state: &mut ServiceState, reason: &str, now: Instant) {
        log::error!("mod host {reason}");
        self.sent.clear();
        // players and recorders come back stopped: drop their old status
        for (uid, st) in state.mod_status.iter_mut() {
            st.retain(|k, _| k.starts_with("ctl."));
            self.changed.insert(*uid);
        }
        match self.backoff.crashed(now) {
            Some(wait) => {
                log::info!("restarting the mod host in {} ms", wait.as_millis());
                self.restart_at = Some(now + wait);
            }
            None => {
                log::error!("mod host stopped after repeated crashes");
                self.gave_up = true;
            }
        }
    }

    fn notice_lines(&self, wanted: &BTreeMap<u64, InstanceSpec>) -> Vec<String> {
        let title = |uid: u64| {
            wanted
                .get(&uid)
                .and_then(|w| apricott_mod::registry::find(&apricott_mod::manifest::type_name(&w.id)))
                .map(|lm| lm.manifest.info.title.clone())
                .unwrap_or_else(|| "Mod".into())
        };
        let mut lines = Vec::new();
        if let Some(bin) = &self.missing {
            lines.push(format!("Mod modules are silent: the mod host isn't installed ({bin})"));
        } else if self.gave_up {
            lines.push("Mod modules are silent: the mod host stopped after repeated crashes. Load the rack again to retry.".to_string());
        } else if !wanted.is_empty() && self.proc.is_none() {
            let names: BTreeSet<String> = wanted.keys().map(|u| title(*u)).collect();
            lines.push(format!("{}: the mod host isn't running, restarting it", names.into_iter().collect::<Vec<_>>().join(", ")));
        }
        for (uid, e) in &self.node_errors {
            lines.push(format!("{}: {e}", title(*uid)));
        }
        for (_, text, _) in &self.host_notices {
            if !lines.contains(text) {
                lines.push(text.clone());
            }
        }
        lines
    }
}

// the service is stopping: hosts saving recordings get up to STOP_WAIT, unkilled
impl Drop for Mods {
    fn drop(&mut self) {
        if let Some(p) = self.proc.take() {
            self.stopping.extend(p.stop_in_background(STUCK_AFTER));
        }
        let end = Instant::now() + STOP_WAIT;
        for h in self.stopping.drain(..) {
            while !h.is_finished() && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(10));
            }
            if h.is_finished() {
                let _ = h.join();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use apricott_common::module::new_uid;

    fn rack_with_tone() -> (ServiceState, u64) {
        crate::registry::load_modules(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/modules"));
        let dir = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../mods"));
        let lm = apricott_mod::load_dir(&dir.join("apricott.tone-generator"), &apricott_mod::Context::loader()).ok().unwrap();
        apricott_mod::registry::set_thread_mods(vec![lm]);
        let mut s = ServiceState::new();
        let uid = new_uid();
        s.add_module_placed("mod:apricott.tone-generator", uid, [0, 0]).unwrap();
        (s, uid)
    }

    // a fake host: a shell script that reads hello, then runs `body`. It runs
    // through /bin/sh, never exec'd itself: a file just written can't be exec'd
    // while another test thread's fork still holds it open (ETXTBSY)
    fn fake(dir: &std::path::Path, body: &str) -> PathBuf {
        let p = dir.join("fake-modhost");
        std::fs::write(&p, format!("read hello\n{body}\n")).unwrap();
        p
    }

    fn fake_mods(dir: &std::path::Path, body: &str) -> Mods {
        let mut m = Mods::with_binary(PathBuf::from("/bin/sh"), None);
        m.args = vec![fake(dir, body).into_os_string()];
        m
    }

    fn tick_for(m: &mut Mods, s: &mut ServiceState, d: Duration) {
        let end = Instant::now() + d;
        while Instant::now() < end {
            m.tick(s);
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    // tick until `done` holds (true) or a generous deadline passes (false), so
    // a slow, loaded machine never fails a test that's only waiting
    fn tick_until(m: &mut Mods, s: &mut ServiceState, done: impl Fn(&Mods) -> bool) -> bool {
        let end = Instant::now() + Duration::from_secs(30);
        while Instant::now() < end {
            m.tick(s);
            if done(m) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        false
    }

    // a file another process writes: wait until it has a whole line
    fn read_when_written(p: &std::path::Path) -> String {
        let end = Instant::now() + Duration::from_secs(30);
        loop {
            match std::fs::read_to_string(p) {
                Ok(t) if t.ends_with('\n') => return t,
                _ if Instant::now() > end => panic!("{} never written", p.display()),
                _ => std::thread::sleep(Duration::from_millis(5)),
            }
        }
    }

    #[test]
    fn a_crashing_host_is_restarted_with_backoff_then_left_alone() {
        let (mut s, _) = rack_with_tone();
        let dir = tempfile::tempdir().unwrap();
        let tmp = dir.path();
        // dies 50 ms after starting, every time
        let mut m = fake_mods(tmp, "echo '{\"t\":\"ready\",\"core\":\"fake\"}'\nsleep 0.05\nexit 1");
        m.tick(&mut s);
        assert!(m.running());
        // crashed once: waiting before the restart, and saying so
        assert!(tick_until(&mut m, &mut s, |m| !m.running()));
        assert!(m.restart_at.is_some());
        assert!(m.lines().iter().any(|l| l.contains("the mod host isn't running")), "{:?}", m.lines());
        // after five crashes in a row it gives up and says how to try again
        assert!(tick_until(&mut m, &mut s, |m| m.gave_up));
        assert!(m.lines()[0].starts_with("Mod modules are silent: the mod host stopped after repeated crashes"));
        assert!(!m.running());
        // a rack reload tries again
        s.loads += 1;
        m.tick(&mut s);
        assert!(m.running());
    }

    #[test]
    fn a_silent_host_is_restarted() {
        let (mut s, _) = rack_with_tone();
        let dir = tempfile::tempdir().unwrap();
        let tmp = dir.path();
        // reads everything, answers no pings
        let mut m = fake_mods(tmp, "cat > /dev/null");
        let t = Instant::now();
        m.tick(&mut s);
        assert!(m.running());
        assert!(tick_until(&mut m, &mut s, |m| !m.running()), "a host that stops answering pings is stopped");
        assert!(t.elapsed() >= host::PING_TIMEOUT, "not before the ping timeout");
        assert!(m.restart_at.is_some());
    }

    #[test]
    fn no_dsp_mods_no_host() {
        let (mut s, uid) = rack_with_tone();
        let dir = tempfile::tempdir().unwrap();
        let tmp = dir.path();
        let mut m = fake_mods(tmp, "cat > /dev/null");
        m.tick(&mut s);
        assert!(m.running());
        let id = s.module_by_uid(uid).unwrap();
        s.remove_module(id);
        m.tick(&mut s);
        assert!(!m.running());
        assert!(m.lines().is_empty());
    }

    #[test]
    fn a_missing_host_is_not_installed_not_crashing() {
        let (mut s, uid) = rack_with_tone();
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("apricott-modhost");
        let mut m = Mods::with_binary(bin.clone(), None);
        // not retried by itself: still the same after a while
        tick_for(&mut m, &mut s, Duration::from_millis(600));
        assert!(!m.running() && !m.gave_up && m.restart_at.is_none());
        assert_eq!(m.lines(), [format!("Mod modules are silent: the mod host isn't installed ({})", bin.display())]);
        // installed now (a host that runs and stays quiet: cat): the next rack load starts it
        std::os::unix::fs::symlink("/usr/bin/cat", &bin).unwrap();
        s.loads += 1;
        m.tick(&mut s);
        assert!(m.running());
        // gone again; with no mod modules left the notice goes, and adding one tries again
        std::fs::remove_file(&bin).unwrap();
        let id = s.module_by_uid(uid).unwrap();
        s.remove_module(id);
        assert!(tick_until(&mut m, &mut s, |m| m.stopping.is_empty()));
        s.add_module_placed("mod:apricott.tone-generator", new_uid(), [0, 0]).unwrap();
        m.tick(&mut s);
        assert!(!m.lines().is_empty() && !m.running());
        let id = s.modules.keys().next().unwrap();
        s.remove_module(id);
        m.tick(&mut s);
        assert!(m.lines().is_empty());
        std::os::unix::fs::symlink("/usr/bin/cat", &bin).unwrap();
        s.add_module_placed("mod:apricott.tone-generator", new_uid(), [0, 0]).unwrap();
        m.tick(&mut s);
        assert!(m.running());
    }

    #[test]
    fn a_host_still_saving_is_waited_for_never_killed() {
        let (mut s, uid) = rack_with_tone();
        let dir = tempfile::tempdir().unwrap();
        let done = dir.path().join("done");
        // reads until stdin closes, then takes a while to "save" and exits cleanly
        let body = format!("cat > /dev/null\nsleep 1\ntouch '{}'\nexit 0", done.display());
        let mut m = fake_mods(dir.path(), &body);
        m.tick(&mut s);
        assert!(m.running());
        let id = s.module_by_uid(uid).unwrap();
        s.remove_module(id);
        m.tick(&mut s);
        // the tick didn't wait for it: it's still saving
        assert!(!m.running());
        assert_eq!(m.stopping.len(), 1);
        assert!(!done.exists());
        // the service stops: it waits for the host to finish
        drop(m);
        assert!(done.exists());
    }

    #[test]
    fn a_new_host_waits_for_the_old_one_to_go() {
        let (mut s, uid) = rack_with_tone();
        let dir = tempfile::tempdir().unwrap();
        let gone = dir.path().join("gone");
        let mut m = fake_mods(dir.path(), &format!("cat > /dev/null\nsleep 0.3\ntouch '{}'", gone.display()));
        m.tick(&mut s);
        let id = s.module_by_uid(uid).unwrap();
        s.remove_module(id);
        m.tick(&mut s);
        // added again at once: no second host while the first still has its nodes
        s.add_module_placed("mod:apricott.tone-generator", new_uid(), [0, 0]).unwrap();
        m.tick(&mut s);
        assert!(!m.running());
        assert!(tick_until(&mut m, &mut s, |m| m.running()));
        // started only once the old one was gone
        assert!(gone.exists());
    }

    #[test]
    fn a_host_stuck_while_stopping_is_killed_in_the_end() {
        let dir = tempfile::tempdir().unwrap();
        let pidfile = dir.path().join("pid");
        // never stops by itself
        let bin = fake(dir.path(), &format!("echo $$ > '{}'\ntrap '' TERM HUP INT\nwhile :; do sleep 0.1; done", pidfile.display()));
        let p = host::Proc::spawn(std::path::Path::new("/bin/sh"), &[bin.into_os_string()], None).unwrap();
        let pid: u32 = read_when_written(&pidfile).trim().parse().unwrap();
        let t = Instant::now();
        let h = p.stop_in_background(Duration::from_millis(400)).unwrap();
        h.join().unwrap();
        // given its time first, then killed and reaped
        assert!(t.elapsed() >= Duration::from_millis(400));
        assert!(!std::path::Path::new(&format!("/proc/{pid}")).exists(), "killed and reaped");
    }
}
