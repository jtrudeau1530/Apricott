//! Update checks and installs, on their own thread.

use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use apricott_common::paths::{self, free_space, io_cause};
use apricott_common::update::{self, InstallKind, Latest, Release, ServiceMode, UpdatePhase, UpdateStatus, Version};

const CURRENT: &str = env!("CARGO_PKG_VERSION");

// The release public key (ed25519). latest.json's release entry must be signed
// with it, or the check refuses it.
const RELEASE_KEY: [u8; 32] = [
    0x9e, 0xfc, 0x1e, 0x91, 0x63, 0x37, 0x37, 0x41, 0x79, 0x0d, 0x88, 0x7c, 0x7d, 0x4d, 0xb9, 0x9f,
    0xaa, 0xa3, 0xaf, 0xfa, 0xe0, 0xe4, 0x45, 0x54, 0xc1, 0x02, 0x6a, 0xa3, 0x66, 0xec, 0x3d, 0xd2,
];

// runs install.sh, checks the new service starts, rolls back if it doesn't
const INSTALL_SCRIPT: &str = include_str!("update-install.sh");

// first check this long after start (plus up to a minute), then about daily
const FIRST_CHECK: Duration = Duration::from_secs(30);
const CHECK_EVERY: Duration = Duration::from_secs(24 * 3600);
// how long the installer may run before the GUI is told
const INSTALL_TIMEOUT: Duration = Duration::from_secs(600);
const SETTINGS_FILE: &str = ".updates";

/// What the main loop asks the updater to do.
pub enum Request {
    Check,
    SetChecks(bool),
    Install(String),
    Skip(String),
}

/// Handle to the updater thread.
pub struct Updater {
    tx: Sender<Request>,
    rx: Receiver<UpdateStatus>,
}

impl Updater {
    /// Start the updater thread. Returns it with its first status.
    pub fn spawn() -> (Updater, UpdateStatus) {
        let (req_tx, req_rx) = mpsc::channel();
        let (st_tx, st_rx) = mpsc::channel();
        let mut w = Worker::new(req_rx, st_tx);
        let first = w.status.clone();
        let spawned = std::thread::Builder::new().name("apricott-updater".into()).spawn(move || w.run());
        if let Err(e) = spawned {
            log::error!("updates: can't start the updater: {e}");
        }
        (Updater { tx: req_tx, rx: st_rx }, first)
    }

    pub fn request(&self, r: Request) {
        let _ = self.tx.send(r);
    }

    /// Statuses since the last poll, oldest first.
    pub fn poll(&self) -> Vec<UpdateStatus> {
        self.rx.try_iter().collect()
    }
}

// ---- settings ----

#[derive(serde::Serialize, serde::Deserialize, Default, Debug, PartialEq)]
struct Settings {
    // None: on for the release package, off for anything else
    #[serde(default, skip_serializing_if = "Option::is_none")]
    checks: Option<bool>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    skip: String,
}

impl Settings {
    fn load() -> Settings {
        let path = apricott_common::profile::profiles_dir().join(SETTINGS_FILE);
        match std::fs::read_to_string(&path) {
            Ok(text) => toml::from_str(&text).unwrap_or_else(|e| {
                log::warn!("updates: ignoring {}: {e}", path.display());
                Settings::default()
            }),
            Err(_) => Settings::default(),
        }
    }

    fn save(&self) {
        if let Ok(text) = toml::to_string(self) {
            apricott_common::profile::write_setting(SETTINGS_FILE, &text);
        }
    }
}

// ---- where things are ----

// Downloads and the installer's log: $XDG_CACHE_HOME/apricott/updates.
fn cache_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").filter(|h| !h.is_empty()).map(|h| PathBuf::from(h).join(".cache")))?;
    Some(base.join("apricott/updates"))
}

// The release package only updates itself in place; a build from source or a
// distro package is updated the way it was installed.
fn install_kind() -> InstallKind {
    if paths::packaged_exe("apricott-service").is_some() {
        return InstallKind::Package;
    }
    let exe = std::env::current_exe().ok().and_then(|e| std::fs::canonicalize(e).ok());
    InstallKind::Other { path: exe.map(|e| e.display().to_string()).unwrap_or_default() }
}

// Read from /proc, not asked of systemctl: install.sh stops apricott.service,
// so a wrong answer here would stop the installer along with this process.
fn service_mode() -> ServiceMode {
    let in_unit = std::fs::read_to_string("/proc/self/cgroup").is_ok_and(|c| c.lines().any(|l| l.ends_with("/apricott.service")));
    if in_unit {
        return ServiceMode::Systemd;
    }
    let systemd = Command::new("systemctl").args(["--user", "show-environment"]).stdout(Stdio::null()).stderr(Stdio::null()).status();
    if systemd.is_ok_and(|s| s.success()) {
        ServiceMode::ByHand
    } else {
        ServiceMode::NoSystemd
    }
}

// A systemd service other than apricott.service this process runs in.
fn foreign_unit() -> Option<String> {
    let cgroup = std::fs::read_to_string("/proc/self/cgroup").ok()?;
    let unit = cgroup.lines().filter_map(|l| l.rsplit('/').next()).find(|u| u.ends_with(".service"))?;
    // desktop autostart units outlive their main process, so they're fine
    (unit != "apricott.service" && !unit.ends_with("@autostart.service")).then(|| unit.to_string())
}

// True while a systemd user unit is running or starting.
fn unit_active(unit: &str) -> bool {
    let out = Command::new("systemctl").args(["--user", "is-active", unit]).stderr(Stdio::null()).output();
    out.is_ok_and(|o| matches!(String::from_utf8_lossy(&o.stdout).trim(), "active" | "activating" | "reloading"))
}

// The pid of an installer still running from an earlier try, even one
// started before this service did.
fn installer_running(dir: &Path) -> Option<u32> {
    let pid: u32 = std::fs::read_to_string(dir.join("running")).ok()?.trim().parse().ok()?;
    let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    cmdline.split(|b| *b == 0).any(|a| a == b"apricott-update").then_some(pid)
}

// ---- worker ----

struct Worker {
    rx: Receiver<Request>,
    tx: Sender<UpdateStatus>,
    status: UpdateStatus,
    settings: Settings,
    url: String,
    latest: Option<Latest>,
    next_check: Option<Instant>,
}

// what to watch while the installer runs
enum Installer {
    Unit(String),
    Child(Child),
}

impl Worker {
    fn new(rx: Receiver<Request>, tx: Sender<UpdateStatus>) -> Worker {
        // for tests only: a local server
        let url = match std::env::var("APRICOTT_UPDATE_URL") {
            Ok(u) if update::is_loopback(&u) => {
                log::warn!("updates: checking {u} (APRICOTT_UPDATE_URL, for testing)");
                u
            }
            Ok(u) if !u.is_empty() => {
                log::warn!("updates: ignoring APRICOTT_UPDATE_URL={u}: only a server on this machine is allowed");
                update::LATEST_URL.to_string()
            }
            _ => update::LATEST_URL.to_string(),
        };
        let settings = Settings::load();
        let install = install_kind();
        let checks_on = settings.checks.unwrap_or(install == InstallKind::Package);
        let phase = take_result(true).unwrap_or_default();
        let status = UpdateStatus {
            current: CURRENT.into(),
            install,
            mode: service_mode(),
            cache: cache_dir().map(|d| d.display().to_string()).unwrap_or_default(),
            checks_on,
            skipped: settings.skip.clone(),
            phase,
            ..Default::default()
        };
        let next_check = checks_on.then(|| Instant::now() + FIRST_CHECK + jitter(60));
        Worker { rx, tx, status, settings, url, latest: None, next_check }
    }

    fn run(&mut self) {
        loop {
            let wait = self.next_check.map(|t| t.saturating_duration_since(Instant::now())).unwrap_or(Duration::from_secs(3600));
            match self.rx.recv_timeout(wait) {
                Ok(r) => self.handle(r),
                Err(RecvTimeoutError::Timeout) => {
                    if self.next_check.is_some_and(|t| t <= Instant::now()) {
                        self.check(false);
                    }
                }
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    fn handle(&mut self, r: Request) {
        match r {
            Request::Check => self.check(true),
            Request::SetChecks(on) => {
                self.settings.checks = Some(on);
                self.settings.save();
                self.status.checks_on = on;
                self.next_check = on.then(|| Instant::now() + FIRST_CHECK + jitter(60));
                self.send();
            }
            Request::Skip(version) => {
                self.settings.skip = version.clone();
                self.settings.save();
                self.status.skipped = version;
                self.send();
            }
            Request::Install(version) => {
                let release = self.latest.as_ref().map(|l| l.release(CURRENT));
                if let Err(message) = self.install(&version) {
                    log::error!("updates: {message}");
                    // the unpacked copy is only for this attempt
                    if let Some(dir) = cache_dir().filter(|d| installer_running(d).is_none()) {
                        let _ = std::fs::remove_dir_all(dir.join("stage"));
                    }
                    self.set(UpdatePhase::Failed { version, release, message });
                }
            }
        }
    }

    fn send(&self) {
        let _ = self.tx.send(self.status.clone());
    }

    fn set(&mut self, phase: UpdatePhase) {
        self.status.phase = phase;
        self.send();
    }

    // ---- check ----

    fn check(&mut self, manual: bool) {
        if self.status.checks_on {
            self.next_check = Some(Instant::now() + CHECK_EVERY - Duration::from_secs(3600) + jitter(7200));
        }
        if self.status.phase.busy() {
            // answer, so Check now doesn't hang
            if manual {
                self.send();
            }
            return;
        }
        self.status.manual = manual;
        if manual {
            self.status.checking = true;
            self.send();
        }
        let found = fetch_latest(&self.url);
        self.status.checking = false;
        match found {
            Ok(latest) => {
                let newer = update::is_newer(&latest.version, CURRENT);
                log::info!("updates: latest is {}{}", latest.version, if newer { "" } else { " (up to date)" });
                self.status.check_error.clear();
                let phase = after_check(&self.status.phase, newer.then(|| latest.release(CURRENT)));
                self.latest = newer.then_some(latest);
                self.set(phase);
            }
            Err(message) => {
                // automatic checks fail quietly; what's on offer stays
                log::info!("updates: check failed: {message}");
                if manual {
                    self.status.check_error = format!("Couldn't check for updates: {message}.");
                    self.send();
                }
            }
        }
    }

    // ---- install ----

    fn install(&mut self, version: &str) -> Result<(), String> {
        if self.status.phase.busy() {
            return Ok(());
        }
        let dir = cache_dir().ok_or("No cache folder ($HOME isn't set).")?;
        if let Some(pid) = installer_running(&dir) {
            return Err(format!("An earlier update is still being installed (process {pid}). The installer's log is in {}.", dir.join("install.log").display()));
        }
        let latest = self.latest.clone().filter(|l| l.version == version).ok_or("That update isn't on offer any more. Check for updates again.")?;
        if !update::is_newer(&latest.version, CURRENT) {
            return Err(format!("{} isn't newer than {CURRENT}.", latest.version));
        }
        let release = latest.release(CURRENT);
        if release.manual_only {
            return Err(format!("Apricott {CURRENT} can't install {} by itself. Download it from {}.", latest.version, update::DOWNLOAD_PAGE));
        }
        if self.status.install != InstallKind::Package {
            return Err("This copy of Apricott wasn't installed from the release package, so it can't update itself.".into());
        }
        // stopping the old service would stop that unit, and the installer with it
        if let Some(unit) = foreign_unit() {
            return Err(format!("This service runs inside {unit}, so it can't update itself. Install the update by hand."));
        }
        let dest = paths::package_dir().ok_or("No home folder ($HOME isn't set).")?;
        std::fs::create_dir_all(&dir).map_err(|e| format!("Can't create {}: {}", dir.display(), io_cause(&e)))?;
        prune(&dir, &latest.version);
        log::info!("updates: installing {} from {}", latest.version, latest.url);

        // the package and its unpacked copy (about 2.7 times its size), with room to spare
        let need = latest.size.saturating_mul(5);
        if free_space(&dir).is_some_and(|free| free < need) {
            return Err(format!("Not enough free space in {}: the update needs about {}.", dir.display(), update::size_text(need)));
        }

        let tarball = dir.join(update::package_name(&latest.version));
        if !already_downloaded(&tarball, &latest) {
            self.download(&latest, &release, &tarball)?;
        }
        self.set(UpdatePhase::Verifying(release.clone()));
        let pkg = unpack(&tarball, &dir.join("stage"), &latest.version)?;

        // install.sh's new copy, and the installed one kept until the new one runs
        let need = (dir_size(&pkg) + dir_size(&dest)).saturating_mul(11) / 10;
        let opt = dest.parent().unwrap_or(&dest);
        if free_space(opt).is_some_and(|free| free < need) {
            return Err(format!("Not enough free space in {}: installing needs about {}.", opt.display(), update::size_text(need)));
        }
        self.set(UpdatePhase::Installing(release.clone()));
        self.run_installer(&pkg, &dir, &dest, &release)
    }

    fn download(&mut self, latest: &Latest, release: &Release, dest: &Path) -> Result<(), String> {
        let part = dest.with_extension("gz.part");
        let r = self.download_to(latest, release, &part);
        if let Err(e) = r {
            let _ = std::fs::remove_file(&part);
            return Err(e);
        }
        std::fs::rename(&part, dest).map_err(|e| format!("Can't save {}: {}", dest.display(), io_cause(&e)))
    }

    fn download_to(&mut self, latest: &Latest, release: &Release, part: &Path) -> Result<(), String> {
        self.set(UpdatePhase::Downloading { release: release.clone(), done: 0 });
        let resp = agent(&latest.url, Duration::from_secs(30 * 60)).get(&latest.url).call().map_err(|e| format!("Couldn't download it: {}.", net_error(&e)))?;
        if let Some(n) = resp.body().content_length() {
            if n != latest.size {
                return Err(format!("The server offers {} bytes, but latest.json says {}.", n, latest.size));
            }
        }
        let mut body = resp.into_body().into_with_config().limit(latest.size + 1).reader();
        let mut file = std::fs::File::create(part).map_err(|e| format!("Can't write {}: {}", part.display(), io_cause(&e)))?;
        let mut sha = aws_lc_rs::digest::Context::new(&aws_lc_rs::digest::SHA256);
        let mut buf = vec![0u8; 64 << 10];
        let mut done = 0u64;
        let mut shown = Instant::now();
        loop {
            let n = match body.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(format!("Couldn't download it: {}.", io_cause(&e))),
            };
            done += n as u64;
            if done > latest.size {
                return Err(format!("The download is bigger than latest.json says ({} bytes).", latest.size));
            }
            file.write_all(&buf[..n]).map_err(|e| format!("Can't write {}: {}", part.display(), io_cause(&e)))?;
            sha.update(&buf[..n]);
            if shown.elapsed() >= Duration::from_millis(250) {
                shown = Instant::now();
                self.set(UpdatePhase::Downloading { release: release.clone(), done });
            }
        }
        file.sync_all().map_err(|e| format!("Can't write {}: {}", part.display(), io_cause(&e)))?;
        if done != latest.size {
            return Err(format!("The download stopped early ({done} of {} bytes).", latest.size));
        }
        let got = hex(sha.finish().as_ref());
        if !got.eq_ignore_ascii_case(&latest.sha256) {
            log::warn!("updates: {} has sha256 {got}, latest.json says {}", part.display(), latest.sha256);
            return Err("The download's SHA-256 checksum doesn't match. Nothing was installed.".into());
        }
        log::info!("updates: downloaded {} ({done} bytes, checksum ok)", part.display());
        Ok(())
    }

    // The script keeps the installed copy, runs install.sh, starts the new
    // service and puts the old one back if it doesn't answer. Under systemd it
    // runs in its own unit, because install.sh stops apricott.service.
    fn run_installer(&mut self, pkg: &Path, dir: &Path, dest: &Path, release: &Release) -> Result<(), String> {
        let version = release.version.as_str();
        let log_path = dir.join("install.log");
        let _ = std::fs::remove_file(dir.join("result"));
        let mode = if self.status.mode == ServiceMode::Systemd { "systemd" } else { "plain" };
        let mut args: Vec<std::ffi::OsString> = vec!["apricott-update".into(), mode.into(), pkg.into(), dir.into(), version.into(), dest.into()];
        args.push(std::process::id().to_string().into());
        // a hand-run service starts again with the same options
        args.extend(std::env::args_os().skip(1));

        let mut installer = if mode == "systemd" {
            let unit = format!("apricott-update-{}-{}", std::process::id(), now_secs());
            // systemd expands $ in a unit's command line ($$ is a plain $)
            let esc = |s: &std::ffi::OsStr| s.to_string_lossy().replace('$', "$$");
            let out = Command::new("systemd-run")
                .args(["--user", "--collect", "--quiet", "--unit", &unit, "--description", "Apricott update", "/usr/bin/env", "bash", "-c"])
                .arg(INSTALL_SCRIPT.replace('$', "$$"))
                .args(args.iter().map(|a| esc(a)))
                .stdin(Stdio::null())
                .output()
                .map_err(|e| format!("Can't start the installer (systemd-run): {}", io_cause(&e)))?;
            if !out.status.success() {
                return Err(format!("Can't start the installer: {}", String::from_utf8_lossy(&out.stderr).trim()));
            }
            log::info!("updates: installer running as {unit}.service; log in {}", log_path.display());
            Installer::Unit(unit)
        } else {
            // its own process group, so it outlives this service when the
            // script stops it; the new service gets this one's stdout/stderr
            let child = Command::new("bash")
                .arg("-c")
                .arg(INSTALL_SCRIPT)
                .args(&args)
                .stdin(Stdio::null())
                .process_group(0)
                .spawn()
                .map_err(|e| format!("Can't start the installer: {}", io_cause(&e)))?;
            log::info!("updates: installer running as process {}; log in {}", child.id(), log_path.display());
            Installer::Child(child)
        };

        // on success the script stops this service; anything else comes back here
        let until = Instant::now() + INSTALL_TIMEOUT;
        loop {
            let running = match &mut installer {
                Installer::Unit(unit) => unit_active(unit),
                Installer::Child(child) => matches!(child.try_wait(), Ok(None)),
            };
            if let Some(mut phase) = take_result(false) {
                // it can be tried again
                if let UpdatePhase::Failed { release: r @ None, .. } = &mut phase {
                    *r = Some(release.clone());
                }
                self.set(phase);
                return Ok(());
            }
            if !running {
                return Err(format!("The installer stopped without a result. The log is in {}.", log_path.display()));
            }
            if Instant::now() >= until {
                // no Try again: install() refuses while it still runs
                self.set(UpdatePhase::Failed {
                    version: version.to_string(),
                    release: None,
                    message: format!("The installer is taking too long. The log is in {}.", log_path.display()),
                });
                return Ok(());
            }
            match self.rx.recv_timeout(Duration::from_secs(1)) {
                Ok(Request::SetChecks(on)) => self.handle(Request::SetChecks(on)),
                Ok(Request::Skip(v)) => self.handle(Request::Skip(v)),
                // answer, so Check now doesn't hang
                Ok(Request::Check) => self.send(),
                Ok(Request::Install(_)) | Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
            }
        }
    }
}

// The phase after a check that found `newer` (None: up to date).
fn after_check(phase: &UpdatePhase, newer: Option<Release>) -> UpdatePhase {
    match (phase, newer) {
        // keep what the last install said until there's something to act on
        (UpdatePhase::Installed { .. }, None) => phase.clone(),
        // the version that failed to install can be tried again
        (UpdatePhase::Failed { version, message, .. }, Some(r)) if *version == r.version => {
            UpdatePhase::Failed { version: version.clone(), release: Some(r), message: message.clone() }
        }
        (_, Some(r)) => UpdatePhase::Available(r),
        (_, None) => UpdatePhase::UpToDate,
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn jitter(max_secs: u64) -> Duration {
    // no rand crate: the clock's nanoseconds are random enough to spread checks
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos() as u64).unwrap_or(0);
    Duration::from_secs(n % max_secs.max(1))
}

// ---- network ----

fn agent(url: &str, timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .user_agent(format!("Apricott/{CURRENT}"))
        // plain http only for a local test server, which needs no redirects
        .https_only(!update::is_loopback(url))
        .max_redirects(if update::is_loopback(url) { 0 } else { 5 })
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_global(Some(timeout))
        .build()
        .new_agent()
}

fn fetch_latest(url: &str) -> Result<Latest, String> {
    let resp = agent(url, Duration::from_secs(30)).get(url).call().map_err(|e| net_error(&e))?;
    let mut body = resp.into_body();
    let text = body.with_config().limit(64 << 10).read_to_string().map_err(|e| net_error(&e))?;
    read_latest(&text, url, &RELEASE_KEY)
}

// The release entry in latest.json, read only once its signature checks out.
// The package's SHA-256 is in it, so the download is covered too.
fn read_latest(json: &str, from: &str, key: &[u8; 32]) -> Result<Latest, String> {
    let signed = update::Signed::parse(json)?;
    if !signature_ok(&signed.message(), &signed.signature, key) {
        return Err("latest.json isn't signed with the release key".into());
    }
    Latest::parse(&signed.release, from)
}

// Short cause for the GUI.
fn net_error(e: &ureq::Error) -> String {
    match e {
        ureq::Error::StatusCode(code) => format!("the server answered {code}"),
        ureq::Error::HostNotFound => "no network, or the server's name can't be found".into(),
        ureq::Error::ConnectionFailed => "can't connect to the server".into(),
        ureq::Error::Timeout(_) => "the server took too long".into(),
        ureq::Error::Io(io) => io_cause(io),
        other => other.to_string(),
    }
}

// ---- files ----

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut f = std::fs::File::open(path)?;
    let mut sha = aws_lc_rs::digest::Context::new(&aws_lc_rs::digest::SHA256);
    let mut buf = vec![0u8; 64 << 10];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        sha.update(&buf[..n]);
    }
    Ok(hex(sha.finish().as_ref()))
}

// a package downloaded and checked before (a retry after a failed install)
fn already_downloaded(path: &Path, latest: &Latest) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.len() == latest.size) && sha256_file(path).is_ok_and(|s| s.eq_ignore_ascii_case(&latest.sha256))
}

fn signature_ok(message: &[u8], sig_hex: &str, key: &[u8; 32]) -> bool {
    let Some(sig) = unhex(sig_hex) else { return false };
    aws_lc_rs::signature::UnparsedPublicKey::new(&aws_lc_rs::signature::ED25519, key).verify(message, &sig).is_ok()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) || s.is_empty() {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}

// Unpack into a fresh `stage` and check it's the package it claims to be.
fn unpack(tarball: &Path, stage: &Path, version: &str) -> Result<PathBuf, String> {
    let _ = std::fs::remove_dir_all(stage);
    std::fs::create_dir_all(stage).map_err(|e| format!("Can't create {}: {}", stage.display(), io_cause(&e)))?;
    let out = Command::new("tar")
        .arg("-xzf")
        .arg(tarball)
        .arg("-C")
        .arg(stage)
        .arg("--no-same-owner")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Can't run tar: {}", io_cause(&e)))?;
    if !out.status.success() {
        return Err(format!("Can't unpack the package: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    let pkg = stage.join(update::package_dir(version));
    let found = std::fs::read_to_string(pkg.join("VERSION")).unwrap_or_default();
    if found.trim() != version || !pkg.join("install.sh").is_file() {
        return Err(format!("The download isn't the Apricott {version} package."));
    }
    // the new service must run here before anything is replaced
    let out = Command::new(pkg.join("bin/apricott-service")).arg("--version").stdin(Stdio::null()).output();
    match out {
        Ok(o) if o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == format!("apricott-service {version}") => Ok(pkg),
        Ok(o) => Err(format!("Apricott {version} can't run on this system: {}", String::from_utf8_lossy(&o.stderr).trim())),
        Err(e) => Err(format!("Apricott {version} can't run on this system: {}", io_cause(&e))),
    }
}

// Bytes in the files under `path`.
fn dir_size(path: &Path) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(path) else { return 0 };
    if !meta.is_dir() {
        return meta.len();
    }
    std::fs::read_dir(path).map(|rd| rd.flatten().map(|e| dir_size(&e.path())).sum()).unwrap_or(0)
}

// Other versions' downloads, left by failed or replaced updates.
fn prune(dir: &Path, keep: &str) {
    let keep = update::package_name(keep);
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let package = name.starts_with("apricott-") && (name.ends_with(".tar.gz") || name.ends_with(".tar.gz.part"));
        if package && name != keep {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

// What an installer left for this service ("CODE VERSION"), read once.
// The success code is for the new service, so the old one can leave it.
fn take_result(success_too: bool) -> Option<UpdatePhase> {
    let dir = cache_dir()?;
    let text = std::fs::read_to_string(dir.join("result")).ok()?;
    let (code, version) = text.trim().split_once(' ')?;
    if code == "0" && !success_too {
        return None;
    }
    let _ = std::fs::remove_file(dir.join("result"));
    let _ = std::fs::remove_dir_all(dir.join("stage"));
    let log_path = dir.join("install.log");
    let failed = |message: String| Some(UpdatePhase::Failed { version: version.to_string(), release: None, message });
    let same = Version::parse(version).is_some_and(|v| Some(v) == Version::parse(CURRENT));
    match code {
        "0" if same => {
            log::info!("updates: now running {version}");
            let _ = std::fs::remove_file(dir.join(update::package_name(version)));
            Some(UpdatePhase::Installed { version: version.to_string() })
        }
        "0" => failed(format!("Apricott {version} was installed, but the service still runs {CURRENT}. {}", restart_hint())),
        "R" => failed(format!("Apricott {version} was installed but didn't start, so {CURRENT} was put back. The installer's log is in {}.", log_path.display())),
        "90" => failed(format!("Couldn't keep a copy of the installed version, so nothing was changed. The installer's log is in {}.", log_path.display())),
        "92" => failed(format!(
            "Apricott {version} didn't install or start properly, and the previous version couldn't be put back. Installed now: {}. The installer's log is in {}.",
            paths::package_dir().and_then(|d| std::fs::read_to_string(d.join("VERSION")).ok()).map(|v| v.trim().to_string()).unwrap_or_else(|| "unknown".into()),
            log_path.display()
        )),
        "91" => failed(format!("Another update was still being installed, so nothing was changed. The installer's log is in {}.", log_path.display())),
        _ => failed(installer_failed(version, &log_path)),
    }
}

// How to restart the service, for this setup.
fn restart_hint() -> &'static str {
    if service_mode() == ServiceMode::Systemd {
        "Restart it: systemctl --user restart apricott"
    } else {
        "Restart the Apricott service."
    }
}

// The installer's own ERROR line, if it printed one.
fn installer_failed(version: &str, log_path: &Path) -> String {
    let log = std::fs::read_to_string(log_path).unwrap_or_default();
    let why = log.lines().rev().find_map(|l| l.strip_prefix("ERROR: ")).map(|w| format!(": {w}")).unwrap_or_default();
    let back = if log.contains("==> updater: put back") { format!(" {CURRENT} was put back.") } else { String::new() };
    format!("The installer for {version} stopped{why}.{back} The log is in {}.", log_path.display())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rel(v: &str) -> Release {
        Release { version: v.into(), date: String::new(), notes: String::new(), size: 1, host: String::new(), manual_only: false }
    }

    #[test]
    fn checks_move_the_phase_on() {
        assert_eq!(after_check(&UpdatePhase::Idle, None), UpdatePhase::UpToDate);
        assert_eq!(after_check(&UpdatePhase::Idle, Some(rel("0.3.0"))), UpdatePhase::Available(rel("0.3.0")));
        assert_eq!(after_check(&UpdatePhase::Available(rel("0.3.0")), Some(rel("0.3.1"))), UpdatePhase::Available(rel("0.3.1")));
        // just updated: stays on show until something newer comes
        let installed = UpdatePhase::Installed { version: "0.2.2".into() };
        assert_eq!(after_check(&installed, None), installed);
        assert_eq!(after_check(&installed, Some(rel("0.3.0"))), UpdatePhase::Available(rel("0.3.0")));
        // a failed install keeps its message and can be tried again
        let failed = |release| UpdatePhase::Failed { version: "0.3.0".into(), release, message: "The installer for 0.3.0 stopped.".into() };
        assert_eq!(after_check(&failed(None), Some(rel("0.3.0"))), failed(Some(rel("0.3.0"))));
        assert_eq!(after_check(&failed(Some(rel("0.3.0"))), Some(rel("0.3.0"))), failed(Some(rel("0.3.0"))));
        // Try again is only for the version that failed
        assert_eq!(after_check(&failed(None), Some(rel("0.3.1"))), UpdatePhase::Available(rel("0.3.1")));
        assert_eq!(after_check(&failed(None), None), UpdatePhase::UpToDate);
    }

    #[test]
    fn busy_phases_block_new_work() {
        assert!(UpdatePhase::Downloading { release: rel("1.0"), done: 0 }.busy());
        assert!(UpdatePhase::Installing(rel("1.0")).busy());
        assert!(!UpdatePhase::Available(rel("1.0")).busy());
        assert!(!UpdatePhase::Failed { version: String::new(), release: None, message: String::new() }.busy());
    }

    #[test]
    fn checksums_and_hex() {
        let dir = std::env::temp_dir().join(format!("apricott-updater-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("pkg");
        std::fs::write(&f, b"abc").unwrap();
        assert_eq!(sha256_file(&f).unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        let mut l = Latest {
            version: "0.3.0".into(),
            date: String::new(),
            notes: String::new(),
            url: String::new(),
            size: 3,
            sha256: "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD".into(),
            min_self_update: String::new(),
        };
        assert!(already_downloaded(&f, &l));
        l.size = 4;
        assert!(!already_downloaded(&f, &l));
        l.size = 3;
        l.sha256 = "0".repeat(64);
        assert!(!already_downloaded(&f, &l));
        assert_eq!(unhex("00ff10"), Some(vec![0, 255, 16]));
        assert_eq!(unhex("0"), None);
        assert_eq!(unhex("zz"), None);
        assert_eq!(unhex(""), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    // a throwaway key pair, never the release key
    fn test_key() -> (aws_lc_rs::signature::Ed25519KeyPair, [u8; 32]) {
        use aws_lc_rs::signature::KeyPair;
        let rng = aws_lc_rs::rand::SystemRandom::new();
        let doc = aws_lc_rs::signature::Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        let pair = aws_lc_rs::signature::Ed25519KeyPair::from_pkcs8(doc.as_ref()).unwrap();
        let key = pair.public_key().as_ref().try_into().unwrap();
        (pair, key)
    }

    // latest.json with `entry` signed by `pair`
    fn signed(entry: &str, pair: &aws_lc_rs::signature::Ed25519KeyPair) -> String {
        let sig = hex(pair.sign(&[update::SIGNED_PREFIX, entry.as_bytes()].concat()).as_ref());
        serde_json::json!({"format": 1, "release": entry, "signature": sig}).to_string()
    }

    const ENTRY: &str = r#"{"version":"0.3.1","date":"2026-12-28","notes":"Fixes.","url":"https://getapricott.net/downloads/apricott-0.3.1-x86_64-linux.tar.gz","size":18162662,"sha256":"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"}"#;

    #[test]
    fn signatures_are_checked() {
        let (pair, key) = test_key();
        let l = read_latest(&signed(ENTRY, &pair), update::LATEST_URL, &key).unwrap();
        assert_eq!((l.version.as_str(), l.size), ("0.3.1", 18162662));
        // the release key takes neither a test key's signature nor none
        assert!(read_latest(&signed(ENTRY, &pair), update::LATEST_URL, &RELEASE_KEY).is_err());
        let file = |sig: &str| serde_json::json!({"format": 1, "release": ENTRY, "signature": sig}).to_string();
        for sig in ["", "zz", "0", &"00".repeat(64)] {
            let e = read_latest(&file(sig), update::LATEST_URL, &key).unwrap_err();
            assert_eq!(e, "latest.json isn't signed with the release key");
        }
        let (other, _) = test_key();
        assert!(read_latest(&signed(ENTRY, &other), update::LATEST_URL, &key).is_err());
        // a signature over the entry alone, without the prefix
        let bare = serde_json::json!({"format": 1, "release": ENTRY, "signature": hex(pair.sign(ENTRY.as_bytes()).as_ref())}).to_string();
        assert!(read_latest(&bare, update::LATEST_URL, &key).is_err());
    }

    #[test]
    fn the_whole_entry_is_signed() {
        let (pair, key) = test_key();
        let good = signed(ENTRY, &pair);
        let sig = serde_json::from_str::<serde_json::Value>(&good).unwrap()["signature"].as_str().unwrap().to_string();
        for (from, to) in [
            ("0.3.1\",", "0.3.2\","),
            ("getapricott.net", "getapricott.net.evil.example"),
            // one byte
            ("Fixes.", "Fixes!"),
            // same fields, other spacing
            ("\"date\":", "\"date\": "),
        ] {
            let tampered = ENTRY.replacen(from, to, 1);
            assert_ne!(tampered, ENTRY, "{from}");
            let file = serde_json::json!({"format": 1, "release": tampered, "signature": sig}).to_string();
            assert!(read_latest(&file, update::LATEST_URL, &key).is_err(), "accepted {tampered}");
        }
        // fields beside the signed entry aren't read
        let mut v: serde_json::Value = serde_json::from_str(&good).unwrap();
        v["version"] = "9.9.9".into();
        assert_eq!(read_latest(&v.to_string(), update::LATEST_URL, &key).unwrap().version, "0.3.1");
        // signed fields at the top, with no release entry, are refused
        let old = ENTRY.replacen('}', &format!(r#","signature":"{sig}"}}"#), 1);
        assert!(read_latest(&old, update::LATEST_URL, &key).is_err());
    }

    #[test]
    fn a_signed_entry_is_still_checked() {
        let (pair, key) = test_key();
        // signed, but it points at plain http
        let entry = ENTRY.replace("https://getapricott.net", "http://getapricott.net");
        assert!(read_latest(&signed(&entry, &pair), update::LATEST_URL, &key).is_err());
        assert!(read_latest(&signed("not json", &pair), update::LATEST_URL, &key).is_err());
    }

    #[test]
    fn installer_errors_are_quoted() {
        let dir = std::env::temp_dir().join(format!("apricott-updater-log-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("install.log");
        std::fs::write(&log, "==> Installing\nToo old: PipeWire 1.0\nERROR: this system's PipeWire is too old\n").unwrap();
        let m = installer_failed("0.3.0", &log);
        assert!(m.starts_with("The installer for 0.3.0 stopped: this system's PipeWire is too old."), "{m}");
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(installer_failed("0.3.0", &log).starts_with("The installer for 0.3.0 stopped. The log"));
    }

    #[test]
    fn old_downloads_are_pruned() {
        let dir = std::env::temp_dir().join(format!("apricott-updater-prune-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for f in ["apricott-0.3.0-x86_64-linux.tar.gz", "apricott-0.3.1-x86_64-linux.tar.gz", "apricott-0.3.1-x86_64-linux.tar.gz.part", "install.log"] {
            std::fs::write(dir.join(f), b"x").unwrap();
        }
        prune(&dir, "0.3.1");
        let mut left: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, ["apricott-0.3.1-x86_64-linux.tar.gz", "install.log"]);
        assert_eq!(dir_size(&dir), 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_running_installer_is_found_by_its_name() {
        let dir = std::env::temp_dir().join(format!("apricott-updater-running-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut child = fake_installer(&dir);
        assert_eq!(installer_running(&dir), Some(child.id()));
        // some other process with that pid isn't it
        std::fs::write(dir.join("running"), std::process::id().to_string()).unwrap();
        assert_eq!(installer_running(&dir), None);
        child.kill().unwrap();
        child.wait().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    // a process called apricott-update, written to `dir`/running
    fn fake_installer(dir: &Path) -> Child {
        let child = Command::new("bash").args(["-c", "sleep 5; true", "apricott-update"]).spawn().unwrap();
        std::fs::write(dir.join("running"), child.id().to_string()).unwrap();
        // until bash has started, the pid still shows this test's command line
        let until = Instant::now() + Duration::from_secs(5);
        while installer_running(dir).is_none() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        child
    }

    #[test]
    fn settings_file_round_trips() {
        let s = Settings { checks: Some(false), skip: "0.3.0".into() };
        let text = toml::to_string(&s).unwrap();
        assert_eq!(toml::from_str::<Settings>(&text).unwrap(), s);
        assert_eq!(toml::from_str::<Settings>("").unwrap(), Settings::default());
    }

    // ---- the installer script ----

    // install.sh that puts the package in DEST, then exits with `code`
    const REPLACES: &str = "rm -rf \"$FAKE_DEST\" && cp -a \"${0%/*}\" \"$FAKE_DEST\"; exit";

    // DEST has 0.2.2, whose service never answers a ping; the package has 0.3.0
    // and `install` as its install.sh. Only cp's copies and a link get exec'd,
    // never a file this process just wrote (ETXTBSY, see the fake mod host)
    fn installer_rig(name: &str, install: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("apricott-updater-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for (dir, version, install, service) in [
            ("dest", "0.2.2", "exit 0", "[ \"$1\" = --ping ] && exit 1\nexit 0"),
            ("pkg", "0.3.0", install, "exit 0"),
        ] {
            let d = root.join(dir);
            std::fs::create_dir_all(d.join("bin")).unwrap();
            std::fs::write(d.join("VERSION"), version).unwrap();
            std::fs::write(d.join("install.sh"), format!("{install}\n")).unwrap();
            let exe = d.join("bin/apricott-service");
            std::fs::write(&exe, format!("#!/bin/sh\n{service}\n")).unwrap();
            std::fs::set_permissions(&exe, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        }
        // no systemd
        std::fs::create_dir_all(root.join("path")).unwrap();
        std::os::unix::fs::symlink("/bin/false", root.join("path/systemctl")).unwrap();
        std::fs::create_dir_all(root.join("cache")).unwrap();
        root
    }

    // runs the script as a hand-run service would; returns the result file
    fn run_script(root: &Path) -> String {
        // the old service, reaped here so the script sees it go
        let old = Command::new("sleep").arg("30").spawn().unwrap();
        let old_pid = old.id();
        let reaper = std::thread::spawn(move || {
            let mut old = old;
            old.wait()
        });
        let path = format!("{}:{}", root.join("path").display(), std::env::var("PATH").unwrap_or_default());
        let status = Command::new("bash")
            .arg("-c")
            .arg(INSTALL_SCRIPT)
            .args(["apricott-update", "plain"])
            .args([root.join("pkg"), root.join("cache")])
            .arg("0.3.0")
            .arg(root.join("dest"))
            .arg(old_pid.to_string())
            .env("PATH", path)
            .env("FAKE_DEST", root.join("dest"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert!(status.code().is_some());
        let _ = Command::new("kill").arg(old_pid.to_string()).stderr(Stdio::null()).status();
        reaper.join().unwrap().unwrap();
        std::fs::read_to_string(root.join("cache/result")).unwrap_or_default()
    }

    fn version_in(root: &Path) -> String {
        std::fs::read_to_string(root.join("dest/VERSION")).unwrap_or_default()
    }

    #[test]
    fn a_failed_install_leaves_the_old_version() {
        // stopped before touching DEST
        let root = installer_rig("early", "exit 1");
        assert_eq!(run_script(&root), "1 0.3.0\n");
        assert_eq!(version_in(&root), "0.2.2");
        assert!(!root.join("dest.previous").exists());
        std::fs::remove_dir_all(&root).unwrap();

        // stopped after replacing DEST: the kept copy goes back
        let root = installer_rig("late", &format!("{REPLACES} 1"));
        assert_eq!(run_script(&root), "1 0.3.0\n");
        assert_eq!(version_in(&root), "0.2.2");
        assert!(std::fs::read_to_string(root.join("cache/install.log")).unwrap().contains("==> updater: put back 0.2.2"));
        assert!(!root.join("dest.previous").exists() && !root.join("dest.failed").exists());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_new_service_that_doesnt_answer_is_rolled_back() {
        let root = installer_rig("rollback", &format!("{REPLACES} 0"));
        assert_eq!(run_script(&root), "R 0.3.0\n");
        assert_eq!(version_in(&root), "0.2.2");
        assert!(!root.join("dest.previous").exists() && !root.join("dest.failed").exists());
        std::fs::remove_dir_all(&root).unwrap();

        // the kept copy isn't whole: the new version stays
        let root = installer_rig("no-copy", &format!("{REPLACES} 0"));
        std::fs::remove_file(root.join("dest/install.sh")).unwrap();
        assert_eq!(run_script(&root), "92 0.3.0\n");
        assert_eq!(version_in(&root), "0.3.0");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_second_installer_changes_nothing() {
        let root = installer_rig("second", &format!("{REPLACES} 0"));
        let mut other = fake_installer(&root.join("cache"));
        assert_eq!(run_script(&root), "91 0.3.0\n");
        assert_eq!(version_in(&root), "0.2.2");
        assert!(!root.join("dest.previous").exists());
        other.kill().unwrap();
        other.wait().unwrap();
        std::fs::remove_dir_all(&root).unwrap();
    }
}
