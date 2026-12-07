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
}
