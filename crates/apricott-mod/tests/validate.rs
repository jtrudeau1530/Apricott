//! One failing manifest per validation rule, each with the problem it must raise.

use apricott_mod::validate::{validate, Context, Severity};
use apricott_mod::Manifest;

const TONE: &str = include_str!("../../../mods/apricott.tone-generator/mod.toml");
const PLAYER: &str = include_str!("../../../mods/apricott.file-player/mod.toml");
const RECORDER: &str = include_str!("../../../mods/apricott.recorder/mod.toml");

fn first_party() -> Context {
    Context { first_party: true, ..Context::default() }
}

// `base` with `from` replaced by `to` (from must be there)
fn with(base: &str, from: &str, to: &str) -> String {
    assert!(base.contains(from), "fixture text not found: {from}");
    base.replacen(from, to, 1)
}

fn tone(from: &str, to: &str) -> String {
    with(TONE, from, to)
}

fn plus(extra: &str) -> String {
    format!("{TONE}\n{extra}\n")
}

#[track_caller]
fn expect(name: &str, text: &str, severity: Severity, path: &str, msg: &str) {
    let m = match Manifest::parse(text) {
        Ok(m) => m,
        Err(e) => panic!("{name}: didn't parse: {e}"),
    };
    let problems = validate(&m, &first_party(), None);
    assert!(
        problems.iter().any(|p| p.severity == severity && p.path.starts_with(path) && p.message.contains(msg)),
        "{name}: expected {severity:?} at {path} containing \"{msg}\", got:\n{}",
        problems.iter().map(|p| format!("  {:?} {p}", p.severity)).collect::<Vec<_>>().join("\n")
    );
}

#[test]
fn first_party_mods_are_clean() {
    for text in [TONE, PLAYER, RECORDER] {
        let m = Manifest::parse(text).unwrap();
        let problems = validate(&m, &first_party(), None);
        assert!(problems.is_empty(), "{}: {problems:#?}", m.info.id);
    }
}

#[test]
fn reserved_ids_need_first_party() {
    let m = Manifest::parse(TONE).unwrap();
    let p = validate(&m, &Context::default(), None);
    assert!(p.iter().any(|p| p.path == "mod.id" && p.message.contains("kept for Apricott")));
}

use Severity::{Error as E, Warning as W};

#[test]
fn mod_rules() {
    expect("id", &tone("id = \"apricott.tone-generator\"", "id = \"Tone\""), E, "mod.id", "ids look like");
    expect("id no dot", &tone("id = \"apricott.tone-generator\"", "id = \"tone-generator\""), E, "mod.id", "ids look like");
    expect("title", &tone("title = \"Tone Generator\"", "title = \"A title much longer than allowed\""), E, "mod.title", "1..24");
    expect("title control", &tone("title = \"Tone Generator\"", "title = \"Tone\\u0007\""), E, "mod.title", "printable");
    expect("author", &tone("author = \"Apricott\"", "author = \"\""), E, "mod.author", "1..48");
    let long = "x".repeat(201);
    expect("description", &tone("description = \"A test tone: sine, square, saw, triangle or noise.\"", &format!("description = \"{long}\"")), E, "mod.description", "200");
    expect("version", &tone("version = \"1.0.0\"", "version = \"1.0\""), E, "mod.version", "isn't a version");
    expect("min_apricott newer", &tone("min_apricott = \"0.3.0\"", "min_apricott = \"9.0.0\""), E, "mod.min_apricott", "needs Apricott 9.0.0");
    expect("min_apricott bad", &tone("min_apricott = \"0.3.0\"", "min_apricott = \"soon\""), E, "mod.min_apricott", "isn't a version");
    expect("category", &tone("category = \"Generators\"", "category = \"Toys\""), W, "mod.category", "shown under Other");
}

#[test]
fn panel_rules() {
    expect("width", &tone("width = 144", "width = 150"), E, "panel.width", "multiple of 16");
    expect("width range", &tone("width = 144", "width = 1168"), E, "panel.width", "64..1152");
    expect("height", &tone("height = 256", "height = 112"), E, "panel.height", "128..768");
    expect("nine_slice no art", &tone("lcd = true", "lcd = true\nnine_slice = [16, 10, 16, 10]"), E, "panel.nine_slice", "needs panel art");
    expect("art name", &tone("lcd = true", "lcd = true\nart = \"Panel Art\""), E, "panel.art", "isn't an asset name");
    expect("lcd field", &tone("lcd_text = \"{wave} {freq}\"", "lcd_text = \"{nope}\""), E, "panel.lcd_text", "unknown field {nope}");
    expect("lcd brace", &tone("lcd_text = \"{wave} {freq}\"", "lcd_text = \"{wave\""), E, "panel.lcd_text", "unmatched brace");
    expect("lcd glyph", &tone("lcd_text = \"{wave} {freq}\"", "lcd_text = \"{wave} ~\""), W, "panel.lcd_text", "can't draw \"~\"");
    expect("lcd status", &tone("lcd_text = \"{wave} {freq}\"", "lcd_text = \"{osc.time}\""), E, "panel.lcd_text", "tone blocks have no status \"time\"");
}

#[test]
fn panel_size_limits() {
    for (w, h, ok) in [(64, 128, true), (1152, 768, true), (48, 256, false), (1168, 256, false), (144, 112, false), (144, 784, false)] {
        let m = Manifest::parse(&with(&tone("width = 144", &format!("width = {w}")), "height = 256", &format!("height = {h}"))).unwrap();
        let bad = validate(&m, &first_party(), None).iter().any(|p| p.path == "panel.width" || p.path == "panel.height");
        assert_eq!(!bad, ok, "{w}x{h}");
        // rack files take the same sizes
        assert_eq!(apricott_common::module::size_ok([w, h]), ok, "{w}x{h}");
    }
}

#[test]
fn param_rules() {
    let many: String = (0..64).map(|i| format!("[[params]]\nid = \"p{i}\"\ntoggle = true\n")).collect();
    expect("too many", &plus(&many), E, "params", "at most 64");
    expect("id", &tone("id = \"wave\"\nlabel", "id = \"Wave\"\nlabel"), E, "params[0].id", "param ids");
    expect("dup", &tone("id = \"level\"\nlabel", "id = \"freq\"\nlabel"), E, "params[2].id", "declared twice");
    expect("label", &tone("label = \"Wave\"", &format!("label = \"{}\"", "w".repeat(25))), E, "params[0].label", "24");
    expect("mixed kinds", &tone("choices = [\"SINE\"", "min = 0.0\nchoices = [\"SINE\""), E, "params[0]", "one of: number");
    expect("no max", &tone("max = 20000.0\n", ""), E, "params[1]", "needs min and max");
    expect("min >= max", &tone("max = 20000.0", "max = 20.0"), E, "params[1].max", "below max");
    expect("default range", &tone("default = 440.0", "default = 30000.0"), E, "params[1].default", "outside");
    expect("default type", &tone("default = 440.0", "default = \"loud\""), E, "params[1].default", "must be a number");
    expect("log min", &tone("min = 20.0", "min = 0.0"), E, "params[1].curve", "log curve");
    expect("min_off", &tone("curve = \"log\"", "curve = \"log\"\nmin_off = true"), E, "params[1].min_off", "only for db");
    expect("unit", &tone("unit = \"Hz\"", "unit = \"Hertz\""), E, "params[1].unit", "up to 4");
    expect("digits", &tone("digits = 0", "digits = 4"), E, "params[1].digits", "0..3");
    expect("step", &tone("digits = 0", "digits = 0\nstep = 0.0"), E, "params[1].step", "above 0");
    expect("choices count", &tone("choices = [\"SINE\", \"SQUARE\", \"SAW\", \"TRI\", \"WHITE\", \"PINK\"]", "choices = [\"SINE\"]"), E, "params[0].choices", "2..16");
    expect("choice length", &tone("\"SQUARE\"", "\"SQUAREWAVE\""), E, "params[0].choices[1]", "1..8");
    expect("enum default", &tone("default = 0\n\n[[params]]\nid = \"freq\"", "default = 6\n\n[[params]]\nid = \"freq\""), E, "params[0].default", "0..5");
    expect("toggle default", &tone("toggle = true\ndefault = 0", "toggle = true\ndefault = 2"), E, "params[3].default", "0..1");
    expect("smooth", &tone("digits = 0", "digits = 0\nsmooth_ms = 600"), E, "params[1].smooth_ms", "0..500");
    expect("setting kind", &plus("[[params]]\nid = \"file\"\nsetting = true"), E, "params[4].kind", "needs kind");
    expect("kind without setting", &plus("[[params]]\nid = \"file\"\nkind = \"file\"\nmin = 0.0\nmax = 1.0"), E, "params[4].kind", "only for settings");
    expect("setting default", &plus("[[params]]\nid = \"file\"\nsetting = true\nkind = \"text\"\ndefault = 3"), E, "params[4].default", "is text");
}

#[test]
fn jack_rules() {
    let many: String = (0..46).map(|i| format!("[[jacks]]\nid = {}\ndir = \"out\"\nsignal = \"data\"\nx = {}\ny = {}\n", 100 + i, 10 + (i % 8) * 16, 10 + (i / 8) * 16)).collect();
    expect("too many", &plus(&many), E, "jacks", "at most 48");
    expect("data port", &tone("id = 1\nlabel = \"L OUT\"", "id = 200\nlabel = \"L OUT\""), E, "jacks[0].id", "automatic DATA port");
    expect("id range", &tone("id = 1\nlabel = \"L OUT\"", "id = 0\nlabel = \"L OUT\""), E, "jacks[0].id", "1..199");
    expect("dup", &tone("id = 2\nlabel = \"R OUT\"", "id = 1\nlabel = \"R OUT\""), E, "jacks[1].id", "declared twice");
    expect("label", &tone("label = \"L OUT\"", "label = \"LEFT OUTPUT\""), E, "jacks[0].label", "up to 8");
    expect("inside", &tone("x = 40\ny = 216", "x = 3\ny = 216"), E, "jacks[0].x", "inside the 144x256 panel");
    expect("spacing", &tone("x = 104\ny = 216", "x = 50\ny = 216"), E, "jacks[0]", "closer than 14");
    expect("data input", &plus("[[jacks]]\nid = 30\ndir = \"in\"\nsignal = \"data\"\nx = 72\ny = 140"), E, "jacks[5].dir", "only be outputs");
    expect("control in needs on", &tone("on = { hold = \"on\" }\n", ""), E, "jacks[2].on", "needs on");
    expect("on on audio", &tone("signal = \"audio\"\nx = 40\ny = 216", "signal = \"audio\"\nx = 40\ny = 216\non = { param = \"freq\" }"), E, "jacks[0].on", "only control inputs");
    expect("two forms", &tone("on = { hold = \"on\" }", "on = { hold = \"on\", param = \"freq\" }"), E, "jacks[2].on", "exactly one");
    expect("on param", &tone("on = { param = \"freq\" }", "on = { param = \"pitch\" }"), E, "jacks[3].on.param", "no param \"pitch\"");
    expect("hold toggle", &tone("on = { hold = \"on\" }", "on = { hold = \"freq\" }"), E, "jacks[2].on.hold", "needs a toggle");
    expect("action verb", &tone("on = { hold = \"on\" }", "on = { action = \"osc.play\" }"), E, "jacks[2].on.action", "tone blocks have no action \"play\"");
    expect("action block", &tone("on = { hold = \"on\" }", "on = { action = \"player.play\" }"), E, "jacks[2].on.action", "no DSP block \"player\"");
    let out = "[[jacks]]\nid = 30\ndir = \"out\"\nsignal = \"control\"\nx = 72\ny = 140";
    expect("control out needs from", &plus(out), E, "jacks[5].from", "needs from");
    expect("from", &plus(&format!("{out}\nfrom = \"osc.level\"")), E, "jacks[5].from", "no gate, pulse or value");
    expect("from param", &plus(&format!("{out}\nfrom = \"param:nope\"")), E, "jacks[5].from", "no param \"nope\"");
    expect("from on input", &tone("on = { hold = \"on\" }", "on = { hold = \"on\" }\nfrom = \"param:on\""), E, "jacks[2].from", "only control outputs");
    expect("route and dsp", &plus("[[jacks]]\nid = 30\ndir = \"in\"\nx = 72\ny = 140\n[routes]\npass = [[30, 1]]"), E, "jacks[0].id", "both a passthrough route and a DSP port");
    expect("unused", &plus("[[jacks]]\nid = 30\ndir = \"in\"\nx = 72\ny = 140"), W, "jacks[5].id", "isn't connected inside");
}

#[test]
fn control_rules() {
    let many: String = (0..64).map(|i| format!("[[controls]]\nid = \"l{i}\"\nkind = \"label\"\ntext = \"A\"\nx = 10\ny = 10\n")).collect();
    expect("too many", &plus(&many), E, "controls", "at most 64");
    expect("dup", &tone("id = \"level-knob\"", "id = \"freq-knob\""), E, "controls[2].id", "declared twice");
    expect("bad id", &tone("id = \"wave-btn\"", "id = \"Wave Btn\""), E, "controls[0].id", "control ids");
    expect("label", &tone("label = \"FREQ\"\nx = 44", "label = \"FREQUENCY\"\nx = 44"), E, "controls[1].label", "up to 8");
    expect("knob size", &tone("y = 100\nsize = 36\n\n[[controls]]\nid = \"level-knob\"", "y = 100\nsize = 10\n\n[[controls]]\nid = \"level-knob\""), E, "controls[1].size", "20..80");
    expect("knob param", &tone("param = \"freq\"\nlabel = \"FREQ\"", "label = \"FREQ\""), E, "controls[1].param", "needs param");
    expect("knob kind", &tone("param = \"freq\"\nlabel = \"FREQ\"", "param = \"on\"\nlabel = \"FREQ\""), E, "controls[1].param", "isn't one");
    let fader = "[[controls]]\nid = \"f\"\nkind = \"fader\"\nparam = \"level\"\nx = 8\ny = 60";
    expect("fader wh", &plus(fader), E, "controls[4]", "needs w and h");
    expect("button bindings", &tone("param = \"on\"\nlabel = \"ON\"", "param = \"on\"\nhold = \"on\"\nlabel = \"ON\""), E, "controls[3]", "exactly one of");
    expect("button toggle", &tone("param = \"on\"\nlabel = \"ON\"", "param = \"freq\"\nlabel = \"ON\""), E, "controls[3].param", "a toggle param");
    expect("selector", &tone("param = \"wave\"", "param = \"freq\""), E, "controls[0].param", "a choice param");
    let lcd = "[[controls]]\nid = \"lcd2\"\nkind = \"lcd\"\nx = 8\ny = 60\nw = 40";
    expect("lcd height", &plus(&format!("{lcd}\nh = 30\ntext = \"{{freq}}\"")), E, "controls[4].h", "12..24");
    expect("lcd text", &plus(&format!("{lcd}\nh = 16")), E, "controls[4].text", "needs text");
    expect("lcd field", &plus(&format!("{lcd}\nh = 16\ntext = \"{{x.y}}\"")), E, "controls[4].text", "unknown field");
    let led = "[[controls]]\nid = \"led\"\nkind = \"led\"\nx = 130\ny = 70";
    expect("led source", &plus(&format!("{led}\nsource = \"freq\"")), E, "controls[4].source", "isn't a block gate or a toggle");
    expect("led ok", &plus(&format!("{led}\nsource = \"on\"\n{led}\nsource = \"nothing\"")), E, "controls[5].source", "isn't a block gate");
    let label = "[[controls]]\nid = \"lab\"\nkind = \"label\"\nx = 10\ny = 70";
    expect("label text", &plus(label), E, "controls[4].text", "needs text");
    expect("label size", &plus(&format!("{label}\ntext = \"HI\"\nsize = 7")), E, "controls[4].size", "6 or 8");
    let meter = "[[controls]]\nid = \"m\"\nkind = \"meter\"\nx = 128\ny = 60\nw = 8\nh = 40";
    expect("meter segments", &plus(&format!("{meter}\nsegments = 2\nsource = \"osc.level\"")), E, "controls[4].segments", "4..32");
    expect("meter source", &plus(&format!("{meter}\nsegments = 8\nsource = \"osc.level\"")), E, "controls[4].source", "0..1 block value");
    let file = "[[controls]]\nid = \"f\"\nkind = \"file\"\nx = 8\ny = 60\nw = 30\nh = 12";
    expect("file param", &plus(&format!("{file}\nparam = \"freq\"")), E, "controls[4].param", "file or folder setting");
    let scrub = "[[controls]]\nid = \"s\"\nkind = \"scrub\"\nx = 8\ny = 60\nw = 30\nh = 8";
    expect("scrub source", &plus(&format!("{scrub}\nsource = \"osc.out\"\naction = \"osc.seek\"")), E, "controls[4].source", "0..1 value");
    let player_scrub = with(PLAYER, "action = \"player.seek\"", "action = \"player.stop\"");
    expect("scrub action", &player_scrub, E, "controls[5].action", "a seek");
    expect("outside", &tone("x = 24\ny = 40", "x = 100\ny = 40"), E, "controls[0].x", "sticks out");
    expect("overlap", &tone("x = 100\ny = 100", "x = 60\ny = 100"), W, "controls[2].x", "overlaps \"freq-knob\"");
    expect("overlaps jack", &tone("x = 52\ny = 138", "x = 52\ny = 170"), W, "controls[3].x", "overlaps jack");
    expect("art part", &tone("size = 36\n\n[[controls]]\nid = \"on-btn\"", "size = 36\nart = { cap = \"my-cap\" }\n\n[[controls]]\nid = \"on-btn\""), E, "controls[2].art.cap", "no art part \"cap\"");
    expect("art name", &tone("size = 36\n\n[[controls]]\nid = \"on-btn\"", "size = 36\nart = { body = \"My Body\" }\n\n[[controls]]\nid = \"on-btn\""), E, "controls[2].art.body", "isn't an asset name");
}

#[test]
fn route_rules() {
    let pass = "[[jacks]]\nid = 30\ndir = \"in\"\nx = 72\ny = 140";
    expect("route from output", &plus(&format!("{pass}\n[routes]\npass = [[2, 1]]")), E, "routes.pass[0]", "jack 2 isn't an audio input");
    expect("route to missing", &plus(&format!("{pass}\n[routes]\npass = [[30, 99]]")), E, "routes.pass[0]", "no jack 99");
    expect("route to input", &plus(&format!("{pass}\n[routes]\npass = [[30, 9]]")), E, "routes.pass[0]", "jack 9 isn't an audio output");
}

#[test]
fn dsp_rules() {
    expect("type", &tone("type = \"tone\"", "type = \"synth\""), E, "dsp.blocks[0].type", "unknown block type \"synth\"");
    expect("block id", &tone("id = \"osc\"", "id = \"Osc\""), E, "dsp.blocks[0].id", "block ids");
    let gain = "[[dsp.blocks]]\nid = \"osc\"\ntype = \"gain\"";
    expect("dup block", &plus(gain), E, "dsp.blocks[1].id", "declared twice");
    let mix = "[[dsp.blocks]]\nid = \"mx\"\ntype = \"mix\"";
    expect("set key", &plus(&format!("{mix}\nset = {{ outputs = 2 }}")), E, "dsp.blocks[1].set.outputs", "no setting");
    expect("set range", &plus(&format!("{mix}\nset = {{ inputs = 40 }}")), E, "dsp.blocks[1].set.inputs", "2..16");
    let player = "[[dsp.blocks]]\nid = \"pl\"\ntype = \"player\"";
    expect("set setting", &plus(&format!("{player}\nset = {{ file = \"freq\" }}")), E, "dsp.blocks[1].set.file", "file setting param");
    expect("bind key", &tone("bind = { wave = \"wave\"", "bind = { shape = \"wave\""), E, "dsp.blocks[0].bind.shape", "no param \"shape\"");
    expect("bind target", &tone("freq = \"freq\", level", "freq = \"pitch\", level"), E, "dsp.blocks[0].bind.freq", "no param \"pitch\"");
    expect("bind kind", &tone("freq = \"freq\", level", "freq = \"on\", level"), E, "dsp.blocks[0].bind.freq", "needs a number param");
    expect("bind choices", &tone(", \"PINK\"]", "]"), E, "dsp.blocks[0].bind.wave", "needs 6 choices");
    expect("value range", &plus(&format!("{mix}\nvalue = {{ master = 40.0 }}")), E, "dsp.blocks[1].value.master", "outside");
    expect("value and bind", &tone("on = \"on\" }", "on = \"on\" }\nvalue = { freq = 100.0 }"), E, "dsp.blocks[0].value.freq", "both bound and fixed");
    expect("wire syntax", &tone("from = \"osc.out\"", "from = \"osc\""), E, "dsp.wires[0].from", "isn't jack.N or block.port");
    expect("wire from output jack", &tone("from = \"osc.out\"", "from = \"jack.1\""), E, "dsp.wires[0].from", "isn't an audio input");
    expect("wire port", &tone("from = \"osc.out\"", "from = \"osc.sig\""), E, "dsp.wires[0].from", "has no output \"sig\"");
    expect("wire block", &tone("from = \"osc.out\"", "from = \"lfo.out\""), E, "dsp.wires[0].from", "no DSP block \"lfo\"");
    expect("wire to", &tone("to = [\"jack.1\", \"jack.2\"]", "to = [\"jack.1\", \"jack.9\"]"), E, "dsp.wires[0].to[1]", "isn't an audio output");
    let looped = "[[dsp.blocks]]\nid = \"a\"\ntype = \"gain\"\n[[dsp.blocks]]\nid = \"b\"\ntype = \"gain\"\n[[dsp.wires]]\nfrom = \"a.out\"\nto = \"b.in\"\n[[dsp.wires]]\nfrom = \"b.out\"\nto = \"a.in\"";
    expect("cycle", &plus(looped), E, "dsp.wires", "routing loop: a -> b -> a");
    let many: String = (0..64).map(|i| format!("[[dsp.blocks]]\nid = \"g{i}\"\ntype = \"gain\"\n")).collect();
    expect("too many blocks", &plus(&many), E, "dsp.blocks", "at most 64");
}

#[test]
fn parse_errors() {
    let e = Manifest::parse(&tone("modkit = 1", "modkit = 2")).unwrap_err();
    assert!(e.message.contains("needs a newer Apricott"), "{e}");
    let e = Manifest::parse(&tone("modkit = 1", "")).unwrap_err();
    assert!(e.message.contains("modkit = 1 is missing"), "{e}");
    let e = Manifest::parse(&tone("lcd = true", "lcd = true\ncolour = \"red\"")).unwrap_err();
    assert_eq!(e.line, Some(16), "{e}");
    assert!(e.message.contains("unknown field `colour`"), "{e}");
    let e = Manifest::parse(&tone("x = 40\ny = 216", "x = \"forty\"\ny = 216")).unwrap_err();
    assert!(e.line.is_some() && e.message.contains("invalid type"), "{e}");
    let e = Manifest::parse("modkit = 1\n[mod\n").unwrap_err();
    assert_eq!(e.line, Some(2));
    assert!(e.to_string().starts_with("line 2: "), "{e}");
}

#[test]
fn round_trip() {
    for text in [TONE, PLAYER, RECORDER] {
        let m = Manifest::parse(text).unwrap();
        let again = Manifest::parse(&m.to_toml()).unwrap();
        assert_eq!(m, again);
        assert_eq!(again.to_toml(), m.to_toml());
    }
}

#[test]
fn numbers_must_be_real() {
    expect("jack nan", &tone("x = 40", "x = nan"), E, "jacks[0].x", "inside");
    expect("jack inf", &tone("x = 40", "x = inf"), E, "jacks[0].x", "inside");
    expect("knob nan", &tone("size = 36", "size = nan"), E, "controls[1].x", "isn't a number");
    expect("lcd w nan", &plus("[[controls]]\nid = \"l\"\nkind = \"lcd\"\nx = 10\ny = 60\nw = nan\nh = 16\ntext = \"{title}\""), E, "controls[4].x", "isn't a number");
    expect("long label", &plus("[[controls]]\nid = \"l\"\nkind = \"label\"\nx = 72\ny = 70\ntext = \"THIS LABEL TEXT IS MUCH TOO LONG TO FIT\""), E, "controls[4].text", "up to 32");
    expect("label off", &plus("[[controls]]\nid = \"l\"\nkind = \"label\"\nx = 140\ny = 70\ntext = \"WIDE LABEL\"\nalign = \"left\""), W, "controls[4].text", "run off");
}

#[test]
fn svg_limits() {
    use apricott_mod::art::{check_box, check_svg, AssetBox};
    let check = |svg: &str| {
        let mut p = Vec::new();
        let b = check_svg(svg, "art/x.svg", &mut p);
        (b, p.into_iter().map(|p| p.message).collect::<Vec<_>>().join("; "))
    };
    // <use> fan-out: each level shows the one below twice
    let mut svg = String::from("<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:xlink=\"http://www.w3.org/1999/xlink\" width=\"10\" height=\"10\"><defs><rect id=\"l0\" width=\"1\" height=\"1\"/>");
    for i in 1..=16 {
        svg += &format!("<g id=\"l{i}\"><use xlink:href=\"#l{0}\"/><use xlink:href=\"#l{0}\"/></g>", i - 1);
    }
    svg += "</defs><use xlink:href=\"#l16\"/></svg>";
    let (b, msg) = check(&svg);
    assert!(b.is_none() && msg.contains("expand to over"), "{msg}");
    let looped = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"10\" height=\"10\"><g id=\"a\"><use href=\"#a\"/></g></svg>";
    assert!(check(looped).1.contains("loop"));
    let many = format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"10\" height=\"10\">{}</svg>", "<rect/>".repeat(6000));
    assert!(check(&many).1.contains("elements, at most"));
    let deep = format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"10\" height=\"10\">{}{}</svg>", "<g>".repeat(80), "</g>".repeat(80));
    assert!(check(&deep).1.contains("nests deeper"));
    let ok = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"10\" height=\"10\"><rect id=\"r\"/><use href=\"#r\"/></svg>";
    assert!(check(ok).0.is_some());
    // an icon drawn bigger than its viewBox fills its own box
    let icon = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"64\" height=\"64\" viewBox=\"0 0 24 24\"><rect width=\"24\" height=\"24\"/></svg>";
    assert_eq!(check(icon).0, Some(AssetBox { w: 64.0, h: 64.0, ox: 0.0, oy: 0.0, vw: 64.0, vh: 64.0 }));
    let no_size = "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 12\"><rect width=\"24\" height=\"12\"/></svg>";
    assert_eq!(check(no_size).0, Some(AssetBox { w: 24.0, h: 12.0, ox: 0.0, oy: 0.0, vw: 24.0, vh: 12.0 }));
    // asset boxes
    let b = |w: f32, ox: f32| AssetBox { w, h: 10.0, ox, oy: 0.0, vw: 0.0, vh: 0.0 };
    assert!(check_box(&b(10.0, 0.0)).is_none());
    assert!(check_box(&b(f32::NAN, 0.0)).is_some());
    assert!(check_box(&b(10.0, f32::INFINITY)).is_some());
    assert!(check_box(&b(10_000.0, 0.0)).is_some());
    assert!(check_box(&b(-1.0, 0.0)).is_some());
}
