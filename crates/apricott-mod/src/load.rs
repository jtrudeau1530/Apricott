//! Loading installed mods and turning them into Apricott module types.

use std::path::{Path, PathBuf};

use apricott_common::jack::{JackDef, JackKind, SignalKind};
use apricott_common::module::{AudioKind, ModuleType, MODULE_W, PANEL_ART_W};

use crate::art::ArtIndex;
use crate::layout::PanelLayout;
use crate::manifest::{Dir, Manifest, Signal};
use crate::validate::{self, Context, Problem, Severity};

/// A mod that loaded, with everything the GUI and the service need.
#[derive(Clone)]
pub struct LoadedMod {
    pub manifest: Manifest,
    pub dir: PathBuf,
    pub module_type: ModuleType,
    pub layout: PanelLayout,
    pub art: ArtIndex,
    /// Warnings (a loaded mod has no errors).
    pub problems: Vec<Problem>,
}

impl LoadedMod {
    pub fn id(&self) -> &str {
        &self.manifest.info.id
    }

    /// Passthrough routes as (input jack, output jack).
    pub fn routes(&self) -> Vec<(u8, u8)> {
        self.manifest.routes.pass.iter().filter_map(|[a, b]| Some((u8::try_from(*a).ok()?, u8::try_from(*b).ok()?))).collect()
    }

    /// Does the mod run a DSP graph (and so need a node in the mod host)?
    pub fn has_dsp(&self) -> bool {
        self.manifest.dsp.as_ref().is_some_and(|d| !d.blocks.is_empty())
    }
}

/// A mod folder that didn't load.
#[derive(Clone, Debug)]
pub struct Broken {
    pub dir: PathBuf,
    /// The folder name (the id it should have).
    pub name: String,
    pub problems: Vec<Problem>,
}

impl Broken {
    /// One line for the notices: "Mod jason.foo could not load: mod.toml line 12: ...".
    pub fn notice(&self) -> String {
        let first = self.problems.iter().find(|p| p.is_error()).map(ToString::to_string).unwrap_or_default();
        let more = self.problems.iter().filter(|p| p.is_error()).count().saturating_sub(1);
        let more = if more > 0 { format!(" (and {more} more)") } else { String::new() };
        format!("Mod {} could not load: {first}{more}", self.name)
    }
}

/// Everything found in a mods dir.
#[derive(Clone, Default)]
pub struct Installed {
    pub mods: Vec<LoadedMod>,
    pub broken: Vec<Broken>,
}

/// Read, check and lay out the mod in `dir`. Its folder name must be its id.
pub fn load_dir(dir: &Path, ctx: &Context) -> Result<LoadedMod, Broken> {
    let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let broken = |problems: Vec<Problem>| Broken { dir: dir.to_path_buf(), name: name.clone(), problems };
    let checked = check_dir(dir, ctx, Severity::Warning);
    let mut problems = checked.problems;
    let Some(manifest) = checked.manifest else { return Err(broken(problems)) };
    if manifest.info.id != name {
        problems.push(Problem::error("mod.id", format!("\"{}\" doesn't match its folder \"{name}\"", manifest.info.id)));
    }
    if validate::has_errors(&problems) {
        return Err(broken(problems));
    }
    let art = checked.art;
    let layout = PanelLayout::new(&manifest, &art);
    let module_type = to_module_type(&manifest, dir);
    Ok(LoadedMod { manifest, dir: dir.to_path_buf(), module_type, layout, art, problems })
}

/// A package folder after checking.
pub struct Checked {
    pub manifest: Option<Manifest>,
    pub art: ArtIndex,
    pub problems: Vec<Problem>,
}

/// Parse and check a package folder: files, manifest and art.
pub fn check_dir(dir: &Path, ctx: &Context, unknown: Severity) -> Checked {
    let mut problems = crate::files::check(dir, unknown);
    let fail = |problems| Checked { manifest: None, art: ArtIndex::default(), problems };
    let path = dir.join("mod.toml");
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) => {
            problems.push(Problem::error("mod.toml", format!("can't read it: {}", apricott_common::paths::io_cause(&e))));
            return fail(problems);
        }
    };
    if text.len() as u64 > crate::files::MAX_MANIFEST_BYTES {
        // files::check reported the size
        return fail(problems);
    }
    let manifest = match Manifest::parse(&text) {
        Ok(m) => m,
        Err(e) => {
            let at = match e.line {
                Some(l) => format!("mod.toml line {l}"),
                None => "mod.toml".into(),
            };
            problems.push(Problem::error(at, e.message));
            return fail(problems);
        }
    };
    let (art, art_problems) = crate::art::scan(dir);
    problems.extend(art_problems);
    problems.extend(validate::validate(&manifest, ctx, Some(&art)));
    Checked { manifest: Some(manifest), art, problems }
}

/// Load every mod in `mods_dir` (names starting with `.` are skipped), sorted by id.
pub fn load_installed(mods_dir: &Path) -> Installed {
    let mut out = Installed::default();
    let Ok(entries) = std::fs::read_dir(mods_dir) else { return out };
    let ctx = Context::loader();
    let mut dirs: Vec<PathBuf> = entries
        .flatten()
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    for dir in dirs {
        match load_dir(&dir, &ctx) {
            Ok(m) => out.mods.push(m),
            Err(b) => out.broken.push(b),
        }
    }
    out
}

/// The module type Apricott places for a mod (`mod:<id>`), with the DATA port added.
pub fn to_module_type(m: &Manifest, dir: &Path) -> ModuleType {
    // jack x is authored in base px; module types keep it on the 64-wide art
    let to_art = PANEL_ART_W / MODULE_W as f32;
    let mut jack_defs: Vec<JackDef> = m
        .jacks
        .iter()
        .filter_map(|j| {
            let jack_id = u8::try_from(j.id).ok()?;
            let kind = match j.dir {
                Dir::In => JackKind::Input,
                Dir::Out => JackKind::Output,
            };
            let signal = match j.signal {
                Signal::Audio => SignalKind::Audio,
                Signal::Control => SignalKind::Control,
                Signal::Data => SignalKind::Data,
            };
            let jack_style = if kind == JackKind::Input { 1 } else { 2 };
            Some(JackDef { kind, label: j.label.clone(), offset: [j.x * to_art, j.y], jack_id, jack_style, signal })
        })
        .collect();
    jack_defs.push(JackDef {
        kind: JackKind::Output,
        label: String::new(),
        offset: [m.panel.width as f32 * to_art, 28.0],
        jack_id: apricott_common::control::DATA_JACK,
        jack_style: 2,
        signal: SignalKind::Data,
    });
    ModuleType {
        name: m.type_name(),
        title: m.info.title.clone(),
        description: m.info.description.clone(),
        asset_dir: dir.to_string_lossy().into_owned(),
        panel_sprite: String::new(),
        jack_defs,
        audio_kind: AudioKind::Mod,
        script_path: None,
        channels: 2,
        category: m.info.category.clone(),
        size: [m.panel.width, m.panel.height],
    }
}
