//! In-app file and folder picker for mod settings (a player's file, a recorder's folder).

use std::path::{Path, PathBuf};

use apricott_common::paths;

use crate::state::AppState;

// recent picks, kept with the other GUI settings
const RECENT_FILE: &str = ".recent";
const MAX_RECENT: usize = 10;

/// An open picker for one mod module's file or folder setting.
pub struct Picker {
    uid: u64,
    setting: String,
    folder: bool,
    dir: PathBuf,
    path_text: String,
    chosen: Option<PathBuf>,
    // the folder's entries, read when it changes
    listing: Option<(PathBuf, Vec<Entry>)>,
    // recent picks, read when the picker opens
    recents: Vec<PathBuf>,
    // the folder's free space, read when it changes and every few seconds
    free: Option<(PathBuf, std::time::Instant, String)>,
}

#[derive(Clone)]
struct Entry {
    name: String,
    is_dir: bool,
}

impl Picker {
    /// Start in the folder of `current` (or the music folder).
    pub fn new(uid: u64, setting: &str, folder: bool, current: &str) -> Self {
        let cur = Path::new(current);
        let dir = if folder && cur.is_dir() {
            cur.to_path_buf()
        } else {
            cur.parent().filter(|d| !current.is_empty() && d.is_dir()).map(Path::to_path_buf).unwrap_or_else(start_dir)
        };
        let chosen = (!folder && cur.is_file()).then(|| cur.to_path_buf());
        let path_text = chosen.as_deref().unwrap_or(&dir).display().to_string();
        Self { uid, setting: setting.to_string(), folder, dir, path_text, chosen, listing: None, recents: recent(folder), free: None }
    }

    fn go(&mut self, dir: PathBuf) {
        self.path_text = dir.display().to_string();
        self.dir = dir;
        self.chosen = None;
    }

    // what Open would use
    fn result(&self) -> Option<PathBuf> {
        if self.folder {
            self.dir.is_dir().then(|| self.dir.clone())
        } else {
            self.chosen.clone().filter(|p| p.is_file())
        }
    }
}

// the XDG music folder, else ~/Music, else home
fn start_dir() -> PathBuf {
    let home = paths::expand_home("~");
    [paths::music_dir(), home.join("Music")].into_iter().find(|d| d.is_dir()).unwrap_or(home)
}

// files a player can open
fn is_audio(name: &str) -> bool {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    apricott_mod::files::SAMPLE_EXTS.contains(&ext.as_str())
}

// shown in the list: folders, plus audio files when picking a file
fn shown(name: &str, is_dir: bool, folder: bool) -> bool {
    !name.starts_with('.') && (is_dir || (!folder && is_audio(name)))
}

fn read_dir(dir: &Path, folder: bool) -> Vec<Entry> {
    let mut out: Vec<Entry> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| {
                    let name = e.file_name().to_string_lossy().into_owned();
                    // follows links, so a linked folder is a folder
                    let is_dir = e.path().is_dir();
                    shown(&name, is_dir, folder).then_some(Entry { name, is_dir })
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    out
}

// Free space on the disk holding `dir`, like "120 GB free".
fn free_space(dir: &Path) -> Option<String> {
    paths::free_space(dir).map(|b| format!("{} free", paths::free_text(b)))
}

// ---- recent ----

fn recent(folder: bool) -> Vec<PathBuf> {
    let key = if folder { "folder=" } else { "file=" };
    let text = std::fs::read_to_string(apricott_common::profile::profiles_dir().join(RECENT_FILE)).unwrap_or_default();
    text.lines().filter_map(|l| l.strip_prefix(key)).map(PathBuf::from).collect()
}

fn remember(path: &Path, folder: bool) {
    let mut files = recent(false);
    let mut folders = recent(true);
    let list = if folder { &mut folders } else { &mut files };
    list.retain(|p| p != path);
    list.insert(0, path.to_path_buf());
    list.truncate(MAX_RECENT);
    let mut text = String::new();
    for p in &files {
        text.push_str(&format!("file={}\n", p.display()));
    }
    for p in &folders {
        text.push_str(&format!("folder={}\n", p.display()));
    }
    apricott_common::profile::write_setting(RECENT_FILE, &text);
}

// ---- window ----

pub fn draw(ctx: &egui::Context, state: &mut AppState) {
    let Some(mut pick) = state.file_pick.take() else { return };
    let mut open = true;
    let mut done: Option<Option<PathBuf>> = None;
    if pick.listing.as_ref().is_none_or(|(d, _)| *d != pick.dir) {
        pick.listing = Some((pick.dir.clone(), read_dir(&pick.dir, pick.folder)));
    }
    if pick.folder && pick.free.as_ref().is_none_or(|(d, at, _)| *d != pick.dir || at.elapsed() > std::time::Duration::from_secs(5)) {
        let text = free_space(&pick.dir).unwrap_or_else(|| "Free space unknown".into());
        pick.free = Some((pick.dir.clone(), std::time::Instant::now(), text));
    }
    // borrowed for this frame, put back below while the folder stays the same
    let (listed, entries) = pick.listing.take().unwrap_or_default();
    let title = if pick.folder { "Choose a folder" } else { "Choose a file" };
    egui::Window::new(title)
        .id(egui::Id::new("mod_file_pick"))
        .open(&mut open)
        .collapsible(false)
        .resizable(true)
        .default_size([520.0, 420.0])
        .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                if ui.button("Up").clicked() {
                    if let Some(up) = pick.dir.parent() {
                        let up = up.to_path_buf();
                        pick.go(up);
                    }
                }
                let edit = ui.add(egui::TextEdit::singleline(&mut pick.path_text).desired_width(ui.available_width()));
                if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    let typed = paths::expand_home(pick.path_text.trim());
                    if typed.is_dir() {
                        pick.go(typed);
                    } else if !pick.folder && typed.is_file() {
                        pick.chosen = Some(typed);
                    }
                }
            });
            let recents = pick.recents.clone();
            if !recents.is_empty() {
                ui.add_space(4.0);
                ui.menu_button("Recent", |ui| {
                    for p in &recents {
                        if ui.button(p.display().to_string()).clicked() {
                            if pick.folder || p.is_dir() {
                                pick.go(p.clone());
                            } else if let Some(d) = p.parent() {
                                pick.go(d.to_path_buf());
                                pick.chosen = Some(p.clone());
                                pick.path_text = p.display().to_string();
                            }
                            ui.close_menu();
                        }
                    }
                });
            }
            ui.separator();
            let footer = if pick.folder { 70.0 } else { 40.0 };
            egui::ScrollArea::vertical()
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                .max_height((ui.available_height() - footer).max(80.0))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if entries.is_empty() {
                        ui.label(egui::RichText::new(if pick.folder { "No folders here" } else { "No folders or audio files here" }).color(egui::Color32::from_gray(120)));
                    }
                    for e in &entries {
                        let path = pick.dir.join(&e.name);
                        let text = if e.is_dir { format!("{}/", e.name) } else { e.name.clone() };
                        let resp = ui.selectable_label(pick.chosen.as_deref() == Some(path.as_path()), text);
                        if e.is_dir && resp.clicked() {
                            pick.go(path);
                        } else if !e.is_dir && resp.double_clicked() {
                            done = Some(Some(path));
                        } else if !e.is_dir && resp.clicked() {
                            pick.path_text = path.display().to_string();
                            pick.chosen = Some(path);
                        }
                    }
                });
            ui.separator();
            if pick.folder {
                // where recordings will go, and room for them
                ui.label(format!("Folder: {}", pick.dir.display()));
                ui.label(pick.free.as_ref().map(|(_, _, t)| t.as_str()).unwrap_or(""));
            }
            ui.horizontal(|ui| {
                let result = pick.result();
                let label = if pick.folder { "Choose" } else { "Open" };
                if ui.add_enabled(result.is_some(), egui::Button::new(label)).clicked() {
                    done = Some(result);
                }
                if ui.button("Cancel").clicked() {
                    done = Some(None);
                }
            });
        });
    if pick.dir == listed {
        pick.listing = Some((listed, entries));
    }
    match done {
        Some(Some(path)) => {
            remember(&path, pick.folder);
            state.set_mod_setting(pick.uid, &pick.setting, &path.to_string_lossy());
        }
        Some(None) => {}
        None if open => state.file_pick = Some(pick),
        None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_folders_and_audio_files_only() {
        assert!(shown("Music", true, false));
        assert!(shown("song.FLAC", false, false));
        assert!(shown("a.ogg", false, false) && shown("b.oga", false, false) && shown("c.mp3", false, false) && shown("d.wav", false, false));
        assert!(!shown("notes.txt", false, false));
        assert!(!shown("song.m4a", false, false));
        assert!(!shown(".hidden", true, false));
        // a folder picker shows folders only
        assert!(!shown("song.wav", false, true));
        assert!(shown("Recordings", true, true));
    }

    #[test]
    fn starts_where_the_setting_points() {
        let fixtures = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../modkit-tests/fixtures/good"));
        let svg = fixtures.join("test.with-art/art/panel.svg");
        let p = Picker::new(1, "file", false, &svg.to_string_lossy());
        assert_eq!(p.dir, fixtures.join("test.with-art/art"));
        // not an audio file, but it is what the setting holds
        assert_eq!(p.result(), Some(svg));
        let f = Picker::new(1, "folder", true, &fixtures.to_string_lossy());
        assert_eq!(f.result(), Some(fixtures.clone()));
        assert!(free_space(&fixtures).is_some_and(|t| t.ends_with("free")));
        let names: Vec<String> = read_dir(&fixtures, true).into_iter().map(|e| e.name).collect();
        assert!(names.windows(2).all(|w| w[0].to_lowercase() <= w[1].to_lowercase()), "{names:?}");
        assert!(names.iter().any(|n| n == "test.with-art"));
        assert!(read_dir(&fixtures.join("test.with-art/art"), false).is_empty());
    }

}
