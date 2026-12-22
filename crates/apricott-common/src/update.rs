//! latest.json, release versions and the update state shared with the GUI.

use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

/// Where the service looks for new releases.
pub const LATEST_URL: &str = "https://getapricott.net/latest.json";
/// Download page for updates Apricott can't install by itself.
pub const DOWNLOAD_PAGE: &str = "https://getapricott.net/download.php";
/// Largest package the updater will download.
pub const MAX_PACKAGE_SIZE: u64 = 512 << 20;
/// Newest latest.json layout this version understands.
pub const LATEST_FORMAT: u32 = 1;
/// Start of the signed bytes; the release entry follows it.
pub const SIGNED_PREFIX: &[u8] = b"apricott-latest-v1\n";

// ---- versions ----

/// A release version: dotted numbers, maybe a "-rc.1" style suffix.
// not semver: 0.3 == 0.3.0, and rc2 < rc10 by number
#[derive(Debug, Clone)]
pub struct Version {
    nums: Vec<u64>,
    pre: Option<String>,
}

impl Version {
    /// Parse "0.2.3" or "0.3.0-rc.2" (letters, digits and dots after the dash).
    pub fn parse(s: &str) -> Option<Version> {
        let (core, pre) = match s.split_once('-') {
            Some((c, p)) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.') => (c, Some(p.to_string())),
            Some(_) => return None,
            None => (s, None),
        };
        let nums = core.split('.').map(|n| if n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) { None } else { n.parse().ok() }).collect::<Option<Vec<u64>>>()?;
        if nums.is_empty() || nums.len() > 4 {
            return None;
        }
        Some(Version { nums, pre })
    }
}

// Pre-release tags part by part, numbers as numbers: rc2 < rc10, rc < rc.1.
fn cmp_pre(a: &str, b: &str) -> Ordering {
    let split = |s: &str| -> Vec<(String, u64)> {
        s.split('.')
            .map(|p| {
                let digits = p.len() - p.bytes().rev().take_while(u8::is_ascii_digit).count();
                (p[..digits].to_string(), p[digits..].parse().unwrap_or(0))
            })
            .collect()
    };
    split(a).cmp(&split(b))
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        // missing parts count as 0: 0.3 == 0.3.0
        let n = self.nums.len().max(other.nums.len());
        for i in 0..n {
            let (a, b) = (self.nums.get(i).copied().unwrap_or(0), other.nums.get(i).copied().unwrap_or(0));
            if a != b {
                return a.cmp(&b);
            }
        }
        // a pre-release comes before its release
        match (&self.pre, &other.pre) {
            (None, None) => Ordering::Equal,
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (Some(a), Some(b)) => cmp_pre(a, b),
        }
    }
}

// equal as ordered: 0.3 == 0.3.0
impl PartialEq for Version {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Version {}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// True if `new` is a newer version than `current` (false if either doesn't parse).
pub fn is_newer(new: &str, current: &str) -> bool {
    match (Version::parse(new), Version::parse(current)) {
        (Some(n), Some(c)) => n > c,
        _ => false,
    }
}

// ---- latest.json ----

/// The website's latest.json: the release entry as a string, and its signature.
#[derive(Deserialize, Debug)]
pub struct Signed {
    /// Layout of the file; newer layouts are refused.
    #[serde(default = "first_format")]
    pub format: u32,
    /// The release entry (JSON), exactly as it was signed.
    pub release: String,
    /// Hex ed25519 signature of SIGNED_PREFIX + release.
    #[serde(default)]
    pub signature: String,
}

fn first_format() -> u32 {
    1
}

impl Signed {
    /// Parse latest.json; the release entry isn't read until its signature checks out.
    pub fn parse(json: &str) -> Result<Signed, String> {
        let s: Signed = serde_json::from_str(json).map_err(|e| format!("latest.json doesn't parse: {e}"))?;
        if s.format > LATEST_FORMAT {
            return Err(format!("latest.json is format {}; this version reads {LATEST_FORMAT}", s.format));
        }
        Ok(s)
    }

    /// The bytes the signature covers.
    pub fn message(&self) -> Vec<u8> {
        [SIGNED_PREFIX, self.release.as_bytes()].concat()
    }
}

/// A release entry from latest.json.
#[derive(Deserialize, Debug, Clone, PartialEq)]
pub struct Latest {
    pub version: String,
    #[serde(default)]
    pub date: String,
    #[serde(default)]
    pub notes: String,
    /// The x86_64 package (.tar.gz).
    pub url: String,
    /// Package size in bytes.
    pub size: u64,
    pub sha256: String,
    /// Oldest version that can install this one by itself.
    #[serde(default)]
    pub min_self_update: String,
}

impl Latest {
    /// Parse and check a release entry whose signature checked out. `from` is the URL it came from.
    pub fn parse(entry: &str, from: &str) -> Result<Latest, String> {
        let l: Latest = serde_json::from_str(entry).map_err(|e| format!("latest.json's release entry doesn't parse: {e}"))?;
        if Version::parse(&l.version).is_none() {
            return Err(format!("latest.json has a bad version \"{}\"", l.version));
        }
        if !l.min_self_update.is_empty() && Version::parse(&l.min_self_update).is_none() {
            return Err(format!("latest.json has a bad min_self_update \"{}\"", l.min_self_update));
        }
        if l.size == 0 || l.size > MAX_PACKAGE_SIZE {
            return Err(format!("latest.json has a bad size {}", l.size));
        }
        if l.sha256.len() != 64 || !l.sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("latest.json has a bad sha256".into());
        }
        if !url_allowed(&l.url, from) {
            return Err(format!("latest.json points at a URL that isn't allowed: {}", l.url));
        }
        if l.file_name() != Some(package_name(&l.version)) {
            return Err(format!("the package for {} should be called {}", l.version, package_name(&l.version)));
        }
        Ok(l)
    }

    /// The package's file name, from its URL.
    pub fn file_name(&self) -> Option<String> {
        let path = self.url.split(['?', '#']).next()?;
        path.rsplit('/').next().filter(|n| !n.is_empty()).map(str::to_string)
    }

    /// The release as the GUI shows it, for an install of `current`.
    pub fn release(&self, current: &str) -> Release {
        let manual_only = match (Version::parse(&self.min_self_update), Version::parse(current)) {
            (Some(min), Some(cur)) => cur < min,
            (Some(_), None) => true,
            (None, _) => false,
        };
        Release {
            version: self.version.clone(),
            date: self.date.clone(),
            notes: self.notes.clone(),
            size: self.size,
            host: host_of(&self.url).unwrap_or_default().to_string(),
            manual_only,
        }
    }
}

/// File name of a release package.
pub fn package_name(version: &str) -> String {
    format!("apricott-{version}-x86_64-linux.tar.gz")
}

/// Folder a release package unpacks into.
pub fn package_dir(version: &str) -> String {
    format!("apricott-{version}-x86_64-linux")
}

// https only; plain http just for a local test server, and only when
// latest.json itself came from one
pub fn url_allowed(url: &str, from: &str) -> bool {
    if url.starts_with("https://") {
        return host_of(url).is_some_and(|h| !h.is_empty());
    }
    url.starts_with("http://") && is_loopback(url) && is_loopback(from)
}

fn host_of(url: &str) -> Option<&str> {
    let rest = url.split_once("://")?.1;
    let authority = rest.split(['/', '?', '#']).next()?;
    // no user@host: nothing in a release URL needs it
    if authority.contains('@') {
        return None;
    }
    let host = match authority.strip_prefix('[') {
        Some(v6) => v6.split(']').next()?,
        None => authority.split(':').next()?,
    };
    Some(host)
}

/// True for http(s) URLs on this machine (127.0.0.1, ::1, localhost).
pub fn is_loopback(url: &str) -> bool {
    matches!(host_of(url), Some("127.0.0.1" | "::1" | "localhost"))
}

// ---- state shared with the GUI ----

/// A newer release, as the GUI shows it.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Release {
    pub version: String,
    pub date: String,
    pub notes: String,
    /// Download size in bytes.
    pub size: u64,
    /// Where it downloads from.
    pub host: String,
    /// Too new for this version to install by itself.
    pub manual_only: bool,
}

/// How this copy of Apricott was installed.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub enum InstallKind {
    /// From the release package, in ~/.local/opt/apricott: it can update itself.
    #[default]
    Package,
    /// Anything else (a build from source, a distro package): the service's path.
    Other { path: String },
}

/// How the service runs, which changes what installing does.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Default)]
pub enum ServiceMode {
    /// As apricott.service.
    #[default]
    Systemd,
    /// Started some other way on a system with systemd.
    ByHand,
    /// No systemd user manager.
    NoSystemd,
}

/// What the updater is doing.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub enum UpdatePhase {
    #[default]
    Idle,
    UpToDate,
    Available(Release),
    Downloading { release: Release, done: u64 },
    /// Size and checksum checks, unpacking.
    Verifying(Release),
    /// The installer is running; the service restarts.
    Installing(Release),
    /// The last update ran and this is the version it installed.
    Installed { version: String },
    /// Installing `version` failed; `release` is set when it can be tried again.
    Failed { version: String, release: Option<Release>, message: String },
}

/// The updater's state, sent to the GUI whenever it changes.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct UpdateStatus {
    /// The service's version.
    pub current: String,
    pub install: InstallKind,
    pub mode: ServiceMode,
    /// Where downloads and the installer's log go.
    pub cache: String,
    /// Automatic checks are on.
    pub checks_on: bool,
    /// A version the user chose to skip.
    pub skipped: String,
    pub phase: UpdatePhase,
    /// The last check was asked for (Check now), not automatic.
    pub manual: bool,
    /// A check is running.
    pub checking: bool,
    /// Why the last Check now failed ("" if it didn't).
    pub check_error: String,
}

impl UpdatePhase {
    /// Downloading, checking or installing.
    pub fn busy(&self) -> bool {
        matches!(self, UpdatePhase::Downloading { .. } | UpdatePhase::Verifying(_) | UpdatePhase::Installing(_))
    }
}

impl UpdateStatus {
    /// The newer release found, if any.
    pub fn release(&self) -> Option<&Release> {
        match &self.phase {
            UpdatePhase::Available(r) | UpdatePhase::Verifying(r) | UpdatePhase::Installing(r) => Some(r),
            UpdatePhase::Downloading { release, .. } => Some(release),
            UpdatePhase::Failed { release, .. } => release.as_ref(),
            _ => None,
        }
    }
}

/// Bytes as "12.8 MB".
pub fn size_text(bytes: u64) -> String {
    const MB: f64 = 1_000_000.0;
    if bytes >= 1_000_000 {
        format!("{:.1} MB", bytes as f64 / MB)
    } else {
        format!("{} KB", bytes.div_ceil(1000).max(1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    // every client refuses every update if this changes
    #[test]
    fn the_signed_prefix_is_fixed() {
        assert_eq!(SIGNED_PREFIX, b"apricott-latest-v1\n");
    }

    #[test]
    fn versions_compare_by_number() {
        assert!(v("0.2.10") > v("0.2.9"));
        assert!(v("0.3.0") > v("0.2.99"));
        assert!(v("1.0.0") > v("0.9.9"));
        assert_eq!(v("0.3"), v("0.3"));
        assert_eq!(v("0.3"), v("0.3.0"));
        assert!(v("0.3.0-rc1") < v("0.3.0"));
        assert!(v("0.3.0-rc2") < v("0.3.0-rc10"));
        assert!(v("0.3.0-rc") < v("0.3.0-rc.1"));
        assert!(v("0.3.0-beta.2") < v("0.3.0-rc.1"));
        assert!(v("0.3.0-rc1") > v("0.2.2"));
        assert!(v("0.3.0-rc2") > v("0.3.0-rc1"));
    }

    #[test]
    fn bad_versions_do_not_parse() {
        for s in ["", "abc", "0..1", "0.2.x", "0.2-", "1.2.3.4.5", "-1.0", "0.2.2 beta", "+1.0", "v0.2.2", " 0.2.2", "0.3-rc 1", "0.3-rc\n1", "0.3-../x"] {
            assert!(Version::parse(s).is_none(), "{s:?} parsed");
        }
    }

    #[test]
    fn newer_never_means_a_downgrade() {
        assert!(is_newer("0.2.3", "0.2.2"));
        assert!(!is_newer("0.2.2", "0.2.2"));
        assert!(!is_newer("0.2.1", "0.2.2"));
        assert!(!is_newer("junk", "0.2.2"));
        assert!(!is_newer("0.2.3", "junk"));
    }

    const SUM: &str = "403f6c3d907df09ac6ce7d7081650948e871e16a30241522537b9a1a79695ccf";

    fn json(version: &str, url: &str, extra: &str) -> String {
        format!(r#"{{"version":"{version}","date":"2026-12-28","notes":"Fixes.","url":"{url}","size":12763896,"sha256":"{SUM}"{extra}}}"#)
    }

    #[test]
    fn latest_json_parses() {
        let url = "https://getapricott.net/downloads/apricott-0.2.3-x86_64-linux.tar.gz";
        let l = Latest::parse(&json("0.2.3", url, r#","min_self_update":"0.2.3","future_field":[1]"#), LATEST_URL).unwrap();
        assert_eq!(l.version, "0.2.3");
        assert_eq!(l.size, 12763896);
        assert_eq!(l.file_name().as_deref(), Some("apricott-0.2.3-x86_64-linux.tar.gz"));
        let r = l.release("0.2.2");
        assert_eq!(r.host, "getapricott.net");
        assert!(r.manual_only, "0.2.2 is older than min_self_update");
        assert!(!l.release("0.2.3").manual_only);
        assert!(!l.release("0.3").manual_only);
        // no minimum: anything can update
        let l = Latest::parse(&json("0.2.3", url, ""), LATEST_URL).unwrap();
        assert!(!l.release("0.1.0").manual_only);
    }

    #[test]
    fn bad_latest_json_is_refused() {
        let url = "https://getapricott.net/downloads/apricott-0.2.3-x86_64-linux.tar.gz";
        let bad = [
            "not json".to_string(),
            json("zero", url, ""),
            json("0.2.3", "http://getapricott.net/downloads/apricott-0.2.3-x86_64-linux.tar.gz", ""),
            json("0.2.3", "https://getapricott.net/downloads/other.tar.gz", ""),
            json("0.2.3", "https://getapricott.net/downloads/apricott-0.2.4-x86_64-linux.tar.gz", ""),
            json("0.2.3", "https://user@evil/apricott-0.2.3-x86_64-linux.tar.gz", ""),
            json("0.2.3", "ftp://x/apricott-0.2.3-x86_64-linux.tar.gz", ""),
            json("0.2.3", url, r#","min_self_update":"soon""#),
            json("0.2.3", url, "").replace(SUM, "abc"),
            json("0.2.3", url, "").replace("12763896", "0"),
            json("0.2.3", url, "").replace("12763896", "99999999999"),
            r#"{"version":"0.2.3"}"#.to_string(),
            json("v0.2.3", "https://getapricott.net/downloads/apricott-v0.2.3-x86_64-linux.tar.gz", ""),
            // a field given twice
            json("0.2.3", url, r#","version":"0.2.4""#),
        ];
        for j in bad {
            assert!(Latest::parse(&j, LATEST_URL).is_err(), "accepted {j}");
        }
    }

    #[test]
    fn the_signed_message_is_the_entry_as_sent() {
        let entry = json("0.2.3", "https://getapricott.net/downloads/apricott-0.2.3-x86_64-linux.tar.gz", "");
        let file = serde_json::json!({"format": 1, "release": entry, "signature": "ab"}).to_string();
        let s = Signed::parse(&file).unwrap();
        assert_eq!(s.release, entry);
        assert_eq!(s.signature, "ab");
        // no signature is still a file; the updater refuses it
        assert_eq!(Signed::parse(r#"{"release":"x"}"#).unwrap().signature, "");
        for bad in ["not json", r#"{"signature":"ab"}"#, r#"{"format":2,"release":"x","signature":"ab"}"#, r#"{"release":{"version":"0.2.3"}}"#] {
            assert!(Signed::parse(bad).is_err(), "accepted {bad}");
        }
    }

    #[test]
    fn plain_http_only_for_a_local_test_server() {
        let local = "http://127.0.0.1:8000/apricott-0.2.3-x86_64-linux.tar.gz";
        assert!(Latest::parse(&json("0.2.3", local, ""), "http://127.0.0.1:8000/latest.json").is_ok());
        assert!(Latest::parse(&json("0.2.3", local, ""), LATEST_URL).is_err());
        assert!(Latest::parse(&json("0.2.3", "http://[::1]:8000/apricott-0.2.3-x86_64-linux.tar.gz", ""), "http://localhost/latest.json").is_ok());
        assert!(!is_loopback("http://127.0.0.1.evil.net/x"));
    }

    #[test]
    fn sizes_read_like_the_website() {
        assert_eq!(size_text(12763896), "12.8 MB");
        assert_eq!(size_text(900), "1 KB");
        assert_eq!(size_text(0), "1 KB");
    }

    #[test]
    fn status_round_trips_through_ipc() {
        let r = Release { version: "0.2.3".into(), date: "2026-12-28".into(), notes: "n".into(), size: 5, host: "h".into(), manual_only: false };
        let s = UpdateStatus { current: "0.2.2".into(), checks_on: true, phase: UpdatePhase::Downloading { release: r.clone(), done: 3 }, ..Default::default() };
        let back: UpdateStatus = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back, s);
        assert_eq!(back.release(), Some(&r));
    }
}
