//! File Player: a decoder thread feeds the realtime `player` block through a ring.

use std::collections::{BTreeMap, VecDeque};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use apricott_mod::dsp::blocks::{db_to_gain, Smooth};
use apricott_mod::dsp::engine::{Block, Ctx};
use apricott_mod::hostproto::StatusValue;
use rtrb::{Consumer, Producer, RingBuffer};
use rubato::{FftFixedIn, Resampler};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{Decoder, DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

use crate::Cmd;

/// One item in the decoder -> audio ring.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Item {
    Frame([f32; 2]),
    /// Frames after this belong to seek `epoch`, starting at frame `pos`.
    Epoch { epoch: u32, pos: u64 },
    /// The file ends here and starts over: the block loops or stops.
    Wrap,
}

// 2 s at 96 kHz
const RING: usize = 192_000;
// fades on play, pause, stop and seek
const FADE_MS: f32 = 5.0;

// verbs the main thread sends to the block
pub const RT_PLAY: usize = 0;
pub const RT_PAUSE: usize = 1;

// decoder states
const NO_FILE: u8 = 0;
const LOADING: u8 = 1;
const READY: u8 = 2;
const MISSING: u8 = 3;
const FAILED: u8 = 4;

/// What the block, the decoder and the main thread share.
#[derive(Default)]
pub struct Shared {
    /// The epoch the main thread wants (a seek); the block takes it when it can.
    pub want_epoch: AtomicU32,
    /// Graph rate seen by the block (0 until it runs).
    pub rate: AtomicU32,
    /// Frames played in the current file position, at the graph rate.
    pub pos: AtomicU64,
    /// File length at the graph rate.
    pub len: AtomicU64,
    pub playing: AtomicBool,
    /// Times the file ended (not looping).
    pub ended: AtomicU32,
    pub underruns: AtomicU32,
    state: AtomicU8,
    error: Mutex<String>,
    /// The file has more than two channels (only the first two play).
    pub many_channels: AtomicBool,
}

// ---- realtime block ----

/// The `player` block: pops decoded frames, fades, applies level.
pub struct PlayerBlock {
    ring: Consumer<Item>,
    shared: Arc<Shared>,
    want_play: bool,
    fade: f32,
    fade_step: f32,
    want_epoch: u32,
    cur_epoch: u32,
    pending_epoch: Option<u32>,
    pos: u64,
    looping: bool,
    // the epoch the file ended in: what's queued after that waits for a new seek
    ended_in: Option<u32>,
    level: Smooth,
}

impl PlayerBlock {
    fn new(ring: Consumer<Item>, shared: Arc<Shared>, rate: f32, level_ms: f32) -> Self {
        let mut b = Self {
            ring,
            shared,
            want_play: false,
            fade: 0.0,
            fade_step: 1.0,
            want_epoch: 0,
            cur_epoch: u32::MAX,
            pending_epoch: None,
            pos: 0,
            looping: false,
            ended_in: None,
            level: Smooth::new(level_ms, rate),
        };
        b.set_rate(rate);
        b
    }

    // the next frame of the current epoch; None on underrun or at the end
    fn next_frame(&mut self, underrun: &mut bool) -> Option<[f32; 2]> {
        // stale frames after a seek are dropped, a bounded number per call
        for _ in 0..32_768 {
            let Ok(item) = self.ring.pop() else {
                if self.cur_epoch == self.want_epoch && self.want_play {
                    *underrun = true;
                }
                return None;
            };
            let current = self.cur_epoch == self.want_epoch;
            match item {
                Item::Epoch { epoch, pos } => {
                    self.cur_epoch = epoch;
                    if epoch == self.want_epoch {
                        self.pos = pos;
                    }
                }
                Item::Wrap if current && self.looping => self.pos = 0,
                Item::Wrap if current => {
                    self.want_play = false;
                    self.fade = 0.0;
                    // what's queued after the end is the start again: not for now
                    self.cur_epoch = u32::MAX;
                    self.ended_in = Some(self.want_epoch);
                    self.shared.ended.fetch_add(1, Ordering::Relaxed);
                    return None;
                }
                Item::Frame(f) if current => {
                    self.pos += 1;
                    return Some(f);
                }
                _ => {}
            }
        }
        None
    }

    // Stopped after a seek: take the new position without playing anything.
    fn catch_up(&mut self) {
        // ended and no new place asked for yet: leave the queue alone, so the
        // decoder isn't kept decoding for nothing
        if self.ended_in == Some(self.want_epoch) {
            return;
        }
        for _ in 0..32_768 {
            if self.cur_epoch == self.want_epoch {
                return;
            }
            match self.ring.pop() {
                Ok(Item::Epoch { epoch, pos }) => {
                    self.cur_epoch = epoch;
                    if epoch == self.want_epoch {
                        self.pos = pos;
                    }
                }
                Ok(_) => {}
                Err(_) => return,
            }
        }
    }
}

impl Block for PlayerBlock {
    fn set_rate(&mut self, rate: f32) {
        self.fade_step = 1.0 / (FADE_MS * 0.001 * rate).max(1.0);
        self.level.set_rate(rate);
        self.shared.rate.store(rate as u32, Ordering::Relaxed);
    }

    fn process(&mut self, ctx: &Ctx, p: &[f32], _: &[Vec<f32>], outs: &mut [Vec<f32>]) {
        self.shared.rate.store(ctx.rate as u32, Ordering::Relaxed);
        self.looping = p[1] >= 0.5;
        // an atomic, so a seek is never lost when the command ring is full
        let want = self.shared.want_epoch.load(Ordering::Acquire);
        if want != self.want_epoch && self.pending_epoch != Some(want) {
            self.pending_epoch = Some(want);
        }
        self.level.target(db_to_gain(p[0]));
        let mut underrun = false;
        let (first, rest) = outs.split_at_mut(1);
        let mut right = rest.first_mut();
        for (i, left) in first[0][..ctx.frames].iter_mut().enumerate() {
            // a seek waits for the fade out, then takes the new epoch
            if self.fade == 0.0 {
                if let Some(e) = self.pending_epoch.take() {
                    self.want_epoch = e;
                }
            }
            let target = if self.want_play && self.pending_epoch.is_none() { 1.0 } else { 0.0 };
            let level = self.level.tick();
            let frame = if self.fade == 0.0 && target == 0.0 {
                self.catch_up();
                None
            } else {
                self.next_frame(&mut underrun)
            };
            let [l, r] = frame.unwrap_or([0.0, 0.0]);
            if frame.is_some() || target == 0.0 {
                self.fade = if target > self.fade { (self.fade + self.fade_step).min(1.0) } else { (self.fade - self.fade_step).max(0.0) };
            }
            let g = self.fade * level;
            match right.as_deref_mut() {
                Some(out) => {
                    *left = l * g;
                    out[i] = r * g;
                }
                // one output: both channels mixed
                None => *left = (l + r) * 0.5 * g,
            }
        }
        if underrun {
            self.shared.underruns.fetch_add(1, Ordering::Relaxed);
        }
        self.shared.pos.store(self.pos, Ordering::Relaxed);
        self.shared.playing.store(self.want_play, Ordering::Relaxed);
    }

    fn action(&mut self, verb: usize, _arg: f32) {
        match verb {
            RT_PLAY => self.want_play = true,
            RT_PAUSE => self.want_play = false,
            _ => {}
        }
    }
}

// ---- decoder thread ----

/// Commands to a player's decoder thread.
pub enum DecCmd {
    Load(Option<PathBuf>),
    /// Go to `frac` of the file; frames after it belong to `epoch`.
    Seek { frac: f64, epoch: u32 },
    Quit,
}

// the full error goes to the log; the notice gets the short reason
fn logged(path: &Path, e: impl std::fmt::Display, reason: &str) -> String {
    log::warn!("player: {}: {e}", path.display());
    reason.to_string()
}

struct Source {
    path: PathBuf,
    format: Box<dyn FormatReader>,
    decoder: Box<dyn Decoder>,
    track: u32,
    rate: u32,
    frames: Option<u64>,
}

impl Source {
    // errors are short reasons for "File Player: song.mp3 <reason>"
    fn open(path: &Path) -> Result<Source, String> {
        let file = File::open(path).map_err(|e| {
            let reason = match e.kind() {
                std::io::ErrorKind::NotFound => "is missing",
                std::io::ErrorKind::PermissionDenied => "can't be opened: no permission",
                _ => "can't be opened",
            };
            logged(path, e, reason)
        })?;
        let mss = MediaSourceStream::new(Box::new(file), Default::default());
        let mut hint = Hint::new();
        if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            hint.with_extension(ext);
        }
        let probed = symphonia::default::get_probe()
            // gapless: mp3 encoder delay and padding are trimmed, so loops have no gap
            .format(&hint, mss, &FormatOptions { enable_gapless: true, ..Default::default() }, &MetadataOptions::default())
            .map_err(|e| logged(path, e, "isn't a WAV, FLAC, OGG or MP3 file"))?;
        let format = probed.format;
        let track = format.tracks().iter().find(|t| t.codec_params.codec != CODEC_TYPE_NULL).ok_or("has no audio")?;
        let decoder = symphonia::default::get_codecs().make(&track.codec_params, &DecoderOptions::default()).map_err(|e| logged(path, e, "uses an audio format the player can't decode"))?;
        let rate = track.codec_params.sample_rate.ok_or("has no sample rate")?;
        Ok(Source { path: path.to_path_buf(), track: track.id, rate, frames: track.codec_params.n_frames, format, decoder })
    }

    // go to frame `ts` (file rate); returns frames to skip after it
    fn seek(&mut self, ts: u64) -> Result<u64, String> {
        if ts == 0 {
            // reopening is the one seek every format does exactly
            let fresh = Source::open(&self.path)?;
            *self = fresh;
            return Ok(0);
        }
        let to = SeekTo::TimeStamp { ts, track_id: self.track };
        let s = self.format.seek(SeekMode::Accurate, to).map_err(|e| logged(&self.path, e, "can't be played from that point"))?;
        self.decoder.reset();
        Ok(s.required_ts.saturating_sub(s.actual_ts))
    }

    // the next decoded frames, stereo; None at the end
    fn decode(&mut self, many: &AtomicBool) -> Result<Option<Vec<[f32; 2]>>, String> {
        loop {
            let packet = match self.format.next_packet() {
                Ok(p) => p,
                Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
                Err(SymError::ResetRequired) => return Ok(None),
                Err(e) => return Err(logged(&self.path, e, "is damaged")),
            };
            if packet.track_id() != self.track {
                continue;
            }
            let decoded = match self.decoder.decode(&packet) {
                Ok(d) => d,
                // a damaged packet: skip it
                Err(SymError::DecodeError(_)) => continue,
                Err(e) => return Err(logged(&self.path, e, "is damaged")),
            };
            let spec = *decoded.spec();
            let ch = spec.channels.count().max(1);
            if ch > 2 {
                many.store(true, Ordering::Relaxed);
            }
            let mut sb = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
            sb.copy_interleaved_ref(decoded);
            let frames = sb
                .samples()
                .chunks_exact(ch)
                .map(|f| if ch == 1 { [f[0], f[0]] } else { [f[0], f[1]] })
                .collect();
            return Ok(Some(frames));
        }
    }
}

// Converts the file rate to the graph rate. It keeps its state across a loop,
// so looping is gapless, and puts each Wrap where the file really ends.
struct Rate {
    ratio: f64,
    rs: Option<FftFixedIn<f32>>,
    pending: [Vec<f32>; 2],
    // resampler delay still to drop, and frames in and out since the last reset
    skip: usize,
    frames_in: u64,
    frames_out: u64,
    // output frame counts where the file ended
    wraps: VecDeque<u64>,
}

impl Rate {
    fn new(from: u32, to: u32) -> Rate {
        let rs = (from != to).then(|| FftFixedIn::<f32>::new(from as usize, to as usize, 1024, 2, 2).ok()).flatten();
        let skip = rs.as_ref().map_or(0, |r| r.output_delay());
        Rate { ratio: to as f64 / from as f64, rs, pending: [Vec::new(), Vec::new()], skip, frames_in: 0, frames_out: 0, wraps: VecDeque::new() }
    }

    // the file ends after the frames pushed so far
    fn wrap(&mut self, out: &mut VecDeque<Item>) {
        if self.rs.is_none() {
            out.push_back(Item::Wrap);
        } else if self.wraps.len() < 16 {
            self.wraps.push_back((self.frames_in as f64 * self.ratio).round() as u64);
        }
    }

    fn push(&mut self, frames: &[[f32; 2]], out: &mut VecDeque<Item>) {
        self.frames_in += frames.len() as u64;
        let Some(rs) = &mut self.rs else {
            out.extend(frames.iter().map(|f| Item::Frame(*f)));
            return;
        };
        for f in frames {
            self.pending[0].push(f[0]);
            self.pending[1].push(f[1]);
        }
        loop {
            let need = rs.input_frames_next();
            if self.pending[0].len() < need {
                break;
            }
            let chunk: Vec<Vec<f32>> = self.pending.iter_mut().map(|p| p.drain(..need).collect()).collect();
            let Ok(res) = rs.process(&chunk, None) else { break };
            for (l, r) in res[0].iter().zip(&res[1]) {
                if self.skip > 0 {
                    self.skip -= 1;
                    continue;
                }
                while self.wraps.front().is_some_and(|w| *w <= self.frames_out) {
                    self.wraps.pop_front();
                    out.push_back(Item::Wrap);
                }
                out.push_back(Item::Frame([*l, *r]));
                self.frames_out += 1;
            }
        }
    }
}

/// Start a decoder thread; it feeds `ring` until told to quit.
pub fn spawn_decoder(ring: Producer<Item>, shared: Arc<Shared>) -> (Sender<DecCmd>, std::thread::JoinHandle<()>) {
    let (tx, rx) = mpsc::channel();
    let h = std::thread::Builder::new()
        .name("apricott-modhost-decoder".into())
        .spawn(move || {
            let sh = shared.clone();
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || decoder(rx, ring, sh)));
            if res.is_err() {
                set_error(&shared, "made the player's decoder crash".into());
            }
        })
        .expect("spawn decoder thread");
    (tx, h)
}

fn set_error(shared: &Shared, e: String) {
    if let Ok(mut m) = shared.error.lock() {
        *m = e;
    }
    shared.state.store(FAILED, Ordering::Relaxed);
}

fn decoder(rx: Receiver<DecCmd>, mut ring: Producer<Item>, shared: Arc<Shared>) {
    let mut src: Option<Source> = None;
    let mut rate: Option<Rate> = None;
    let mut out: VecDeque<Item> = VecDeque::new();
    let mut skip = 0u64;
    // frames decoded since the last start or seek, and whether that was the file's start
    let mut pass_frames = 0u64;
    let mut from_start = true;
    loop {
        // move what's decoded into the ring
        while let Some(item) = out.front() {
            if ring.push(*item).is_err() {
                break;
            }
            out.pop_front();
        }
        let busy = out.len() < 8192 && src.is_some() && rate.is_some();
        let cmd = if busy {
            rx.try_recv().map_err(|e| matches!(e, mpsc::TryRecvError::Disconnected))
        } else {
            match rx.recv_timeout(Duration::from_millis(5)) {
                Ok(c) => Ok(c),
                Err(RecvTimeoutError::Timeout) => Err(false),
                Err(RecvTimeoutError::Disconnected) => Err(true),
            }
        };
        match cmd {
            Ok(DecCmd::Quit) | Err(true) => return,
            Ok(DecCmd::Load(path)) => {
                out.clear();
                src = None;
                rate = None;
                shared.len.store(0, Ordering::Relaxed);
                shared.many_channels.store(false, Ordering::Relaxed);
                let Some(path) = path else {
                    shared.state.store(NO_FILE, Ordering::Relaxed);
                    continue;
                };
                if !path.is_file() {
                    shared.state.store(MISSING, Ordering::Relaxed);
                    continue;
                }
                shared.state.store(LOADING, Ordering::Relaxed);
                match Source::open(&path) {
                    Ok(s) => {
                        src = Some(s);
                        shared.state.store(READY, Ordering::Relaxed);
                    }
                    Err(e) => set_error(&shared, e),
                }
                continue;
            }
            Ok(DecCmd::Seek { frac, epoch }) => {
                out.clear();
                let Some(s) = &mut src else { continue };
                let to = graph_rate(&shared);
                let ts = s.frames.map_or(0, |n| (frac.clamp(0.0, 1.0) * n as f64) as u64);
                match s.seek(ts) {
                    Ok(k) => skip = k,
                    Err(e) => {
                        set_error(&shared, e);
                        src = None;
                        continue;
                    }
                }
                rate = Some(Rate::new(s.rate, to));
                pass_frames = 0;
                from_start = ts == 0;
                shared.len.store(s.frames.map_or(0, |n| n * to as u64 / s.rate as u64), Ordering::Relaxed);
                out.push_back(Item::Epoch { epoch, pos: ts * to as u64 / s.rate as u64 });
                continue;
            }
            Err(false) => {}
        }
        if !busy {
            continue;
        }
        // a graph rate change is handled by a fresh seek from the main thread
        let (Some(s), Some(r)) = (&mut src, &mut rate) else { continue };
        match s.decode(&shared.many_channels) {
            Ok(Some(mut frames)) => {
                if skip > 0 {
                    let k = (skip as usize).min(frames.len());
                    frames.drain(..k);
                    skip -= k as u64;
                }
                pass_frames += frames.len() as u64;
                r.push(&frames, &mut out);
            }
            // a whole file without a single frame: nothing to play, stop trying
            Ok(None) if from_start && pass_frames == 0 => {
                set_error(&shared, "has no audio".into());
                src = None;
                rate = None;
            }
            // the end: mark it and go on from the start; the block loops or stops there
            Ok(None) => match s.seek(0) {
                Ok(_) => {
                    r.wrap(&mut out);
                    pass_frames = 0;
                    from_start = true;
                    // what a seek left to skip belongs to the pass that ended
                    skip = 0;
                }
                Err(e) => {
                    set_error(&shared, e);
                    src = None;
                }
            },
            Err(e) => {
                set_error(&shared, e);
                src = None;
            }
        }
    }
}

fn graph_rate(shared: &Shared) -> u32 {
    match shared.rate.load(Ordering::Relaxed) {
        0 => 48_000,
        r => r,
    }
}

// ---- main thread ----

/// The main thread's side of one `player` block.
pub struct Player {
    /// Graph block index and block id.
    pub block: usize,
    pub id: String,
    /// The mod setting naming the file.
    pub setting: Option<String>,
    shared: Arc<Shared>,
    tx: Sender<DecCmd>,
    thread: Option<std::thread::JoinHandle<()>>,
    epoch: u32,
    paused: bool,
    file: String,
    ended_seen: u32,
    many_told: bool,
    missing_told: bool,
    error_told: Option<String>,
    // graph rate the queued frames were made for
    rate_seen: u32,
}

impl Player {
    /// A player block for the graph and its control here.
    pub fn new(block: usize, id: &str, setting: Option<String>, rate: f32, level_ms: f32) -> (Player, PlayerBlock) {
        let (prod, cons) = RingBuffer::new(RING);
        let shared = Arc::new(Shared::default());
        let rt = PlayerBlock::new(cons, shared.clone(), rate, level_ms);
        let (tx, thread) = spawn_decoder(prod, shared.clone());
        let p = Player {
            block,
            id: id.to_string(),
            setting,
            shared,
            tx,
            thread: Some(thread),
            epoch: 0,
            paused: false,
            file: String::new(),
            ended_seen: 0,
            many_told: false,
            missing_told: false,
            error_told: None,
            rate_seen: rate as u32,
        };
        (p, rt)
    }

    /// Open a file (a path, `pkg:samples/...` or empty); the player stops.
    pub fn load(&mut self, value: &str, mod_dir: &Path, cmds: &mut Producer<Cmd>) {
        let path = resolve(value, mod_dir);
        self.file = path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        self.many_told = false;
        self.missing_told = false;
        self.error_told = None;
        // until the decoder has it, this file is loading, not the last one's error
        self.shared.state.store(LOADING, Ordering::Relaxed);
        let _ = self.tx.send(DecCmd::Load(path));
        self.stop(cmds);
    }

    fn rt(&self, cmds: &mut Producer<Cmd>, verb: usize, arg: f32) {
        // a full ring drops the command; the ring holds 64
        let _ = cmds.push(Cmd { block: self.block as u16, verb: verb as u8, arg });
    }

    fn seek(&mut self, frac: f64) {
        self.epoch = self.epoch.wrapping_add(1);
        self.rate_seen = graph_rate(&self.shared);
        let _ = self.tx.send(DecCmd::Seek { frac, epoch: self.epoch });
        self.shared.want_epoch.store(self.epoch, Ordering::Release);
    }

    fn stop(&mut self, cmds: &mut Producer<Cmd>) {
        self.paused = false;
        self.rt(cmds, RT_PAUSE, 0.0);
        self.seek(0.0);
    }

    // where the block is now, 0..1
    fn frac(&self) -> f64 {
        let len = self.shared.len.load(Ordering::Relaxed);
        if len == 0 { 0.0 } else { (self.shared.pos.load(Ordering::Relaxed) as f64 / len as f64).clamp(0.0, 1.0) }
    }

    fn ready(&self) -> bool {
        self.shared.state.load(Ordering::Relaxed) == READY
    }

    /// Run a verb (`play`, `pause`, `toggle`, `stop`, `rewind`, `seek` with 0..1).
    pub fn action(&mut self, verb: &str, arg: Option<f64>, cmds: &mut Producer<Cmd>) {
        let playing = self.shared.playing.load(Ordering::Relaxed);
        match verb {
            "play" if self.ready() => {
                self.paused = false;
                self.rt(cmds, RT_PLAY, 0.0);
            }
            "pause" => {
                self.paused = playing || self.paused;
                self.rt(cmds, RT_PAUSE, 0.0);
            }
            "toggle" if playing => self.action("pause", None, cmds),
            "toggle" => self.action("play", None, cmds),
            "stop" => self.stop(cmds),
            "rewind" => self.seek(0.0),
            "seek" => self.seek(arg.unwrap_or(0.0)),
            _ => {}
        }
    }

    /// Fired pulses and things to tell the user, checked on the main thread's timer.
    pub fn poll(&mut self, cmds: &mut Producer<Cmd>, pulses: &mut Vec<String>, notices: &mut Vec<String>) {
        let ended = self.shared.ended.load(Ordering::Relaxed);
        if ended != self.ended_seen {
            self.ended_seen = ended;
            pulses.push(format!("{}.ended", self.id));
            // back to the start, stopped, ready to play again
            self.stop(cmds);
        }
        // the graph runs at another rate than the queued frames were made for:
        // decode again from here at the new rate
        let rate = self.shared.rate.load(Ordering::Relaxed);
        if rate != 0 && rate != self.rate_seen && self.ready() {
            let at = self.frac();
            self.seek(at);
        }
        if self.shared.state.load(Ordering::Relaxed) == MISSING && !self.missing_told {
            self.missing_told = true;
            notices.push(format!("File Player: {} is missing", self.file));
        }
        if self.shared.many_channels.load(Ordering::Relaxed) && !self.many_told {
            self.many_told = true;
            notices.push(format!("File Player: {} has more than two channels, playing the first two", self.file));
        }
    }

    /// The file's error, once per Load.
    pub fn untold_error(&mut self) -> Option<String> {
        let e = self.error().filter(|e| self.error_told.as_ref() != Some(e))?;
        self.error_told = Some(e.clone());
        Some(e)
    }

    pub fn error(&self) -> Option<String> {
        (self.shared.state.load(Ordering::Relaxed) == FAILED).then(|| self.shared.error.lock().map(|e| e.clone()).unwrap_or_default())
    }

    pub fn file(&self) -> &str {
        &self.file
    }

    /// Status values and gates under `<id>.`.
    pub fn status(&self, values: &mut BTreeMap<String, StatusValue>, gates: &mut BTreeMap<String, bool>) {
        let sh = &self.shared;
        let playing = sh.playing.load(Ordering::Relaxed);
        let state = match sh.state.load(Ordering::Relaxed) {
            NO_FILE => "NO FILE",
            LOADING => "LOADING",
            MISSING => "MISSING",
            FAILED => "ERROR",
            _ if playing => "PLAYING",
            _ if self.paused => "PAUSED",
            _ => "STOPPED",
        };
        let rate = graph_rate(sh) as f64;
        let len = sh.len.load(Ordering::Relaxed) as f64 / rate;
        let pos = (sh.pos.load(Ordering::Relaxed) as f64 / rate).min(if len > 0.0 { len } else { f64::MAX });
        let frac = if len > 0.0 { (pos / len).clamp(0.0, 1.0) } else { 0.0 };
        let k = |s: &str| format!("{}.{s}", self.id);
        values.insert(k("state"), StatusValue::Text(state.into()));
        values.insert(k("time"), StatusValue::Text(format!("{} / {}", clock(pos), clock(len))));
        values.insert(k("pos"), StatusValue::Num((pos * 10.0).round() / 10.0));
        values.insert(k("len"), StatusValue::Num((len * 10.0).round() / 10.0));
        values.insert(k("frac"), StatusValue::Num((frac * 1000.0).round() / 1000.0));
        values.insert(k("file"), StatusValue::Text(if self.file.is_empty() { "NO FILE".into() } else { self.file.clone() }));
        values.insert(k("underruns"), StatusValue::Num(sh.underruns.load(Ordering::Relaxed) as f64));
        gates.insert(k("playing"), playing);
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.tx.send(DecCmd::Quit);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// A setting value as a path: `pkg:` is inside the mod folder; empty is none.
pub fn resolve(value: &str, mod_dir: &Path) -> Option<PathBuf> {
    let v = value.trim();
    if v.is_empty() {
        return None;
    }
    if let Some(rel) = v.strip_prefix("pkg:") {
        // a mod's own files only
        let p = Path::new(rel);
        if p.components().any(|c| !matches!(c, std::path::Component::Normal(_))) {
            return None;
        }
        return Some(mod_dir.join(p));
    }
    Some(apricott_common::paths::expand_home(v))
}

// "01:23"; hours when needed
fn clock(s: f64) -> String {
    let t = s.max(0.0) as u64;
    if t >= 3600 {
        format!("{}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60)
    } else {
        format!("{:02}:{:02}", t / 60, t % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AUDIO: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../modkit-tests/fixtures/audio");

    struct Rig {
        p: Player,
        b: PlayerBlock,
        tx: Producer<Cmd>,
        rx: rtrb::Consumer<Cmd>,
        outs: Vec<Vec<f32>>,
        params: [f32; 2],
        rate: f32,
    }

    impl Rig {
        fn new(file: &str) -> Rig {
            let (p, b) = Player::new(0, "player", Some("file".into()), 48_000.0, 20.0);
            let (tx, rx) = RingBuffer::new(64);
            let mut r = Rig { p, b, tx, rx, outs: vec![vec![0.0; 1024]; 2], params: [0.0, 0.0], rate: 48_000.0 };
            r.p.load(file, Path::new(AUDIO), &mut r.tx);
            // let the decoder open the file and fill the ring
            let t = std::time::Instant::now();
            let settled = |p: &Player| p.ready() || p.error().is_some() || p.shared.state.load(Ordering::Relaxed) == MISSING || file.is_empty();
            while !settled(&r.p) && t.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(5));
            }
            std::thread::sleep(Duration::from_millis(100));
            r
        }

        fn act(&mut self, verb: &str, arg: Option<f64>) {
            self.p.action(verb, arg, &mut self.tx);
        }

        // run `frames` frames in 256-frame cycles, keeping pace with the decoder
        fn run(&mut self, frames: usize) -> Vec<[f32; 2]> {
            let mut out = Vec::new();
            while out.len() < frames {
                while let Ok(c) = self.rx.pop() {
                    self.b.action(c.verb as usize, c.arg);
                }
                let n = 256.min(frames - out.len());
                self.b.process(&Ctx { rate: self.rate, frames: n }, &self.params, &[], &mut self.outs);
                out.extend((0..n).map(|i| [self.outs[0][i], self.outs[1][i]]));
                self.p.poll(&mut self.tx, &mut Vec::new(), &mut Vec::new());
                std::thread::sleep(Duration::from_micros(300));
            }
            out
        }

        fn status(&self, key: &str) -> StatusValue {
            let (mut v, mut g) = (BTreeMap::new(), BTreeMap::new());
            self.p.status(&mut v, &mut g);
            v.remove(&format!("player.{key}")).unwrap_or_else(|| StatusValue::Text(g[&format!("player.{key}")].to_string()))
        }
    }

    fn rms(x: &[f32]) -> f64 {
        (x.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / x.len().max(1) as f64).sqrt()
    }

    fn freq(x: &[f32], rate: f64) -> f64 {
        let at: Vec<f64> = x
            .windows(2)
            .enumerate()
            .filter(|(_, w)| w[0] < 0.0 && w[1] >= 0.0)
            .map(|(i, w)| i as f64 + (w[0] / (w[0] - w[1])) as f64)
            .collect();
        (at.len() - 1) as f64 * rate / (at[at.len() - 1] - at[0])
    }

    #[test]
    fn every_format_decodes_to_the_right_length_and_level() {
        for (name, slack) in [
            ("tone-44k-s16.wav", 0),
            ("tone-44k-s24.wav", 0),
            ("tone-44k-f32.wav", 0),
            ("tone-44k.flac", 0),
            // vorbis ends on a packet
            ("tone-44k.ogg", 64),
            // encoder delay and padding trimmed (gapless)
            ("tone-44k.mp3", 0),
            ("tone-48k-mono.wav", 0),
        ] {
            let mut s = Source::open(&Path::new(AUDIO).join(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
            let mut all = Vec::new();
            while let Some(f) = s.decode(&AtomicBool::new(false)).unwrap() {
                all.extend(f);
            }
            let want = s.rate as usize / 2;
            assert!(all.len() >= want && all.len() <= want + slack, "{name}: {} frames", all.len());
            // skip the encoders' edges, then 0.5 amplitude = -9.03 dB rms on both channels
            let mid: Vec<f32> = all[all.len() / 4..all.len() * 3 / 4].iter().map(|f| f[1]).collect();
            let db = 20.0 * rms(&mid).log10();
            // lossy at 128 kbit/s: within 0.6 dB
            let most = if name.ends_with(".mp3") { 0.6 } else { 0.2 };
            assert!((db + 9.03).abs() < most, "{name}: {db:.2} dB");
            println!("{name}: {} frames at {} Hz, {db:.2} dB rms", all.len(), s.rate);
        }
    }

    #[test]
    fn plays_44k_at_48k_at_the_same_pitch_then_stops_at_the_end() {
        let mut r = Rig::new("pkg:tone-44k-s16.wav");
        r.act("play", None);
        let out = r.run(30_000);
        let l: Vec<f32> = out.iter().map(|f| f[0]).collect();
        // 0.5 s at 48 kHz, then silence
        let last = l.iter().rposition(|v| v.abs() > 1e-3).unwrap();
        assert!((last as i64 - 24_000).abs() < 300, "sound until frame {last}");
        let f = freq(&l[2000..22_000], 48_000.0);
        assert!((f - 1000.0).abs() < 1.0, "{f} Hz");
        println!("44.1 kHz file at 48 kHz: {f:.3} Hz, {} frames", last + 1);
        assert_eq!(r.status("state"), StatusValue::Text("STOPPED".into()));
        assert_eq!(r.p.shared.ended.load(Ordering::Relaxed), 1);
        // back at the start, ready again
        assert_eq!(r.status("pos"), StatusValue::Num(0.0));
        r.act("play", None);
        let again = r.run(4800);
        assert!(rms(&again.iter().map(|f| f[0]).collect::<Vec<_>>()[1000..]) > 0.3);
    }

    #[test]
    fn loops_without_a_gap() {
        for file in ["pkg:tone-48k-mono.wav", "pkg:tone-44k-s16.wav"] {
            let mut r = Rig::new(file);
            r.params[1] = 1.0;
            r.act("play", None);
            let out = r.run(48_000 * 2);
            let l: Vec<f32> = out[1000..].iter().map(|f| f[0]).collect();
            // a 1 kHz sine at 0.5 moves at most 0.5 * 2 pi * 1000 / 48000 = 0.0654 per sample
            let step = l.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0f32, f32::max);
            assert!(step < 0.0654 * 1.02, "{file}: step {step}");
            let quiet = l.chunks(480).filter(|c| rms(c) < 0.3).count();
            assert_eq!(quiet, 0, "{file}: {quiet} quiet 10 ms windows");
            assert_eq!(r.p.shared.ended.load(Ordering::Relaxed), 0);
            assert_eq!(r.p.shared.underruns.load(Ordering::Relaxed), 0, "{file}");
            println!("{file} looped 2 s: max step {step:.4}");
        }
    }

    // a 1 s 48 kHz mono ramp 0..1, so each frame says where it came from
    fn ramp_file() -> tempfile::TempPath {
        let p = tempfile::Builder::new().suffix(".wav").tempfile().unwrap().into_temp_path();
        let spec = hound::WavSpec { channels: 1, sample_rate: 48_000, bits_per_sample: 32, sample_format: hound::SampleFormat::Float };
        let mut w = hound::WavWriter::create(&p, spec).unwrap();
        for i in 0..48_000 {
            w.write_sample(i as f32 / 48_000.0).unwrap();
        }
        w.finalize().unwrap();
        p
    }

    #[test]
    fn a_seek_drops_what_was_queued_before_it() {
        let file = ramp_file();
        let mut r = Rig::new(file.to_str().unwrap());
        r.act("play", None);
        let before = r.run(4800);
        assert!(before[4799][0] < 0.11);
        r.act("seek", Some(0.5));
        let after = r.run(4800);
        // a 5 ms fade out, then frames of the new place only: during the fade in
        // each frame divided by its fade is still the ramp from 0.5 on
        let start = after.iter().skip(240).position(|f| f[0] != 0.0).unwrap() + 240;
        for (k, f) in after[start..].iter().enumerate() {
            let fade = ((k + 1) as f32 / 240.0).min(1.0);
            let v = f[0] / fade;
            assert!((0.499..0.62).contains(&v), "frame {k} after the seek: {v}");
        }
    }

    #[test]
    fn missing_and_empty_files() {
        let r = Rig::new("/nonexistent/song.flac");
        assert_eq!(r.status("state"), StatusValue::Text("MISSING".into()));
        assert_eq!(r.status("file"), StatusValue::Text("song.flac".into()));
        let r = Rig::new("");
        assert_eq!(r.status("state"), StatusValue::Text("NO FILE".into()));
        // a pkg: path can't leave the mod folder
        assert!(resolve("pkg:../x.wav", Path::new("/m")).is_none());
        assert_eq!(resolve("pkg:samples/a.wav", Path::new("/m")), Some(PathBuf::from("/m/samples/a.wav")));
    }

    #[test]
    fn a_graph_at_another_rate_gets_frames_made_for_it() {
        // queued at 48 kHz before the node first ran, then the graph runs at 44.1 kHz
        let mut r = Rig::new("pkg:tone-48k-mono.wav");
        r.rate = 44_100.0;
        r.run(441);
        std::thread::sleep(Duration::from_millis(200));
        r.params[1] = 1.0;
        r.act("play", None);
        let out = r.run(44_100);
        let l: Vec<f32> = out[4410..].iter().map(|f| f[0]).collect();
        let f = freq(&l, 44_100.0);
        assert!((f - 1000.0).abs() < 1.0, "{f} Hz");
    }

    // a WAV with a header and no frames
    fn empty_wav(rate: u32) -> tempfile::TempPath {
        let f = tempfile::Builder::new().suffix(".wav").tempfile().unwrap().into_temp_path();
        let spec = hound::WavSpec { channels: 2, sample_rate: rate, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        hound::WavWriter::create(&f, spec).unwrap().finalize().unwrap();
        f
    }

    #[test]
    fn files_without_audio_fail_once_and_stay_quiet() {
        let garbage = tempfile::Builder::new().suffix(".mp3").tempfile().unwrap().into_temp_path();
        std::fs::write(&garbage, vec![0x5au8; 64 * 1024]).unwrap();
        let empty44 = empty_wav(44_100);
        let empty48 = empty_wav(48_000);
        for (file, why) in [(&empty44, "has no audio"), (&empty48, "has no audio"), (&garbage, "isn't a WAV, FLAC, OGG or MP3 file")] {
            let mut r = Rig::new(file.to_str().unwrap());
            r.params[1] = 1.0;
            r.act("play", None);
            r.run(4800);
            std::thread::sleep(Duration::from_millis(300));
            assert_eq!(r.status("state"), StatusValue::Text("ERROR".into()), "{}", file.display());
            assert_eq!(r.p.error().as_deref(), Some(why));
            // nothing piles up in the ring: the decoder has stopped
            assert!(r.b.ring.slots() < 16, "{} items queued", r.b.ring.slots());
            let before = r.b.ring.slots();
            std::thread::sleep(Duration::from_millis(300));
            assert_eq!(r.b.ring.slots(), before);
        }
    }

    #[test]
    fn wrap_marks_are_bounded() {
        let mut r = Rate::new(44_100, 48_000);
        let mut out = VecDeque::new();
        for _ in 0..1000 {
            r.wrap(&mut out);
        }
        assert!(r.wraps.len() <= 16 && out.is_empty());
    }

    #[test]
    fn after_the_end_the_queue_waits_for_a_new_place() {
        let mut r = Rig::new("pkg:tone-48k-mono.wav");
        r.act("play", None);
        // to the end without polling, so nothing asks for a new place yet
        let mut ended = false;
        for _ in 0..400 {
            while let Ok(c) = r.rx.pop() {
                r.b.action(c.verb as usize, c.arg);
            }
            r.b.process(&Ctx { rate: 48_000.0, frames: 256 }, &r.params, &[], &mut r.outs);
            if r.p.shared.ended.load(Ordering::Relaxed) == 1 {
                ended = true;
                break;
            }
            std::thread::sleep(Duration::from_micros(300));
        }
        assert!(ended);
        // the decoder fills the queue once and stops: the block doesn't drain it
        let filled = |r: &Rig| r.b.ring.slots();
        for _ in 0..200 {
            r.b.process(&Ctx { rate: 48_000.0, frames: 256 }, &r.params, &[], &mut r.outs);
            std::thread::sleep(Duration::from_millis(2));
        }
        let a = filled(&r);
        for _ in 0..50 {
            r.b.process(&Ctx { rate: 48_000.0, frames: 256 }, &r.params, &[], &mut r.outs);
        }
        assert!(a > 0 && filled(&r) >= a, "{a} -> {}", filled(&r));
        // a stop then finds the start at once
        let rt = r.run(256);
        assert!(rt.iter().all(|f| f[0] == 0.0));
        let t = std::time::Instant::now();
        while r.status("pos") != StatusValue::Num(0.0) && t.elapsed() < Duration::from_secs(10) {
            r.run(256);
        }
        assert_eq!(r.status("pos"), StatusValue::Num(0.0));
    }
}
