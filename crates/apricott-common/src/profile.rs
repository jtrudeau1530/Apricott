use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Default)]
pub struct Profile {
    pub name: String,
    pub slot_count: usize,
    #[serde(default = "default_row_count")]
    pub row_count: usize,
    pub next_cable_color: usize,
    pub modules: Vec<ProfileModule>,
    pub cables: Vec<ProfileCable>,
    /// The default patch was added once; never re-added after it is removed.
    #[serde(default)]
    pub default_patch_added: bool,
    /// Module width the positions were saved with (older racks used 64).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub module_w: Option<i32>,
    /// Canvas decor JSON (GUI-owned, opaque to the service).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub decor: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct ProfileModule {
    pub type_name: String,
    pub slot_index: usize,
    /// Device (node.name or "default") or app matcher the module is bound to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_name: Option<String>,
    /// Friendly name of the chosen app, shown while it is closed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_label: Option<String>,
    /// Port chosen on the card (Hardware Input).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_port: Option<String>,
    /// Permanent id and canvas position. Older profiles have only slot_index.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uid: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pos: Option<[i32; 2]>,
    /// Canvas size of a mod's module, so its space stays taken while the mod is missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<[i32; 2]>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct ProfileCable {
    pub from_slot: usize,
    pub from_jack_id: u8,
    pub to_slot: usize,
    pub to_jack_id: u8,
    pub color_index: usize,
    /// The modules' uids (older profiles use the slots).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_uid: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_uid: Option<u64>,
}

impl Profile {
    /// uid of a profile module (old profiles: derived from its slot).
    pub fn module_uid(m: &ProfileModule) -> u64 {
        m.uid.unwrap_or(m.slot_index as u64 + 1)
    }
    /// Canvas position of a profile module (old profiles: laid out from the rack slot).
    pub fn module_pos(&self, m: &ProfileModule) -> [i32; 2] {
        if let Some(p) = m.pos {
            // saved with narrower modules: spread out to keep the arrangement
            let saved_w = self.module_w.unwrap_or(64);
            if saved_w != crate::module::MODULE_W {
                let x = p[0] as f32 * crate::module::MODULE_W as f32 / saved_w as f32;
                return crate::module::snap([x, p[1] as f32]);
            }
            return p;
        }
        m.pos.unwrap_or_else(|| {
            let cols = self.slot_count.max(1);
            let (col, row) = ((m.slot_index % cols) as i32, (m.slot_index / cols) as i32);
            [col * crate::module::MODULE_W, row * (crate::module::MODULE_H + crate::module::GRID)]
        })
    }
    /// The decor JSON, spread in x like the modules if saved with narrower modules.
    pub fn decor_json(&self) -> String {
        let saved_w = self.module_w.unwrap_or(64);
        if saved_w == crate::module::MODULE_W || self.decor.trim().is_empty() {
            return self.decor.clone();
        }
        let k = crate::module::MODULE_W as f64 / saved_w as f64;
        let Ok(mut v) = serde_json::from_str::<serde_json::Value>(&self.decor) else { return self.decor.clone() };
        let sx = |x: f64| crate::module::snap([(x * k) as f32, 0.0])[0] as f64;
        for list in ["areas", "boards"] {
            for r in v.get_mut(list).and_then(|a| a.as_array_mut()).into_iter().flatten() {
                let rect = r.get_mut("rect").and_then(|x| x.as_array_mut());
                if let Some(rect) = rect.filter(|r| r.len() == 4) {
                    let (x, w) = (rect[0].as_f64().unwrap_or(0.0), rect[2].as_f64().unwrap_or(0.0));
                    let (x0, x1) = (sx(x), sx(x + w));
                    rect[0] = serde_json::json!(x0 as i64);
                    rect[2] = serde_json::json!((x1 - x0) as i64);
                }
            }
        }
        for c in v.get_mut("clips").and_then(|a| a.as_array_mut()).into_iter().flatten() {
            if let Some(p) = c.get_mut("pos").and_then(|x| x.as_array_mut()).filter(|p| p.len() == 2) {
                p[0] = serde_json::json!(sx(p[0].as_f64().unwrap_or(0.0)) as i64);
            }
        }
        for l in v.get_mut("loose").and_then(|a| a.as_array_mut()).into_iter().flatten() {
            if let Some(p) = l.get_mut("at").and_then(|x| x.as_array_mut()).filter(|p| p.len() == 2) {
                p[0] = serde_json::json!(p[0].as_f64().unwrap_or(0.0) * k);
            }
        }
        v.to_string()
    }

    /// The (from, to) module uids of a cable.
    pub fn cable_uids(c: &ProfileCable) -> (u64, u64) {
        (c.from_uid.unwrap_or(c.from_slot as u64 + 1), c.to_uid.unwrap_or(c.to_slot as u64 + 1))
    }
}

fn default_row_count() -> usize {
    2
}

// ---- profiles dir ----

static PROFILES_DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Files in the profiles dir that are GUI settings, not racks.
pub const SETTINGS_FILES: [&str; 2] = ["ui_sounds.toml", "cable_tweaks.toml"];

/// Where racks and GUI settings live: $APRICOTT_PROFILES_DIR, else
/// $XDG_DATA_HOME/apricott/profiles (~/.local/share/apricott/profiles).
pub fn profiles_dir() -> PathBuf {
    PROFILES_DIR
        .get_or_init(|| {
            if let Some(d) = std::env::var_os("APRICOTT_PROFILES_DIR").filter(|d| !d.is_empty()) {
                let dir = PathBuf::from(d);
                ensure_dir(&dir);
                return dir;
            }
            let Some(dir) = xdg_profiles_dir() else {
                log::warn!("no $XDG_DATA_HOME or $HOME: keeping profiles in ./profiles");
                ensure_dir(Path::new("profiles"));
                return PathBuf::from("profiles");
            };
            ensure_dir(&dir);
            migrate_legacy(Path::new("profiles"), &dir);
            dir
        })
        .clone()
}

fn xdg_profiles_dir() -> Option<PathBuf> {
    let data = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").filter(|h| !h.is_empty()).map(|h| PathBuf::from(h).join(".local/share")))?;
    Some(data.join("apricott").join("profiles"))
}

fn ensure_dir(dir: &Path) {
    if let Err(e) = std::fs::create_dir_all(dir) {
        log::error!("can't create profiles dir {}: {}", dir.display(), crate::paths::io_cause(&e));
    }
}

/// Rack files (.toml, not GUI settings) in a dir.
fn rack_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|x| x == "toml"))
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| !n.starts_with('.') && !SETTINGS_FILES.contains(&n)))
        .collect()
}

/// One-time copy of racks and settings from an old ./profiles into an empty `new`.
/// Never moves or deletes anything. Returns the files copied.
pub fn migrate_legacy(legacy: &Path, new: &Path) -> Vec<PathBuf> {
    let same = match (std::fs::canonicalize(legacy), std::fs::canonicalize(new)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    };
    if same || !rack_files(new).is_empty() || rack_files(legacy).is_empty() {
        return Vec::new();
    }
    let Ok(entries) = std::fs::read_dir(legacy) else { return Vec::new() };
    let mut copied = Vec::new();
    for path in entries.flatten().map(|e| e.path()) {
        let Some(name) = path.file_name().and_then(|n| n.to_str()).map(str::to_string) else { continue };
        let wanted = path.is_file()
            && !name.ends_with(".tmp")
            && (name.ends_with(".toml") || matches!(name.as_str(), ".active" | ".default" | ".catalog"));
        let dest = new.join(&name);
        if !wanted || dest.exists() {
            continue;
        }
        // copy to a temp name, then rename: never a half-written rack
        let tmp = new.join(format!(".{name}.migrate.tmp"));
        match std::fs::copy(&path, &tmp).and_then(|_| std::fs::rename(&tmp, &dest)) {
            Ok(()) => copied.push(dest),
            Err(e) => {
                let _ = std::fs::remove_file(&tmp);
                log::error!("can't copy {} to {}: {}", path.display(), dest.display(), crate::paths::io_cause(&e));
            }
        }
    }
    if !copied.is_empty() {
        let legacy_abs = std::fs::canonicalize(legacy).unwrap_or_else(|_| legacy.to_path_buf());
        log::info!(
            "copied {} profile files from {} to {} (the originals are untouched)",
            copied.len(),
            legacy_abs.display(),
            new.display()
        );
    }
    copied
}

pub fn sanitize_filename(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_alphanumeric() || *c == '-' || *c == '_' || *c == ' ')
        .collect::<String>()
        .trim()
        .to_string()
}

pub fn list_profiles() -> Vec<String> {
    let dir = profiles_dir();
    let mut names = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("toml") {
                // settings files beside the racks aren't racks
                if let Some(stem) = path.file_stem().and_then(|s| s.to_str()).filter(|s| !matches!(*s, "ui_sounds" | "cable_tweaks")) {
                    names.push(stem.to_string());
                }
            }
        }
    }
    names.sort();
    names
}

pub fn get_default_profile() -> Option<String> {
    let path = profiles_dir().join(".default");
    std::fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// The profile last in use, so routing survives a restart with no default marked.
pub fn get_active_profile() -> Option<String> {
    std::fs::read_to_string(profiles_dir().join(".active"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub fn set_active_profile(name: &str) {
    write_setting(".active", name);
}

pub fn set_default_profile(name: &str) {
    write_setting(".default", name);
}

/// Write a small file in the profiles dir; failures are logged with path and cause.
pub fn write_setting(file: &str, content: &str) -> bool {
    let path = profiles_dir().join(file);
    match std::fs::write(&path, content) {
        Ok(()) => true,
        Err(e) => {
            log::error!("can't write {}: {}", path.display(), crate::paths::io_cause(&e));
            false
        }
    }
}

pub fn clear_default_profile() {
    let path = profiles_dir().join(".default");
    std::fs::remove_file(path).ok();
}

impl Profile {
    pub fn save_to_file(&self) -> Result<(), String> {
        let dir = profiles_dir();
        let filename = sanitize_filename(&self.name);
        if filename.is_empty() {
            return Err("Profile name is empty".to_string());
        }
        let path = dir.join(format!("{filename}.toml"));
        let content =
            toml::to_string_pretty(self).map_err(|e| format!("Serialize error: {e}"))?;
        // temp file then rename, so a crash mid-save never leaves a truncated profile
        let tmp = dir.join(format!(".{filename}.toml.tmp"));
        let cant = |p: &Path, e: std::io::Error| format!("can't write {}: {}", p.display(), crate::paths::io_cause(&e));
        std::fs::write(&tmp, content).map_err(|e| cant(&path, e))?;
        std::fs::rename(&tmp, &path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            cant(&path, e)
        })?;
        log::info!("Saved profile to {}", path.display());
        Ok(())
    }

    pub fn load_from_file(path: &std::path::Path) -> Result<Profile, String> {
        let content =
            std::fs::read_to_string(path).map_err(|e| format!("can't read {}: {}", path.display(), crate::paths::io_cause(&e)))?;
        toml::from_str(&content).map_err(|e| format!("can't parse {}: {e}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn module_port_round_trips() {
        let m = ProfileModule {
            type_name: "Hardware Input".into(),
            slot_index: 0,
            device_name: Some("alsa_input.card".into()),
            device_label: None,
            device_port: Some("analog-input-linein".into()),
            uid: Some(7),
            pos: Some([0, 0]),
            size: None,
        };
        let text = toml::to_string(&m).unwrap();
        assert!(text.contains("device_port = \"analog-input-linein\""));
        let back: ProfileModule = toml::from_str(&text).unwrap();
        assert_eq!(back.device_port.as_deref(), Some("analog-input-linein"));
        // racks saved before ports load with none
        let old: ProfileModule = toml::from_str("type_name = \"Hardware Input\"\nslot_index = 0\ndevice_name = \"alsa_input.card\"\n").unwrap();
        assert_eq!(old.device_port, None);
    }

    #[test]
    fn legacy_racks_are_copied_once() {
        let base = std::env::temp_dir().join(format!("apricott-migrate-{}", std::process::id()));
        let (old, new) = (base.join("old"), base.join("new"));
        std::fs::create_dir_all(&old).unwrap();
        std::fs::create_dir_all(&new).unwrap();
        for (f, c) in [("Main.toml", "rack"), (".active", "Main"), (".default", "Main"), (".catalog", "category = 1"), ("ui_sounds.toml", "x"), (".Main.toml.tmp", "partial")] {
            std::fs::write(old.join(f), c).unwrap();
        }
        // a settings file alone doesn't count as racks, and is kept
        std::fs::write(new.join("ui_sounds.toml"), "mine").unwrap();
        let copied = migrate_legacy(&old, &new);
        assert_eq!(copied.len(), 4);
        assert_eq!(std::fs::read_to_string(new.join("Main.toml")).unwrap(), "rack");
        assert_eq!(std::fs::read_to_string(new.join("ui_sounds.toml")).unwrap(), "mine");
        assert!(!new.join(".Main.toml.tmp").exists());
        assert!(old.join("Main.toml").exists(), "originals stay");
        // racks there now: nothing more is copied
        std::fs::write(old.join("Other.toml"), "rack2").unwrap();
        assert!(migrate_legacy(&old, &new).is_empty());
        // same dir: nothing
        assert!(migrate_legacy(&new, &new).is_empty());
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn decor_spreads_with_wider_modules() {
        let p = Profile {
            module_w: Some(96),
            decor: r#"{"areas":[{"rect":[96,0,240,288]}],"boards":[],"clips":[{"pos":[32,200],"slots":2}],"loose":[{"at":[100.0,50.0]}]}"#.into(),
            ..Default::default()
        };
        let v: serde_json::Value = serde_json::from_str(&p.decor_json()).unwrap();
        let k = crate::module::MODULE_W as f64 / 96.0;
        assert_eq!(v["areas"][0]["rect"][0].as_f64().unwrap(), crate::module::snap([(96.0 * k) as f32, 0.0])[0] as f64);
        assert!(v["areas"][0]["rect"][2].as_f64().unwrap() >= 240.0 * k - 16.0);
        assert_eq!(v["loose"][0]["at"][0].as_f64().unwrap(), 100.0 * k);
        // same width: untouched
        let same = Profile { module_w: Some(crate::module::MODULE_W), decor: "{\"x\":1}".into(), ..Default::default() };
        assert_eq!(same.decor_json(), "{\"x\":1}");
    }
}
