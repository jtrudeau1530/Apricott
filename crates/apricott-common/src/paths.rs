use std::path::{Path, PathBuf};
use std::sync::OnceLock;

// ---- assets ----

/// Where the assets were found, or every place that was tried.
static ASSETS: OnceLock<Result<PathBuf, Vec<PathBuf>>> = OnceLock::new();

/// Places the assets may live, in the order they are tried.
pub fn asset_candidates() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(d) = std::env::var_os("APRICOTT_DATA_DIR").filter(|d| !d.is_empty()) {
        let d = PathBuf::from(d);
        // the assets dir itself, or a data dir holding assets/
        out.push(d.join("assets"));
        out.push(d);
    }
    if let Some(bin) = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)) {
        out.push(bin.join("../assets"));
        out.push(bin.join("../share/apricott/assets"));
    }
    out.push(PathBuf::from("/usr/share/apricott/assets"));
    out.push(PathBuf::from("assets"));
    out
}

/// The assets dir (one holding modules/), or the paths tried.
pub fn assets_dir() -> Result<&'static Path, &'static [PathBuf]> {
    let found = ASSETS.get_or_init(|| {
        let tried = asset_candidates();
        match tried.iter().find(|d| d.join("modules").is_dir()) {
            Some(d) => Ok(std::fs::canonicalize(d).unwrap_or_else(|_| d.clone())),
            None => Err(tried),
        }
    });
    match found {
        Ok(d) => Ok(d.as_path()),
        Err(tried) => Err(tried.as_slice()),
    }
}

/// A file or dir under the assets dir (relative "assets/..." if none was found).
pub fn asset(rel: &str) -> PathBuf {
    match assets_dir() {
        Ok(d) => d.join(rel),
        Err(_) => Path::new("assets").join(rel),
    }
}

/// One line listing the places tried for the assets.
pub fn assets_tried() -> String {
    asset_candidates().iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", ")
}

// ---- mods ----

/// Where mod packages are installed: $APRICOTT_MODS_DIR, else
/// $XDG_DATA_HOME/apricott/mods (~/.local/share/apricott/mods).
pub fn mods_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("APRICOTT_MODS_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(d);
    }
    let data = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").filter(|h| !h.is_empty()).map(|h| PathBuf::from(h).join(".local/share")));
    match data {
        Some(d) => d.join("apricott").join("mods"),
        None => PathBuf::from("mods"),
    }
}

// ---- home and the release package ----

/// A typed or saved path: `~/x` and relative paths are in the home folder.
pub fn expand_home(v: &str) -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"));
    match v.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None if v == "~" => home,
        None => home.join(v),
    }
}

/// The XDG music folder (user-dirs.dirs), else ~/Music. It may not exist.
pub fn music_dir() -> PathBuf {
    let home = expand_home("~");
    let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".config"));
    std::fs::read_to_string(config.join("user-dirs.dirs"))
        .ok()
        .and_then(|t| xdg_music(&t, &home))
        .unwrap_or_else(|| home.join("Music"))
}

// XDG_MUSIC_DIR in a user-dirs.dirs file; a music folder that is home itself doesn't count
fn xdg_music(text: &str, home: &Path) -> Option<PathBuf> {
    text.lines()
        .find_map(|l| {
            let v = l.trim().strip_prefix("XDG_MUSIC_DIR=")?.trim().trim_matches('"');
            Some(PathBuf::from(v.replace("$HOME", &home.to_string_lossy())))
        })
        .filter(|p| p.is_absolute() && p != home)
}

/// Where the release package installs itself (install.sh).
pub fn package_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").filter(|h| !h.is_empty()).map(|h| PathBuf::from(h).join(".local/opt/apricott"))
}

/// The release package's `bin/<name>`, if this process is it.
pub fn packaged_exe(name: &str) -> Option<PathBuf> {
    let packaged = std::fs::canonicalize(package_dir()?.join("bin").join(name)).ok()?;
    let me = std::env::current_exe().ok().and_then(|e| std::fs::canonicalize(e).ok())?;
    (me == packaged).then_some(packaged)
}

// ---- disk space ----

/// Free bytes on the file system holding `path`.
pub fn free_space(path: &Path) -> Option<u64> {
    let c = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).ok()?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: c is a valid C string and st a zeroed statvfs the call fills in
    let r = unsafe { libc::statvfs(c.as_ptr(), &mut st) };
    (r == 0).then(|| st.f_bavail as u64 * st.f_frsize as u64)
}

/// Free space as "12 GB", "1.2 GB" or "512 MB".
pub fn free_text(bytes: u64) -> String {
    let gb = bytes as f64 / 1e9;
    if gb >= 10.0 {
        format!("{gb:.0} GB")
    } else if gb >= 1.0 {
        format!("{gb:.1} GB")
    } else {
        format!("{:.0} MB", bytes as f64 / 1e6)
    }
}

// ---- errors ----

/// An io error as a short cause ("Read-only file system").
pub fn io_cause(e: &std::io::Error) -> String {
    let s = e.to_string();
    match s.rfind(" (os error ") {
        Some(i) if s.ends_with(')') => s[..i].to_string(),
        _ => s,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn io_cause_drops_os_error_suffix() {
        let e = std::io::Error::from_raw_os_error(30);
        assert_eq!(io_cause(&e), "Read-only file system");
        let e = std::io::Error::other("plain");
        assert_eq!(io_cause(&e), "plain");
    }

    #[test]
    fn typed_paths_start_at_home() {
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        assert_eq!(expand_home("~/Music"), home.join("Music"));
        assert_eq!(expand_home("Music/a.wav"), home.join("Music/a.wav"));
        assert_eq!(expand_home("/tmp/x"), PathBuf::from("/tmp/x"));
    }

    #[test]
    fn the_music_folder_comes_from_user_dirs() {
        let home = Path::new("/home/a");
        let dirs = "# XDG_MUSIC_DIR=\"$HOME/Old\"\nXDG_DOWNLOAD_DIR=\"$HOME/Downloads\"\nXDG_MUSIC_DIR=\"$HOME/Musik\"\n";
        assert_eq!(xdg_music(dirs, home), Some(PathBuf::from("/home/a/Musik")));
        assert_eq!(xdg_music("XDG_MUSIC_DIR=\"/srv/music\"", home), Some(PathBuf::from("/srv/music")));
        // unset, relative, or home itself: the caller uses ~/Music
        assert_eq!(xdg_music("XDG_DOWNLOAD_DIR=\"$HOME/Downloads\"", home), None);
        assert_eq!(xdg_music("XDG_MUSIC_DIR=\"Musik\"", home), None);
        assert_eq!(xdg_music("XDG_MUSIC_DIR=\"$HOME/\"", home), None);
    }

    #[test]
    fn free_space_reads_and_formats() {
        assert!(free_space(Path::new("/")).is_some());
        assert_eq!(free_space(Path::new("/no/such/folder")), None);
        assert_eq!(free_text(123_400_000_000), "123 GB");
        assert_eq!(free_text(1_234_000_000), "1.2 GB");
        assert_eq!(free_text(512_300_000), "512 MB");
    }
}
