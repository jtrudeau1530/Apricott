//! The built-in DSP blocks: gain, vca, mix, pan, xfade, switch, split, tone, biquad, delay, meter,
//! env, dynamics, clock, lfo and ad.

use std::f64::consts::PI;

use super::engine::{Block, BlockInit, Ctx, ParamSrc, StatusOut};

/// Build a built-in block; None for blocks the host makes (player, recorder).
pub fn build(init: &BlockInit) -> Option<Box<dyn Block>> {
    let d = init.desc;
    let rate = init.rate;
    let smooth = |name: &str| d.param_index(name).map_or(0.0, |i| d.params[i].smooth_ms);
    let block: Box<dyn Block> = match d.spec.name {
        "gain" => Box::new(Gain { gain: Smooth::new(smooth("gain_db"), rate), mute: Ramp::new(5.0, rate), invert: Ramp::new(5.0, rate) }),
        "vca" => Box::new(Vca { offset: Smooth::new(smooth("offset"), rate), depth: Smooth::new(smooth("depth"), rate) }),
        "env" => Box::new(Env::new(rate)),
        "dynamics" => {
            // true-peak state only where `true_peak` can be on
            let tp = d.param_index("true_peak").is_some_and(|i| match d.params[i].src {
                ParamSrc::Default => false,
                ParamSrc::Fixed(v) => v >= 0.5,
                ParamSrc::Bound(_) => true,
            });
            Box::new(Dynamics::new(rate, smooth("makeup"), tp))
        }
        "clock" => Box::new(Clock::new(rate)),
        "lfo" => Box::new(Lfo { rate: rate as f64, phase: 0.0 }),
        "ad" => Box::new(Ad::new(rate)),
        "mix" => {
            let n = d.count as usize;
            Box::new(Mix {
                gains: (0..n).map(|i| Smooth::new(smooth(&format!("g{}", i + 1)), rate)).collect(),
                master: Smooth::new(smooth("master"), rate),
            })
        }
        "pan" => Box::new(Pan { pan: Smooth::new(smooth("pan"), rate) }),
        "xfade" => Box::new(Xfade { pos: Glide::new(rate) }),
        "switch" => Box::new(Switch { pos: Glide::new(rate) }),
        "split" => Box::new(Split),
        "tone" => Box::new(Tone::new(rate, smooth("freq"), smooth("level"))),
        "biquad" => Box::new(Biquad::new(rate, smooth("freq"), smooth("q"), smooth("gain_db"))),
        "delay" => {
            let max_ms = d.set.get("max_ms").and_then(toml::Value::as_integer).unwrap_or(1000) as f32;
            Box::new(Delay::new(rate, max_ms, smooth("time_ms"), smooth("feedback"), smooth("mix")))
        }
        "meter" => Box::new(Meter::new(rate)),
        _ => return None,
    };
    Some(block)
}

/// Outputs nothing (a block the host couldn't make).
pub struct Silence;

impl Block for Silence {
    fn process(&mut self, ctx: &Ctx, _: &[f32], _: &[Vec<f32>], outs: &mut [Vec<f32>]) {
        for o in outs {
            o[..ctx.frames].fill(0.0);
        }
    }
}

// ---- helpers ----

/// dB to linear gain; -inf (and anything under -150 dB) is silence, +48 dB the most.
pub fn db_to_gain(db: f32) -> f32 {
    if db.is_nan() || db < -150.0 {
        0.0
    } else {
        10f32.powf(db.min(48.0) / 20.0)
    }
}

fn finite_or(v: f32, d: f32) -> f32 {
    if v.is_finite() { v } else { d }
}

/// One-pole smoothing toward a target, per sample. Starts at the first target.
#[derive(Clone, Copy)]
pub struct Smooth {
    cur: f32,
    target: f32,
    coef: f32,
    ms: f32,
    started: bool,
}

impl Smooth {
    pub fn new(ms: f32, rate: f32) -> Self {
        let mut s = Self { cur: 0.0, target: 0.0, coef: 0.0, ms, started: false };
        s.set_rate(rate);
        s
    }

    pub fn set_rate(&mut self, rate: f32) {
        self.coef = if self.ms > 0.0 && rate > 0.0 { (-1.0 / (self.ms * 0.001 * rate)).exp() } else { 0.0 };
    }

    pub fn target(&mut self, t: f32) {
        self.target = t;
        if !self.started {
            self.started = true;
            self.cur = t;
        }
    }

    pub fn tick(&mut self) -> f32 {
        let next = self.target + (self.cur - self.target) * self.coef;
        // f32 stops moving short of the target; land on it then
        self.cur = if next == self.cur || (next - self.target).abs() < 1e-7 { self.target } else { next };
        self.cur
    }

    /// Settled on its target (no per-sample work needed).
    pub fn settled(&self) -> bool {
        self.cur == self.target
    }
}

/// A linear 0..1 ramp of fixed length.
#[derive(Clone, Copy)]
struct Ramp {
    cur: f32,
    step: f32,
    ms: f32,
    started: bool,
}

impl Ramp {
    fn new(ms: f32, rate: f32) -> Self {
        let mut r = Self { cur: 0.0, step: 1.0, ms, started: false };
        r.set_rate(rate);
        r
    }

    fn set_rate(&mut self, rate: f32) {
        self.step = 1.0 / (self.ms * 0.001 * rate).max(1.0);
    }

    // first call jumps to the target, so a block starts where it should
    fn start(&mut self, target: f32) {
        if !self.started {
            self.started = true;
            self.cur = target;
        }
    }

    fn next(&mut self, target: f32) -> f32 {
        if self.cur < target {
            self.cur = (self.cur + self.step).min(target);
        } else if self.cur > target {
            self.cur = (self.cur - self.step).max(target);
        }
        self.cur
    }
}

/// A 0..1 position gliding linearly to its target over a time given per cycle.
#[derive(Clone, Copy)]
struct Glide {
    cur: f32,
    rate: f32,
    started: bool,
}

impl Glide {
    fn new(rate: f32) -> Self {
        Self { cur: 0.0, rate, started: false }
    }

    fn next(&mut self, target: f32, time_ms: f32) -> f32 {
        if !self.started {
            self.started = true;
            self.cur = target;
        }
        let step = 1.0 / (time_ms.max(0.0) * 0.001 * self.rate).max(1.0);
        if self.cur < target {
            self.cur = (self.cur + step).min(target);
        } else if self.cur > target {
            self.cur = (self.cur - step).max(target);
        }
        self.cur
    }
}

// equal-power gains of position 0..1: (a, b)
fn equal_power(pos: f32) -> (f32, f32) {
    let a = pos.clamp(0.0, 1.0) * std::f32::consts::FRAC_PI_2;
    (a.cos(), a.sin())
}

// ---- gain, mix, pan, xfade, switch, split ----

struct Gain {
    gain: Smooth,
    mute: Ramp,
    // 0 as is, 1 inverted; the sign passes through 0 over 5 ms
    invert: Ramp,
}

impl Block for Gain {
    fn set_rate(&mut self, rate: f32) {
        self.gain.set_rate(rate);
        self.mute.set_rate(rate);
        self.invert.set_rate(rate);
    }

    fn process(&mut self, ctx: &Ctx, p: &[f32], ins: &[Vec<f32>], outs: &mut [Vec<f32>]) {
        self.gain.target(db_to_gain(p[0]));
        let open = if p[1] >= 0.5 { 0.0 } else { 1.0 };
        let flip = if p[2] >= 0.5 { 1.0 } else { 0.0 };
        self.mute.start(open);
        self.invert.start(flip);
        for (o, x) in outs[0][..ctx.frames].iter_mut().zip(&ins[0][..ctx.frames]) {
            let sign = 1.0 - 2.0 * self.invert.next(flip);
            *o = x * self.gain.tick() * self.mute.next(open) * sign;
        }
    }
}

struct Vca {
    offset: Smooth,
    depth: Smooth,
}

impl Block for Vca {
    fn set_rate(&mut self, rate: f32) {
        self.offset.set_rate(rate);
        self.depth.set_rate(rate);
    }

    fn process(&mut self, ctx: &Ctx, p: &[f32], ins: &[Vec<f32>], outs: &mut [Vec<f32>]) {
        self.offset.target(finite_or(p[0], 1.0).clamp(-4.0, 4.0));
        self.depth.target(finite_or(p[1], 0.0).clamp(-4.0, 4.0));
        let n = ctx.frames;
        for ((o, x), cv) in outs[0][..n].iter_mut().zip(&ins[0][..n]).zip(&ins[1][..n]) {
            let (x, cv) = (finite_or(*x, 0.0), finite_or(*cv, 0.0));
            *o = x * (self.offset.tick() + self.depth.tick() * cv);
        }
    }
}

struct Mix {
    gains: Vec<Smooth>,
    master: Smooth,
}

impl Block for Mix {
    fn set_rate(&mut self, rate: f32) {
        for g in &mut self.gains {
            g.set_rate(rate);
        }
        self.master.set_rate(rate);
    }

    fn process(&mut self, ctx: &Ctx, p: &[f32], ins: &[Vec<f32>], outs: &mut [Vec<f32>]) {
        let n = ctx.frames;
        let out = &mut outs[0][..n];
        out.fill(0.0);
        for (i, g) in self.gains.iter_mut().enumerate() {
            g.target(db_to_gain(p[i]));
            for (o, x) in out.iter_mut().zip(&ins[i][..n]) {
                *o += x * g.tick();
            }
        }
        self.master.target(db_to_gain(p[self.gains.len()]));
        for o in out {
            *o *= self.master.tick();
        }
    }
}

struct Pan {
    pan: Smooth,
}

impl Block for Pan {
    fn set_rate(&mut self, rate: f32) {
        self.pan.set_rate(rate);
    }

    fn process(&mut self, ctx: &Ctx, p: &[f32], ins: &[Vec<f32>], outs: &mut [Vec<f32>]) {
        self.pan.target(finite_or(p[0], 0.0).clamp(-1.0, 1.0));
        let (l, r) = outs.split_at_mut(1);
        for ((x, a), b) in ins[0][..ctx.frames].iter().zip(&mut l[0][..ctx.frames]).zip(&mut r[0][..ctx.frames]) {
            let (gl, gr) = equal_power((self.pan.tick() + 1.0) * 0.5);
            *a = x * gl;
            *b = x * gr;
        }
    }
}

struct Xfade {
    pos: Glide,
}

impl Block for Xfade {
    fn set_rate(&mut self, rate: f32) {
        self.pos.rate = rate;
    }

    fn process(&mut self, ctx: &Ctx, p: &[f32], ins: &[Vec<f32>], outs: &mut [Vec<f32>]) {
        let (target, time) = (finite_or(p[0], 0.0).clamp(0.0, 1.0), finite_or(p[1], 0.0));
        let n = ctx.frames;
        for ((o, a), b) in outs[0][..n].iter_mut().zip(&ins[0][..n]).zip(&ins[1][..n]) {
            let (ga, gb) = equal_power(self.pos.next(target, time));
            *o = a * ga + b * gb;
        }
    }
}

struct Switch {
    pos: Glide,
}

impl Block for Switch {
    fn set_rate(&mut self, rate: f32) {
        self.pos.rate = rate;
    }

    fn process(&mut self, ctx: &Ctx, p: &[f32], ins: &[Vec<f32>], outs: &mut [Vec<f32>]) {
        let (target, time) = (if p[0] >= 0.5 { 1.0 } else { 0.0 }, finite_or(p[1], 10.0));
        let n = ctx.frames;
        for ((o, a), b) in outs[0][..n].iter_mut().zip(&ins[0][..n]).zip(&ins[1][..n]) {
            // equal gain: a and b are usually the same signal, processed or not
            let t = self.pos.next(target, time);
            let (ga, gb) = (1.0 - t, t);
            *o = a * ga + b * gb;
        }
    }
}

struct Split;

impl Block for Split {
    fn process(&mut self, ctx: &Ctx, _: &[f32], ins: &[Vec<f32>], outs: &mut [Vec<f32>]) {
        for o in outs {
            o[..ctx.frames].copy_from_slice(&ins[0][..ctx.frames]);
        }
    }
}

// ---- tone ----

const SINE: usize = 0;
const WHITE: usize = 4;
const PINK: usize = 5;

// Band-limited square, saw and triangle: one table per octave of harmonic
// limit, so no harmonic ever passes Nyquist.
const TABLE_LEN: usize = 4096;
const TABLE_LEVELS: usize = 10;

struct Tables([[Vec<f32>; TABLE_LEVELS]; 3]);

static TABLES: std::sync::OnceLock<Tables> = std::sync::OnceLock::new();

impl Tables {
    fn get() -> &'static Tables {
        TABLES.get_or_init(|| Tables([0, 1, 2].map(|w| std::array::from_fn(|lvl| Self::table(w, 1 << lvl)))))
    }

    // wave 0 square, 1 saw, 2 triangle, with harmonics 1..=limit, peak 1
    fn table(wave: usize, limit: usize) -> Vec<f32> {
        let mut t = vec![0f64; TABLE_LEN];
        for k in 1..=limit {
            let a = match wave {
                0 if k % 2 == 1 => 4.0 / (PI * k as f64),
                1 => -2.0 / (PI * k as f64),
                2 if k % 2 == 1 => -8.0 / (PI * PI * (k * k) as f64),
                _ => continue,
            };
            // rotate a unit vector instead of calling sin/cos per sample
            let (ds, dc) = (2.0 * PI * k as f64 / TABLE_LEN as f64).sin_cos();
            let (mut s, mut c) = (0.0f64, 1.0f64);
            for v in &mut t {
                *v += a * if wave == 2 { c } else { s };
                (s, c) = (s * dc + c * ds, c * dc - s * ds);
            }
        }
        let peak = t.iter().fold(0f64, |m, v| m.max(v.abs())).max(1e-9);
        t.iter().map(|v| (v / peak) as f32).collect()
    }

    // the richest table whose top harmonic stays under Nyquist
    fn pick(&self, wave: usize, dt: f64) -> &[f32] {
        let harmonics = (0.5 / dt.max(1e-9)) as usize;
        let lvl = (usize::BITS - 1 - harmonics.max(1).leading_zeros()) as usize;
        &self.0[wave - 1][lvl.min(TABLE_LEVELS - 1)]
    }
}

struct Tone {
    rate: f64,
    phase: f64,
    freq: Smooth,
    level: Smooth,
    on: Ramp,
    noise: u32,
    pink: [f32; 7],
    tables: &'static Tables,
}

impl Tone {
    fn new(rate: f32, freq_ms: f32, level_ms: f32) -> Self {
        Self {
            rate: rate as f64,
            phase: 0.0,
            freq: Smooth::new(freq_ms, rate),
            level: Smooth::new(level_ms, rate),
            on: Ramp::new(20.0, rate),
            noise: 0x9E37_79B9,
            pink: [0.0; 7],
            tables: Tables::get(),
        }
    }

    fn white(&mut self) -> f32 {
        // xorshift32
        let mut x = self.noise;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.noise = x;
        (x as f32 / u32::MAX as f32) * 2.0 - 1.0
    }

    // Paul Kellet's refined pink filter
    fn pink(&mut self) -> f32 {
        let w = self.white();
        let b = &mut self.pink;
        b[0] = 0.99886 * b[0] + w * 0.0555179;
        b[1] = 0.99332 * b[1] + w * 0.0750759;
        b[2] = 0.96900 * b[2] + w * 0.153852;
        b[3] = 0.86650 * b[3] + w * 0.3104856;
        b[4] = 0.55000 * b[4] + w * 0.5329522;
        b[5] = -0.7616 * b[5] - w * 0.0168980;
        let out = b[0] + b[1] + b[2] + b[3] + b[4] + b[5] + b[6] + w * 0.5362;
        b[6] = w * 0.115926;
        out * 0.11
    }
}

impl Block for Tone {
    fn set_rate(&mut self, rate: f32) {
        self.rate = rate as f64;
        self.freq.set_rate(rate);
        self.level.set_rate(rate);
        self.on.set_rate(rate);
    }

    fn process(&mut self, ctx: &Ctx, p: &[f32], _: &[Vec<f32>], outs: &mut [Vec<f32>]) {
        let wave = if p[0].is_finite() { (p[0].max(0.0) as usize).min(PINK) } else { SINE };
        let nyquist = (self.rate * 0.5) as f32;
        self.freq.target(finite_or(p[1], 440.0).clamp(1.0, nyquist * 0.98));
        self.level.target(db_to_gain(p[2]));
        let on = if p[3] >= 0.5 { 1.0 } else { 0.0 };
        self.on.start(on);
        for o in &mut outs[0][..ctx.frames] {
            let dt = self.freq.tick() as f64 / self.rate;
            let v = match wave {
                SINE => (2.0 * PI * self.phase).sin() as f32,
                WHITE => self.white(),
                PINK => self.pink(),
                _ => {
                    let t = self.tables.pick(wave, dt);
                    let x = self.phase * TABLE_LEN as f64;
                    let i = x as usize % TABLE_LEN;
                    let f = (x - x.floor()) as f32;
                    t[i] + (t[(i + 1) % TABLE_LEN] - t[i]) * f
                }
            };
            self.phase += dt;
            if self.phase >= 1.0 {
                self.phase -= self.phase.floor();
            }
            *o = v * self.level.tick() * self.on.next(on);
        }
    }
}

// ---- biquad ----

struct Biquad {
    rate: f64,
    freq: Smooth,
    q: Smooth,
    gain: Smooth,
    mode: usize,
    // b0 b1 b2 a1 a2 (normalized), and the params they were made from
    c: [f64; 5],
    made: Option<(usize, f32, f32, f32)>,
    z1: f64,
    z2: f64,
}

// coefficients are recomputed at most this often while params move
const COEF_STEP: usize = 32;

impl Biquad {
    fn new(rate: f32, freq_ms: f32, q_ms: f32, gain_ms: f32) -> Self {
        Self {
            rate: rate as f64,
            freq: Smooth::new(freq_ms, rate),
            q: Smooth::new(q_ms, rate),
            gain: Smooth::new(gain_ms, rate),
            mode: 0,
            c: [1.0, 0.0, 0.0, 0.0, 0.0],
            made: None,
            z1: 0.0,
            z2: 0.0,
        }
    }

    fn coefs(&mut self, freq: f32, q: f32, gain_db: f32) {
        let key = (self.mode, freq, q, gain_db);
        if self.made == Some(key) {
            return;
        }
        self.made = Some(key);
        self.c = rbj(self.mode, freq as f64, q as f64, gain_db as f64, self.rate);
    }
}

/// RBJ cookbook coefficients (b0, b1, b2, a1, a2), normalized by a0.
pub fn rbj(mode: usize, freq: f64, q: f64, gain_db: f64, rate: f64) -> [f64; 5] {
    let w0 = 2.0 * PI * (freq / rate).clamp(1e-5, 0.49);
    let (sw, cw) = w0.sin_cos();
    let alpha = sw / (2.0 * q.max(0.05));
    let a = 10f64.powf(gain_db / 40.0);
    let (b0, b1, b2, a0, a1, a2) = match mode {
        0 => ((1.0 - cw) / 2.0, 1.0 - cw, (1.0 - cw) / 2.0, 1.0 + alpha, -2.0 * cw, 1.0 - alpha),
        1 => ((1.0 + cw) / 2.0, -(1.0 + cw), (1.0 + cw) / 2.0, 1.0 + alpha, -2.0 * cw, 1.0 - alpha),
        2 => (alpha, 0.0, -alpha, 1.0 + alpha, -2.0 * cw, 1.0 - alpha),
        3 => (1.0, -2.0 * cw, 1.0, 1.0 + alpha, -2.0 * cw, 1.0 - alpha),
        4 => (1.0 + alpha * a, -2.0 * cw, 1.0 - alpha * a, 1.0 + alpha / a, -2.0 * cw, 1.0 - alpha / a),
        5 | 6 => {
            let sa = 2.0 * a.sqrt() * alpha;
            let s = if mode == 5 { 1.0 } else { -1.0 };
            (
                a * ((a + 1.0) - s * (a - 1.0) * cw + sa),
                s * 2.0 * a * ((a - 1.0) - s * (a + 1.0) * cw),
                a * ((a + 1.0) - s * (a - 1.0) * cw - sa),
                (a + 1.0) + s * (a - 1.0) * cw + sa,
                -s * 2.0 * ((a - 1.0) + s * (a + 1.0) * cw),
                (a + 1.0) + s * (a - 1.0) * cw - sa,
            )
        }
        _ => (1.0 - alpha, -2.0 * cw, 1.0 + alpha, 1.0 + alpha, -2.0 * cw, 1.0 - alpha),
    };
    [b0 / a0, b1 / a0, b2 / a0, a1 / a0, a2 / a0]
}

impl Block for Biquad {
    fn set_rate(&mut self, rate: f32) {
        self.rate = rate as f64;
        self.freq.set_rate(rate);
        self.q.set_rate(rate);
        self.gain.set_rate(rate);
        self.made = None;
    }

    fn process(&mut self, ctx: &Ctx, p: &[f32], ins: &[Vec<f32>], outs: &mut [Vec<f32>]) {
        self.mode = if p[0].is_finite() { (p[0].max(0.0) as usize).min(7) } else { 0 };
        let nyq = (self.rate * 0.49) as f32;
        self.freq.target(finite_or(p[1], 1000.0).clamp(10.0, nyq));
        self.q.target(finite_or(p[2], 0.707).clamp(0.1, 18.0));
        self.gain.target(finite_or(p[3], 0.0).clamp(-24.0, 24.0));
        let n = ctx.frames;
        let mut i = 0;
        while i < n {
            let end = (i + COEF_STEP).min(n);
            let (mut f, mut q, mut g) = (0.0, 0.0, 0.0);
            for _ in i..end {
                f = self.freq.tick();
                q = self.q.tick();
                g = self.gain.tick();
            }
            self.coefs(f, q, g);
            let [b0, b1, b2, a1, a2] = self.c;
            for (o, x) in outs[0][i..end].iter_mut().zip(&ins[0][i..end]) {
                let x = *x as f64;
                let y = b0 * x + self.z1;
                self.z1 = b1 * x - a1 * y + self.z2;
                self.z2 = b2 * x - a2 * y;
                *o = y as f32;
            }
            i = end;
        }
        // a NaN fed in must not stick or go on
        if !self.z1.is_finite() || !self.z2.is_finite() {
            self.z1 = 0.0;
            self.z2 = 0.0;
            outs[0][..n].fill(0.0);
        }
    }
}

// ---- delay ----

/// Shortest glide of a delay time change, ms.
pub const TIME_GLIDE_MS: f32 = 150.0;

struct Delay {
    rate: f32,
    max_ms: f32,
    buf: Vec<f32>,
    pos: usize,
    // delay in samples, gliding in f64 toward a whole number of samples, and the time asked for in ms
    time: f64,
    asked_ms: f64,
    time_ms: f32,
    time_coef: f64,
    started: bool,
    feedback: Smooth,
    mix: Smooth,
}

impl Delay {
    fn new(rate: f32, max_ms: f32, time_ms: f32, fb_ms: f32, mix_ms: f32) -> Self {
        // room for the longest delay at 192 kHz, so a rate change never allocates
        let len = (max_ms.clamp(1.0, 2000.0) * 0.001 * 192_000.0) as usize + 3;
        Self {
            rate,
            max_ms: max_ms.clamp(1.0, 2000.0),
            buf: vec![0.0; len],
            pos: 0,
            time: 0.0,
            asked_ms: 0.0,
            // a slow glide, so a time change is a pitch bend instead of a crackle
            time_ms: time_ms.max(TIME_GLIDE_MS),
            time_coef: (-1.0 / (time_ms.max(TIME_GLIDE_MS) as f64 * 0.001 * rate as f64)).exp(),
            started: false,
            feedback: Smooth::new(fb_ms, rate),
            mix: Smooth::new(mix_ms, rate),
        }
    }
}

impl Block for Delay {
    fn set_rate(&mut self, rate: f32) {
        // the time is in samples: keep it the same in ms, on a whole sample if it was settled
        let settled = (self.time - (self.asked_ms * self.rate as f64 / 1000.0).round()).abs() < 1e-9;
        self.time = if settled { (self.asked_ms * rate as f64 / 1000.0).round() } else { self.time * rate as f64 / self.rate as f64 };
        self.rate = rate;
        self.time_coef = (-1.0 / (self.time_ms as f64 * 0.001 * rate as f64)).exp();
        self.feedback.set_rate(rate);
        self.mix.set_rate(rate);
    }

    fn process(&mut self, ctx: &Ctx, p: &[f32], ins: &[Vec<f32>], outs: &mut [Vec<f32>]) {
        let max = self.max_ms.min(self.buf.len() as f32 / self.rate * 1000.0 - 1.0);
        // a whole number of samples: once settled the read is exact, with no interpolation
        self.asked_ms = finite_or(p[0], 0.0).clamp(0.0, max) as f64;
        let target = (self.asked_ms * self.rate as f64 / 1000.0).round();
        if !self.started {
            self.started = true;
            self.time = target;
        }
        self.feedback.target(finite_or(p[1], 0.0).clamp(0.0, 0.95));
        self.mix.target(finite_or(p[2], 0.5).clamp(0.0, 1.0));
        let len = self.buf.len();
        let (out, rest) = outs.split_at_mut(1);
        let (dry_out, wet_out) = rest.split_at_mut(1);
        for (i, x) in ins[0][..ctx.frames].iter().enumerate() {
            // while it glides the read falls between two samples; 0 is the input itself
            self.time = target + (self.time - target) * self.time_coef;
            if (self.time - target).abs() < 1e-3 {
                self.time = target;
            }
            let d = self.time.clamp(0.0, (len - 2) as f64);
            let (k, f) = (d.floor() as usize, (d - d.floor()) as f32);
            let at = |k: usize| if k == 0 { *x } else { self.buf[(self.pos + len - k) % len] };
            let wet = at(k) + (at(k + 1) - at(k)) * f;
            let fb = self.feedback.tick();
            // under one sample there's no room for a repeat
            self.buf[self.pos] = if d >= 1.0 { x + wet * fb } else { *x };
            self.pos = (self.pos + 1) % len;
            let mix = self.mix.tick();
            dry_out[0][i] = x * (1.0 - mix);
            wet_out[0][i] = wet * mix;
            out[0][i] = dry_out[0][i] + wet_out[0][i];
        }
        if out[0][..ctx.frames].iter().any(|v| !v.is_finite()) {
            self.buf.fill(0.0);
            for o in outs.iter_mut() {
                o[..ctx.frames].fill(0.0);
            }
        }
    }
}

// ---- meter ----

struct Meter {
    rate: f32,
    peak: f32,
    sum: f64,
    count: usize,
    rms: f32,
}

impl Meter {
    fn new(rate: f32) -> Self {
        Self { rate, peak: 0.0, sum: 0.0, count: 0, rms: 0.0 }
    }
}

impl Block for Meter {
    fn set_rate(&mut self, rate: f32) {
        self.rate = rate;
    }

    fn process(&mut self, ctx: &Ctx, _: &[f32], ins: &[Vec<f32>], _: &mut [Vec<f32>]) {
        let window = (self.rate / 30.0) as usize;
        self.peak = 0.0;
        for x in &ins[0][..ctx.frames] {
            let a = x.abs();
            if a.is_finite() {
                self.peak = self.peak.max(a);
                self.sum += (a * a) as f64;
            }
            self.count += 1;
            if self.count >= window.max(1) {
                self.rms = (self.sum / self.count as f64).sqrt() as f32;
                self.sum = 0.0;
                self.count = 0;
            }
        }
    }

    // level: linear peak since the main thread last took it; rms: linear, last window
    fn report(&mut self, out: &StatusOut) {
        out.raise(0, self.peak);
        out.set(1, self.rms);
    }
}

// ---- env, dynamics ----

/// One-pole coefficient for a time constant: after `ms` a step has gone 63.2 % of the way.
pub fn pole(ms: f32, rate: f32) -> f32 {
    if ms > 0.0 && rate > 0.0 { (-1.0 / (ms * 0.001 * rate)).exp() } else { 0.0 }
}

// level in dBFS, -120 for silence
fn to_db(x: f32) -> f32 {
    20.0 * x.abs().max(1e-6).log10()
}

// 0..1 over -60..0 dB, as meters show it
fn meter_frac(db: f32) -> f32 {
    ((db + 60.0) / 60.0).clamp(0.0, 1.0)
}

struct Env {
    rate: f32,
    // the envelope, or its square in rms mode
    e: f32,
    rms: bool,
}

impl Env {
    fn new(rate: f32) -> Self {
        Self { rate, e: 0.0, rms: false }
    }
}

impl Block for Env {
    fn set_rate(&mut self, rate: f32) {
        self.rate = rate;
    }

    fn process(&mut self, ctx: &Ctx, p: &[f32], ins: &[Vec<f32>], outs: &mut [Vec<f32>]) {
        let rms = p[0] >= 0.5;
        if rms != self.rms {
            self.rms = rms;
            self.e = 0.0;
        }
        let (ca, cr) = (pole(finite_or(p[1], 10.0).max(0.0), self.rate), pole(finite_or(p[2], 150.0).max(0.0), self.rate));
        for (o, x) in outs[0][..ctx.frames].iter_mut().zip(&ins[0][..ctx.frames]) {
            let x = if x.is_finite() { if rms { x * x } else { x.abs() } } else { 0.0 };
            let c = if x > self.e { ca } else { cr };
            self.e = x + (self.e - x) * c;
            *o = if rms { self.e.sqrt() } else { self.e };
        }
    }

    fn report(&mut self, out: &StatusOut) {
        out.set(0, meter_frac(to_db(if self.rms { self.e.sqrt() } else { self.e })));
    }
}

const COMPRESSOR: usize = 0;
const LIMITER: usize = 1;
const EXPANDER: usize = 2;
const GATE: usize = 3;
const DUCKER: usize = 4;
/// How long a gate, expander or ducker holds a peak of the level before it drops, ms.
pub const DETECT_MS: f32 = 25.0;
/// A gate or ducker opens above its threshold and closes this far under it.
pub const HYSTERESIS_DB: f32 = 3.0;

/// Gain change in dB of a compressor (slope `s` = 1/ratio - 1) at level `x`, soft knee `w` dB wide.
pub fn compress_db(x: f32, t: f32, s: f32, w: f32) -> f32 {
    let over = x - t;
    if w > 0.0 && over.abs() <= w / 2.0 {
        s * (over + w / 2.0).powi(2) / (2.0 * w)
    } else if over > 0.0 {
        s * over
    } else {
        0.0
    }
}

struct Dynamics {
    rate: f32,
    // gain change now, dB
    g: f32,
    open: bool,
    started: bool,
    // peak-held level of the detected signal, and samples left to hold it
    held: f32,
    peak_left: u32,
    // samples a gate or ducker stays as it is after the level drops
    hold_left: u32,
    makeup: Smooth,
    // the true-peak state, only in blocks that can use it
    tp: Option<Box<TruePeak>>,
    // most reduction since the main thread last read it, dB (positive)
    most: f32,
}

// ---- true peak ----

struct TruePeak {
    look: Lookahead<TP_TAPS>,
    // the limiter's second pass, and the first pass's gain waiting for it
    look2: Lookahead<TP_TAPS2>,
    g1: [f32; RING],
    g1_at: usize,
}

impl TruePeak {
    fn new() -> Self {
        Self { look: Lookahead::new(), look2: Lookahead::new(), g1: [1.0; RING], g1_at: 0 }
    }
}

/// Points between two samples the true-peak detector looks at (8x).
const TP_OVER: usize = 8;
/// Samples of history each in-between point is made from.
const TP_TAPS: usize = 48;
/// The same for the limiter's second pass: longer, so it reads close to Nyquist.
const TP_TAPS2: usize = 128;
/// The look-ahead window, ms: the gain ramps down over it before a peak.
pub const LOOKAHEAD_MS: f32 = 1.5;
// longest look-ahead window, at 192 kHz
const LOOK_MAX: usize = 288;
const RING: usize = 1024;

/// How far under the threshold a limiter's second pass aims, dB.
pub const TP_MARGIN_DB: f32 = 0.1;
/// The second pass's look-ahead window, ms.
pub const LOOKAHEAD2_MS: f32 = 0.5;

/// Samples a `true_peak` dynamics block holds its audio back at `rate` (a limiter makes two passes).
pub fn true_peak_latency(rate: f32, limiter: bool) -> usize {
    let one = TP_TAPS / 2 + look_len(rate) - 1;
    if limiter { one + TP_TAPS2 / 2 + look2_len(rate) - 1 } else { one }
}

fn look2_len(rate: f32) -> usize {
    ((LOOKAHEAD2_MS * 0.001 * rate).round() as usize).clamp(1, LOOK_MAX)
}

fn look_len(rate: f32) -> usize {
    ((LOOKAHEAD_MS * 0.001 * rate).round() as usize).clamp(1, LOOK_MAX)
}

// windowed-sinc weights for the 7 points between the two middle samples of N,
// each row summing to 1
fn true_peak_taps<const N: usize>(beta: f64) -> [[f32; N]; TP_OVER - 1] {
    let mut taps = [[0f32; N]; TP_OVER - 1];
    let mid = (N / 2 - 1) as f64;
    for (p, row) in taps.iter_mut().enumerate() {
        let t = mid + (p + 1) as f64 / TP_OVER as f64;
        let mut w = [0f64; N];
        for (k, v) in w.iter_mut().enumerate() {
            let x = t - k as f64;
            let sinc = if x == 0.0 { 1.0 } else { (PI * x).sin() / (PI * x) };
            // Kaiser window over the taps
            let r = x / (N as f64 / 2.0 + 0.5);
            *v = sinc * bessel_i0(beta * (1.0 - r * r).max(0.0).sqrt()) / bessel_i0(beta);
        }
        let sum: f64 = w.iter().sum();
        for (r, v) in row.iter_mut().zip(w) {
            *r = (v / sum) as f32;
        }
    }
    taps
}

// modified Bessel function of the first kind, order 0
fn bessel_i0(x: f64) -> f64 {
    let (mut sum, mut term) = (1.0, 1.0);
    for k in 1..32 {
        term *= (x / 2.0) / k as f64;
        sum += term * term;
    }
    sum
}

static TAPS: std::sync::OnceLock<[[f32; TP_TAPS]; TP_OVER - 1]> = std::sync::OnceLock::new();
static TAPS2: std::sync::OnceLock<[[f32; TP_TAPS2]; TP_OVER - 1]> = std::sync::OnceLock::new();

fn taps1() -> &'static [[f32; TP_TAPS]; TP_OVER - 1] {
    TAPS.get_or_init(|| true_peak_taps(8.0))
}

fn taps2() -> &'static [[f32; TP_TAPS2]; TP_OVER - 1] {
    TAPS2.get_or_init(|| true_peak_taps(6.0))
}

// the wave at 8x between the two middle samples, both ends included
fn interval_points<const N: usize>(h: &[f32; N], taps: &[[f32; N]; TP_OVER - 1]) -> [f32; TP_OVER + 1] {
    let mid = N / 2 - 1;
    let mut pts = [0f32; TP_OVER + 1];
    pts[0] = h[mid];
    pts[TP_OVER] = h[mid + 1];
    for (p, row) in pts[1..TP_OVER].iter_mut().zip(taps) {
        *p = row.iter().zip(h).map(|(a, b)| a * b).sum();
    }
    pts
}

// highest magnitude of a wave given at even steps, each peak refined with a parabola
// through it and its neighbours, so a peak between two points isn't missed
fn refined_peak(pts: &[f32]) -> f32 {
    let mut m = pts.iter().fold(0f32, |m, v| m.max(v.abs()));
    for w in pts.windows(3) {
        let (a, b, c) = (w[0], w[1], w[2]);
        let curve = a - 2.0 * b + c;
        // a top (or a bottom) at b
        if (b > a && b >= c && curve < 0.0) || (b < a && b <= c && curve > 0.0) {
            m = m.max((b - (a - c) * (a - c) / (8.0 * curve)).abs());
        }
    }
    m
}

// The look-ahead path: true-peak history, then for the gain a sliding minimum over the
// window, a release, and a moving average over the window, so the gain is down before a
// peak arrives and never changes faster than the window allows. All preallocated.
struct Lookahead<const N: usize> {
    hist: [[f32; N]; 2],
    // the 8x points of the interval before, per signal
    prev: [[f32; TP_OVER + 1]; 2],
    // audio waiting for its gain
    audio: [f32; RING],
    // wanted gain in dB per sample, for the sliding minimum (a queue of indexes)
    want: [f32; RING],
    mins: [usize; RING],
    min_head: usize,
    min_len: usize,
    // gain after the release, linear, for the moving average
    gains: [f32; RING],
    sum: f64,
    n: usize,
    released: f32,
}

impl<const N: usize> Lookahead<N> {
    fn new() -> Self {
        Self {
            hist: [[0.0; N]; 2],
            prev: [[0.0; TP_OVER + 1]; 2],
            audio: [0.0; RING],
            want: [0.0; RING],
            mins: [0; RING],
            min_head: 0,
            min_len: 0,
            gains: [1.0; RING],
            sum: 0.0,
            n: 0,
            released: 0.0,
        }
    }

    // push a sample of in and side; the true-peak level of the sample `N / 2` back, and that sample
    fn detect(&mut self, x: f32, s: f32, use_in: bool, use_side: bool, taps: &[[f32; N]; TP_OVER - 1]) -> (f32, f32) {
        for (h, v) in self.hist.iter_mut().zip([x, s]) {
            h.copy_within(1.., 0);
            h[N - 1] = v;
        }
        let mut level = 0f32;
        for (k, used) in [use_in, use_side].into_iter().enumerate() {
            if !used {
                continue;
            }
            let pts = interval_points(&self.hist[k], taps);
            // the sample sits between the interval before it and this one
            let mut both = [0f32; 2 * TP_OVER + 1];
            both[..=TP_OVER].copy_from_slice(&self.prev[k]);
            both[TP_OVER..].copy_from_slice(&pts);
            level = level.max(refined_peak(&both));
            self.prev[k] = pts;
        }
        (level, self.hist[0][N / 2 - 1])
    }

    // the wanted gain (dB) and audio of a sample in; the gain (linear) and audio `len - 1` samples back out
    fn step(&mut self, want: f32, x: f32, len: usize, release: f32) -> (f32, f32) {
        let i = self.n;
        if i == 0 {
            // before the start the gain was 1
            self.sum = len as f64;
        }
        self.audio[i % RING] = x;
        self.want[i % RING] = want;
        // sliding minimum of the wanted gain over the last `len` samples
        while self.min_len > 0 && self.want[self.mins[(self.min_head + self.min_len - 1) % RING] % RING] >= want {
            self.min_len -= 1;
        }
        self.mins[(self.min_head + self.min_len) % RING] = i;
        self.min_len += 1;
        while self.mins[self.min_head] + len <= i {
            self.min_head = (self.min_head + 1) % RING;
            self.min_len -= 1;
        }
        let low = self.want[self.mins[self.min_head] % RING];
        // down at once, back up at the release
        self.released = if low < self.released { low } else { low + (self.released - low) * release };
        let g = 10f32.powf(self.released / 20.0);
        // moving average of the last `len` gains: a ramp as long as the window
        let gone = if i >= len { self.gains[(i - len) % RING] } else { 1.0 };
        self.sum += g as f64 - gone as f64;
        self.gains[i % RING] = g;
        self.n += 1;
        let gain = (self.sum / len as f64).min(1.0) as f32;
        (gain, if i + 1 >= len { self.audio[(i + 1 - len) % RING] } else { 0.0 })
    }
}

impl Dynamics {
    fn new(rate: f32, makeup_ms: f32, true_peak: bool) -> Self {
        taps1();
        taps2();
        Self {
            rate,
            g: 0.0,
            open: false,
            started: false,
            held: 0.0,
            peak_left: 0,
            hold_left: 0,
            makeup: Smooth::new(makeup_ms, rate),
            tp: true_peak.then(|| Box::new(TruePeak::new())),
            most: 0.0,
        }
    }
}

impl Block for Dynamics {
    fn set_rate(&mut self, rate: f32) {
        self.rate = rate;
        self.makeup.set_rate(rate);
        // starts over at the new rate; in place, so nothing is allocated
        if let Some(tp) = self.tp.as_deref_mut() {
            *tp = TruePeak::new();
        }
    }

    fn process(&mut self, ctx: &Ctx, p: &[f32], ins: &[Vec<f32>], outs: &mut [Vec<f32>]) {
        let mode = if p[0].is_finite() { (p[0].max(0.0) as usize).min(DUCKER) } else { COMPRESSOR };
        let t = finite_or(p[1], -18.0).clamp(-100.0, 0.0);
        let ratio = finite_or(p[2], 4.0).clamp(1.0, 100.0);
        let knee = finite_or(p[3], 0.0).clamp(0.0, 48.0);
        let ca = pole(finite_or(p[4], 10.0).clamp(0.0, 5000.0), self.rate);
        let cr = pole(finite_or(p[5], 150.0).clamp(0.0, 5000.0), self.rate);
        self.makeup.target(db_to_gain(finite_or(p[6], 0.0).clamp(-24.0, 48.0)));
        let range = finite_or(p[7], -80.0).clamp(-120.0, 0.0);
        let side = p[8] >= 0.5 || mode == DUCKER;
        let link = p[9] >= 0.5;
        let hold_n = (finite_or(p[10], 0.0).clamp(0.0, 5000.0) * 0.001 * self.rate) as u32;
        // only compressors and limiters look ahead
        let true_peak = p[11] >= 0.5 && mode <= LIMITER && self.tp.is_some();
        let window = (DETECT_MS * 0.001 * self.rate) as u32;
        let len = look_len(self.rate);
        let len2 = look2_len(self.rate);
        let (taps, taps_2) = (taps1(), taps2());
        let n = ctx.frames;
        let (out, rest) = outs.split_at_mut(1);
        // what to read: in, side, or the louder of the two (a linked pair)
        let (use_in, use_side) = (link || !side, link || side);
        for i in 0..n {
            let fin = |v: f32| if v.is_finite() { v } else { 0.0 };
            let (x, s) = (fin(ins[0][i]), fin(ins[1][i]));
            if let (true, Some(tp)) = (true_peak, self.tp.as_deref_mut()) {
                let (level, x) = tp.look.detect(x, s, use_in, use_side, taps);
                let level = to_db(level);
                let want = match mode {
                    COMPRESSOR => compress_db(level, t, 1.0 / ratio - 1.0, knee),
                    _ => compress_db(level, t, -1.0, knee),
                };
                let (mut gain, mut x) = tp.look.step(want, x, len, cr);
                if mode == LIMITER {
                    // a second pass on what the first let through: its own gain change
                    // makes small new peaks between samples, and this one catches them
                    let y = x * gain;
                    // the first pass's gain, held back as long as the second pass holds the audio
                    let k = tp.g1_at % RING;
                    tp.g1[k] = gain;
                    let late = tp.g1[(tp.g1_at + RING - (TP_TAPS2 / 2 + len2 - 1)) % RING];
                    tp.g1_at += 1;
                    let (level, y_late) = tp.look2.detect(y, 0.0, true, false, taps_2);
                    // aim a little under, for what the interpolator can't see
                    let want2 = compress_db(to_db(level), t - TP_MARGIN_DB, -1.0, 0.0);
                    let (gain2, y) = tp.look2.step(want2, y_late, len2, cr);
                    x = y;
                    gain = gain2;
                    self.g = to_db(late * gain2);
                } else {
                    self.g = to_db(gain);
                }
                out[0][i] = x * gain * self.makeup.tick();
                rest[0][i] = 10f32.powf(self.g / 20.0);
                self.most = self.most.max(-self.g);
                continue;
            }
            let raw = if use_in { x.abs() } else { 0.0 }.max(if use_side { s.abs() } else { 0.0 });
            // gates, expanders and duckers hold each peak for DETECT_MS, so a wave's zero
            // crossings don't close them
            if raw >= self.held || self.peak_left == 0 {
                self.held = raw;
                self.peak_left = window;
            } else {
                self.peak_left -= 1;
            }
            let level = to_db(if mode >= EXPANDER { self.held } else { raw });
            let want = match mode {
                COMPRESSOR => compress_db(level, t, 1.0 / ratio - 1.0, knee),
                LIMITER => compress_db(level, t, -1.0, knee),
                // mirrored: under the threshold the level falls `ratio` times as fast
                EXPANDER => (-compress_db(-level, -t, ratio - 1.0, knee)).max(range),
                _ => {
                    if level > t {
                        self.open = true;
                        self.hold_left = hold_n;
                    } else if level < t - HYSTERESIS_DB {
                        if self.hold_left > 0 {
                            self.hold_left -= 1;
                        } else {
                            self.open = false;
                        }
                    }
                    match (mode, self.open) {
                        (GATE, true) | (DUCKER, false) => 0.0,
                        _ => range,
                    }
                }
            };
            if !self.started {
                self.started = true;
                self.g = want;
            }
            // attack is the move into more reduction; gates and expanders attack as they open
            let opens = mode == GATE || mode == EXPANDER;
            let c = if (want < self.g) != opens { ca } else { cr };
            self.g = want + (self.g - want) * c;
            if (self.g - want).abs() < 1e-6 {
                self.g = want;
            }
            let gain = 10f32.powf(self.g / 20.0);
            out[0][i] = x * gain * self.makeup.tick();
            rest[0][i] = gain;
            self.most = self.most.max(-self.g);
        }
    }

    fn report(&mut self, out: &StatusOut) {
        // peaks since the last read; + 0.0 turns -0 into 0
        out.raise(0, self.most + 0.0);
        out.set(1, if self.open { 1.0 } else { 0.0 });
        out.raise(2, (self.most / 24.0).clamp(0.0, 1.0));
        self.most = 0.0;
    }
}

// ---- clock, lfo, ad ----

struct Clock {
    rate: f32,
    // samples until the next beat
    left: f64,
    // beats since the start, 0 before the first
    count: u32,
    running: bool,
    // samples the light stays on
    light: usize,
    beats: f32,
    bars: f32,
}

// the beat light stays on this long
const LIGHT_MS: f32 = 60.0;

impl Clock {
    fn new(rate: f32) -> Self {
        Self { rate, left: 0.0, count: 0, running: false, light: 0, beats: 0.0, bars: 0.0 }
    }
}

impl Block for Clock {
    fn set_rate(&mut self, rate: f32) {
        self.rate = rate;
    }

    fn process(&mut self, ctx: &Ctx, p: &[f32], _: &[Vec<f32>], outs: &mut [Vec<f32>]) {
        let bpm = finite_or(p[0], 120.0).clamp(1.0, 999.0) as f64;
        let beats = finite_or(p[1], 4.0).round().clamp(1.0, 32.0) as u32;
        let run = p[2] >= 0.5;
        let period = 60.0 * self.rate as f64 / bpm;
        let (bar, other) = outs.split_at_mut(1);
        for i in 0..ctx.frames {
            bar[0][i] = 0.0;
            other[0][i] = 0.0;
            if !run {
                self.running = false;
                continue;
            }
            if !self.running {
                // starting always starts a bar, on this sample
                self.running = true;
                self.left = 0.0;
                self.count = 0;
            }
            if self.left <= 0.0 {
                let first = self.count.is_multiple_of(beats);
                if first {
                    bar[0][i] = 1.0;
                    self.bars += 1.0;
                } else {
                    other[0][i] = 1.0;
                }
                self.beats += 1.0;
                self.count = self.count % beats + 1;
                self.light = (LIGHT_MS * 0.001 * self.rate) as usize;
                self.left += period;
            }
            self.left -= 1.0;
            self.light = self.light.saturating_sub(1);
        }
        if !run {
            self.count = 0;
            self.light = 0;
        }
    }

    fn action(&mut self, _verb: usize, _arg: f32) {
        // reset: the next sample starts a bar
        self.running = false;
    }

    fn report(&mut self, out: &StatusOut) {
        out.set(0, self.count as f32);
        out.set(1, if self.light > 0 { 1.0 } else { 0.0 });
        out.set(2, self.beats);
        out.set(3, self.bars);
    }
}

struct Lfo {
    rate: f64,
    phase: f64,
}

impl Block for Lfo {
    fn set_rate(&mut self, rate: f32) {
        self.rate = rate as f64;
    }

    fn process(&mut self, ctx: &Ctx, p: &[f32], _: &[Vec<f32>], outs: &mut [Vec<f32>]) {
        let dt = finite_or(p[0], 1.0).clamp(0.01, 100.0) as f64 / self.rate;
        let wave = if p[1].is_finite() { (p[1].max(0.0) as usize).min(3) } else { 0 };
        for o in &mut outs[0][..ctx.frames] {
            let ph = self.phase;
            *o = match wave {
                0 => (2.0 * PI * ph).sin(),
                1 => 4.0 * (ph - 0.25 - (ph - 0.25).floor() - 0.5).abs() - 1.0,
                2 => if ph < 0.5 { 1.0 } else { -1.0 },
                _ => 2.0 * ph - 1.0,
            } as f32;
            self.phase += dt;
            self.phase -= self.phase.floor();
        }
    }

    fn action(&mut self, _verb: usize, _arg: f32) {
        self.phase = 0.0;
    }
}

struct Ad {
    rate: f32,
    env: f32,
    // samples into the current stage
    n: u32,
    rising: bool,
    last: f32,
}

impl Ad {
    fn new(rate: f32) -> Self {
        Self { rate, env: 0.0, n: 0, rising: false, last: 0.0 }
    }
}

impl Block for Ad {
    fn set_rate(&mut self, rate: f32) {
        self.rate = rate;
    }

    fn process(&mut self, ctx: &Ctx, p: &[f32], ins: &[Vec<f32>], outs: &mut [Vec<f32>]) {
        let samples = |ms: f32, max: f32| (finite_or(ms, 0.0).clamp(0.0, max) * 0.001 * self.rate).round().max(1.0) as u32;
        let (up, down) = (samples(p[0], 5000.0), samples(p[1], 10000.0));
        let (out, env) = outs.split_at_mut(1);
        for i in 0..ctx.frames {
            let trig = ins[1][i];
            if trig >= 0.5 && self.last < 0.5 {
                // a new hit rises from where the envelope is, so it never drops
                self.rising = true;
                self.n = (self.env * up as f32) as u32;
            }
            self.last = if trig.is_finite() { trig } else { 0.0 };
            if self.rising {
                self.n += 1;
                self.env = (self.n as f32 / up as f32).min(1.0);
                if self.n >= up {
                    self.rising = false;
                    self.n = 0;
                }
            } else if self.env > 0.0 {
                self.n += 1;
                self.env = if self.n >= down { 0.0 } else { 1.0 - self.n as f32 / down as f32 };
            }
            env[0][i] = self.env;
            let x = ins[0][i];
            out[0][i] = if x.is_finite() { x * self.env } else { 0.0 };
        }
    }
}
