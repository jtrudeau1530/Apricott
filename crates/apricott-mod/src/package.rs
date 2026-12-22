//! `.apmod` files (a zip of a mod folder) and installing into the mods dir.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use crate::files::{self, FileKind};
use crate::load::check_dir;
use crate::manifest::{Manifest, ParamKind};
use crate::validate::{self, Context, Problem, Severity};

/// File extension of a shared mod.
pub const EXT: &str = "apmod";
pub const MAX_ENTRIES: usize = 256;
pub const MAX_UNPACKED: u64 = 64 * 1024 * 1024;
/// Highest unpacked:packed size ratio of an entry.
pub const MAX_RATIO: u64 = 100;
/// Replaced versions kept per mod in `.old`.
pub const KEEP_OLD: usize = 3;

/// Why packing, unpacking or installing failed.
#[derive(Debug, thiserror::Error)]
pub enum PackageError {
    #[error("{0}")]
    Io(String),
    #[error("{0}")]
    Bad(String),
    #[error("the mod has problems:\n{}", .0.iter().filter(|p| p.is_error()).map(|p| format!("  {p}")).collect::<Vec<_>>().join("\n"))]
    Invalid(Vec<Problem>),
}

fn io(what: &str, path: &Path, e: std::io::Error) -> PackageError {
    PackageError::Io(format!("can't {what} {}: {}", path.display(), apricott_common::paths::io_cause(&e)))
}

/// File name a package is shared as: `<id>-<version>.apmod`.
pub fn file_name(m: &Manifest) -> String {
    format!("{}-{}.{EXT}", m.info.id, m.info.version)
}

// ---- pack ----

/// Zip the mod folder `dir` into `out`; a mod with errors is refused.
pub fn pack(dir: &Path, out: &Path, ctx: &Context) -> Result<Manifest, PackageError> {
    let checked = check_dir(dir, ctx, Severity::Error);
    let manifest = match checked.manifest {
        Some(m) if !validate::has_errors(&checked.problems) => m,
        _ => return Err(PackageError::Invalid(checked.problems)),
    };
    let (list, _) = files::walk(dir);
    let tmp = out.with_extension("apmod.tmp");
    let file = std::fs::File::create(&tmp).map_err(|e| io("write", &tmp, e))?;
    let mut zip = zip::ZipWriter::new(file);
    let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated).unix_permissions(0o644);
    let result = (|| -> Result<(), PackageError> {
        for (rel, _) in list.iter().filter(|(rel, _)| files::kind_of(rel).is_some()) {
            let data = std::fs::read(dir.join(rel)).map_err(|e| io("read", &dir.join(rel), e))?;
            zip.start_file(rel.as_str(), opts).map_err(|e| PackageError::Io(e.to_string()))?;
            zip.write_all(&data).map_err(|e| io("write", &tmp, e))?;
        }
        zip.finish().map_err(|e| PackageError::Io(e.to_string()))?;
        Ok(())
    })();
    if let Err(e) = result {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    std::fs::rename(&tmp, out).map_err(|e| io("write", out, e))?;
    Ok(manifest)
}

// ---- unpack ----

/// Unpack an `.apmod` into `dest`, refusing links, paths outside it, unknown files and bombs.
pub fn unpack(apmod: &Path, dest: &Path) -> Result<(), PackageError> {
    let file = std::fs::File::open(apmod).map_err(|e| io("open", apmod, e))?;
    let bad = |msg: String| PackageError::Bad(format!("{}: {msg}", apmod.display()));
    let mut zip = zip::ZipArchive::new(file).map_err(|e| bad(format!("not a mod package ({e})")))?;
    if zip.len() > MAX_ENTRIES {
        return Err(bad(format!("{} entries, at most {MAX_ENTRIES}", zip.len())));
    }

    // check every header before writing anything
    let mut total = 0u64;
    let mut plan: Vec<(usize, String, FileKind)> = Vec::new();
    for i in 0..zip.len() {
        let f = zip.by_index_raw(i).map_err(|e| bad(e.to_string()))?;
        let name = f.name().to_string();
        if f.is_symlink() {
            return Err(bad(format!("\"{name}\" is a link")));
        }
        if f.enclosed_name().is_none() || name.starts_with('/') || name.contains('\\') || name.split('/').any(|p| p == "..") {
            return Err(bad(format!("\"{name}\" points outside the mod")));
        }
        if f.is_dir() {
            continue;
        }
        let Some(kind) = files::kind_of(&name) else {
            return Err(bad(format!("\"{name}\" isn't part of a mod")));
        };
        if f.size() > files::max_bytes(kind) {
            return Err(bad(format!("\"{name}\" is {} KB, at most {} KB", f.size() / 1024, files::max_bytes(kind) / 1024)));
        }
        if f.size() > 0 && (f.compressed_size() == 0 || f.size() / f.compressed_size().max(1) > MAX_RATIO) {
            return Err(bad(format!("\"{name}\" unpacks to over {MAX_RATIO} times its size")));
        }
        total += f.size();
        if total > MAX_UNPACKED {
            return Err(bad(format!("unpacks to over {} MB", MAX_UNPACKED >> 20)));
        }
        plan.push((i, name, kind));
    }
    if !plan.iter().any(|(_, _, k)| *k == FileKind::Manifest) {
        return Err(bad("there's no mod.toml at the top".into()));
    }

    std::fs::create_dir_all(dest).map_err(|e| io("create", dest, e))?;
    let mut written = 0u64;
    for (i, name, kind) in plan {
        let f = zip.by_index(i).map_err(|e| bad(e.to_string()))?;
        let path = dest.join(&name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| io("create", parent, e))?;
        }
        // the headers can lie: count what really comes out
        let limit = files::max_bytes(kind).min(MAX_UNPACKED - written);
        let mut data = Vec::new();
        f.take(limit + 1).read_to_end(&mut data).map_err(|e| bad(format!("\"{name}\": {e}")))?;
        if data.len() as u64 > limit {
            return Err(bad(format!("\"{name}\" unpacks bigger than it says")));
        }
        written += data.len() as u64;
        std::fs::write(&path, &data).map_err(|e| io("write", &path, e))?;
    }
    Ok(())
}

// ---- install ----

/// What installing a package would do, for the confirmation view.
#[derive(Debug)]
pub struct InstallPlan {
    pub manifest: Manifest,
    /// Where it goes: `<mods dir>/<id>`.
    pub dest: PathBuf,
    /// The installed copy it replaces.
    pub replaces: Option<Manifest>,
    /// Changes that break racks using the installed copy.
    pub breaking: Vec<String>,
    pub problems: Vec<Problem>,
    /// Unpacked size in bytes.
    pub size: u64,
    // the checked folder (a temp folder for an .apmod)
    staged: PathBuf,
    temp: bool,
}

impl InstallPlan {
    pub fn can_install(&self) -> bool {
        !validate::has_errors(&self.problems)
    }
}

impl Drop for InstallPlan {
    fn drop(&mut self) {
        if self.temp {
            let _ = std::fs::remove_dir_all(&self.staged);
        }
    }
}

/// Check a mod folder or `.apmod` for installing into `mods_dir`.
pub fn plan_install(src: &Path, mods_dir: &Path, ctx: &Context) -> Result<InstallPlan, PackageError> {
    std::fs::create_dir_all(mods_dir).map_err(|e| io("create", mods_dir, e))?;
    let (staged, temp) = if src.is_dir() {
        (src.to_path_buf(), false)
    } else {
        let tmp = mods_dir.join(format!(".tmp-{}", unique()));
        if let Err(e) = unpack(src, &tmp) {
            let _ = std::fs::remove_dir_all(&tmp);
            return Err(e);
        }
        (tmp, true)
    };
    let checked = check_dir(&staged, ctx, Severity::Error);
    let Some(manifest) = checked.manifest else {
        if temp {
            let _ = std::fs::remove_dir_all(&staged);
        }
        return Err(PackageError::Invalid(checked.problems));
    };
    let dest = mods_dir.join(&manifest.info.id);
    let replaces = std::fs::read_to_string(dest.join("mod.toml")).ok().and_then(|t| Manifest::parse(&t).ok());
    let breaking = replaces.as_ref().map(|old| breaking_changes(old, &manifest)).unwrap_or_default();
    let size = files::walk(&staged).0.iter().filter(|(r, _)| files::kind_of(r).is_some()).map(|(_, s)| s).sum();
    Ok(InstallPlan { manifest, dest, replaces, breaking, problems: checked.problems, size, staged, temp })
}

/// Install a checked plan; the old copy moves to `.old/<id>-<version>-<unix time>` (returned).
pub fn install(plan: InstallPlan, mods_dir: &Path) -> Result<Option<PathBuf>, PackageError> {
    if !plan.can_install() {
        return Err(PackageError::Invalid(plan.problems.clone()));
    }
    // copy into a temp folder next to the destination, then rename into place
    let tmp = mods_dir.join(format!(".tmp-{}", unique()));
    let staged = &plan.staged;
    let (list, _) = files::walk(staged);
    let copy = || -> Result<(), PackageError> {
        for (rel, _) in list.iter().filter(|(r, _)| files::kind_of(r).is_some()) {
            let to = tmp.join(rel);
            if let Some(parent) = to.parent() {
                std::fs::create_dir_all(parent).map_err(|e| io("create", parent, e))?;
            }
            std::fs::copy(staged.join(rel), &to).map_err(|e| io("write", &to, e))?;
        }
        Ok(())
    };
    std::fs::create_dir_all(&tmp).map_err(|e| io("create", &tmp, e))?;
    if let Err(e) = copy() {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err(e);
    }

    let id = plan.manifest.info.id.clone();
    let mut backup = None;
    if plan.dest.exists() {
        // only a real version goes into the backup's folder name
        let old_version = plan.replaces.as_ref().map(|m| m.info.version.clone()).filter(|v| semver::Version::parse(v).is_ok()).unwrap_or_else(|| "unknown".into());
        let old_dir = mods_dir.join(".old");
        std::fs::create_dir_all(&old_dir).map_err(|e| io("create", &old_dir, e))?;
        // one backup per second; a second install in the same second takes the next
        let mut t = unix_time();
        while old_dir.join(format!("{id}-{old_version}-{t}")).exists() {
            t += 1;
        }
        let to = old_dir.join(format!("{id}-{old_version}-{t}"));
        if let Err(e) = std::fs::rename(&plan.dest, &to) {
            let _ = std::fs::remove_dir_all(&tmp);
            return Err(io("move the old copy of", &plan.dest, e));
        }
        backup = Some(to);
    }
    if let Err(e) = std::fs::rename(&tmp, &plan.dest) {
        // put the old copy back
        if let Some(b) = &backup {
            let _ = std::fs::rename(b, &plan.dest);
        }
        let _ = std::fs::remove_dir_all(&tmp);
        return Err(io("install into", &plan.dest, e));
    }
    prune_old(mods_dir, &id);
    Ok(backup)
}

// keep the KEEP_OLD newest backups of a mod
fn prune_old(mods_dir: &Path, id: &str) {
    let Ok(entries) = std::fs::read_dir(mods_dir.join(".old")) else { return };
    let prefix = format!("{id}-");
    let mut backups: Vec<(u64, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            // <version>-<unix time>; another id sharing the prefix leaves no valid version
            let (version, time) = name.strip_prefix(&prefix)?.rsplit_once('-')?;
            let time: u64 = time.parse().ok()?;
            (version == "unknown" || semver::Version::parse(version).is_ok()).then_some((time, e.path()))
        })
        .collect();
    backups.sort();
    while backups.len() > KEEP_OLD {
        let (_, path) = backups.remove(0);
        let _ = std::fs::remove_dir_all(path);
    }
}

/// What breaks for racks saved with `old` when `new` replaces it.
pub fn breaking_changes(old: &Manifest, new: &Manifest) -> Vec<String> {
    let mut out = Vec::new();
    for j in &old.jacks {
        let name = if j.label.is_empty() { format!("Jack {}", j.id) } else { format!("Jack {} ({})", j.label, j.id) };
        match new.jack(j.id) {
            None => out.push(format!("{name} is removed: racks using {} lose its cables", old.info.version)),
            Some(n) if n.dir != j.dir || n.signal != j.signal => out.push(format!("{name} changes kind: its cables are removed")),
            Some(_) => {}
        }
    }
    for p in &old.params {
        match new.param(&p.id) {
            None => out.push(format!("Param {} is removed: its saved value is dropped", p.id)),
            Some(n) if std::mem::discriminant(&n.kind()) != std::mem::discriminant(&p.kind()) => {
                out.push(format!("Param {} changes kind: saved values go back to the default", p.id))
            }
            Some(n) if n.kind() == ParamKind::Enum && n.choices != p.choices => {
                out.push(format!("Param {} has different choices: saved choices may change", p.id))
            }
            Some(_) => {}
        }
    }
    out
}

fn unix_time() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

// a name no other install running now will pick
fn unique() -> String {
    format!("{}-{}", std::process::id(), apricott_common::module::new_uid())
}
