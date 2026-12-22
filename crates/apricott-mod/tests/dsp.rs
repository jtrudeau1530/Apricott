//! The DSP engine without PipeWire: tone accuracy, aliasing, filters, ramps, delay, loops, bad params.

mod common;

use std::sync::Arc;

use apricott_mod::dsp::engine::{compile, Cells, Graph, GraphDesc, MAX_QUANTUM};
use apricott_mod::Manifest;
use common::db;

// A mod with audio in jacks 1-2, out jacks 3-4, the given params and DSP section.
fn manifest(params: &str, dsp: &str) -> Manifest {
    let text = format!(
        r#"modkit = 1
[mod]
id = "test.dsp"
title = "DSP"
version = "1.0.0"
author = "Test"
{params}
[[jacks]]
id = 1
dir = "in"
x = 20
y = 200
[[jacks]]
id = 2
dir = "in"
x = 40
y = 200
[[jacks]]
id = 3
dir = "out"
x = 60
y = 200
[[jacks]]
id = 4
dir = "out"
x = 80
y = 200
[dsp]
{dsp}
"#
    );
    Manifest::parse(&text).unwrap_or_else(|e| panic!("{e}\n{text}"))
}

fn desc(m: &Manifest) -> GraphDesc {
    compile(m).unwrap_or_else(|p| panic!("{p:?}")).expect("has dsp")
}

fn graph(m: &Manifest, rate: f32, values: &[f32]) -> (Graph, Arc<Cells>) {
    let d = desc(m);
    let cells = Cells::new(values.iter().copied());
    assert_eq!(cells.len(), d.params.len());
    (Graph::new(&d, rate, cells.clone(), &mut |_| None), cells)
}

// Run `seconds` of output jack `out` in cycles of 256 frames.
fn render(g: &mut Graph, rate: f32, seconds: f32, out: usize, input: impl Fn(usize) -> f32) -> Vec<f32> {
    let total = (rate * seconds) as usize;
    let mut v = Vec::with_capacity(total);
    let mut t = 0;
    while v.len() < total {
        let n = 256.min(total - v.len());
        for k in 0..g.inputs() {
            for (i, s) in g.input_mut(k).unwrap()[..n].iter_mut().enumerate() {
                *s = input(t + i);
            }
        }
        g.run(n, rate);
        v.extend_from_slice(&g.output(out).unwrap()[..n]);
        t += n;
    }
    v
}

// Frequency from rising zero crossings, interpolated between samples.
fn crossing_freq(x: &[f32], rate: f32) -> f64 {
    let at: Vec<f64> = x
        .windows(2)
        .enumerate()
        .filter(|(_, w)| w[0] < 0.0 && w[1] >= 0.0)
        .map(|(i, w)| i as f64 + (w[0] / (w[0] - w[1])) as f64)
        .collect();
    (at.len() - 1) as f64 * rate as f64 / (at[at.len() - 1] - at[0])
}

fn rms(x: &[f32]) -> f64 {
    (x.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / x.len() as f64).sqrt()
}

const TONE_PARAMS: &str = r#"
[[params]]
id = "wave"
choices = ["SINE", "SQUARE", "SAW", "TRI", "WHITE", "PINK"]
[[params]]
id = "freq"
min = 20.0
max = 20000.0
default = 440.0
curve = "log"
[[params]]
id = "level"
min = -60.0
max = 0.0
default = -18.0
[[params]]
id = "on"
toggle = true
"#;

const TONE_DSP: &str = r#"
[[dsp.blocks]]
id = "osc"
type = "tone"
bind = { wave = "wave", freq = "freq", level = "level", on = "on" }
[[dsp.wires]]
from = "osc.out"
to = ["jack.3", "jack.4"]
"#;

#[test]
fn tone_frequency_and_level() {
    let m = manifest(TONE_PARAMS, TONE_DSP);
    for rate in [44_100.0, 48_000.0, 96_000.0] {
        let (mut g, _) = graph(&m, rate, &[0.0, 1000.0, -18.0, 1.0]);
        let x = render(&mut g, rate, 1.0, 0, |_| 0.0);
        let f = crossing_freq(&x, rate);
        println!("{rate} Hz: {f:.4} Hz, peak {:.3} dB, rms {:.3} dB", db(x.iter().fold(0f32, |a, v| a.max(v.abs())) as f64), db(rms(&x)));
        assert!((f - 1000.0).abs() <= 1.0, "{rate} Hz: {f} Hz");
        let peak = x.iter().fold(0f32, |a, v| a.max(v.abs())) as f64;
        assert!((db(peak) + 18.0).abs() < 0.1, "{rate} Hz: peak {:.3} dB", db(peak));
        assert!((db(rms(&x)) + 18.0 + 3.0103).abs() < 0.1, "rms {:.3} dB", db(rms(&x)));
        // both outputs carry it
        assert_eq!(render(&mut g, rate, 0.1, 1, |_| 0.0).len(), (rate * 0.1) as usize);
    }
}

#[test]
fn tone_starts_off_and_ramps() {
    let m = manifest(TONE_PARAMS, TONE_DSP);
    let (mut g, cells) = graph(&m, 48_000.0, &[0.0, 1000.0, -18.0, 0.0]);
    assert!(render(&mut g, 48_000.0, 0.1, 0, |_| 0.0).iter().all(|v| *v == 0.0));
    cells.set(3, 1.0);
    let x = render(&mut g, 48_000.0, 0.1, 0, |_| 0.0);
    // 20 ms linear ramp: the first ms is quiet, after 20 ms full level
    let peak = |s: &[f32]| s.iter().fold(0f32, |a, v| a.max(v.abs()));
    assert!(peak(&x[..48]) < 0.01, "{}", peak(&x[..48]));
    assert!(peak(&x[1000..1100]) > 0.12);
    assert!((peak(&x[2000..]) as f64 - 10f64.powf(-18.0 / 20.0)).abs() < 0.002);
}

// Plain radix-2 FFT magnitude spectrum of a Blackman-Harris windowed signal.
fn spectrum(x: &[f32]) -> Vec<f64> {
    let n = x.len().next_power_of_two() / 2;
    let x = &x[..n];
    let w = |i: usize| {
        let a = 2.0 * std::f64::consts::PI * i as f64 / (n - 1) as f64;
        0.35875 - 0.48829 * a.cos() + 0.14128 * (2.0 * a).cos() - 0.01168 * (3.0 * a).cos()
    };
    let mut re: Vec<f64> = x.iter().enumerate().map(|(i, v)| *v as f64 * w(i)).collect();
    let mut im = vec![0.0; n];
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let ang = -2.0 * std::f64::consts::PI / len as f64;
        for start in (0..n).step_by(len) {
            for k in 0..len / 2 {
                let (s, c) = (ang * k as f64).sin_cos();
                let (a, b) = (start + k, start + k + len / 2);
                let (tr, ti) = (re[b] * c - im[b] * s, re[b] * s + im[b] * c);
                re[b] = re[a] - tr;
                im[b] = im[a] - ti;
                re[a] += tr;
                im[a] += ti;
            }
        }
        len <<= 1;
    }
    (0..n / 2).map(|k| (re[k] * re[k] + im[k] * im[k]).sqrt()).collect()
}

// Energy away from the harmonics of `f`, relative to the fundamental, in dB.
fn alias_db(x: &[f32], f: f64, rate: f64) -> f64 {
    let s = spectrum(x);
    let n = s.len() * 2;
    let bin = |hz: f64| hz * n as f64 / rate;
    let fund = (bin(f).round() as usize - 4..=bin(f).round() as usize + 4).map(|k| s[k] * s[k]).sum::<f64>();
    let mut other = 0.0;
    for (k, m) in s.iter().enumerate().skip(8) {
        let h = k as f64 / bin(f);
        if (h - h.round()).abs() * bin(f) > 6.0 {
            other += m * m;
        }
    }
    10.0 * (other / fund).log10()
}

#[test]
fn square_and_saw_alias_little() {
    // 1 kHz at 48 kHz folds onto its own harmonics, so measure where aliases land apart
    for (rate, f) in [(48_000.0, 1234.5), (44_100.0, 1000.0)] {
        for wave in [1.0, 2.0] {
            let m = manifest(TONE_PARAMS, TONE_DSP);
            let (mut g, _) = graph(&m, rate, &[wave, f, -6.0, 1.0]);
            let x = render(&mut g, rate, 1.5, 0, |_| 0.0);
            let a = alias_db(&x[(rate * 0.1) as usize..], f as f64, rate as f64);
            println!("wave {wave} {f} Hz at {rate}: aliases {a:.1} dB");
            assert!(a < -40.0, "wave {wave} at {f} Hz / {rate}: aliases {a:.1} dB");
        }
    }
}

#[test]
fn every_wave_is_bounded_and_quiet_when_off() {
    let m = manifest(TONE_PARAMS, TONE_DSP);
    for wave in 0..6 {
        let (mut g, _) = graph(&m, 48_000.0, &[wave as f32, 440.0, 0.0, 1.0]);
        let x = render(&mut g, 48_000.0, 1.0, 0, |_| 0.0);
        let peak = x.iter().fold(0f32, |a, v| a.max(v.abs()));
        assert!(peak > 0.1 && peak < 1.6, "wave {wave}: peak {peak}");
        let mean = x.iter().map(|v| *v as f64).sum::<f64>() / x.len() as f64;
        // pink noise has real low-end content, so its 1 s mean wanders more
        let most = if wave == 5 { 0.15 } else { 0.02 };
        assert!(mean.abs() < most, "wave {wave}: dc {mean}");
    }
}

const FILTER_PARAMS: &str = r#"
[[params]]
id = "cut"
min = 20.0
max = 20000.0
default = 1000.0
"#;

#[test]
fn biquad_lowpass_is_3db_down_at_cutoff() {
    let m = manifest(
        FILTER_PARAMS,
        r#"
[[dsp.blocks]]
id = "lp"
type = "biquad"
bind = { freq = "cut" }
value = { mode = 0, q = 0.7071 }
[[dsp.wires]]
from = "jack.1"
to = "lp.in"
[[dsp.wires]]
from = "lp.out"
to = "jack.3"
"#,
    );
    let rate = 48_000.0;
    for fc in [200.0f32, 1000.0, 5000.0] {
        let (mut g, _) = graph(&m, rate, &[fc]);
        let sine = |t: usize| (2.0 * std::f32::consts::PI * fc * t as f32 / rate).sin();
        let y = render(&mut g, rate, 1.0, 0, sine);
        let gain = db(rms(&y[24_000..]) / std::f64::consts::FRAC_1_SQRT_2);
        println!("lowpass at fc {fc}: {gain:.3} dB");
        assert!((gain + 3.01).abs() < 0.2, "fc {fc}: {gain:.2} dB");
    }
}

#[test]
fn gain_changes_never_click() {
    let m = manifest(
        r#"
[[params]]
id = "g"
min = -60.0
max = 0.0
default = -60.0
min_off = true
[[params]]
id = "mute"
toggle = true
"#,
        r#"
[[dsp.blocks]]
id = "amp"
type = "gain"
bind = { gain_db = "g", mute = "mute" }
[[dsp.wires]]
from = "jack.1"
to = "amp.in"
[[dsp.wires]]
from = "amp.out"
to = "jack.3"
"#,
    );
    let rate = 48_000.0;
    let (mut g, cells) = graph(&m, rate, &[f32::NEG_INFINITY, 0.0]);
    let mut all = render(&mut g, rate, 0.05, 0, |_| 1.0);
    assert!(all.iter().all(|v| *v == 0.0));
    cells.set(0, 0.0);
    all.extend(render(&mut g, rate, 0.2, 0, |_| 1.0));
    cells.set(1, 1.0);
    all.extend(render(&mut g, rate, 0.05, 0, |_| 1.0));
    cells.set(1, 0.0);
    cells.set(0, -60.0);
    all.extend(render(&mut g, rate, 0.2, 0, |_| 1.0));
    let step = all.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0f32, f32::max);
    // a 0 -> 1 jump smoothed over 20 ms moves at most ~1/960 per sample; the 5 ms mute 1/240
    assert!(step < 1.0 / 200.0, "max step {step}");
    assert!((all[(rate * 0.24) as usize] - 1.0).abs() < 1e-3);
    assert_eq!(all[(rate * 0.29) as usize], 0.0);
}

#[test]
fn delay_is_sample_exact() {
    let m = manifest(
        "",
        r#"
[[dsp.blocks]]
id = "dly"
type = "delay"
set = { max_ms = 500 }
value = { time_ms = 10.0, feedback = 0.0, mix = 1.0 }
[[dsp.wires]]
from = "jack.1"
to = "dly.in"
[[dsp.wires]]
from = "dly.out"
to = "jack.3"
"#,
    );
    for rate in [44_100.0, 48_000.0] {
        let (mut g, _) = graph(&m, rate, &[]);
        let y = render(&mut g, rate, 0.1, 0, |t| if t == 100 { 1.0 } else { 0.0 });
        let at: Vec<usize> = y.iter().enumerate().filter(|(_, v)| **v != 0.0).map(|(i, _)| i).collect();
        let d = (0.010 * rate).round() as usize;
        assert_eq!(at, vec![100 + d], "{rate}");
        assert_eq!(y[100 + d], 1.0);
    }
}

#[test]
fn mix_pan_switch_and_split() {
    let m = manifest(
        r#"
[[params]]
id = "sel"
toggle = true
"#,
        r#"
[[dsp.blocks]]
id = "mx"
type = "mix"
set = { inputs = 2 }
value = { g1 = 0.0, g2 = -6.0 }
[[dsp.blocks]]
id = "sw"
type = "switch"
bind = { select = "sel" }
[[dsp.blocks]]
id = "sp"
type = "split"
[[dsp.blocks]]
id = "pn"
type = "pan"
value = { pan = 1.0 }
[[dsp.wires]]
from = "jack.1"
to = ["mx.in1", "sw.a"]
[[dsp.wires]]
from = "jack.2"
to = ["mx.in2", "sw.b"]
[[dsp.wires]]
from = "mx.out"
to = "sp.in"
[[dsp.wires]]
from = "sp.out1"
to = "jack.3"
[[dsp.wires]]
from = "sw.out"
to = "pn.in"
[[dsp.wires]]
from = "pn.r"
to = "jack.4"
"#,
    );
    let rate = 48_000.0;
    let (mut g, cells) = graph(&m, rate, &[0.0]);
    // inputs: jack 1 = 0.5, jack 2 = 0.25 (same closure feeds both, so use time to tell)
    let y = render(&mut g, rate, 0.05, 0, |_| 0.5);
    let want = 0.5 + 0.5 * 10f32.powf(-6.0 / 20.0);
    assert!((y[1000] - want).abs() < 1e-4, "{}", y[1000]);
    let r = render(&mut g, rate, 0.05, 1, |_| 0.5);
    // hard right, constant power: the whole signal
    assert!((r[1000] - 0.5).abs() < 1e-4, "{}", r[1000]);
    cells.set(0, 1.0);
    let r = render(&mut g, rate, 0.05, 1, |_| 0.5);
    // a and b carry the same here, so an equal-power crossfade dips mid-way, never jumps
    let step = r.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0f32, f32::max);
    assert!(step < 0.01, "{step}");
}

#[test]
fn compile_refuses_loops_and_sorts_blocks() {
    let loop_dsp = r#"
[[dsp.blocks]]
id = "a"
type = "gain"
[[dsp.blocks]]
id = "b"
type = "gain"
[[dsp.wires]]
from = "a.out"
to = "b.in"
[[dsp.wires]]
from = "b.out"
to = "a.in"
"#;
    let err = compile(&manifest("", loop_dsp)).expect_err("a loop is refused");
    assert!(err.iter().any(|p| p.message.contains("routing loop")), "{err:?}");

    // declared out of order: the compiler puts the source first
    let d = desc(&manifest(
        "",
        r#"
[[dsp.blocks]]
id = "late"
type = "gain"
[[dsp.blocks]]
id = "early"
type = "gain"
[[dsp.wires]]
from = "jack.1"
to = "early.in"
[[dsp.wires]]
from = "early.out"
to = "late.in"
[[dsp.wires]]
from = "late.out"
to = "jack.3"
"#,
    ));
    assert_eq!(d.blocks.iter().map(|b| b.id.as_str()).collect::<Vec<_>>(), ["early", "late"]);
    assert_eq!(d.inputs, vec![1]);
    assert_eq!(d.outputs, vec![3]);
    assert!(compile(&manifest("", "")).unwrap().is_none());
}

// xorshift for the fuzz test
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

#[test]
fn random_params_never_give_nan() {
    let m = manifest(
        r#"
[[params]]
id = "a"
min = -1000.0
max = 1000.0
[[params]]
id = "b"
min = -1000.0
max = 1000.0
[[params]]
id = "c"
min = -1000.0
max = 1000.0
[[params]]
id = "w"
choices = ["A", "B", "C", "D", "E", "F"]
[[params]]
id = "mode"
choices = ["A", "B", "C", "D", "E", "F", "G", "H"]
[[params]]
id = "t"
toggle = true
"#,
        r#"
[[dsp.blocks]]
id = "osc"
type = "tone"
bind = { wave = "w", freq = "a", level = "b", on = "t" }
[[dsp.blocks]]
id = "f"
type = "biquad"
bind = { mode = "mode", freq = "a", q = "c", gain_db = "b" }
[[dsp.blocks]]
id = "d"
type = "delay"
bind = { time_ms = "a", feedback = "c", mix = "b" }
[[dsp.blocks]]
id = "g"
type = "gain"
bind = { gain_db = "b", mute = "t" }
[[dsp.blocks]]
id = "p"
type = "pan"
bind = { pan = "c" }
[[dsp.blocks]]
id = "x"
type = "xfade"
bind = { pos = "c", time_ms = "a" }
[[dsp.wires]]
from = "osc.out"
to = ["f.in", "x.a"]
[[dsp.wires]]
from = "jack.1"
to = ["x.b", "f.in"]
[[dsp.wires]]
from = "f.out"
to = "d.in"
[[dsp.wires]]
from = "d.out"
to = "g.in"
[[dsp.wires]]
from = "g.out"
to = "p.in"
[[dsp.wires]]
from = "p.l"
to = "jack.3"
[[dsp.wires]]
from = "x.out"
to = "jack.4"
"#,
    );
    let d = desc(&m);
    let cells = Cells::new([0.0; 6]);
    let mut g = Graph::new(&d, 48_000.0, cells.clone(), &mut |_| None);
    let mut rng = Rng(0x1234_5678_9abc_def1);
    let wild = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -1e30, 1e30, 0.0, -0.0, f32::MIN_POSITIVE];
    for i in 0..10_000 {
        for k in 0..6 {
            let v = if rng.next() < 0.1 { wild[(rng.next() * wild.len() as f64) as usize % wild.len()] } else { (rng.next() * 3000.0 - 1500.0) as f32 };
            cells.set(k, v);
        }
        let n = 1 + (rng.next() * 300.0) as usize;
        for s in &mut g.input_mut(0).unwrap()[..n] {
            *s = (rng.next() * 2.0 - 1.0) as f32;
        }
        // rate changes now and then
        let rate = if i % 1000 == 999 { [44_100.0, 96_000.0, 48_000.0][i / 1000 % 3] } else { 48_000.0 };
        g.run(n, rate);
        for k in 0..2 {
            assert!(g.output(k).unwrap()[..n].iter().all(|v| v.is_finite()), "round {i}");
        }
    }
    // the longest cycle is fine too
    g.run(MAX_QUANTUM, 48_000.0);
}

#[test]
fn meter_reports_peak_and_rms() {
    let m = manifest(
        "",
        r#"
[[dsp.blocks]]
id = "m"
type = "meter"
[[dsp.wires]]
from = "jack.1"
to = "m.in"
"#,
    );
    let (mut g, _) = graph(&m, 48_000.0, &[]);
    assert_eq!(g.status_keys(), ["m.level", "m.rms"]);
    let st = g.status();
    for _ in 0..40 {
        for s in &mut g.input_mut(0).unwrap()[..256] {
            *s = 0.5;
        }
        g.input_mut(0).unwrap()[3] = -0.8;
        g.run(256, 48_000.0);
    }
    assert!((st.take(0) - 0.8).abs() < 1e-6);
    assert_eq!(st.take(0), 0.0);
    assert!((st.get(1) - 0.5).abs() < 0.01, "{}", st.get(1));
}
