//! Loading mod folders: discovery, folder and art rules, module types and layout.

mod common;

use std::path::{Path, PathBuf};

use apricott_common::jack::{JackKind, SignalKind};
use apricott_common::module::AudioKind;
use apricott_mod::load::check_dir;
use apricott_mod::{load_dir, load_installed, Context, Severity};
use common::{copy_dir, mod_dir, repo, scratch};

fn fixture(name: &str) -> PathBuf {
    repo().join("modkit-tests/fixtures/good").join(name)
}

// the with-art fixture copied into `dir/test.with-art`, changed by `f`
fn art_variant(dir: &str, f: impl FnOnce(&Path)) -> PathBuf {
    let root = scratch(dir);
    let m = root.join("test.with-art");
    copy_dir(&fixture("test.with-art"), &m);
    f(&m);
    m
}

fn edit(path: &Path, from: &str, to: &str) {
    let s = std::fs::read_to_string(path).unwrap();
    assert!(s.contains(from), "{from}");
    std::fs::write(path, s.replacen(from, to, 1)).unwrap();
}

#[track_caller]
fn has(problems: &[apricott_mod::Problem], severity: Severity, path: &str, msg: &str) {
    assert!(
        problems.iter().any(|p| p.severity == severity && p.path.starts_with(path) && p.message.contains(msg)),
        "expected {severity:?} at {path} containing \"{msg}\", got:\n{problems:#?}"
    );
}

#[test]
fn discovers_installed_mods() {
    let dir = scratch("installed");
    for m in ["apricott.tone-generator", "apricott.file-player", "apricott.recorder"] {
        copy_dir(&mod_dir(m), &dir.join(m));
    }
    copy_dir(&fixture("test.passthrough"), &dir.join("test.passthrough"));
    copy_dir(&fixture("test.with-art"), &dir.join("test.with-art"));
    // wrong folder name, dot folders and stray files
    copy_dir(&fixture("test.passthrough"), &dir.join("test.renamed"));
    copy_dir(&fixture("test.passthrough"), &dir.join(".old/test.passthrough-0.9.0-1"));
    std::fs::create_dir_all(dir.join(".tmp-1")).unwrap();
    std::fs::write(dir.join("notes.txt"), "x").unwrap();

    let found = load_installed(&dir);
    let ids: Vec<&str> = found.mods.iter().map(|m| m.id()).collect();
    assert_eq!(ids, ["apricott.file-player", "apricott.recorder", "apricott.tone-generator", "test.passthrough", "test.with-art"]);
    assert_eq!(found.broken.len(), 1);
    let notice = found.broken[0].notice();
    assert!(notice.starts_with("Mod test.renamed could not load: mod.id: \"test.passthrough\" doesn't match its folder"), "{notice}");
    assert!(load_installed(&dir.join("missing")).mods.is_empty());
}

#[test]
fn broken_manifest_notice_has_the_line() {
    let root = scratch("broken");
    let m = root.join("test.passthrough");
    copy_dir(&fixture("test.passthrough"), &m);
    edit(&m.join("mod.toml"), "x = 40\ny = 64", "x = 40\ny = sixty");
    let b = load_dir(&m, &Context::loader()).err().unwrap();
    assert!(b.notice().starts_with("Mod test.passthrough could not load: mod.toml line 16: "), "{}", b.notice());
}

#[test]
fn module_type_from_manifest() {
    let tone = load_dir(&mod_dir("apricott.tone-generator"), &Context::loader()).ok().unwrap();
    let t = &tone.module_type;
    assert_eq!(t.name, "mod:apricott.tone-generator");
    assert_eq!(t.title(), "Tone Generator");
    assert_eq!(t.audio_kind, AudioKind::Mod);
    assert_eq!(t.category, "Generators");
    assert_eq!(t.size, [144, 256]);
    let l_out = t.jack_defs.iter().find(|j| j.jack_id == 1).unwrap();
    assert_eq!(l_out.kind, JackKind::Output);
    assert_eq!(apricott_common::module::jack_offset(l_out.offset), [40.0, 216.0]);
    let on = t.jack_defs.iter().find(|j| j.jack_id == 9).unwrap();
    assert_eq!((on.kind, on.signal), (JackKind::Input, SignalKind::Control));
    let data = t.jack_defs.iter().find(|j| j.jack_id == apricott_common::control::DATA_JACK).unwrap();
    assert_eq!((data.signal, apricott_common::module::jack_offset(data.offset)), (SignalKind::Data, [144.0, 28.0]));

    let player = load_dir(&mod_dir("apricott.file-player"), &Context::loader()).ok().unwrap();
    let data = player.module_type.jack_defs.iter().find(|j| j.jack_id == 200).unwrap();
    assert_eq!(apricott_common::module::jack_offset(data.offset), [288.0, 28.0]);
    assert!(player.has_dsp());
    let through = load_dir(&fixture("test.passthrough"), &Context::loader()).ok().unwrap();
    assert_eq!(through.routes(), [(1, 3), (2, 4)]);
    assert!(!through.has_dsp());
}

#[test]
fn layout_resolves_art() {
    let tone = load_dir(&mod_dir("apricott.tone-generator"), &Context::loader()).ok().unwrap();
    assert_eq!(tone.layout.faceplate, "panel/faceplate-no-lcd");
    assert_eq!(tone.layout.lcd.as_deref(), Some("{wave} {freq}"));
    let knob = tone.layout.controls.iter().find(|c| c.id == "freq-knob").unwrap();
    assert_eq!(knob.rect, [26.0, 82.0, 36.0, 36.0]);
    assert_eq!(knob.art["body"], "knob/body");

    let own = load_dir(&fixture("test.with-art"), &Context::loader()).ok().unwrap();
    assert!(own.problems.is_empty(), "{:#?}", own.problems);
    assert_eq!(own.layout.faceplate, "mod:test.with-art/panel");
    assert_eq!(own.layout.nine_slice, Some([16.0, 10.0, 16.0, 10.0]));
    assert_eq!(own.layout.lcd.as_deref(), Some("{title}"));
    let knob = &own.layout.controls[0];
    assert_eq!(knob.art["body"], "mod:test.with-art/knob-body");
    assert_eq!(knob.art["pointer"], "knob/pointer");
    assert_eq!(own.art.get("panel").map(|b| (b.w, b.h)), Some((144.0, 256.0)));
}

#[test]
fn art_rules() {
    let check = |m: &Path| check_dir(m, &Context::default(), Severity::Warning).problems;

    let m = art_variant("href", |m| edit(&m.join("art/knob-body.svg"), "<g ", "<use href=\"other.svg\"/><g "));
    has(&check(&m), Severity::Error, "art/knob-body.svg", "can't load other files or URLs");
    let m = art_variant("xlink", |m| edit(&m.join("art/knob-body.svg"), "<g ", "<use xlink:href=\"https://example.com/a.svg\"/><g "));
    has(&check(&m), Severity::Error, "art/knob-body.svg", "can't load other files");
    let m = art_variant("image", |m| edit(&m.join("art/knob-body.svg"), "<g ", "<image href=\"data:image/png;base64,AA\"/><g "));
    has(&check(&m), Severity::Error, "art/knob-body.svg", "embeds an image");
    let m = art_variant("filter", |m| edit(&m.join("art/knob-body.svg"), "<g ", "<filter id=\"f\"><feGaussianBlur stdDeviation=\"2\"/></filter><g "));
    has(&check(&m), Severity::Warning, "art/knob-body.svg", "no shadows or blur");
    let m = art_variant("text", |m| edit(&m.join("art/knob-body.svg"), "<g ", "<text>HI</text><g "));
    has(&check(&m), Severity::Warning, "art/knob-body.svg", "use real text");
    let m = art_variant("xml", |m| std::fs::write(m.join("art/knob-body.svg"), "<svg><g></svg>").unwrap());
    has(&check(&m), Severity::Error, "art/knob-body.svg", "isn't valid SVG");
    let m = art_variant("name", |m| std::fs::rename(m.join("art/knob-body.svg"), m.join("art/Knob Body.svg")).unwrap());
    has(&check(&m), Severity::Error, "art/Knob Body.svg", "asset names");
    let m = art_variant("json", |m| std::fs::write(m.join("art/manifest.json"), "{").unwrap());
    has(&check(&m), Severity::Error, "art/manifest.json", "can't read it");
    let m = art_variant("big", |m| {
        let s = std::fs::read_to_string(m.join("art/knob-body.svg")).unwrap();
        std::fs::write(m.join("art/knob-body.svg"), s.replacen("<g ", &format!("<!--{}--><g ", "x".repeat(600 * 1024)), 1)).unwrap();
    });
    has(&check(&m), Severity::Error, "art/knob-body.svg", "at most 512 KB");
    let m = art_variant("count", |m| {
        for i in 0..64 {
            std::fs::copy(m.join("art/knob-body.svg"), m.join(format!("art/k{i}.svg"))).unwrap();
        }
    });
    has(&check(&m), Severity::Error, "art", "at most 64");
    let m = art_variant("total", |m| {
        let s = std::fs::read_to_string(m.join("art/knob-body.svg")).unwrap();
        let padded = s.replacen("<g ", &format!("<!--{}--><g ", "x".repeat(400 * 1024)), 1);
        for i in 0..11 {
            std::fs::write(m.join(format!("art/k{i}.svg")), &padded).unwrap();
        }
    });
    has(&check(&m), Severity::Error, "art", "at most 4096 KB");
}

#[test]
fn panel_art_rules() {
    let check = |m: &Path| check_dir(m, &Context::default(), Severity::Warning).problems;
    let m = art_variant("size", |m| edit(&m.join("mod.toml"), "nine_slice = [16, 10, 16, 10]\n", ""));
    has(&check(&m), Severity::Error, "panel.art", "art is 144x256 but the panel is 288x256");
    let m = art_variant("slice", |m| edit(&m.join("mod.toml"), "nine_slice = [16, 10, 16, 10]", "nine_slice = [72, 10, 72, 10]"));
    has(&check(&m), Severity::Error, "panel.nine_slice", "no centre");
    let m = art_variant("missing", |m| edit(&m.join("mod.toml"), "body = \"knob-body\"", "body = \"knob-cap\""));
    has(&check(&m), Severity::Warning, "controls[0].art.body", "built-in art is used");
    let m = art_variant("missing-panel", |m| edit(&m.join("mod.toml"), "art = \"panel\"\nnine_slice = [16, 10, 16, 10]", "art = \"face\""));
    has(&check(&m), Severity::Warning, "panel.art", "built-in faceplate");
    let lm = load_dir(&m, &Context::loader()).ok().unwrap();
    assert_eq!(lm.layout.faceplate, "panel/faceplate-no-lcd");
}

#[test]
fn file_rules() {
    let m = art_variant("png", |m| std::fs::write(m.join("art/knob.png"), [0u8; 8]).unwrap());
    let p = check_dir(&m, &Context::default(), Severity::Warning).problems;
    has(&p, Severity::Warning, "art/knob.png", "PNG art isn't supported");
    // loaders ignore it, installs refuse it
    assert!(load_dir(&m, &Context::loader()).is_ok());
    has(&check_dir(&m, &Context::default(), Severity::Error).problems, Severity::Error, "art/knob.png", "PNG");

    let m = art_variant("unknown", |m| std::fs::write(m.join("plugin.so"), "x").unwrap());
    has(&check_dir(&m, &Context::default(), Severity::Error).problems, Severity::Error, "plugin.so", "isn't part of a mod");

    let m = art_variant("link", |m| std::os::unix::fs::symlink("/etc/hostname", m.join("README.txt")).unwrap());
    has(&check_dir(&m, &Context::default(), Severity::Warning).problems, Severity::Error, "README.txt", "links aren't allowed");

    let m = art_variant("toml-size", |m| {
        let s = std::fs::read_to_string(m.join("mod.toml")).unwrap();
        std::fs::write(m.join("mod.toml"), format!("{s}\n# {}\n", "x".repeat(300 * 1024))).unwrap();
    });
    let c = check_dir(&m, &Context::default(), Severity::Warning);
    assert!(c.manifest.is_none());
    has(&c.problems, Severity::Error, "mod.toml", "at most 256 KB");

    let m = art_variant("samples", |m| {
        std::fs::create_dir_all(m.join("samples")).unwrap();
        // sparse files: only the size counts
        for name in ["a.wav", "b.flac"] {
            std::fs::File::create(m.join("samples").join(name)).unwrap().set_len(17 << 20).unwrap();
        }
    });
    has(&check_dir(&m, &Context::default(), Severity::Warning).problems, Severity::Error, "samples", "at most 32 MB");

    let m = art_variant("no-toml", |m| std::fs::remove_file(m.join("mod.toml")).unwrap());
    has(&check_dir(&m, &Context::default(), Severity::Warning).problems, Severity::Error, "mod.toml", "can't read it");
}
