//! .apmod packing, safe unpacking and installing with backups.

mod common;

use std::io::Write;
use std::path::Path;

use apricott_mod::package::{self, PackageError};
use apricott_mod::Context;
use common::{copy_dir, repo, scratch};

fn first_party() -> Context {
    Context { first_party: true, ..Context::default() }
}

fn set_version(dir: &Path, v: &str) {
    let p = dir.join("mod.toml");
    let s = std::fs::read_to_string(&p).unwrap();
    let start = s.find("version = \"").unwrap();
    let end = start + s[start..].find('\n').unwrap();
    std::fs::write(&p, format!("{}version = \"{v}\"{}", &s[..start], &s[end..])).unwrap();
}

// a zip with the given (name, data) entries, stored or deflated
fn zip_of(path: &Path, entries: &[(&str, Vec<u8>)], deflate: bool) {
    let mut z = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    let method = if deflate { zip::CompressionMethod::Deflated } else { zip::CompressionMethod::Stored };
    let opts = zip::write::SimpleFileOptions::default().compression_method(method).large_file(true);
    for (name, data) in entries {
        z.start_file(*name, opts).unwrap();
        z.write_all(data).unwrap();
    }
    z.finish().unwrap();
}

fn manifest() -> Vec<u8> {
    std::fs::read(repo().join("modkit-tests/fixtures/good/test.passthrough/mod.toml")).unwrap()
}

// bytes that don't compress
fn noise(n: usize) -> Vec<u8> {
    let mut x = 0x9e3779b9u32;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        })
        .collect()
}

#[track_caller]
fn refused(apmod: &Path, msg: &str) {
    let dest = apmod.with_extension("out");
    match package::unpack(apmod, &dest) {
        Err(PackageError::Bad(e)) => assert!(e.contains(msg), "{e}"),
        other => panic!("expected refusal \"{msg}\", got {other:?}"),
    }
    assert!(!dest.join("mod.toml").exists(), "nothing is written when refused");
}

#[test]
fn pack_and_unpack_round_trip() {
    let dir = scratch("round");
    let src = dir.join("test.with-art");
    copy_dir(&repo().join("modkit-tests/fixtures/good/test.with-art"), &src);
    std::fs::write(src.join("notes.md"), "not part of a mod").unwrap();
    // packing refuses unknown files
    let out = dir.join("x.apmod");
    assert!(matches!(package::pack(&src, &out, &Context::default()), Err(PackageError::Invalid(_))));
    std::fs::remove_file(src.join("notes.md")).unwrap();
    std::fs::write(src.join("README.txt"), "hello").unwrap();

    let m = package::pack(&src, &out, &Context::default()).unwrap();
    assert_eq!(package::file_name(&m), "test.with-art-1.0.0.apmod");
    let back = dir.join("back");
    package::unpack(&out, &back).unwrap();
    for f in ["mod.toml", "README.txt", "art/panel.svg", "art/knob-body.svg", "art/manifest.json"] {
        assert_eq!(std::fs::read(src.join(f)).unwrap(), std::fs::read(back.join(f)).unwrap(), "{f}");
    }
    assert!(!out.with_extension("apmod.tmp").exists());
}

#[test]
fn pack_refuses_errors() {
    let dir = scratch("errors");
    let src = dir.join("apricott.tone-generator");
    copy_dir(&repo().join("mods/apricott.tone-generator"), &src);
    // reserved id without first party
    let r = package::pack(&src, &dir.join("t.apmod"), &Context::default());
    let Err(PackageError::Invalid(p)) = r else { panic!("expected Invalid") };
    assert!(p.iter().any(|p| p.path == "mod.id"));
    assert!(package::pack(&src, &dir.join("t.apmod"), &first_party()).is_ok());
}

#[test]
fn unsafe_packages_are_refused() {
    let dir = scratch("unsafe");
    let toml = manifest();

    let p = dir.join("slip.apmod");
    zip_of(&p, &[("mod.toml", toml.clone()), ("../evil.txt", b"x".to_vec())], true);
    refused(&p, "points outside");
    let p = dir.join("abs.apmod");
    zip_of(&p, &[("mod.toml", toml.clone()), ("/etc/evil", b"x".to_vec())], true);
    refused(&p, "points outside");
    let p = dir.join("nested.apmod");
    zip_of(&p, &[("mod.toml", toml.clone()), ("art/../../evil.svg", b"x".to_vec())], true);
    refused(&p, "points outside");

    let p = dir.join("link.apmod");
    let mut z = zip::ZipWriter::new(std::fs::File::create(&p).unwrap());
    let opts = zip::write::SimpleFileOptions::default();
    z.start_file("mod.toml", opts).unwrap();
    z.write_all(&toml).unwrap();
    z.add_symlink("README.txt", "/etc/passwd", opts).unwrap();
    z.finish().unwrap();
    refused(&p, "is a link");

    let p = dir.join("unknown.apmod");
    zip_of(&p, &[("mod.toml", toml.clone()), ("lib.so", b"x".to_vec())], true);
    refused(&p, "\"lib.so\" isn't part of a mod");

    let p = dir.join("ratio.apmod");
    zip_of(&p, &[("mod.toml", toml.clone()), ("samples/silence.wav", vec![0u8; 4 << 20])], true);
    refused(&p, "over 100 times its size");

    let p = dir.join("big-file.apmod");
    zip_of(&p, &[("mod.toml", toml.clone()), ("samples/a.wav", noise((32 << 20) + 1))], false);
    refused(&p, "at most 32768 KB");

    let p = dir.join("big-total.apmod");
    let chunk = noise(30 << 20);
    zip_of(&p, &[("mod.toml", toml.clone()), ("samples/a.wav", chunk.clone()), ("samples/b.wav", chunk.clone()), ("samples/c.wav", chunk)], false);
    refused(&p, "over 64 MB");

    let p = dir.join("count.apmod");
    let many: Vec<(String, Vec<u8>)> = (0..256).map(|i| (format!("README{i}"), b"x".to_vec())).collect();
    let mut entries: Vec<(&str, Vec<u8>)> = many.iter().map(|(n, d)| (n.as_str(), d.clone())).collect();
    entries.push(("mod.toml", toml.clone()));
    zip_of(&p, &entries, false);
    refused(&p, "at most 256");

    let p = dir.join("no-toml.apmod");
    zip_of(&p, &[("README.txt", b"x".to_vec())], false);
    refused(&p, "no mod.toml");

    let p = dir.join("junk.apmod");
    std::fs::write(&p, b"not a zip").unwrap();
    refused(&p, "not a mod package");
}

#[test]
fn install_replace_and_backups() {
    let dir = scratch("install");
    let mods = dir.join("mods");
    let src = dir.join("src/test.passthrough");
    copy_dir(&repo().join("modkit-tests/fixtures/good/test.passthrough"), &src);

    let plan = package::plan_install(&src, &mods, &Context::default()).unwrap();
    assert!(plan.replaces.is_none() && plan.can_install());
    assert_eq!(plan.dest, mods.join("test.passthrough"));
    assert_eq!(package::install(plan, &mods).unwrap(), None);
    assert!(mods.join("test.passthrough/mod.toml").exists());

    // a new version that drops R OUT (jack 4) and its route
    set_version(&src, "2.0.0");
    let p = src.join("mod.toml");
    let s = std::fs::read_to_string(&p).unwrap();
    let s = s.replace("[[jacks]]\nid = 4\nlabel = \"R OUT\"\ndir = \"out\"\nx = 104\ny = 216\n\n", "").replace("pass = [[1, 3], [2, 4]]", "pass = [[1, 3], [2, 3]]");
    std::fs::write(&p, s).unwrap();
    let apmod = dir.join("test.passthrough-2.0.0.apmod");
    package::pack(&src, &apmod, &Context::default()).unwrap();
    let plan = package::plan_install(&apmod, &mods, &Context::default()).unwrap();
    assert_eq!(plan.replaces.as_ref().map(|m| m.info.version.as_str()), Some("1.0.0"));
    assert_eq!(plan.breaking, ["Jack R OUT (4) is removed: racks using 1.0.0 lose its cables"]);
    let backup = package::install(plan, &mods).unwrap().unwrap();
    assert!(backup.starts_with(mods.join(".old")));
    assert!(backup.file_name().unwrap().to_string_lossy().starts_with("test.passthrough-1.0.0-"));
    // the temp unpack folder is gone
    let leftovers: Vec<_> = std::fs::read_dir(&mods).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with(".tmp-")).collect();
    assert!(leftovers.is_empty());

    // only the newest three backups stay
    for v in ["2.0.1", "2.0.2", "2.0.3", "2.0.4"] {
        set_version(&src, v);
        let plan = package::plan_install(&src, &mods, &Context::default()).unwrap();
        package::install(plan, &mods).unwrap();
    }
    let mut old: Vec<String> = std::fs::read_dir(mods.join(".old")).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    old.sort();
    assert_eq!(old.len(), 3, "{old:?}");
    assert!(old.iter().all(|n| !n.contains("-1.0.0-") && !n.contains("-2.0.0-")), "{old:?}");
    let installed = apricott_mod::load_installed(&mods);
    assert_eq!(installed.mods[0].manifest.info.version, "2.0.4");
}

#[test]
fn install_refuses_bad_mods() {
    let dir = scratch("install-bad");
    let mods = dir.join("mods");
    let src = dir.join("src/test.passthrough");
    copy_dir(&repo().join("modkit-tests/fixtures/good/test.passthrough"), &src);
    std::fs::write(src.join("run.sh"), "#!/bin/sh").unwrap();
    let plan = package::plan_install(&src, &mods, &Context::default()).unwrap();
    assert!(!plan.can_install());
    assert!(matches!(package::install(plan, &mods), Err(PackageError::Invalid(_))));
    assert!(!mods.join("test.passthrough").exists());
}
