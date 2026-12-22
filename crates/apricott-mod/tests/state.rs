//! Instance state in device_name: defaults, clamping, versions and bad input.

use apricott_mod::state::InstanceState;
use apricott_mod::template;
use apricott_mod::Manifest;

const TONE: &str = include_str!("../../../mods/apricott.tone-generator/mod.toml");
const PLAYER: &str = include_str!("../../../mods/apricott.file-player/mod.toml");

#[test]
fn new_modules_get_defaults() {
    let m = Manifest::parse(TONE).unwrap();
    for device_name in ["default", "", "{not json", "[1,2]"] {
        let s = InstanceState::parse(device_name, &m);
        assert_eq!(s.param("wave"), Some(0.0));
        assert_eq!(s.param("freq"), Some(440.0));
        assert_eq!(s.param("level"), Some(-18.0));
        // a new Tone Generator starts off
        assert_eq!(s.param("on"), Some(0.0));
    }
}

#[test]
fn values_are_clamped_and_unknown_params_dropped() {
    let m = Manifest::parse(TONE).unwrap();
    let json = r#"{"modkit":1,"version":"0.9.0","params":{"wave":9,"freq":5,"level":"loud","on":0.7,"gone":3},"future":{"a":1}}"#;
    let s = InstanceState::parse(json, &m);
    assert_eq!(s.param("wave"), Some(5.0));
    assert_eq!(s.param("freq"), Some(20.0));
    assert_eq!(s.param("level"), Some(-18.0));
    assert_eq!(s.param("on"), Some(1.0));
    assert_eq!(s.param("gone"), None);
    let out: serde_json::Value = serde_json::from_str(&s.to_json(&m)).unwrap();
    assert_eq!(out["version"], "1.0.0");
    assert_eq!(out["future"]["a"], 1);
    assert!(out["params"].get("gone").is_none());
    assert_eq!(InstanceState::parse(&s.to_json(&m), &m), s);
}

#[test]
fn settings_and_minus_infinity() {
    let m = Manifest::parse(PLAYER).unwrap();
    let mut s = InstanceState::parse("default", &m);
    assert_eq!(s.setting("file"), Some(""));
    assert!(s.set_setting(&m, "file", "/music/a.flac"));
    assert!(!s.set_setting(&m, "level", "x"));
    assert!(s.set_param(&m, "level", f64::NEG_INFINITY));
    assert!(!s.set_param(&m, "file", 1.0));
    let json = s.to_json(&m);
    assert!(json.contains(r#""level":null"#), "{json}");
    let back = InstanceState::parse(&json, &m);
    assert_eq!(back.param("level"), Some(f64::NEG_INFINITY));
    assert_eq!(back.setting("file"), Some("/music/a.flac"));
}

#[test]
fn values_format_for_the_lcd() {
    let m = Manifest::parse(TONE).unwrap();
    let s = InstanceState::parse("default", &m);
    let text = template::render(m.panel.lcd_text.as_deref().unwrap(), |f| {
        let p = m.param(f)?;
        Some(template::format_value(p, s.param(f)?))
    });
    assert_eq!(text, "SINE 440 Hz");
    let level = m.param("level").unwrap();
    assert_eq!(template::format_value(level, -6.25), "-6.2 dB");
    let player = Manifest::parse(PLAYER).unwrap();
    assert_eq!(template::format_value(player.param("level").unwrap(), f64::NEG_INFINITY), "-INF dB");
    assert_eq!(template::format_value(m.param("on").unwrap(), 1.0), "ON");
}

#[test]
fn knob_travel_follows_the_curve() {
    let m = Manifest::parse(TONE).unwrap();
    let freq = m.param("freq").unwrap();
    assert_eq!(freq.to_frac(20.0), 0.0);
    assert_eq!(freq.to_frac(20000.0), 1.0);
    // log: the middle of the travel is the geometric middle
    let mid = freq.from_frac(0.5);
    assert!((mid - (20.0f64 * 20000.0).sqrt()).abs() < 1e-6, "{mid}");
    for v in [20.0, 100.0, 440.0, 5000.0, 20000.0] {
        assert!((freq.from_frac(freq.to_frac(v)) - v).abs() < 1e-6, "{v}");
    }
    let wave = m.param("wave").unwrap();
    assert_eq!(wave.from_frac(0.49), 2.0);
    assert_eq!(wave.to_frac(5.0), 1.0);
    let on = m.param("on").unwrap();
    assert_eq!(on.from_frac(0.7), 1.0);

    let player = Manifest::parse(PLAYER).unwrap();
    let level = player.param("level").unwrap();
    assert_eq!(level.from_frac(0.0), f64::NEG_INFINITY);
    assert_eq!(level.to_frac(f64::NEG_INFINITY), 0.0);
    assert_eq!(level.from_frac(1.0), 6.0);
    assert!((level.from_frac(0.5) - -27.0).abs() < 1e-9);
    assert_eq!(level.from_frac(f64::NAN), f64::NEG_INFINITY);
}
