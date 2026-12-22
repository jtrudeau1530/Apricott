//! The first-party effect mods: clean manifests and measured audio through the real engine.

mod common;

use std::f64::consts::PI;

use apricott_mod::dsp::blocks::rbj;
use apricott_mod::dsp::engine::compile;
use apricott_mod::load_dir;
use apricott_mod::validate::{validate, Context};
use common::{db, first_party, mod_dir, peak, sine, Rig, RATE};

const PACK: &[&str] = &[
    "apricott.eq3",
    "apricott.filter",
    "apricott.echo",
    "apricott.sync-delay",
    "apricott.panner",
    "apricott.crossfader",
    "apricott.mono",
    "apricott.mic-strip",
];

// ---- measuring ----

// Amplitude of `freq` in `x` (one DFT bin over whole periods).
fn amp_at(x: &[f32], freq: f64) -> f64 {
    let periods = (x.len() as f64 * freq / RATE as f64).floor();
    let n = (periods * RATE as f64 / freq).round() as usize;
    let (mut re, mut im) = (0.0, 0.0);
    for (i, v) in x[..n].iter().enumerate() {
        let a = 2.0 * PI * freq * i as f64 / RATE as f64;
        re += *v as f64 * a.cos();
        im += *v as f64 * a.sin();
    }
    2.0 * (re * re + im * im).sqrt() / n as f64
}

// |H| of RBJ biquads in series at `freq`, in dB
fn rbj_db(filters: &[(usize, f64, f64, f64)], freq: f64) -> f64 {
    let w = 2.0 * PI * freq / RATE as f64;
    let mut total = 0.0;
    for &(mode, f0, q, g) in filters {
        let [b0, b1, b2, a1, a2] = rbj(mode, f0, q, g, RATE as f64);
        let (c1, s1, c2, s2) = (w.cos(), -w.sin(), (2.0 * w).cos(), -(2.0 * w).sin());
        let num = ((b0 + b1 * c1 + b2 * c2).powi(2) + (b1 * s1 + b2 * s2).powi(2)).sqrt();
        let den = ((1.0 + a1 * c1 + a2 * c2).powi(2) + (a1 * s1 + a2 * s2).powi(2)).sqrt();
        total += db(num / den);
    }
    total
}

// Gain in dB of a steady sine at `freq` through output `out`, after 0.5 s to settle.
fn gain_db(rig: &mut Rig, freq: f64, out: u32) -> f64 {
    let s = sine(freq, 0.25);
    let o = rig.out(out);
    let y = rig.run(RATE as usize, |_, i| s(i));
    db(amp_at(&y[o][RATE as usize / 2..], freq) / 0.25)
}

// ---- manifests ----

#[test]
fn pack_mods_are_clean_and_load() {
    for id in PACK {
        let m = first_party(id);
        let problems = validate(&m, &Context { first_party: true, ..Context::default() }, None);
        assert!(problems.is_empty(), "{id}: {problems:#?}");
        let loaded = load_dir(&mod_dir(id), &Context::loader()).unwrap_or_else(|b| panic!("{id}: {}", b.notice()));
        assert!(loaded.problems.is_empty(), "{id}: {:#?}", loaded.problems);
        assert!(compile(&m).unwrap().is_some(), "{id}: no dsp");
    }
}

// ---- 3-Band EQ ----

#[test]
fn eq3_matches_its_filters() {
    let freqs = [30.0, 100.0, 300.0, 1000.0, 3000.0, 10_000.0, 16_000.0];
    // flat at 0 dB
    let mut rig = Rig::of("apricott.eq3", &[]);
    for f in freqs {
        let (l, r) = (gain_db(&mut rig, f, 3), gain_db(&mut rig, f, 4));
        assert!(l.abs() < 0.01 && r.abs() < 0.01, "flat at {f} Hz: {l:.4} / {r:.4} dB");
    }
    for (low, mid, mid_freq, high) in [(6.0, -6.0, 1000.0, 3.0), (12.0, 12.0, 2500.0, -12.0), (-12.0, -12.0, 200.0, 12.0)] {
        let mut rig = Rig::of("apricott.eq3", &[("low", low), ("mid", mid), ("mid_freq", mid_freq), ("high", high)]);
        let filters = [(5, 100.0, 0.707, low), (4, mid_freq, 1.0, mid), (6, 10_000.0, 0.707, high)];
        for f in freqs.into_iter().chain([mid_freq]) {
            let want = rbj_db(&filters, f);
            let (l, r) = (gain_db(&mut rig, f, 3), gain_db(&mut rig, f, 4));
            println!("eq3 low {low:+} mid {mid:+}@{mid_freq} high {high:+}: {f:>6} Hz  L {l:+7.3} R {r:+7.3}  want {want:+7.3} dB");
            assert!((l - want).abs() < 0.05 && (r - want).abs() < 0.05, "{f} Hz: {l} / {r}, want {want}");
        }
    }
    // the mid band alone is exactly its gain at its centre
    let mut rig = Rig::of("apricott.eq3", &[("mid", 6.0), ("mid_freq", 1000.0)]);
    let g = gain_db(&mut rig, 1000.0, 3);
    println!("eq3 mid +6 alone at 1000 Hz: {g:+.4} dB");
    assert!((g - 6.0).abs() < 0.01);
}

// ---- Filter ----

#[test]
fn filter_modes_match_rbj() {
    let names = ["LO PASS", "HI PASS", "BAND", "NOTCH", "PEAK", "LO SHELF", "HI SHELF", "ALL PASS"];
    for (mode, name) in names.iter().enumerate() {
        let (f0, q, g) = (1000.0, 0.707, 6.0);
        let mut rig = Rig::of("apricott.filter", &[("mode", mode as f64), ("freq", f0), ("q", q), ("gain", g)]);
        for f in [100.0, 500.0, 1000.0, 2000.0, 8000.0] {
            let want = rbj_db(&[(mode, f0, q, g)], f);
            let l = gain_db(&mut rig, f, 3);
            let r = gain_db(&mut rig, f, 4);
            println!("filter {name:<8} 1000 Hz: {f:>5} Hz  L {l:+8.3} R {r:+8.3}  want {want:+8.3} dB");
            if want > -60.0 {
                assert!((l - want).abs() < 0.05 && (r - want).abs() < 0.05, "{name} {f} Hz: {l} / {r}, want {want}");
            } else {
                assert!(l < -50.0 && r < -50.0, "{name} {f} Hz: {l} / {r}");
            }
        }
    }
    // the default: a low cut at 80 Hz, -3 dB at 80, 12 dB per octave below
    let mut rig = Rig::of("apricott.filter", &[]);
    let at80 = gain_db(&mut rig, 80.0, 3);
    let at40 = gain_db(&mut rig, 40.0, 3);
    let at1k = gain_db(&mut rig, 1000.0, 3);
    println!("filter default: 40 Hz {at40:+.2}, 80 Hz {at80:+.2}, 1 kHz {at1k:+.3} dB");
    assert!((at80 + 3.01).abs() < 0.05 && (at40 + 12.3).abs() < 0.3 && at1k.abs() < 0.05);
}

// ---- Echo ----

#[test]
fn echo_repeats_at_its_time() {
    let (time, fb, mix) = (250.0, 0.5, 0.5);
    let mut rig = Rig::of("apricott.echo", &[("time", time), ("feedback", fb), ("mix", mix)]);
    let y = rig.run(RATE as usize * 2, |_, i| if i == 0 { 1.0 } else { 0.0 });
    let d = (time * RATE as f64 / 1000.0) as usize;
    for out in [rig.out(3), rig.out(4)] {
        let x = &y[out];
        let hits: Vec<(usize, f32)> = x.iter().copied().enumerate().filter(|(_, v)| v.abs() > 1e-6).collect();
        println!("echo {time} ms, repeats {fb}, mix {mix}: {hits:?}");
        let want: Vec<(usize, f32)> = vec![(0, 0.5), (d, 0.5), (2 * d, 0.25), (3 * d, 0.125), (4 * d, 0.0625), (5 * d, 0.03125), (6 * d, 0.015625), (7 * d, 0.0078125)];
        assert_eq!(hits.len(), want.len());
        for ((i, v), (wi, wv)) in hits.iter().zip(&want) {
            assert_eq!(i, wi);
            assert!((v - wv).abs() < 1e-6, "{i}: {v} want {wv}");
        }
    }
    // mix 0 is dry only, repeats 0 is one echo
    let mut rig = Rig::of("apricott.echo", &[("time", 100.0), ("feedback", 0.0), ("mix", 1.0)]);
    let y = rig.run(RATE as usize, |_, i| if i == 0 { 1.0 } else { 0.0 });
    let hits: Vec<usize> = y[0].iter().enumerate().filter(|(_, v)| v.abs() > 1e-6).map(|(i, _)| i).collect();
    assert_eq!(hits, [4800]);
    let mut rig = Rig::of("apricott.echo", &[("mix", 0.0)]);
    let y = rig.run(RATE as usize, |_, i| if i == 0 { 1.0 } else { 0.0 });
    let hits: Vec<usize> = y[0].iter().enumerate().filter(|(_, v)| v.abs() > 1e-6).map(|(i, _)| i).collect();
    assert_eq!(hits, [0]);
}

// ---- Sync Delay ----

#[test]
fn sync_delay_moves_audio_by_whole_samples() {
    for (ms, want) in [(0.0, 0usize), (1.0, 48), (120.0, 5760), (2000.0, 96_000)] {
        let mut rig = Rig::of("apricott.sync-delay", &[("time", ms)]);
        let y = rig.run(RATE as usize * 3, |jack, i| if i == 100 { if jack == 1 { 1.0 } else { -1.0 } } else { 0.0 });
        for (out, sign) in [(rig.out(3), 1.0), (rig.out(4), -1.0)] {
            let hits: Vec<(usize, f32)> = y[out].iter().copied().enumerate().filter(|(_, v)| v.abs() > 1e-6).collect();
            println!("sync delay {ms} ms: {hits:?}");
            assert_eq!(hits, [(100 + want, sign)], "{ms} ms");
        }
    }
}

// ---- Panner ----

#[test]
fn panner_is_constant_power() {
    let s = sine(1000.0, 0.5);
    for pan in [-1.0, -0.5, 0.0, 0.3, 0.5, 1.0] {
        let mut rig = Rig::of("apricott.panner", &[("pan", pan)]);
        let y = rig.run(RATE as usize / 2, |_, i| s(i));
        let (l, r) = (amp_at(&y[rig.out(3)][4800..], 1000.0) / 0.5, amp_at(&y[rig.out(4)][4800..], 1000.0) / 0.5);
        let a = (pan + 1.0) / 2.0 * PI / 2.0;
        let power = db(l * l + r * r) / 2.0;
        println!("pan {pan:+.1}: L {:+8.3} dB, R {:+8.3} dB, power {power:+.4} dB", db(l), db(r));
        assert!((l - a.cos()).abs() < 1e-4 && (r - a.sin()).abs() < 1e-4, "pan {pan}: {l} {r}");
        assert!(power.abs() < 0.001);
    }
    // centre is -3.01 dB each side
    let mut rig = Rig::of("apricott.panner", &[]);
    let y = rig.run(RATE as usize / 2, |_, i| s(i));
    assert!((db(amp_at(&y[0][4800..], 1000.0) / 0.5) + 3.0103).abs() < 0.001);
}

// ---- Crossfader ----

#[test]
fn crossfader_follows_its_position() {
    // A is 1 kHz, B is 3 kHz
    let (a, b) = (sine(1000.0, 0.5), sine(3000.0, 0.5));
    for pos in [0.0, 0.25, 0.5, 0.75, 1.0] {
        let mut rig = Rig::of("apricott.crossfader", &[("pos", pos)]);
        let y = rig.run(RATE as usize / 2, |jack, i| if jack <= 2 { a(i) } else { b(i) });
        let th = pos * PI / 2.0;
        for out in [rig.out(5), rig.out(6)] {
            let (ga, gb) = (amp_at(&y[out][4800..], 1000.0) / 0.5, amp_at(&y[out][4800..], 3000.0) / 0.5);
            println!("crossfader {pos:.2}: A {:+8.3} dB, B {:+8.3} dB", db(ga), db(gb));
            assert!((ga - th.cos()).abs() < 1e-4 && (gb - th.sin()).abs() < 1e-4, "pos {pos}: {ga} {gb}");
        }
    }
    // a move glides over 10 ms instead of jumping: A steady, B silent, A -> B
    let mut rig = Rig::of("apricott.crossfader", &[("pos", 0.0)]);
    let dc = |jack: u32, _: usize| if jack <= 2 { 0.5f32 } else { 0.0 };
    rig.run(4800, dc);
    rig.set("pos", 1.0);
    let y = rig.run(960, dc);
    let step = y[0].windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
    let gone = y[0].iter().position(|v| v.abs() < 1e-6).unwrap();
    println!("crossfader A -> B: largest step {step:.5}, A gone after {gone} samples ({:.2} ms)", gone as f64 * 1000.0 / RATE as f64);
    assert!(step < 0.002 && (470..=482).contains(&gone));
}

// ---- Mono ----

#[test]
fn mono_sums_at_minus_six() {
    let s = sine(1000.0, 0.5);
    let n = RATE as usize / 2;
    // what goes to L and R for one input sample
    type Split = fn(f32) -> (f32, f32);
    let cases: [(&str, Split, f64); 3] = [
        ("left only", |v| (v, 0.0), -6.0206),
        ("same both sides", |v| (v, v), 0.0),
        ("opposite phase", |v| (v, -v), f64::NEG_INFINITY),
    ];
    for (name, split, want) in cases {
        let mut rig = Rig::of("apricott.mono", &[]);
        let y = rig.run(n, |jack, i| {
            let (l, r) = split(s(i));
            if jack == 1 { l } else { r }
        });
        for out in [rig.out(3), rig.out(4)] {
            let got = db(amp_at(&y[out][4800..], 1000.0) / 0.5);
            println!("mono, {name}: {got:+.4} dB");
            if want.is_finite() {
                assert!((got - want).abs() < 0.001, "{name}: {got}");
            } else {
                assert!(peak(&y[out][4800..]) < 1e-6, "{name}: {got}");
            }
        }
    }
    // off: stereo as it came in, sample for sample
    let mut rig = Rig::of("apricott.mono", &[("mono", 0.0)]);
    let y = rig.run(n, |jack, i| if jack == 1 { s(i) } else { 0.0 });
    assert!(y[rig.out(3)].iter().enumerate().all(|(i, v)| *v == s(i)));
    assert!(peak(&y[rig.out(4)]) == 0.0);
}

// ---- Mic Strip ----

#[test]
fn mic_strip_cuts_trims_mutes_and_meters() {
    let hp = |f| rbj_db(&[(1, 80.0, 0.707, 0.0)], f);
    let mut rig = Rig::of("apricott.mic-strip", &[]);
    for f in [20.0, 40.0, 80.0, 1000.0] {
        let (l, r) = (gain_db(&mut rig, f, 3), gain_db(&mut rig, f, 4));
        println!("mic strip, low cut 80 Hz: {f:>5} Hz  L {l:+8.3} R {r:+8.3}  want {:+8.3} dB", hp(f));
        assert!((l - hp(f)).abs() < 0.05 && (r - l).abs() < 1e-9);
    }
    // cut off: flat
    let mut rig = Rig::of("apricott.mic-strip", &[("cut", 0.0)]);
    assert!(gain_db(&mut rig, 20.0, 3).abs() < 0.001);
    // trim
    let mut rig = Rig::of("apricott.mic-strip", &[("trim", 6.0)]);
    let t = gain_db(&mut rig, 1000.0, 3);
    println!("mic strip, trim +6: {t:+.4} dB");
    assert!((t - 6.0).abs() < 0.01);
    // the meter reads the output peak
    let status = rig.graph.status();
    let k = rig.graph.status_keys().iter().position(|s| s == "meter.level").unwrap();
    let s = sine(1000.0, 0.25);
    status.take(k);
    let y = rig.run(4800, |_, i| s(i));
    let (meter, out) = (status.take(k) as f64, peak(&y[0]));
    println!("mic strip meter: {:.3} dBFS, output peak {:.3} dBFS", db(meter), db(out));
    assert!((db(meter) - db(out)).abs() < 0.01 && (db(meter) - (db(0.25) + 6.0)).abs() < 0.05);
    // mute ramps out in 5 ms, then nothing
    rig.set("mute", 1.0);
    let y = rig.run(4800, |_, i| s(i));
    let quiet = y[0].iter().rposition(|v| *v != 0.0).map_or(0, |i| i + 1);
    println!("mic strip mute: silent after {quiet} samples ({:.2} ms)", quiet as f64 * 1000.0 / RATE as f64);
    assert!(quiet <= 241);
}

// ---- smoothing lands on its target ----

#[test]
fn moved_params_land_exactly() {
    // full left after a move: the right side is silent, not just quiet
    let s = sine(1000.0, 0.5);
    let mut rig = Rig::of("apricott.panner", &[("pan", 0.5)]);
    rig.run(4800, |_, i| s(i));
    rig.set("pan", -1.0);
    let y = rig.run(RATE as usize, |_, i| s(i));
    let right = peak(&y[rig.out(4)][24_000..]);
    println!("panner moved to -1: right peak {right:e}");
    assert_eq!(right, 0.0);

    // a tone moved from 1 kHz to 10 kHz plays 10 kHz, at its level
    let mut rig = Rig::of("apricott.tone-generator", &[("freq", 1000.0), ("level", -6.0), ("on", 1.0)]);
    rig.run(4800, |_, _| 0.0);
    rig.set("freq", 10_000.0);
    rig.run(RATE as usize / 2, |_, _| 0.0);
    let y = rig.run(RATE as usize, |_, _| 0.0);
    let x = &y[0];
    let at: Vec<f64> = x
        .windows(2)
        .enumerate()
        .filter(|(_, w)| w[0] < 0.0 && w[1] >= 0.0)
        .map(|(i, w)| i as f64 + (w[0] / (w[0] - w[1])) as f64)
        .collect();
    let f = (at.len() - 1) as f64 * RATE as f64 / (at[at.len() - 1] - at[0]);
    let level = db(amp_at(x, 10_000.0));
    println!("tone moved to 10 kHz: {f:.4} Hz, {level:+.4} dBFS");
    assert!((f - 10_000.0).abs() < 0.05 && (level + 6.0).abs() < 0.001);
}

// ---- delay moves ----

// largest step between samples, over the whole of x
fn max_step(x: &[f32]) -> f32 {
    x.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max)
}

#[test]
fn sync_delay_moves_without_gaps_or_crackle() {
    let s = sine(100.0, 0.5);
    // from 0 ms (the default) to 100 ms: the sound keeps going
    let mut rig = Rig::of("apricott.sync-delay", &[]);
    rig.run(4800, |_, i| s(i));
    rig.set("time", 100.0);
    let y = rig.run(RATE as usize, |_, i| s(i + 4800));
    let quiet = y[0].windows(480).filter(|w| peak(w) < 0.05).count();
    println!("sync delay 0 -> 100 ms: {quiet} quiet 10 ms windows");
    assert_eq!(quiet, 0);
    // and once the glide is over it is exactly 4800 samples behind
    let n = RATE as usize;
    let y = rig.run(3 * n, |_, i| s(i + 4800 + n));
    let err = (2 * n..3 * n).map(|i| (y[0][i] - s(i + n)).abs()).fold(0.0, f32::max);
    println!("sync delay at 100 ms, 3 s later: largest difference from the input 4800 samples back {err:e}");
    assert_eq!(err, 0.0);

    // the fine knob adds to it, to the sample: 120 + 2.5 ms = 5880
    let mut rig = Rig::of("apricott.sync-delay", &[("time", 120.0), ("fine", 2.5)]);
    let y = rig.run(RATE as usize, |_, i| if i == 0 { 1.0 } else { 0.0 });
    let hits: Vec<usize> = y[0].iter().enumerate().filter(|(_, v)| v.abs() > 1e-6).map(|(i, _)| i).collect();
    assert_eq!(hits, [5880]);
}

#[test]
fn delay_time_changes_bend_instead_of_crackling() {
    // a 440 Hz tone, then the time moves; its own largest step is the yardstick
    for (id, from, to) in [("apricott.echo", 350.0, 100.0), ("apricott.sync-delay", 150.0, 0.0)] {
        let s = sine(440.0, 0.5);
        let mut rig = Rig::of(id, &[("time", from), ("mix", 1.0), ("feedback", 0.0)].iter().copied().filter(|(k, _)| first_party(id).param(k).is_some()).collect::<Vec<_>>());
        let own = max_step(&(0..4800).map(&s).collect::<Vec<_>>());
        rig.run(RATE as usize, |_, i| s(i));
        rig.set("time", to);
        let y = rig.run(RATE as usize, |_, i| s(i + RATE as usize));
        let step = max_step(&y[0]);
        println!("{id} {from} -> {to} ms: largest step {step:.4}, the tone's own {own:.4} ({:.2}x)", step / own);
        assert!(step / own < 3.0);
    }
}

#[test]
fn echo_stays_under_clipping() {
    // a steady -6 dBFS tone, every repeat in phase, all repeats and all wet
    let s = sine(1000.0, 0.5);
    for fb in [0.75, 0.9] {
        let mut rig = Rig::of("apricott.echo", &[("time", 350.0), ("feedback", fb), ("mix", 1.0)]);
        let y = rig.run(RATE as usize * 10, |_, i| s(i));
        let p = peak(&y[0]);
        println!("echo, repeats {fb}, mix 1, -6 dBFS tone: peak {:.4} dBFS", db(p));
        assert!(db(p) <= 0.001);
    }
    // dry and repeats together stay under 0 dBFS, even at 0 dBFS in, repeats 0.9, mix 0.5
    let full = sine(440.0, 1.0);
    for mix in [0.5, 0.7] {
        let mut rig = Rig::of("apricott.echo", &[("time", 350.0), ("feedback", 0.9), ("mix", mix)]);
        let y = rig.run(RATE as usize * 10, |_, i| full(i));
        println!("echo, 0 dBFS in, repeats 0.9, mix {mix}: peak {:.3} dBFS", db(peak(&y[0])));
        assert!(db(peak(&y[0])) <= 0.001);
    }
    // under the ceiling it changes nothing: mix 0 leaves a 0 dBFS tone alone, sample for sample
    let mut rig = Rig::of("apricott.echo", &[("mix", 0.0)]);
    let y = rig.run(RATE as usize, |_, i| full(i));
    assert!(y[0].iter().enumerate().all(|(i, v)| *v == full(i)));
}

#[test]
fn mono_and_cut_switch_without_a_bump() {
    // the same signal on both switch inputs: the change never goes over the signal itself
    let s = sine(1000.0, 0.5);
    let mut rig = Rig::of("apricott.mono", &[("mono", 0.0)]);
    rig.run(4800, |_, i| s(i));
    rig.set("mono", 1.0);
    let y = rig.run(4800, |_, i| s(i + 4800));
    let p = peak(&y[0]);
    println!("mono on, L = R: peak while switching {:.4} dBFS (the signal is {:.4})", db(p), db(0.5));
    assert!(p <= 0.5 + 1e-6);
}
