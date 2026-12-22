//! The mod host process: spawning it, talking to it and restarting it when it dies.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use apricott_mod::hostproto::{line, FromHost, ToHost};

/// Waits before each restart; the fifth crash within [`CRASH_WINDOW`] leaves it stopped.
pub const RESTART_DELAYS_MS: [u64; 4] = [500, 1000, 2000, 5000];
/// Crashes within this window count towards giving up.
pub const CRASH_WINDOW: Duration = Duration::from_secs(120);
/// No pong for this long: the host is stuck.
pub const PING_TIMEOUT: Duration = Duration::from_secs(3);
/// More than this queued for the host: it's stuck.
pub const MAX_QUEUED: usize = 1 << 20;

/// The mod host binary: `APRICOTT_MODHOST`, else next to this one.
pub fn binary() -> PathBuf {
    if let Some(p) = std::env::var_os("APRICOTT_MODHOST").filter(|p| !p.is_empty()) {
        return PathBuf::from(p);
    }
    std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|d| d.join("apricott-modhost")))
        .unwrap_or_else(|| PathBuf::from("apricott-modhost"))
}

// ---- restart policy ----

/// When to restart after crashes.
#[derive(Default)]
pub struct Backoff {
    crashes: Vec<Instant>,
}

impl Backoff {
    /// A crash at `now`: how long to wait before the restart, None to give up.
    pub fn crashed(&mut self, now: Instant) -> Option<Duration> {
        self.crashes.retain(|t| now.duration_since(*t) < CRASH_WINDOW);
        self.crashes.push(now);
        RESTART_DELAYS_MS.get(self.crashes.len() - 1).map(|ms| Duration::from_millis(*ms))
    }

    /// Start over (a rack reload).
    pub fn reset(&mut self) {
        self.crashes.clear();
    }
}

// ---- the process ----

/// A running mod host.
pub struct Proc {
    child: Child,
    tx: Option<Sender<String>>,
    queued: Arc<AtomicUsize>,
    rx: Receiver<FromHost>,
    pub started: Instant,
    last_pong: Instant,
    last_ping: Instant,
    ping_n: u64,
    // asked to stop and left to finish: never killed on drop
    released: bool,
}

impl Proc {
    /// Start the host and say hello.
    pub fn spawn(bin: &std::path::Path, args: &[std::ffi::OsString], expect_core: Option<String>) -> std::io::Result<Proc> {
        let mut child = Command::new(bin).args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
        let (stdin, stdout, stderr) = (child.stdin.take(), child.stdout.take(), child.stderr.take());

        // writes go through a thread, so a stuck host never blocks the service
        let (tx, wrx) = mpsc::channel::<String>();
        let queued = Arc::new(AtomicUsize::new(0));
        let q = queued.clone();
        std::thread::Builder::new().name("apricott-modhost-in".into()).spawn(move || {
            let Some(mut stdin) = stdin else { return };
            for l in wrx {
                let n = l.len();
                if stdin.write_all(l.as_bytes()).and_then(|_| stdin.flush()).is_err() {
                    return;
                }
                q.fetch_sub(n, Ordering::Relaxed);
            }
        })?;

        let (otx, orx) = mpsc::channel();
        std::thread::Builder::new().name("apricott-modhost-out".into()).spawn(move || {
            let Some(out) = stdout else { return };
            for l in BufReader::new(out).lines() {
                let Ok(l) = l else { return };
                match serde_json::from_str::<FromHost>(&l) {
                    Ok(m) => {
                        if otx.send(m).is_err() {
                            return;
                        }
                    }
                    Err(e) => log::warn!("mod host: unreadable message ({e}): {l}"),
                }
            }
        })?;

        std::thread::Builder::new().name("apricott-modhost-log".into()).spawn(move || {
            let Some(err) = stderr else { return };
            for l in BufReader::new(err).lines() {
                let Ok(l) = l else { return };
                log::info!("mod host: {l}");
            }
        })?;

        let now = Instant::now();
        let mut p = Proc { child, tx: Some(tx), queued, rx: orx, started: now, last_pong: now, last_ping: now, ping_n: 0, released: false };
        p.send(&ToHost::Hello { proto: apricott_mod::hostproto::PROTO, expect_core });
        log::info!("mod host started (pid {})", p.child.id());
        Ok(p)
    }

    pub fn send(&mut self, msg: &ToHost) {
        let l = line(msg);
        self.queued.fetch_add(l.len(), Ordering::Relaxed);
        if let Some(tx) = &self.tx {
            let _ = tx.send(l);
        }
    }

    /// Messages received so far.
    pub fn recv(&mut self) -> Vec<FromHost> {
        let msgs: Vec<FromHost> = self.rx.try_iter().collect();
        for m in &msgs {
            if let FromHost::Pong { .. } = m {
                self.last_pong = Instant::now();
            }
        }
        msgs
    }

    /// Ping once a second. Some(reason) when the host is gone or stuck.
    pub fn check(&mut self) -> Option<String> {
        match self.child.try_wait() {
            Ok(Some(st)) => return Some(format!("exited ({st})")),
            Err(e) => return Some(format!("can't be checked: {e}")),
            Ok(None) => {}
        }
        if self.queued.load(Ordering::Relaxed) > MAX_QUEUED {
            return Some("isn't reading its commands".into());
        }
        let now = Instant::now();
        if now.duration_since(self.last_pong) > PING_TIMEOUT && now.duration_since(self.started) > PING_TIMEOUT {
            return Some("stopped answering".into());
        }
        if now.duration_since(self.last_ping) >= Duration::from_secs(1) {
            self.last_ping = now;
            self.ping_n += 1;
            let n = self.ping_n;
            self.send(&ToHost::Ping { n });
        }
        None
    }

    /// Ask the host to stop and let it finish (recorders save first) on a
    /// thread of its own; one still running after `limit` is stuck and killed.
    pub fn stop_in_background(mut self, limit: Duration) -> Option<std::thread::JoinHandle<()>> {
        self.send(&ToHost::Quit);
        self.tx = None;
        self.released = true;
        let spawned = std::thread::Builder::new().name("apricott-modhost-stop".into()).spawn(move || {
            let end = Instant::now() + limit;
            while Instant::now() < end {
                if !matches!(self.child.try_wait(), Ok(None)) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            log::warn!("mod host didn't stop in {} s: killing it", limit.as_secs());
            self.kill();
        });
        match spawned {
            Ok(h) => Some(h),
            Err(e) => {
                log::warn!("can't wait for the mod host to stop: {e}");
                None
            }
        }
    }

    pub fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Proc {
    fn drop(&mut self) {
        if !self.released {
            if let Ok(None) = self.child.try_wait() {
                self.kill();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_waits_longer_then_gives_up() {
        let mut b = Backoff::default();
        let t0 = Instant::now();
        let got: Vec<Option<u64>> = (0..5).map(|i| b.crashed(t0 + Duration::from_secs(i)).map(|d| d.as_millis() as u64)).collect();
        assert_eq!(got, vec![Some(500), Some(1000), Some(2000), Some(5000), None]);
        // crashes older than two minutes are forgotten
        let mut b = Backoff::default();
        for i in 0..4 {
            b.crashed(t0 + Duration::from_secs(i));
        }
        assert_eq!(b.crashed(t0 + Duration::from_secs(200)), Some(Duration::from_millis(500)));
        b.reset();
        assert_eq!(b.crashed(t0 + Duration::from_secs(201)), Some(Duration::from_millis(500)));
    }
}
