//! The dynamics, envelope, clock, LFO, AD, invert and VCA blocks, and the mods made from them.

mod common;

use std::f64::consts::PI;

use apricott_mod::dsp::blocks::{compress_db, HYSTERESIS_DB};
use apricott_mod::validate::{validate, Context};
use apricott_mod::{load_dir, Manifest};
use common::{db, first_party, mod_dir, peak, sine, Rig, RATE};

const SR: usize = 48_000;

// a test graph: audio in 1, 2; out 3, 4; params and dsp as given
fn test_rig(params: &str, dsp: &str, set: &[(&str, f64)]) -> Rig {
    let text = format!(
        "modkit = 1\n[mod]\nid = \"test.dyn\"\ntitle = \"T\"\nversion = \"1.0.0\"\nauthor = \"T\"\n{params}\n\
         [[jacks]]\nid = 1\ndir = \"in\"\nx = 20\ny = 200\n[[jacks]]\nid = 2\ndir = \"in\"\nx = 40\ny = 200\n\
         [[jacks]]\nid = 3\ndir = \"out\"\nx = 60\ny = 200\n[[jacks]]\nid = 4\ndir = \"out\"\nx = 80\ny = 200\n[dsp]\n{dsp}"
    );
    Rig::from(&Manifest::parse(&text).unwrap_or_else(|e| panic!("{e}\n{text}")), set)
}

fn lin(db: f64) -> f32 {
    10f64.powf(db / 20.0) as f32
}

fn hits(x: &[f32]) -> Vec<usize> {
    x.iter().enumerate().filter(|(_, v)| v.abs() > 1e-6).map(|(i, _)| i).collect()
}

const DYN: &str = "[[dsp.blocks]]\nid = \"d\"\ntype = \"dynamics\"\n";
const DYN_WIRES: &str = "[[dsp.wires]]\nfrom = \"jack.1\"\nto = \"d.in\"\n[[dsp.wires]]\nfrom = \"jack.2\"\nto = \"d.side\"\n\
                         [[dsp.wires]]\nfrom = \"d.out\"\nto = \"jack.3\"\n[[dsp.wires]]\nfrom = \"d.gain\"\nto = \"jack.4\"\n";

// a dynamics block with fixed values
fn dynamics(values: &str) -> Rig {
    test_rig("", &format!("{DYN}value = {{ {values} }}\n{DYN_WIRES}"), &[])
}

// gain change in dB on a steady level `x` dB (DC), after it settles
fn steady(rig: &mut Rig, x: f64) -> f64 {
    let v = lin(x);
    let y = rig.run(SR, |_, _| v);
    db(y[0][SR - 1] as f64) - x
}

// ---- static curves ----

#[test]
fn compressor_limiter_and_expander_curves() {
    for (name, values, curve) in [
        ("compressor 4:1 at -20, hard", "mode = 0, threshold = -20.0, ratio = 4.0, knee = 0.0, attack_ms = 1.0, release_ms = 1.0", (-20.0, 0.25 - 1.0, 0.0)),
        ("compressor 4:1 at -20, 12 dB knee", "mode = 0, threshold = -20.0, ratio = 4.0, knee = 12.0, attack_ms = 1.0, release_ms = 1.0", (-20.0, -0.75, 12.0)),
        ("compressor 2:1 at -30, 6 dB makeup", "mode = 0, threshold = -30.0, ratio = 2.0, attack_ms = 1.0, release_ms = 1.0, makeup = 6.0", (-30.0, -0.5, 0.0)),
        ("limiter at -6", "mode = 1, threshold = -6.0, attack_ms = 0.0, release_ms = 1.0", (-6.0, -1.0, 0.0)),
    ] {
        let mut rig = dynamics(values);
        let makeup = if name.contains("makeup") { 6.0 } else { 0.0 };
        let mut worst = 0f64;
        for x in (-60..=0).step_by(2).map(f64::from) {
            let got = steady(&mut rig, x);
            let want = compress_db(x as f32, curve.0, curve.1, curve.2) as f64 + makeup;
            worst = worst.max((got - want).abs());
            assert!((got - want).abs() < 0.1, "{name} at {x} dB: {got:.3}, want {want:.3}");
        }
        println!("{name}: within {worst:.5} dB of the curve from -60 to 0 dB");
    }
    // hand-checked points: 4:1 at -20 turns -4 dB into -16 dB, the knee's middle is 1/8 of 12 dB lower
    let mut rig = dynamics("mode = 0, threshold = -20.0, ratio = 4.0, attack_ms = 1.0, release_ms = 1.0");
    assert!((steady(&mut rig, -4.0) + 12.0).abs() < 0.01);
    let mut rig = dynamics("mode = 0, threshold = -20.0, ratio = 4.0, knee = 12.0, attack_ms = 1.0, release_ms = 1.0");
    assert!((steady(&mut rig, -20.0) + 1.125).abs() < 0.01);
    // expander 2:1 under -40, floor -30: -50 dB comes out 10 dB lower, -80 dB stops at the floor
    let mut rig = dynamics("mode = 2, threshold = -40.0, ratio = 2.0, range = -30.0, attack_ms = 1.0, release_ms = 1.0");
    let (a, b, c) = (steady(&mut rig, -30.0), steady(&mut rig, -50.0), steady(&mut rig, -80.0));
    println!("expander 2:1 at -40: -30 dB {a:+.3}, -50 dB {b:+.3}, -80 dB {c:+.3}");
    assert!(a.abs() < 0.01 && (b + 10.0).abs() < 0.01 && (c + 30.0).abs() < 0.01);
}

#[test]
fn attack_and_release_are_time_constants() {
    // 100:1 at -20 with a step from -40 to 0 dB: the gain change heads for -19.8 dB
    let mut rig = dynamics("mode = 0, threshold = -20.0, ratio = 100.0, attack_ms = 10.0, release_ms = 100.0");
    rig.run(SR, |_, _| lin(-40.0));
    let y = rig.run(SR, |_, _| 1.0);
    let full = -19.8;
    let at = |ms: f64| db(y[1][(ms * 48.0) as usize - 1] as f64);
    println!("attack 10 ms: {:.3} dB at 10 ms (want {:.3}), {:.3} at 30 ms", at(10.0), full * (1.0 - (-1f64).exp()), at(30.0));
    assert!((at(10.0) - full * (1.0 - (-1f64).exp())).abs() < 0.05);
    assert!((at(30.0) - full * (1.0 - (-3f64).exp())).abs() < 0.05);
    let y = rig.run(SR, |_, _| lin(-40.0));
    let at = |ms: f64| db(y[1][(ms * 48.0) as usize - 1] as f64);
    println!("release 100 ms: {:.3} dB at 100 ms (want {:.3})", at(100.0), full * (-1f64).exp());
    assert!((at(100.0) - full * (-1f64).exp()).abs() < 0.05);
    assert!((at(300.0) - full * (-3f64).exp()).abs() < 0.05);
    // the status: reduction in dB, and 0..1 over 24 dB for meters
    rig.run(SR, |_, _| 1.0);
    assert!((rig.status("d.gr") - 19.8).abs() < 0.01 && (rig.status("d.reduction") - 19.8 / 24.0).abs() < 0.001);
}

#[test]
fn gate_opens_at_the_threshold_and_closes_under_it() {
    let mut rig = dynamics("mode = 3, threshold = -40.0, range = -80.0, attack_ms = 0.0, release_ms = 0.0");
    let mut opened = None;
    for x in (0..=40).map(|k| -50.0 + k as f64 * 0.5) {
        if opened.is_none() && steady(&mut rig, x).abs() < 1e-6 {
            opened = Some(x);
        }
    }
    let mut closed = None;
    for x in (0..=40).map(|k| -30.0 - k as f64 * 0.5) {
        if closed.is_none() && (steady(&mut rig, x) + 80.0).abs() < 1e-3 {
            closed = Some(x);
        }
    }
    println!("gate at -40 dB: opens at {opened:?} dB, closes at {closed:?} dB ({HYSTERESIS_DB} dB under)");
    assert_eq!(opened, Some(-39.5));
    assert_eq!(closed, Some(-43.5));
    assert_eq!(rig.status("d.open"), 0.0);
}

#[test]
fn ducker_follows_the_side_input() {
    let mut rig = dynamics("mode = 4, threshold = -30.0, range = -12.0, attack_ms = 0.0, release_ms = 0.0");
    let music = lin(-10.0);
    let y = rig.run(SR / 10, |j, _| if j == 1 { music } else { lin(-20.0) });
    let ducked = db(y[0][SR / 10 - 1] as f64) + 10.0;
    let y = rig.run(SR / 10, |j, _| if j == 1 { music } else { 0.0 });
    let back = db(y[0][SR / 10 - 1] as f64) + 10.0;
    println!("ducker, key at -20 over -30: {ducked:+.3} dB; key silent: {back:+.3} dB");
    assert!((ducked + 12.0).abs() < 0.001 && back.abs() < 0.001);
}

// ---- env ----

#[test]
fn envelope_follower() {
    let env = "[[params]]\nid = \"m\"\nchoices = [\"PEAK\", \"RMS\"]\n";
    let dsp = "[[dsp.blocks]]\nid = \"e\"\ntype = \"env\"\nbind = { mode = \"m\" }\nvalue = { attack_ms = 10.0, release_ms = 100.0 }\n\
               [[dsp.wires]]\nfrom = \"jack.1\"\nto = \"e.in\"\n[[dsp.wires]]\nfrom = \"e.out\"\nto = \"jack.3\"\n";
    let mut rig = test_rig(env, dsp, &[]);
    let y = rig.run(SR, |_, _| 1.0);
    let at10 = y[0][479];
    let y = rig.run(SR, |_, _| 0.0);
    let after100 = y[0][4799];
    println!("env peak: {at10:.4} 10 ms into a step (want 0.6321), {after100:.4} 100 ms after it ends (want 0.3679)");
    assert!((at10 - 0.6321).abs() < 0.001 && (after100 - 0.3679).abs() < 0.001);
    // rms of a full-scale sine is 0.7071
    let mut rig = test_rig(env, &dsp.replace("attack_ms = 10.0, release_ms = 100.0", "attack_ms = 300.0, release_ms = 300.0"), &[("m", 1.0)]);
    let s = sine(1000.0, 1.0);
    let y = rig.run(5 * SR, |_, i| s(i));
    let tail = &y[0][4 * SR..];
    let mean = tail.iter().map(|v| *v as f64).sum::<f64>() / tail.len() as f64;
    println!("env rms of a 0 dBFS sine: {mean:.4}");
    assert!((mean - std::f64::consts::FRAC_1_SQRT_2).abs() < 0.002);
}

// ---- clock, lfo, ad ----

const CLOCK: &str = "[[params]]\nid = \"bpm\"\nmin = 1.0\nmax = 999.0\ndefault = 120.0\n[[params]]\nid = \"run\"\ntoggle = true\ndefault = 1\n";
const CLOCK_DSP: &str = "[[dsp.blocks]]\nid = \"c\"\ntype = \"clock\"\nbind = { bpm = \"bpm\", run = \"run\" }\nvalue = { beats = 4.0 }\n\
                         [[dsp.wires]]\nfrom = \"c.bar\"\nto = \"jack.3\"\n[[dsp.wires]]\nfrom = \"c.other\"\nto = \"jack.4\"\n";

#[test]
fn clock_ticks_on_the_sample() {
    let mut rig = test_rig(CLOCK, CLOCK_DSP, &[]);
    let y = rig.run(5 * SR, |_, _| 0.0);
    println!("clock 120 BPM, 4 beats: bars at {:?}, other beats at {:?}", hits(&y[0]), hits(&y[1]));
    assert_eq!(hits(&y[0]), [0, 96_000, 192_000]);
    assert_eq!(hits(&y[1]), [24_000, 48_000, 72_000, 120_000, 144_000, 168_000, 216_000]);
    // a tempo that isn't a whole number of samples: every beat on the first sample at or after its time
    let mut rig = test_rig(CLOCK, CLOCK_DSP, &[("bpm", 97.0)]);
    let y = rig.run(10 * SR, |_, _| 0.0);
    let mut all: Vec<usize> = hits(&y[0]).into_iter().chain(hits(&y[1])).collect();
    all.sort();
    let period = 60.0 * 48_000.0 / 97.0;
    for (k, i) in all.iter().enumerate() {
        assert_eq!(*i, (k as f64 * period).ceil() as usize, "beat {k}");
    }
    // stop and start: it starts again on a bar, on the sample it was started
    rig.set("run", 0.0);
    assert!(rig.run(1000, |_, _| 0.0).iter().all(|o| hits(o).is_empty()));
    rig.set("run", 1.0);
    let y = rig.run(1000, |_, _| 0.0);
    assert_eq!(hits(&y[0]), [0]);
    // reset: the next sample is a bar
    let y = rig.run(1000, |_, _| 0.0);
    assert!(hits(&y[0]).is_empty());
    let b = rig.desc.block_index("c").unwrap();
    rig.graph.action(b, 0, 0.0);
    let y = rig.run(1000, |_, _| 0.0);
    assert_eq!(hits(&y[0]), [0]);
    assert_eq!(rig.status("c.count"), 1.0);
}

#[test]
fn lfo_and_ad() {
    let dsp = "[[dsp.blocks]]\nid = \"l\"\ntype = \"lfo\"\nvalue = { rate = 2.0 }\n[[dsp.wires]]\nfrom = \"l.out\"\nto = \"jack.3\"\n";
    let mut rig = test_rig("", dsp, &[]);
    let y = rig.run(2 * SR, |_, _| 0.0);
    let ups: Vec<usize> = y[0].windows(2).enumerate().filter(|(_, w)| w[0] < 0.0 && w[1] >= 0.0).map(|(i, _)| i + 1).collect();
    println!("lfo 2 Hz: rising zero crossings at {ups:?}");
    assert_eq!(ups, [24_000, 48_000, 72_000]);
    for wave in 1..4 {
        let mut rig = test_rig("", &dsp.replace("rate = 2.0", &format!("rate = 2.0, wave = {wave}")), &[]);
        let y = rig.run(SR, |_, _| 0.0);
        assert!((peak(&y[0]) - 1.0).abs() < 1e-3, "wave {wave}");
    }

    // AD: a hit at sample 100, 1 ms up, 10 ms down, on a steady 0.5
    let dsp = "[[dsp.blocks]]\nid = \"a\"\ntype = \"ad\"\nvalue = { attack_ms = 1.0, decay_ms = 10.0 }\n\
               [[dsp.wires]]\nfrom = \"jack.1\"\nto = \"a.in\"\n[[dsp.wires]]\nfrom = \"jack.2\"\nto = \"a.trig\"\n\
               [[dsp.wires]]\nfrom = \"a.out\"\nto = \"jack.3\"\n[[dsp.wires]]\nfrom = \"a.env\"\nto = \"jack.4\"\n";
    let mut rig = test_rig("", dsp, &[]);
    let y = rig.run(2000, |j, i| if j == 1 { 0.5 } else if i == 100 { 1.0 } else { 0.0 });
    let env = &y[1];
    let top = env.iter().position(|v| *v == 1.0).unwrap();
    let end = env.iter().rposition(|v| *v > 0.0).unwrap();
    println!("ad: starts at {:?}, full at {top}, last above 0 at {end}", hits(env).first());
    assert_eq!(hits(env).first(), Some(&100));
    assert_eq!(top, 147);
    assert_eq!(end, 147 + 479);
    assert!(y[0].iter().zip(env).all(|(o, e)| (o - 0.5 * e).abs() < 1e-7));
}

// ---- invert, vca ----

#[test]
fn invert_and_vca() {
    let dsp = "[[dsp.blocks]]\nid = \"g\"\ntype = \"gain\"\nvalue = { invert = 1 }\n\
               [[dsp.blocks]]\nid = \"v\"\ntype = \"vca\"\nvalue = { offset = 0.5, depth = 2.0 }\n\
               [[dsp.wires]]\nfrom = \"jack.1\"\nto = [\"g.in\", \"v.in\"]\n[[dsp.wires]]\nfrom = \"jack.2\"\nto = \"v.cv\"\n\
               [[dsp.wires]]\nfrom = \"g.out\"\nto = \"jack.3\"\n[[dsp.wires]]\nfrom = \"v.out\"\nto = \"jack.4\"\n";
    let mut rig = test_rig("", dsp, &[]);
    let s = sine(1000.0, 0.5);
    let y = rig.run(SR / 10, |j, i| if j == 1 { s(i) } else { 0.25 });
    assert!(y[0].iter().enumerate().all(|(i, v)| *v == -s(i)));
    assert!(y[1].iter().enumerate().all(|(i, v)| (v - s(i) * (0.5 + 2.0 * 0.25)).abs() < 1e-7));
}

// ---- the mods ----

const MODS: &[&str] = &["apricott.compressor", "apricott.limiter", "apricott.noise-gate", "apricott.ducker", "apricott.metronome", "apricott.stereo-width"];

#[test]
fn dynamics_mods_are_clean_and_load() {
    for id in MODS {
        let problems = validate(&first_party(id), &Context { first_party: true, ..Context::default() }, None);
        assert!(problems.is_empty(), "{id}: {problems:#?}");
        let loaded = load_dir(&mod_dir(id), &Context::loader()).unwrap_or_else(|b| panic!("{id}: {}", b.notice()));
        assert!(loaded.problems.is_empty(), "{id}: {:#?}", loaded.problems);
    }
}

#[test]
fn compressor_is_linked_and_follows_its_curve() {
    // L at -6 dBFS, R at -30: both turned down by what the louder side asks for
    let set = [("threshold", -20.0), ("ratio", 4.0), ("knee", 0.0), ("attack", 1.0), ("release", 20.0)];
    let want = compress_db(-6.0, -20.0, -0.75, 0.0) as f64;
    for (name, r) in [("L -6, R -30", lin(-30.0)), ("L only", 0.0)] {
        let mut rig = Rig::of("apricott.compressor", &set);
        let l = lin(-6.0);
        let y = rig.run(SR, |j, _| if j == 1 { l } else { r });
        let gl = db(y[rig.out(3)][SR - 1] as f64) + 6.0;
        let gr = if r > 0.0 { db(y[rig.out(4)][SR - 1] as f64) + 30.0 } else { want };
        println!("compressor linked, {name}: L {gl:+.4} dB, R {gr:+.4} dB, want {want:+.4}");
        assert!((gl - want).abs() < 0.01 && (gr - want).abs() < 0.01);
    }
}

#[test]
fn limiter_holds_the_ceiling() {
    // a -6 dBFS tone driven 12 dB into a -1 dB ceiling
    let s = sine(997.0, 0.5);
    let mut rig = Rig::of("apricott.limiter", &[("drive", 12.0), ("ceiling", -1.0)]);
    let y = rig.run(2 * SR, |_, i| s(i));
    let p = db(peak(&y[0]));
    println!("limiter, -6 dBFS + 12 dB drive, ceiling -1: peak {p:.4} dBFS");
    assert!(p <= -1.0 + 1e-4);
    // under the ceiling it leaves the level alone
    let mut rig = Rig::of("apricott.limiter", &[("ceiling", -1.0)]);
    let y = rig.run(SR, |_, i| s(i));
    assert!((db(peak(&y[0][SR / 2..])) - db(0.5)).abs() < 0.001);
}

#[test]
fn noise_gate_and_ducker_mods() {
    let s = sine(1000.0, 1.0);
    // gate at -50 with a -30 dB range: a -60 dBFS tone is dropped 30 dB, a -40 dBFS one passes
    for (level, want) in [(-60.0, -30.0), (-40.0, 0.0)] {
        let a = lin(level) as f64;
        let mut rig = Rig::of("apricott.noise-gate", &[]);
        let y = rig.run(SR, |_, i| (s(i) as f64 * a) as f32);
        let got = db(peak(&y[0][SR / 2..])) - level;
        println!("noise gate at -50 (range -30), tone at {level} dBFS: {got:+.3} dB");
        assert!((got - want).abs() < 0.05);
    }
    // ducker: music at -12 dBFS ducks 12 dB under a -20 dBFS voice, and comes back
    let m = sine(440.0, lin(-12.0) as f64);
    let mut rig = Rig::of("apricott.ducker", &[]);
    let y = rig.run(SR, |j, i| if j == 3 { s(i) * lin(-20.0) } else { m(i) });
    let ducked = db(peak(&y[rig.out(5)][SR / 2..])) + 12.0;
    let y = rig.run(3 * SR, |j, i| if j == 3 { 0.0 } else { m(i) });
    let back = db(peak(&y[rig.out(5)][2 * SR..])) + 12.0;
    println!("ducker: under the voice {ducked:+.3} dB, 2 s after it {back:+.3} dB");
    assert!((ducked + 12.0).abs() < 0.05 && back.abs() < 0.05);
}

#[test]
fn metronome_clicks_on_time_with_an_accent() {
    let mut rig = Rig::of("apricott.metronome", &[("run", 1.0), ("bpm", 120.0), ("beats", 3.0), ("level", 0.0)]);
    let y = rig.run(4 * SR, |_, _| 0.0);
    let x = &y[0];
    for k in 0..8 {
        let at = k * 24_000;
        let start = x[at..].iter().position(|v| v.abs() > 1e-6).map(|p| p + at).unwrap();
        // the tone's phase can put the first sample on 0
        assert!(start - at <= 1, "beat {k} starts at {start}");
        let click = &x[at..at + 1920];
        let ups = click.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
        let want = if k % 3 == 0 { 60 } else { 40 };
        assert!((ups as i32 - want).abs() <= 1, "beat {k}: {ups} crossings in 40 ms");
        // 0.5 ms up and 40 ms down, then nothing until the next beat
        assert!(peak(&x[at + 24 + 1920..at + 24_000]) == 0.0, "beat {k} rings on");
    }
    println!("metronome 120 BPM in 3: a click every 24000 samples, 1500 Hz on beats 1, 4, 7, 1000 Hz between, 40.5 ms each");
    rig.set("run", 0.0);
    assert!(peak(&rig.run(SR, |_, _| 0.0)[0][4800..]) == 0.0);
}

#[test]
fn stereo_width_is_mid_side() {
    let (l, r) = (sine(1000.0, 0.5), sine(300.0, 0.3));
    for w in [0.0, 1.0, 2.0] {
        let mut rig = Rig::of("apricott.stereo-width", &[("width", w)]);
        let y = rig.run(SR / 10, |j, i| if j == 1 { l(i) } else { r(i) });
        let (lo, ro) = (&y[rig.out(3)], &y[rig.out(4)]);
        let mut worst = 0f32;
        for i in 0..SR / 10 {
            let (m, s) = ((l(i) + r(i)) / 2.0, (l(i) - r(i)) / 2.0);
            worst = worst.max((lo[i] - (m + w as f32 * s)).abs()).max((ro[i] - (m - w as f32 * s)).abs());
        }
        println!("stereo width {w}: largest difference from mid +/- width x side {worst:e}");
        assert!(worst < 1e-6);
        if w == 0.0 {
            assert_eq!(lo, ro);
        }
    }
}

// ---- smoothing, true peak, edge cases ----

#[test]
fn makeup_moves_smoothly() {
    // a -12 dBFS tone, makeup 0 -> 12 dB: no jump, it glides over its 20 ms
    let s = sine(1000.0, lin(-12.0) as f64);
    let mut rig = Rig::of("apricott.compressor", &[("threshold", 0.0)]);
    rig.run(SR / 10, |_, i| s(i));
    rig.set("makeup", 12.0);
    let y = rig.run(SR / 2, |_, i| s(i + SR / 10));
    let first = db(peak(&y[0][..48]));
    let later = db(peak(&y[0][SR / 4..]));
    println!("makeup 0 -> 12 dB on a -12 dBFS tone: first 1 ms peaks at {first:.2} dBFS, after 250 ms {later:.3}");
    assert!(first < -10.5 && later.abs() < 0.01);
}

#[test]
fn expander_opens_at_its_attack() {
    // threshold -30, 4:1, attack 10 ms, release 150 ms: -60 dB, then -10 dB
    let mut rig = dynamics("mode = 2, threshold = -30.0, ratio = 4.0, range = -80.0, attack_ms = 10.0, release_ms = 150.0");
    rig.run(SR, |_, _| lin(-60.0));
    let y = rig.run(SR / 5, |_, _| lin(-10.0));
    let at = |ms: f64| db(y[1][(ms * 48.0) as usize - 1] as f64);
    println!("expander opening: {:.2} dB at 10 ms, {:.2} at 50 ms (from -80)", at(10.0), at(50.0));
    assert!((at(10.0) - (-80.0 * (-1f64).exp())).abs() < 0.1 && at(50.0) > -0.6);
}

#[test]
fn delays_settle_on_whole_samples() {
    // Sync Delay with FINE at 0.1 ms (4.8 samples): flat at 15 kHz once settled, and an impulse stays one sample
    let mut rig = Rig::of("apricott.sync-delay", &[("fine", 0.1)]);
    let s = sine(15_000.0, 0.5);
    let y = rig.run(2 * SR, |_, i| s(i));
    let tail = &y[0][SR..];
    let p = db(peak(tail) / 0.5);
    println!("sync delay FINE 0.1 ms: 15 kHz at {p:+.4} dB");
    assert!(p.abs() < 0.01);
    let mut rig = Rig::of("apricott.sync-delay", &[("fine", 0.1)]);
    let y = rig.run(SR / 10, |_, i| if i == 10 { 1.0 } else { 0.0 });
    assert_eq!(hits(&y[0]), [15]);
    // an echo time between samples: every repeat is still one sample, no smearing through the feedback
    let mut rig = Rig::of("apricott.echo", &[("time", 250.01), ("feedback", 0.5), ("mix", 1.0)]);
    let y = rig.run(SR * 2, |_, i| if i == 0 { 1.0 } else { 0.0 });
    let h = hits(&y[0]);
    println!("echo at 250.01 ms: repeats at {h:?}");
    assert_eq!(h, [12_000, 24_000, 36_000, 48_000, 60_000, 72_000, 84_000]);
}

#[test]
fn gr_holds_the_peak_until_read() {
    // a 1 ms over into a fast limiter: the status keeps it after the gain is back
    let mut rig = dynamics("mode = 1, threshold = -6.0, attack_ms = 0.0, release_ms = 5.0");
    rig.run(4800, |_, i| if i < 48 { 1.0 } else { 0.1 });
    rig.run(2400, |_, _| 0.1);
    let k = rig.graph.status_keys().iter().position(|s| s == "d.gr").unwrap();
    let gr = rig.graph.status().take(k);
    println!("1 ms over by 6 dB, read 150 ms later: gr {gr:.3} dB");
    assert!((gr - 6.0).abs() < 0.01);
    rig.run(2400, |_, _| 0.1);
    assert_eq!(rig.graph.status().take(k), 0.0);
}

#[test]
fn limiter_is_linked() {
    // an over on the right turns both down, and the meter (left) shows it
    let s = sine(997.0, 0.5);
    let mut rig = Rig::of("apricott.limiter", &[("drive", 12.0)]);
    let y = rig.run(SR, |j, i| if j == 2 { s(i) } else { 0.1 * s(i) });
    let (l, r) = (db(peak(&y[0][SR / 2..])), db(peak(&y[1][SR / 2..])));
    let (moved_l, moved_r) = (l - (db(0.05) + 12.0), r - (db(0.5) + 12.0));
    println!("limiter, over on R only: R peak {r:.3} dBFS; L turned down {moved_l:.3} dB, R {moved_r:.3} dB");
    // both sides follow the louder one; the second pass trims each side on its own, by at most
    // its 0.1 dB margin
    assert!(r <= -1.0 + 1e-3 && (moved_l - moved_r).abs() < 0.15);
    assert!((rig.status("left.gr") as f64 + moved_l).abs() < 0.05);
}

// a few kinds of programme, about -6 dBFS peak, for the true-peak tests
fn programme(kind: &str) -> Vec<f32> {
    let mut seed = 0x1234_5678u32;
    let mut noise = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as f32 / u32::MAX as f32 * 2.0 - 1.0
    };
    let n = SR;
    let mut out = vec![0f32; n];
    match kind {
        // fs/4 at 45 degrees: samples read 3 dB under the wave's peak
        "fs/4 tone" => (0..n).for_each(|i| out[i] = (0.5 * (PI / 2.0 * i as f64 + PI / 4.0).sin()) as f32),
        // a 55 Hz bass and a decaying noise hit every 250 ms
        "drums and bass" => {
            for (i, o) in out.iter_mut().enumerate() {
                let hit = (i % 12_000) as f32 / 48.0;
                *o = 0.25 * (2.0 * PI * 55.0 * i as f64 / RATE as f64).sin() as f32 + 0.35 * noise() * (-hit / 30.0).exp();
            }
        }
        // noise through two 12 kHz one-poles: bright, band-limited
        "12 kHz noise" => {
            let c = (-2.0 * std::f32::consts::PI * 12_000.0 / RATE).exp();
            let (mut a, mut b) = (0f32, 0f32);
            for o in &mut out {
                a = noise() * (1.0 - c) + a * c;
                b = a * (1.0 - c) + b * c;
                *o = 1.2 * b;
            }
        }
        "white noise" => out.iter_mut().for_each(|o| *o = 0.5 * noise()),
        // a burst at Nyquist, then silence
        "Nyquist burst" => (0..n).for_each(|i| out[i] = if (i / 2400) % 2 == 0 { if i % 2 == 0 { 0.5 } else { -0.5 } } else { 0.0 }),
        _ => unreachable!(),
    }
    out
}

// a long reference meter: 16x, +-128 taps, Kaiser beta 10
fn tp_ref(x: &[f32]) -> f64 {
    fn i0(x: f64) -> f64 {
        let (mut s, mut t) = (1.0, 1.0);
        for k in 1..40 {
            t *= x / 2.0 / k as f64;
            s += t * t;
        }
        s
    }
    // weights[p][j]: point p/16 past sample k, from sample k - 127 + j
    let w: Vec<Vec<f64>> = (0..16)
        .map(|p| {
            (0..256)
                .map(|j| {
                    let d = p as f64 / 16.0 + 127.0 - j as f64;
                    let sinc = if d == 0.0 { 1.0 } else { (PI * d).sin() / (PI * d) };
                    let r = d / 129.0;
                    sinc * i0(10.0 * (1.0 - r * r).max(0.0).sqrt()) / i0(10.0)
                })
                .collect()
        })
        .collect();
    let mut m = 0f64;
    for k in 127..x.len() - 129 {
        for row in &w {
            let v: f64 = row.iter().zip(&x[k - 127..k + 129]).map(|(a, b)| a * *b as f64).sum();
            m = m.max(v.abs());
        }
    }
    m
}

#[test]
fn limiter_holds_true_peak() {
    // on the long 16x reference meter, two stretches of each: dense programme within 0.1 dB of a
    // -1 dBTP ceiling, at 12 dB of drive and at 6. A full-scale tone at Nyquist switched on hard
    // rings at its edge further than the detector reaches; it is only bounded.
    for (kind, drive, allowed) in [
        ("fs/4 tone", 12.0, 0.1),
        ("drums and bass", 12.0, 0.1),
        ("drums and bass", 6.0, 0.1),
        ("12 kHz noise", 12.0, 0.1),
        ("white noise", 12.0, 0.1),
        ("white noise", 6.0, 0.1),
        ("Nyquist burst", 12.0, 1.5),
    ] {
        let x = programme(kind);
        let mut rig = Rig::of("apricott.limiter", &[("drive", drive), ("ceiling", -1.0)]);
        let t0 = std::time::Instant::now();
        let y = rig.run(SR, |_, i| x[i]);
        let took = t0.elapsed().as_secs_f64();
        let mut worst = f64::NEG_INFINITY;
        for start in [SR / 4 - 1200, 3 * SR / 4 - 1200] {
            worst = worst.max(db(tp_ref(&y[0][start..start + 2400])));
        }
        let sp = db(peak(&y[0][SR / 4..]));
        println!("limiter, {kind}, +{drive} dB into -1: sample peak {sp:.3} dBFS, true peak {worst:.3} dBTP (16x reference); 1 s took {:.1} ms", took * 1000.0);
        assert!(worst <= -1.0 + allowed, "{kind}: {worst}");
        if kind == "fs/4 tone" {
            assert!(worst >= -1.0 - allowed - 0.001, "{kind}: {worst}");
        }
    }
}

#[test]
fn true_peak_latency_and_rate_change() {
    // an impulse under the ceiling comes out whole, true_peak_latency later
    let dsp = "[[dsp.blocks]]\nid = \"d\"\ntype = \"dynamics\"\nvalue = { mode = 1, threshold = -1.0, true_peak = 1 }\n\
               [[dsp.wires]]\nfrom = \"jack.1\"\nto = \"d.in\"\n[[dsp.wires]]\nfrom = \"d.out\"\nto = \"jack.3\"\n";
    let mut rig = test_rig("", dsp, &[]);
    let y = rig.run(1000, |_, i| if i == 100 { 0.5 } else { 0.0 });
    let lat = apricott_mod::dsp::blocks::true_peak_latency(RATE, true);
    println!("true peak latency at 48 kHz: {lat} samples ({:.3} ms)", lat as f64 / 48.0);
    println!("impulse out at {:?}", hits(&y[0]));
    assert_eq!(hits(&y[0]), [100 + lat]);
    assert_eq!(y[0][100 + lat], 0.5);
    // a delay keeps its time in ms across a rate change
    let dsp = "[[dsp.blocks]]\nid = \"t\"\ntype = \"delay\"\nvalue = { time_ms = 250.0, mix = 1.0 }\n\
               [[dsp.wires]]\nfrom = \"jack.1\"\nto = \"t.in\"\n[[dsp.wires]]\nfrom = \"t.out\"\nto = \"jack.3\"\n";
    let mut rig = test_rig("", dsp, &[]);
    for _ in 0..4 {
        rig.graph.run(256, 44_100.0);
    }
    let mut out = Vec::new();
    for c in 0..100 {
        let buf = rig.graph.input_mut(0).unwrap();
        buf[..256].fill(0.0);
        if c == 0 {
            buf[0] = 1.0;
        }
        rig.graph.run(256, 48_000.0);
        out.extend_from_slice(&rig.graph.output(0).unwrap()[..256]);
    }
    println!("delay 250 ms after 44.1 -> 48 kHz: impulse out at {:?}", hits(&out));
    assert_eq!(hits(&out), [12_000]);
    // a time that isn't a whole sample at either rate lands on the new whole sample at once
    let mut rig = test_rig("", &dsp.replace("250.0", "333.3"), &[]);
    for _ in 0..4 {
        rig.graph.run(256, 44_100.0);
    }
    let mut out = Vec::new();
    for c in 0..100 {
        let buf = rig.graph.input_mut(0).unwrap();
        buf[..256].fill(0.0);
        if c == 0 {
            buf[0] = 1.0;
        }
        rig.graph.run(256, 48_000.0);
        out.extend_from_slice(&rig.graph.output(0).unwrap()[..256]);
    }
    println!("delay 333.3 ms after 44.1 -> 48 kHz: impulse out at {:?}", hits(&out));
    assert_eq!(hits(&out), [15_998]);
}

#[test]
fn gate_holds_before_closing() {
    // a tone over the threshold, then silence: open for the hold, then the range
    let s = sine(1000.0, 0.1);
    let mut rig = Rig::of("apricott.noise-gate", &[("attack", 0.1), ("release", 10.0), ("hold", 100.0)]);
    rig.run(SR / 2, |_, i| s(i));
    let k = rig.graph.status_keys().iter().position(|x| x == "left.open").unwrap();
    let y = rig.run(SR / 2, |_, _| 0.0001);
    let gain = &y[0];
    // 0.0001 in, gain -30 dB once closed: the output drops to about 3e-6
    let closed = gain.iter().position(|v| *v < 0.00005).unwrap();
    let ms = closed as f64 / 48.0;
    println!("noise gate, hold 100 ms: closes {ms:.1} ms after the tone stops (25 ms peak hold + 100 ms hold + 10 ms release)");
    assert!(ms > 125.0 && ms < 160.0);
    assert_eq!(rig.graph.status().get(k), 0.0);
}

#[test]
fn ad_retrigger_lfo_triangle_and_vca_guard() {
    // AD hit again while decaying: it rises from where it is
    let dsp = "[[dsp.blocks]]\nid = \"a\"\ntype = \"ad\"\nvalue = { attack_ms = 1.0, decay_ms = 10.0 }\n\
               [[dsp.wires]]\nfrom = \"jack.1\"\nto = \"a.in\"\n[[dsp.wires]]\nfrom = \"jack.2\"\nto = \"a.trig\"\n\
               [[dsp.wires]]\nfrom = \"a.env\"\nto = \"jack.3\"\n";
    let mut rig = test_rig("", dsp, &[]);
    let y = rig.run(1000, |j, i| if j == 1 || i == 0 || i == 300 { 1.0 } else { 0.0 });
    let drop = y[0].windows(2).skip(250).take(100).map(|w| w[0] - w[1]).fold(0f32, f32::max);
    println!("ad retrigger at 300: {:.3} -> {:.3}, largest fall around it {drop:.4}", y[0][299], y[0][300]);
    assert!(y[0][300] >= y[0][299] && drop < 0.003);

    // triangle and sine agree: 0, +1, 0, -1 at quarter periods
    for wave in [0, 1] {
        let dsp = format!("[[dsp.blocks]]\nid = \"l\"\ntype = \"lfo\"\nvalue = {{ rate = 1.0, wave = {wave} }}\n[[dsp.wires]]\nfrom = \"l.out\"\nto = \"jack.3\"\n");
        let mut rig = test_rig("", &dsp, &[]);
        let y = rig.run(SR, |_, _| 0.0);
        let q: Vec<f32> = [0, SR / 4, SR / 2, 3 * SR / 4].iter().map(|i| (y[0][*i] * 1000.0).round() / 1000.0).collect();
        println!("lfo wave {wave} at quarter periods: {q:?}");
        assert_eq!(q, [0.0, 1.0, 0.0, -1.0]);
    }

    // a NaN control signal into a vca gives silence, not NaN
    let dsp = "[[dsp.blocks]]\nid = \"v\"\ntype = \"vca\"\nvalue = { depth = 1.0 }\n\
               [[dsp.wires]]\nfrom = \"jack.1\"\nto = \"v.in\"\n[[dsp.wires]]\nfrom = \"jack.2\"\nto = \"v.cv\"\n\
               [[dsp.wires]]\nfrom = \"v.out\"\nto = \"jack.3\"\n";
    let mut rig = test_rig("", dsp, &[]);
    let y = rig.run(256, |j, _| if j == 1 { 0.5 } else { f32::NAN });
    assert!(y[0].iter().all(|v| v.is_finite()));
}
