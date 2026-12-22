//! Which files a package may hold, and their size limits.

use std::path::Path;

use crate::validate::{Problem, Severity};

pub const MAX_MANIFEST_BYTES: u64 = 256 * 1024;
pub const MAX_SAMPLE_BYTES: u64 = 32 * 1024 * 1024;
/// Sample file types a player can open.
pub const SAMPLE_EXTS: &[&str] = &["wav", "flac", "ogg", "oga", "mp3"];

/// What a package path is, or None if it isn't allowed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    Manifest,
    Designer,
    ArtManifest,
    Art,
    Sample,
    Text,
}

/// Classify a relative package path (`/`-separated).
pub fn kind_of(rel: &str) -> Option<FileKind> {
    let parts: Vec<&str> = rel.split('/').collect();
    let ext = |name: &str| name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    match parts.as_slice() {
        ["mod.toml"] => Some(FileKind::Manifest),
        ["designer.json"] => Some(FileKind::Designer),
        ["art", "manifest.json"] => Some(FileKind::ArtManifest),
        ["art", name] if ext(name).as_deref() == Some("svg") => Some(FileKind::Art),
        ["samples", name] if ext(name).is_some_and(|e| SAMPLE_EXTS.contains(&e.as_str())) && !name.starts_with('.') => {
            Some(FileKind::Sample)
        }
        [name] if name.starts_with("README") || name.starts_with("LICENSE") => Some(FileKind::Text),
        _ => None,
    }
}

/// Size limit of one file of a kind.
pub fn max_bytes(kind: FileKind) -> u64 {
    match kind {
        FileKind::Manifest | FileKind::Designer | FileKind::ArtManifest | FileKind::Text => MAX_MANIFEST_BYTES,
        FileKind::Art => crate::art::MAX_FILE_BYTES,
        FileKind::Sample => MAX_SAMPLE_BYTES,
    }
}

/// Every file under `dir` as (relative path, size). Links are reported, not followed.
pub fn walk(dir: &Path) -> (Vec<(String, u64)>, Vec<String>) {
    let mut files = Vec::new();
    let mut links = Vec::new();
    let mut stack = vec![(dir.to_path_buf(), String::new())];
    while let Some((d, prefix)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else { continue };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let rel = if prefix.is_empty() { name } else { format!("{prefix}/{name}") };
            let Ok(meta) = std::fs::symlink_metadata(e.path()) else { continue };
            if meta.file_type().is_symlink() {
                links.push(rel);
            } else if meta.is_dir() {
                stack.push((e.path(), rel));
            } else {
                files.push((rel, meta.len()));
            }
        }
    }
    files.sort();
    links.sort();
    (files, links)
}

/// Check a package folder's files; `unknown` is the severity of files a mod can't hold.
pub fn check(dir: &Path, unknown: Severity) -> Vec<Problem> {
    let mut problems = Vec::new();
    let (files, links) = walk(dir);
    for l in links {
        problems.push(Problem::error(&l, "links aren't allowed in a mod"));
    }
    let mut samples = 0u64;
    for (rel, size) in &files {
        match kind_of(rel) {
            None => {
                let msg = if rel.starts_with("art/") && rel.to_ascii_lowercase().ends_with(".png") {
                    "PNG art isn't supported; export SVG"
                } else {
                    "isn't part of a mod (mod.toml, art/*.svg, samples, README, LICENSE)"
                };
                problems.push(Problem { severity: unknown, path: rel.clone(), message: msg.into() });
            }
            Some(kind) => {
                if kind == FileKind::Sample {
                    samples += size;
                }
                // art sizes are checked with the art
                if kind != FileKind::Art && *size > max_bytes(kind) {
                    problems.push(Problem::error(rel, format!("{} KB, at most {} KB", size / 1024, max_bytes(kind) / 1024)));
                }
            }
        }
    }
    if samples > MAX_SAMPLE_BYTES {
        problems.push(Problem::error("samples", format!("{} MB of samples, at most {} MB", samples >> 20, MAX_SAMPLE_BYTES >> 20)));
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allow_list() {
        assert_eq!(kind_of("mod.toml"), Some(FileKind::Manifest));
        assert_eq!(kind_of("art/knob.svg"), Some(FileKind::Art));
        assert_eq!(kind_of("art/sub/knob.svg"), None);
        assert_eq!(kind_of("samples/a.FLAC"), Some(FileKind::Sample));
        assert_eq!(kind_of("samples/a.exe"), None);
        assert_eq!(kind_of("README.txt"), Some(FileKind::Text));
        assert_eq!(kind_of("lib.so"), None);
        assert_eq!(kind_of("art/a.png"), None);
    }
}
