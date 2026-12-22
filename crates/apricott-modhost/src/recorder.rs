//! Recorder: the realtime `recorder` block feeds a writer thread through a ring.

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use apricott_common::paths::{free_space, free_text};
use apricott_mod::dsp::engine::{Block, Ctx};
use apricott_mod::hostproto::StatusValue;
use rtrb::{Consumer, Producer, RingBuffer};

const GIB: u64 = 1 << 30;
const MIB: u64 = 1 << 20;
// WAV sizes are 32-bit: roll over well before 4 GiB
const MAX_WAV: u64 = 4 * GIB - 64 * MIB;

// writer states
const READY: u8 = 0;
const REC: u8 = 1;
const STOPPING: u8 = 2;
const DISK_LOW: u8 = 3;
const FAILED: u8 = 4;

/// Sample format of the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Wav16,
    Wav24,
    Wav32f,
}

impl Format {
    /// From the `format` choice index.
    pub fn from_index(i: f32) -> Format {
        match i.round() as i64 {
            0 => Format::Wav16,
            2 => Format::Wav32f,
            _ => Format::Wav24,
        }
    }

    fn bytes(self) -> u64 {
        match self {
            Format::Wav16 => 2,
            Format::Wav24 => 3,
            Format::Wav32f => 4,
        }
    }

    fn spec(self, channels: u16, rate: u32) -> hound::WavSpec {
        let (bits, sample_format) = match self {
            Format::Wav16 => (16, hound::SampleFormat::Int),
            Format::Wav24 => (24, hound::SampleFormat::Int),
            Format::Wav32f => (32, hound::SampleFormat::Float),
        };
        hound::WavSpec { channels, sample_rate: rate, bits_per_sample: bits, sample_format }
    }
}

/// Free-space and size limits; lowered by tests.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Free bytes needed to start and to keep going. None: 1 GiB (and 10
    /// minutes at the chosen format) to start, 512 MiB to keep going.
    pub min_free: Option<u64>,
    /// A file rolls over to the next part before this size.
    pub max_file: u64,
}

impl Limits {
    /// The defaults, or `APRICOTT_MODKIT_MIN_FREE` / `APRICOTT_MODKIT_MAX_WAV` (bytes).
    pub fn from_env() -> Limits {
        let env = |k: &str| std::env::var(k).ok().and_then(|v| v.trim().parse::<u64>().ok());
        Limits { min_free: env("APRICOTT_MODKIT_MIN_FREE"), max_file: env("APRICOTT_MODKIT_MAX_WAV").unwrap_or(MAX_WAV) }
    }

    fn start_needs(self, ten_minutes: u64) -> u64 {
        self.min_free.unwrap_or(GIB.max(ten_minutes))
    }

    fn keep_needs(self) -> u64 {
        self.min_free.unwrap_or(512 * MIB)
    }
}

/// Tells the free bytes at a path (statvfs, or a stand-in in tests).
pub type FreeSpace = Box<dyn Fn(&Path) -> Option<u64> + Send>;

/// What the block, the writer and the main thread share.
#[derive(Default)]
pub struct Shared {
    /// Record (set by the writer once a file is open).
    want: AtomicBool,
    /// The block is pushing frames.
    active: AtomicBool,
    pub rate: AtomicU32,
    /// Frames the block couldn't push (ring full).
    pub dropped: AtomicU64,
    /// Frames in the current recording (zeros for dropped ones included).
    pub written: AtomicU64,
    /// Start commands the writer has taken.
    starts: AtomicU64,
    state: AtomicU8,
    file: Mutex<String>,
    free: Mutex<String>,
    notices: Mutex<Vec<String>>,
}

impl Shared {
    fn notice(&self, text: String) {
        if let Ok(mut n) = self.notices.lock() {
            n.push(text);
        }
    }

    fn set_free(&self, folder: &Path, free: &dyn Fn(&Path) -> Option<u64>) {
        let text = existing(folder).and_then(|p| free(&p)).map(|b| format!("{} FREE", free_text(b))).unwrap_or_default();
        if let Ok(mut f) = self.free.lock() {
            *f = text;
        }
    }
}

// ---- realtime block ----

/// The `recorder` block: pushes interleaved frames while recording.
pub struct RecorderBlock {
    ring: Producer<f32>,
    shared: Arc<Shared>,
}

impl Block for RecorderBlock {
    fn set_rate(&mut self, rate: f32) {
        self.shared.rate.store(rate as u32, Ordering::Relaxed);
    }

    fn process(&mut self, ctx: &Ctx, _: &[f32], ins: &[Vec<f32>], _: &mut [Vec<f32>]) {
        self.shared.rate.store(ctx.rate as u32, Ordering::Relaxed);
        let want = self.shared.want.load(Ordering::Acquire);
        if want {
            let ch = ins.len();
            let n = ctx.frames * ch;
            match self.ring.write_chunk_uninit(n) {
                Ok(chunk) => {
                    let samples = (0..ctx.frames).flat_map(|i| ins.iter().map(move |b| b[i]));
                    chunk.fill_from_iter(samples);
                }
                // the disk can't keep up: the writer pads these with silence
                Err(_) => {
                    self.shared.dropped.fetch_add(ctx.frames as u64, Ordering::Relaxed);
                }
            }
        }
        self.shared.active.store(want, Ordering::Release);
    }
}

// ---- writer thread ----

/// Commands to a recorder's writer thread.
pub enum RecCmd {
    Start { folder: PathBuf, prefix: String, format: Format },
    Stop,
    /// Show the free space of this folder while not recording.
    Folder(PathBuf),
    Quit,
}

// one open file
struct Take {
    writer: hound::WavWriter<BufWriter<File>>,
    path: PathBuf,
    format: Format,
    rate: u32,
    bytes: u64,
    dither: u32,
}

impl Take {
    fn create(path: PathBuf, format: Format, channels: u16, rate: u32) -> std::io::Result<Take> {
        // never overwrite: create_new fails if something appeared meanwhile
        let f = OpenOptions::new().write(true).create_new(true).open(&path)?;
        let writer = hound::WavWriter::new(BufWriter::new(f), format.spec(channels, rate)).map_err(std::io::Error::other)?;
        Ok(Take { writer, path, format, rate, bytes: 0, dither: 0x2545_F491 })
    }

    fn rand(&mut self) -> f32 {
        let mut x = self.dither;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.dither = x;
        x as f32 / u32::MAX as f32
    }

    fn write(&mut self, s: f32) -> Result<(), String> {
        let s = if s.is_finite() { s.clamp(-1.0, 1.0) } else { 0.0 };
        let r = match self.format {
            Format::Wav16 => {
                // TPDF dither, one LSB each way
                let d = self.rand() - self.rand();
                let v = (s * 32767.0 + d).round().clamp(-32768.0, 32767.0) as i16;
                self.writer.write_sample(v)
            }
            Format::Wav24 => self.writer.write_sample((s as f64 * 8_388_607.0).round() as i32),
            Format::Wav32f => self.writer.write_sample(s),
        };
        self.bytes += self.format.bytes();
        r.map_err(|e| e.to_string())
    }
}

/// Start a writer thread for a block with `channels` inputs.
pub fn spawn_writer(
    ring: Consumer<f32>,
    shared: Arc<Shared>,
    channels: u16,
    limits: Limits,
    free: FreeSpace,
) -> (Sender<RecCmd>, std::thread::JoinHandle<()>) {
    let (tx, rx) = mpsc::channel();
    let h = std::thread::Builder::new()
        .name("apricott-modhost-writer".into())
        .spawn(move || {
            let sh = shared.clone();
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                Writer { rx, ring, shared: sh, channels, limits, free }.run()
            }));
            if res.is_err() {
                shared.want.store(false, Ordering::Release);
                shared.state.store(FAILED, Ordering::Relaxed);
                shared.notice("Recorder: the writer crashed, recording stopped".into());
            }
        })
        .expect("spawn writer thread");
    (tx, h)
}

struct Writer {
    rx: Receiver<RecCmd>,
    ring: Consumer<f32>,
    shared: Arc<Shared>,
    channels: u16,
    limits: Limits,
    free: FreeSpace,
}

impl Writer {
    fn run(mut self) {
        let mut folder: Option<PathBuf> = None;
        loop {
            match self.rx.recv_timeout(Duration::from_secs(5)) {
                Ok(RecCmd::Quit) | Err(RecvTimeoutError::Disconnected) => return,
                Ok(RecCmd::Start { folder: f, prefix, format }) => {
                    self.shared.starts.fetch_add(1, Ordering::Release);
                    if !self.record(&f, &prefix, format) {
                        return;
                    }
                    folder = Some(f);
                }
                Ok(RecCmd::Folder(f)) => folder = Some(f),
                Ok(RecCmd::Stop) | Err(RecvTimeoutError::Timeout) => {}
            }
            if let Some(f) = &folder {
                self.shared.set_free(f, &*self.free);
            }
        }
    }

    // One recording, until stopped. False if told to quit.
    fn record(&mut self, folder: &Path, prefix: &str, format: Format) -> bool {
        let Some((mut take, base)) = self.first_take(folder, prefix, format) else { return true };
        let sh = self.shared.clone();
        let mut part = 1;
        // whatever is left from before isn't this recording
        while self.ring.pop().is_ok() {}
        let mut dropped_seen = sh.dropped.load(Ordering::Relaxed);
        sh.written.store(0, Ordering::Relaxed);
        set_file(&sh, &take.path);
        sh.state.store(REC, Ordering::Relaxed);
        sh.want.store(true, Ordering::Release);

        let mut flushed = Instant::now();
        let mut checked = Instant::now();
        let mut quit = false;
        let mut fail: Option<String> = None;
        let mut disk_low = false;
        loop {
            let stop = match self.rx.recv_timeout(Duration::from_millis(20)) {
                Ok(RecCmd::Stop) => true,
                Ok(RecCmd::Quit) | Err(RecvTimeoutError::Disconnected) => {
                    quit = true;
                    true
                }
                _ => false,
            };
            if stop {
                break;
            }
            let dropped = sh.dropped.load(Ordering::Relaxed);
            if let Err(e) = self.drain(&mut take, dropped - dropped_seen) {
                fail = Some(e);
                break;
            }
            dropped_seen = dropped;
            if flushed.elapsed() >= Duration::from_secs(1) {
                flushed = Instant::now();
                // a crash from here on still leaves a playable file
                if let Err(e) = take.writer.flush() {
                    fail = Some(e.to_string());
                    break;
                }
            }
            if checked.elapsed() >= Duration::from_secs(2) {
                checked = Instant::now();
                sh.set_free(folder, &*self.free);
                if (self.free)(folder).is_some_and(|f| f < self.limits.keep_needs()) {
                    disk_low = true;
                    break;
                }
            }
            // a new part before the size limit, or when the graph rate changed
            let now_rate = sh.rate.load(Ordering::Relaxed);
            let rate_changed = now_rate != 0 && now_rate != take.rate;
            if take.bytes + 2 * MIB >= self.limits.max_file || rate_changed {
                part += 1;
                let next = Take::create(part_path(&base, part), format, self.channels, if rate_changed { now_rate } else { take.rate });
                match next {
                    Ok(n) => {
                        let old = std::mem::replace(&mut take, n);
                        if let Err(e) = old.writer.finalize() {
                            fail = Some(e.to_string());
                            break;
                        }
                        set_file(&sh, &take.path);
                    }
                    Err(e) => {
                        fail = Some(e.to_string());
                        break;
                    }
                }
            }
        }

        self.finish(take, part, fail, disk_low, dropped_seen);
        !quit
    }

    // The first file of a recording, once there's room for it; None after a notice.
    fn first_take(&mut self, folder: &Path, prefix: &str, format: Format) -> Option<(Take, PathBuf)> {
        let sh = self.shared.clone();
        // the graph's rate, once the node has run (a moment after it's made)
        let t = Instant::now();
        while sh.rate.load(Ordering::Relaxed) == 0 && t.elapsed() < Duration::from_millis(200) {
            std::thread::sleep(Duration::from_millis(5));
        }
        let rate = match sh.rate.load(Ordering::Relaxed) {
            0 => 48_000,
            r => r,
        };
        // room for 10 minutes at this format, and the minimum
        let ten_min = 600 * rate as u64 * self.channels as u64 * format.bytes();
        let need = self.limits.start_needs(ten_min);
        if let Err(e) = std::fs::create_dir_all(folder) {
            sh.state.store(FAILED, Ordering::Relaxed);
            log::warn!("recorder: can't make {}: {e}", folder.display());
            sh.notice(format!("Recorder: can't make the folder {}: {}", name(folder), why(&e)));
            return None;
        }
        let free = (self.free)(folder);
        sh.set_free(folder, &*self.free);
        if free.is_some_and(|f| f < need) {
            sh.state.store(DISK_LOW, Ordering::Relaxed);
            sh.notice(format!("Recorder: not enough free space in {}", name(folder)));
            return None;
        }
        // another recorder may take the same name in the same second: then the next one
        let mut base = unique_name(folder, prefix);
        let mut made = Take::create(part_path(&base, 1), format, self.channels, rate);
        for _ in 0..8 {
            // failed because the name was just taken: pick the next one
            if !made.as_ref().is_err_and(|e| e.kind() == std::io::ErrorKind::AlreadyExists) {
                break;
            }
            base = unique_name(folder, prefix);
            made = Take::create(part_path(&base, 1), format, self.channels, rate);
        }
        match made {
            Ok(t) => Some((t, base)),
            Err(e) => {
                sh.state.store(FAILED, Ordering::Relaxed);
                log::warn!("recorder: can't write in {}: {e}", folder.display());
                sh.notice(format!("Recorder: can't write in {}: {}", name(folder), why(&e)));
                None
            }
        }
    }

    // Stop the block, write what it still has and say how the recording went.
    fn finish(&mut self, mut take: Take, part: u32, mut fail: Option<String>, disk_low: bool, dropped_seen: u64) {
        let sh = self.shared.clone();
        // stop the block, then write what it pushed before it saw that
        sh.state.store(STOPPING, Ordering::Relaxed);
        sh.want.store(false, Ordering::Release);
        let t = Instant::now();
        while sh.active.load(Ordering::Acquire) && t.elapsed() < Duration::from_millis(500) {
            std::thread::sleep(Duration::from_millis(2));
        }
        if fail.is_none() {
            let dropped = sh.dropped.load(Ordering::Relaxed);
            if let Err(e) = self.drain(&mut take, dropped - dropped_seen) {
                fail = Some(e);
            }
        }
        let path = take.path.clone();
        let finished = take.writer.finalize().map_err(|e| e.to_string());
        let fail = fail.or(finished.err());
        let parts = if part > 1 { format!(" (and {} more parts)", part - 1) } else { String::new() };
        match fail {
            Some(e) => {
                sh.state.store(FAILED, Ordering::Relaxed);
                log::warn!("recorder: writing {} failed: {e}", path.display());
                sh.notice(format!("Recorder: recording stopped, writing {} failed", name(&path)));
            }
            None if disk_low => {
                sh.state.store(DISK_LOW, Ordering::Relaxed);
                sh.notice(format!("Recorder: disk almost full, recording stopped. Saved {}", name(&path)));
            }
            None => {
                sh.state.store(READY, Ordering::Relaxed);
                sh.notice(format!("Recorder: saved {}{parts}", name(&path)));
            }
        }
    }

    // Write everything in the ring, plus silence for `dropped` frames.
    fn drain(&mut self, take: &mut Take, dropped: u64) -> Result<(), String> {
        let n = self.ring.slots();
        let ch = self.channels as usize;
        // whole frames only
        let n = n - n % ch;
        if n > 0 {
            let chunk = self.ring.read_chunk(n).map_err(|e| e.to_string())?;
            let (a, b) = chunk.as_slices();
            for s in a.iter().chain(b) {
                take.write(*s)?;
            }
            chunk.commit_all();
        }
        for _ in 0..dropped * ch as u64 {
            take.write(0.0)?;
        }
        self.shared.written.fetch_add(n as u64 / ch as u64 + dropped, Ordering::Relaxed);
        Ok(())
    }
}

// a file or folder as people see it in a notice: its name
fn name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string())
}

// a short reason for a file system error
fn why(e: &std::io::Error) -> &'static str {
    match e.kind() {
        std::io::ErrorKind::PermissionDenied => "no permission",
        std::io::ErrorKind::StorageFull => "the disk is full",
        std::io::ErrorKind::ReadOnlyFilesystem => "the disk is read-only",
        std::io::ErrorKind::NotFound => "the folder is gone",
        _ => "can't write there",
    }
}

fn set_file(sh: &Shared, p: &Path) {
    if let Ok(mut f) = sh.file.lock() {
        *f = p.to_string_lossy().into_owned();
    }
}

// the nearest folder that exists, for its free space
fn existing(p: &Path) -> Option<PathBuf> {
    p.ancestors().find(|a| a.is_dir()).map(Path::to_path_buf)
}

/// `<prefix> 2026-12-21 15-04-05` in `folder` with ` (2)`, ` (3)`... when taken
/// (without the extension).
pub fn unique_name(folder: &Path, prefix: &str) -> PathBuf {
    let prefix = clean_prefix(prefix);
    let stamp = local_stamp();
    let mut n = 1;
    loop {
        let name = if n == 1 { format!("{prefix} {stamp}") } else { format!("{prefix} {stamp} ({n})") };
        let base = folder.join(&name);
        if !part_path(&base, 1).exists() {
            return base;
        }
        n += 1;
    }
}

// part 1 is the plain name, then " part 2"...
fn part_path(base: &Path, part: u32) -> PathBuf {
    let mut s = base.as_os_str().to_owned();
    if part > 1 {
        s.push(format!(" part {part}"));
    }
    s.push(".wav");
    PathBuf::from(s)
}

// a file name prefix: no slashes or control characters
fn clean_prefix(p: &str) -> String {
    let p: String = p.chars().map(|c| if c == '/' || c.is_control() { '-' } else { c }).collect();
    let p = p.trim().trim_start_matches('.');
    // file names have a length limit: keep room for the date and part
    let p: String = p.chars().take(100).collect();
    if p.is_empty() { "Recording".into() } else { p }
}

// local time, 2026-12-21 15-04-05
fn local_stamp() -> String {
    // SAFETY: localtime_r fills the tm we pass.
    unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        format!("{:04}-{:02}-{:02} {:02}-{:02}-{:02}", tm.tm_year + 1900, tm.tm_mon + 1, tm.tm_mday, tm.tm_hour, tm.tm_min, tm.tm_sec)
    }
}

/// The folder recordings go to when none is set: `APRICOTT_RECORDINGS_DIR`, else
/// the XDG music folder (or ~/Music) + "Apricott Recordings".
pub fn default_folder() -> PathBuf {
    if let Some(d) = std::env::var_os("APRICOTT_RECORDINGS_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(d);
    }
    apricott_common::paths::music_dir().join("Apricott Recordings")
}

// ---- main thread ----

/// The main thread's side of one `recorder` block.
pub struct Recorder {
    pub block: usize,
    pub id: String,
    /// Mod settings naming the folder and the file name prefix.
    pub folder_setting: Option<String>,
    pub prefix_setting: Option<String>,
    shared: Arc<Shared>,
    tx: Sender<RecCmd>,
    thread: Option<std::thread::JoinHandle<()>>,
    starts_sent: u64,
}

impl Recorder {
    /// A recorder block for the graph and its control here.
    pub fn new(block: usize, id: &str, channels: u16, folder: Option<String>, prefix: Option<String>) -> (Recorder, RecorderBlock) {
        Self::with(block, id, channels, folder, prefix, Limits::from_env(), Box::new(free_space))
    }

    pub fn with(
        block: usize,
        id: &str,
        channels: u16,
        folder_setting: Option<String>,
        prefix_setting: Option<String>,
        limits: Limits,
        free: FreeSpace,
    ) -> (Recorder, RecorderBlock) {
        // 4 s at 96 kHz
        let (prod, cons) = RingBuffer::new(4 * 96_000 * channels.max(1) as usize);
        let shared = Arc::new(Shared::default());
        let (tx, thread) = spawn_writer(cons, shared.clone(), channels.max(1), limits, free);
        let r = Recorder { block, id: id.to_string(), folder_setting, prefix_setting, shared: shared.clone(), tx, thread: Some(thread), starts_sent: 0 };
        (r, RecorderBlock { ring: prod, shared })
    }

    pub fn recording(&self) -> bool {
        matches!(self.shared.state.load(Ordering::Relaxed), REC | STOPPING)
    }

    /// Show the free space of the folder that will be used.
    pub fn folder_changed(&self, folder: PathBuf) {
        let _ = self.tx.send(RecCmd::Folder(folder));
    }

    // recording, or asked to and the writer hasn't started yet
    fn busy(&self) -> bool {
        self.recording() || self.shared.starts.load(Ordering::Acquire) < self.starts_sent
    }

    /// Run a verb (`record`, `stop`, `toggle`).
    pub fn action(&mut self, verb: &str, folder: PathBuf, prefix: &str, format: Format) {
        match verb {
            "record" if !self.busy() => {
                self.starts_sent += 1;
                let _ = self.tx.send(RecCmd::Start { folder, prefix: prefix.to_string(), format });
            }
            // the writer drops a stop that comes when it's idle
            "stop" if self.busy() => {
                let _ = self.tx.send(RecCmd::Stop);
            }
            "toggle" if self.busy() => self.action("stop", folder, prefix, format),
            "toggle" => self.action("record", folder, prefix, format),
            _ => {}
        }
    }

    /// Things to tell the user since the last call.
    pub fn notices(&self) -> Vec<String> {
        self.shared.notices.lock().map(|mut n| std::mem::take(&mut *n)).unwrap_or_default()
    }

    pub fn status(&self, values: &mut BTreeMap<String, StatusValue>, gates: &mut BTreeMap<String, bool>) {
        let sh = &self.shared;
        let state = sh.state.load(Ordering::Relaxed);
        let text = match state {
            REC => "REC",
            STOPPING => "STOPPING",
            DISK_LOW => "DISK LOW",
            FAILED => "ERROR",
            _ => "READY",
        };
        let rate = match sh.rate.load(Ordering::Relaxed) {
            0 => 48_000,
            r => r,
        };
        let secs = sh.written.load(Ordering::Relaxed) / rate as u64;
        let k = |s: &str| format!("{}.{s}", self.id);
        values.insert(k("state"), StatusValue::Text(text.into()));
        values.insert(k("elapsed"), StatusValue::Text(format!("{:02}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60)));
        let file = sh.file.lock().map(|f| f.clone()).unwrap_or_default();
        let name = Path::new(&file).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        values.insert(k("file"), StatusValue::Text(name));
        values.insert(k("free"), StatusValue::Text(sh.free.lock().map(|f| f.clone()).unwrap_or_default()));
        values.insert(k("dropped"), StatusValue::Num(sh.dropped.load(Ordering::Relaxed) as f64));
        gates.insert(k("recording"), matches!(state, REC | STOPPING));
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        // a recording in progress is finished and saved first
        let _ = self.tx.send(RecCmd::Quit);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("apricott-rec-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    struct Rig {
        r: Recorder,
        b: RecorderBlock,
        ins: Vec<Vec<f32>>,
        t: usize,
    }

    impl Rig {
        fn new(limits: Limits, free: FreeSpace) -> Rig {
            let (r, b) = Recorder::with(0, "rec", 2, None, None, limits, free);
            Rig { r, b, ins: vec![vec![0.0; 480]; 2], t: 0 }
        }

        // `secs` of a 1 kHz tone at 0.5, in real time (10 ms cycles)
        fn run(&mut self, secs: f32) {
            for _ in 0..(secs * 100.0) as usize {
                for i in 0..480 {
                    let v = 0.5 * (2.0 * std::f32::consts::PI * 1000.0 * (self.t + i) as f32 / 48_000.0).sin();
                    self.ins[0][i] = v;
                    self.ins[1][i] = -v;
                }
                self.t += 480;
                self.b.process(&Ctx { rate: 48_000.0, frames: 480 }, &[], &self.ins, &mut []);
                std::thread::sleep(Duration::from_millis(10));
            }
        }

        fn wait_ready(&self) {
            let t = Instant::now();
            while self.r.recording() && t.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        fn state(&self) -> String {
            let (mut v, mut g) = (BTreeMap::new(), BTreeMap::new());
            self.r.status(&mut v, &mut g);
            match v.remove("rec.state") {
                Some(StatusValue::Text(t)) => t,
                _ => String::new(),
            }
        }
    }

    fn plenty() -> FreeSpace {
        Box::new(|_| Some(1 << 40))
    }

    fn files(d: &Path) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = std::fs::read_dir(d).map(|r| r.flatten().map(|e| e.path()).collect()).unwrap_or_default();
        v.sort();
        v
    }

    #[test]
    fn records_a_valid_wav_of_the_right_length() {
        let d = tmp("len");
        for (format, bits) in [(Format::Wav16, 16), (Format::Wav24, 24), (Format::Wav32f, 32)] {
            let mut rig = Rig::new(Limits { min_free: None, max_file: MAX_WAV }, plenty());
            rig.r.action("record", d.clone(), "Take", format);
            // the writer opens the file, then the block starts pushing
            std::thread::sleep(Duration::from_millis(50));
            rig.run(1.0);
            rig.r.action("stop", d.clone(), "Take", format);
            // the block runs on until it has seen the stop
            rig.run(0.05);
            rig.wait_ready();
            let notices = rig.r.notices();
            assert!(notices.iter().any(|n| n.starts_with("Recorder: saved ")), "{notices:?}");
            let path = files(&d).pop().unwrap();
            let mut rd = hound::WavReader::open(&path).unwrap();
            let spec = rd.spec();
            assert_eq!((spec.channels, spec.sample_rate, spec.bits_per_sample), (2, 48_000, bits));
            // everything pushed while recording, nothing lost
            let frames = rd.duration() as u64;
            assert_eq!(frames, rig.r.shared.written.load(Ordering::Relaxed));
            assert!((frames as i64 - 48_000).abs() <= 480 * 6, "{frames} frames");
            let left: Vec<f32> = match format {
                Format::Wav32f => rd.samples::<f32>().step_by(2).map(Result::unwrap).collect(),
                _ => rd.samples::<i32>().step_by(2).map(|s| s.unwrap() as f32 / (1u32 << (bits - 1)) as f32).collect(),
            };
            let rms = (left.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / left.len() as f64).sqrt();
            assert!((20.0 * rms.log10() + 9.03).abs() < 0.05, "{format:?}: {:.3} dB", 20.0 * rms.log10());
            println!("{format:?}: {frames} frames, {:.3} dB rms", 20.0 * rms.log10());
            assert_eq!(rig.state(), "READY");
            std::fs::remove_file(path).unwrap();
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_crash_after_a_flush_leaves_a_playable_file() {
        let d = tmp("crash");
        std::fs::create_dir_all(&d).unwrap();
        let path = d.join("crash.wav");
        let mut t = Take::create(path.clone(), Format::Wav24, 2, 48_000).unwrap();
        for i in 0..48_000 * 2 {
            t.write((i as f32 * 0.001).sin() * 0.5).unwrap();
        }
        t.writer.flush().unwrap();
        // the writer dies here: no finalize
        for _ in 0..1000 {
            t.write(0.1).unwrap();
        }
        std::mem::forget(t);
        let rd = hound::WavReader::open(&path).unwrap();
        assert_eq!(rd.duration(), 48_000);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn names_never_collide() {
        let d = tmp("names");
        std::fs::create_dir_all(&d).unwrap();
        let a = unique_name(&d, "Take");
        std::fs::write(part_path(&a, 1), b"").unwrap();
        let b = unique_name(&d, "Take");
        std::fs::write(part_path(&b, 1), b"").unwrap();
        let c = unique_name(&d, "Take");
        let name = |p: &Path| p.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name(&a).starts_with("Take 20") && !name(&a).contains('('), "{}", name(&a));
        // same second: (2), (3)
        if name(&b).len() > name(&a).len() {
            assert!(name(&b).ends_with(" (2)"), "{}", name(&b));
            assert!(name(&c).ends_with(" (3)"), "{}", name(&c));
        }
        assert_ne!(a, b);
        assert_eq!(clean_prefix("../a/b"), "-a-b");
        assert_eq!(clean_prefix("  "), "Recording");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn too_little_space_refuses_and_running_low_stops() {
        let d = tmp("space");
        let free = Arc::new(AtomicU64::new(1000));
        let f = free.clone();
        let mut rig = Rig::new(Limits { min_free: Some(10_000), max_file: MAX_WAV }, Box::new(move |_| Some(f.load(Ordering::Relaxed))));
        rig.r.action("record", d.clone(), "Take", Format::Wav16);
        // the writer waits up to 200 ms for the graph's rate first
        std::thread::sleep(Duration::from_millis(400));
        assert!(!rig.r.recording());
        assert_eq!(rig.state(), "DISK LOW");
        assert!(rig.r.notices().iter().any(|n| n.starts_with("Recorder: not enough free space in")));
        assert!(files(&d).is_empty());

        free.store(1 << 30, Ordering::Relaxed);
        rig.r.action("record", d.clone(), "Take", Format::Wav16);
        std::thread::sleep(Duration::from_millis(50));
        rig.run(0.5);
        assert!(rig.r.recording());
        free.store(5000, Ordering::Relaxed);
        // checked every 2 s
        rig.run(2.5);
        rig.wait_ready();
        assert!(!rig.r.recording());
        assert_eq!(rig.state(), "DISK LOW");
        assert!(rig.r.notices().iter().any(|n| n.starts_with("Recorder: disk almost full, recording stopped. Saved ")));
        let f = files(&d);
        assert_eq!(f.len(), 1);
        assert!(hound::WavReader::open(&f[0]).unwrap().duration() > 48_000);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn big_recordings_roll_over_to_parts() {
        let d = tmp("parts");
        // 2.2 MiB per part: 16-bit stereo at 48 kHz is 192 kB/s, so a part rolls over about every second
        let mut rig = Rig::new(Limits { min_free: None, max_file: 2 * MIB + 200_000 }, plenty());
        rig.r.action("record", d.clone(), "Big", Format::Wav16);
        std::thread::sleep(Duration::from_millis(50));
        rig.run(2.5);
        rig.r.action("stop", d.clone(), "Big", Format::Wav16);
        rig.run(0.05);
        rig.wait_ready();
        let f = files(&d);
        let names: Vec<String> = f.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert!(names.len() >= 2, "{names:?}");
        assert!(names.iter().any(|n| n.ends_with(" part 2.wav")), "{names:?}");
        // the parts add up to everything recorded
        let total: u64 = f.iter().map(|p| hound::WavReader::open(p).unwrap().duration() as u64).sum();
        assert_eq!(total, rig.r.shared.written.load(Ordering::Relaxed));
        assert!(rig.r.notices().iter().any(|n| n.contains("more parts")));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn dropped_frames_become_silence_of_the_same_length() {
        let d = tmp("drop");
        let mut rig = Rig::new(Limits { min_free: None, max_file: MAX_WAV }, plenty());
        rig.r.action("record", d.clone(), "Take", Format::Wav16);
        std::thread::sleep(Duration::from_millis(50));
        rig.run(0.3);
        // the disk stalled: the block couldn't push 0.25 s
        rig.b.shared.dropped.fetch_add(12_000, Ordering::Relaxed);
        let pushed_before = rig.r.shared.written.load(Ordering::Relaxed);
        rig.run(0.3);
        rig.r.action("stop", d.clone(), "Take", Format::Wav16);
        rig.run(0.05);
        rig.wait_ready();
        let f = files(&d);
        let rd = hound::WavReader::open(&f[0]).unwrap();
        let frames = rd.duration() as i64;
        // 0.6 s pushed plus the 0.25 s that was dropped
        assert!((frames - (28_800 + 12_000)).abs() <= 480 * 6, "{frames} frames");
        assert!(pushed_before > 0);
        let (mut v, mut g) = (BTreeMap::new(), BTreeMap::new());
        rig.r.status(&mut v, &mut g);
        assert_eq!(v["rec.dropped"], StatusValue::Num(12_000.0));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn default_folder_is_in_music() {
        // without the override: the XDG music folder or ~/Music, never written to here
        let f = default_folder();
        assert!(f.ends_with("Apricott Recordings"), "{}", f.display());
    }

    #[test]
    fn a_stop_right_after_record_is_kept() {
        let d = tmp("quick");
        let mut rig = Rig::new(Limits { min_free: None, max_file: MAX_WAV }, plenty());
        // before the writer has opened the file
        rig.r.action("record", d.clone(), "Quick", Format::Wav16);
        rig.r.action("toggle", d.clone(), "Quick", Format::Wav16);
        rig.run(0.3);
        rig.wait_ready();
        assert!(!rig.r.recording());
        assert_eq!(rig.state(), "READY");
        assert_eq!(files(&d).len(), 1);
        let _ = std::fs::remove_dir_all(&d);
    }
}
