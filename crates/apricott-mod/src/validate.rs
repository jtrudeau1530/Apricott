//! Every rule a mod must follow, as a list of problems with where they are.

use std::collections::BTreeSet;

use serde::Serialize;

use crate::art::ArtIndex;
use crate::dsp;
use crate::manifest::{Control, ControlKind, Curve, Dir, Manifest, Param, ParamKind, Signal};
use crate::template;

/// Errors stop a mod from loading; warnings are shown and it loads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum Severity {
    Error,
    Warning,
}

/// One problem, `path` like `jacks[3].x`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Problem {
    pub severity: Severity,
    pub path: String,
    pub message: String,
}

impl Problem {
    pub fn error(path: impl Into<String>, message: impl Into<String>) -> Self {
        Self { severity: Severity::Error, path: path.into(), message: message.into() }
    }

    pub fn warning(path: impl Into<String>, message: impl Into<String>) -> Self {
        Self { severity: Severity::Warning, path: path.into(), message: message.into() }
    }

    pub fn is_error(&self) -> bool {
        self.severity == Severity::Error
    }
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.path.is_empty() { write!(f, "{}", self.message) } else { write!(f, "{}: {}", self.path, self.message) }
    }
}

/// Any errors in the list?
pub fn has_errors(problems: &[Problem]) -> bool {
    problems.iter().any(Problem::is_error)
}

/// What a mod is checked against.
#[derive(Clone, Debug)]
pub struct Context {
    /// The running Apricott, for `min_apricott`.
    pub apricott: semver::Version,
    /// Allow ids under `apricott.` (Apricott's own mods and installed copies).
    pub first_party: bool,
}

impl Default for Context {
    fn default() -> Self {
        Self { apricott: semver::Version::parse(crate::APRICOTT_VERSION).expect("crate version is semver"), first_party: false }
    }
}

impl Context {
    /// Loaders accept whatever was installed, reserved ids included.
    pub fn loader() -> Self {
        Self { first_party: true, ..Self::default() }
    }
}

/// Catalog sections a mod may name.
pub const CATEGORIES: &[&str] = &[
    "Inputs / Sources",
    "Outputs",
    "Processing",
    "Switches",
    "Control",
    "External Connections",
    "Generators",
    "Players / Recorders",
];

pub const MAX_PARAMS: usize = 64;
pub const MAX_JACKS: usize = 48;
pub const MAX_CONTROLS: usize = 64;
/// Jacks stay this far inside the panel edge.
pub const JACK_MARGIN: f32 = 6.0;
/// Closest two jack centres may be.
pub const JACK_SPACING: f32 = 14.0;
/// Longest text of a label control.
pub const MAX_LABEL_TEXT: usize = 32;
// Size of an LED for overlap checks.
const LED_SIZE: f32 = 8.0;

/// Is `id` a valid mod id (`jason.tone-generator`)?
pub fn valid_mod_id(id: &str) -> bool {
    let word = |w: &str| !w.is_empty() && w.split('-').all(|p| !p.is_empty() && p.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()));
    let parts: Vec<&str> = id.split('.').collect();
    (3..=64).contains(&id.len()) && parts.len() >= 2 && parts.iter().all(|p| word(p))
}

fn valid_param_id(id: &str) -> bool {
    let b = id.as_bytes();
    !b.is_empty() && b.len() <= 24 && b[0].is_ascii_lowercase() && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_')
}

fn valid_control_id(id: &str) -> bool {
    let b = id.as_bytes();
    !b.is_empty() && b.len() <= 32 && b[0].is_ascii_lowercase() && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_' || *c == b'-')
}

fn printable(s: &str) -> bool {
    !s.chars().any(char::is_control)
}

/// Check a manifest. With `art`, art references and sizes are checked too.
pub fn validate(m: &Manifest, ctx: &Context, art: Option<&ArtIndex>) -> Vec<Problem> {
    let mut v = V { m, p: Vec::new() };
    v.info(ctx);
    v.panel(art);
    v.params();
    v.jacks();
    v.controls(art);
    v.routes();
    v.p.extend(dsp::check(m));
    v.p
}

struct V<'a> {
    m: &'a Manifest,
    p: Vec<Problem>,
}

impl V<'_> {
    fn err(&mut self, path: impl Into<String>, msg: impl Into<String>) {
        self.p.push(Problem::error(path, msg));
    }

    fn warn(&mut self, path: impl Into<String>, msg: impl Into<String>) {
        self.p.push(Problem::warning(path, msg));
    }

    // ---- [mod] ----

    fn info(&mut self, ctx: &Context) {
        let i = &self.m.info;
        if !valid_mod_id(&i.id) {
            self.err("mod.id", format!("\"{}\": ids look like name.mod-name (a-z, 0-9, - between words, dots between parts, 3..64)", i.id));
        } else if i.id.starts_with(crate::RESERVED_PREFIX) && !ctx.first_party {
            self.err("mod.id", format!("ids starting with \"{}\" are kept for Apricott's own mods", crate::RESERVED_PREFIX));
        }
        let n = i.title.chars().count();
        if !(1..=24).contains(&n) || !printable(&i.title) || i.title.trim().is_empty() {
            self.err("mod.title", "must be 1..24 printable characters");
        }
        let n = i.author.chars().count();
        if !(1..=48).contains(&n) || !printable(&i.author) || i.author.trim().is_empty() {
            self.err("mod.author", "must be 1..48 printable characters");
        }
        if i.description.chars().count() > 200 {
            self.err("mod.description", "is longer than 200 characters");
        }
        if semver::Version::parse(&i.version).is_err() {
            self.err("mod.version", format!("\"{}\" isn't a version like 1.0.0", i.version));
        }
        if let Some(min) = &i.min_apricott {
            match semver::Version::parse(min) {
                Err(_) => self.err("mod.min_apricott", format!("\"{min}\" isn't a version like 0.2.2")),
                Ok(min) if min > ctx.apricott => self.err("mod.min_apricott", format!("needs Apricott {min} or newer")),
                Ok(_) => {}
            }
        }
        if !i.category.is_empty() && !CATEGORIES.contains(&i.category.as_str()) {
            self.warn("mod.category", format!("unknown category \"{}\", shown under Other", i.category));
        }
    }

    // ---- [panel] ----

    fn panel(&mut self, art: Option<&ArtIndex>) {
        let pn = &self.m.panel;
        let grid = apricott_common::module::GRID;
        let (min, max) = (apricott_common::module::MIN_MODULE_SIZE, apricott_common::module::MAX_MODULE_SIZE);
        if pn.width % grid != 0 || !(min[0]..=max[0]).contains(&pn.width) {
            self.err("panel.width", format!("{} must be a multiple of {grid} in {}..{}", pn.width, min[0], max[0]));
        }
        if pn.height % grid != 0 || !(min[1]..=max[1]).contains(&pn.height) {
            self.err("panel.height", format!("{} must be a multiple of {grid} in {}..{}", pn.height, min[1], max[1]));
        }
        match (&pn.art, pn.nine_slice) {
            (None, Some(_)) => self.err("panel.nine_slice", "nine_slice needs panel art"),
            (Some(name), slice) => {
                if !crate::art::valid_name(name) {
                    self.err("panel.art", format!("\"{name}\" isn't an asset name"));
                } else if let Some(art) = art {
                    match art.get(name) {
                        None => self.warn("panel.art", format!("art/{name}.svg not found, the built-in faceplate is used")),
                        Some(b) => match slice {
                            None if (b.w - pn.width as f32).abs() > 0.01 || (b.h - pn.height as f32).abs() > 0.01 => self.err(
                                "panel.art",
                                format!("art is {}x{} but the panel is {}x{}; make them equal or set nine_slice", b.w, b.h, pn.width, pn.height),
                            ),
                            Some([l, t, r, bt]) if !(inset(l) && inset(t) && inset(r) && inset(bt)) || l + r >= b.w || t + bt >= b.h => {
                                self.err("panel.nine_slice", format!("insets leave no centre in the {}x{} art", b.w, b.h));
                            }
                            _ => {}
                        },
                    }
                } else if let Some([l, t, r, b]) = slice {
                    if !(inset(l) && inset(t) && inset(r) && inset(b)) {
                        self.err("panel.nine_slice", "insets must be numbers 0 or more");
                    }
                }
            }
            (None, None) => {}
        }
        if let Some(t) = pn.lcd_text.clone() {
            self.template("panel.lcd_text", &t);
        }
    }

    // ---- text templates ----

    fn template(&mut self, path: &str, t: &str) {
        let pieces = match template::parse(t) {
            Ok(p) => p,
            Err(e) => return self.err(path, e),
        };
        let blocks = dsp::resolve(self.m);
        for piece in pieces {
            let template::Piece::Field(f) = piece else { continue };
            if f == "title" {
                continue;
            }
            if self.m.param(f).is_some() {
                continue;
            }
            if let Some((b, key)) = f.split_once('.') {
                match blocks.get(b) {
                    Some(r) if r.spec.all_status().any(|s| s == key) => continue,
                    Some(r) => {
                        let keys: Vec<&str> = r.spec.all_status().collect();
                        let known = if keys.is_empty() { "none".to_string() } else { keys.join(", ") };
                        self.err(path, format!("{{{f}}}: {} blocks have no status \"{key}\" ({known})", r.spec.name));
                        continue;
                    }
                    None => {}
                }
            }
            self.err(path, format!("unknown field {{{f}}}"));
        }
        let missing = template::missing_glyphs(t);
        if !missing.is_empty() {
            let list: String = missing.into_iter().collect();
            self.warn(path, format!("the LCD can't draw \"{list}\""));
        }
    }

    // ---- [[params]] ----

    fn params(&mut self) {
        if self.m.params.len() > MAX_PARAMS {
            self.err("params", format!("{} params, at most {MAX_PARAMS}", self.m.params.len()));
        }
        let mut seen = BTreeSet::new();
        for (i, p) in self.m.params.iter().enumerate() {
            let at = format!("params[{i}]");
            if !valid_param_id(&p.id) {
                self.err(format!("{at}.id"), format!("\"{}\": param ids are a-z, 0-9 and _, starting with a letter, up to 24", p.id));
            }
            if !seen.insert(p.id.as_str()) {
                self.err(format!("{at}.id"), format!("param \"{}\" is declared twice", p.id));
            }
            if p.label.chars().count() > 24 || !printable(&p.label) {
                self.err(format!("{at}.label"), "labels are up to 24 printable characters");
            }
            self.param(p, &at);
        }
    }

    fn param(&mut self, p: &Param, at: &str) {
        let number_fields = p.min.is_some() || p.max.is_some() || p.curve.is_some() || p.unit.is_some() || p.digits.is_some() || p.step.is_some() || p.min_off.is_some();
        let kinds = [p.setting == Some(true), p.toggle == Some(true), p.choices.is_some()].iter().filter(|k| **k).count();
        if kinds > 1 || (kinds == 1 && number_fields) {
            self.err(at, "a param is one of: number (min/max), choices, toggle or setting");
            return;
        }
        if p.kind.is_some() && p.setting != Some(true) {
            self.err(format!("{at}.kind"), "kind is only for settings (setting = true)");
        }
        if let Some(ms) = p.smooth_ms {
            if !(0.0..=500.0).contains(&ms) {
                self.err(format!("{at}.smooth_ms"), "smooth_ms must be 0..500");
            }
        }
        let default = p.default.as_ref();
        match p.kind() {
            ParamKind::Number => {
                let (Some(min), Some(max)) = (p.min, p.max) else {
                    self.err(at, "a number param needs min and max");
                    return;
                };
                if !min.is_finite() || !max.is_finite() || min >= max {
                    self.err(format!("{at}.max"), "min must be below max");
                    return;
                }
                match default {
                    None => {}
                    Some(d) => match crate::manifest::num(d) {
                        Some(d) if (min..=max).contains(&d) => {}
                        Some(d) if d == f64::NEG_INFINITY && p.min_off == Some(true) => {}
                        Some(d) => self.err(format!("{at}.default"), format!("{d} is outside {min}..{max}")),
                        None => self.err(format!("{at}.default"), "default must be a number"),
                    },
                }
                if p.curve() == Curve::Log && min <= 0.0 {
                    self.err(format!("{at}.curve"), "a log curve needs min above 0");
                }
                if p.min_off == Some(true) && p.curve() != Curve::Db {
                    self.err(format!("{at}.min_off"), "min_off is only for db params");
                }
                if p.unit.as_ref().is_some_and(|u| u.chars().count() > 4 || !printable(u)) {
                    self.err(format!("{at}.unit"), "unit must be up to 4 characters");
                }
                if p.digits.is_some_and(|d| d > 3) {
                    self.err(format!("{at}.digits"), "digits must be 0..3");
                }
                if p.step.is_some_and(|s| s.is_nan() || s <= 0.0) {
                    self.err(format!("{at}.step"), "step must be above 0");
                }
            }
            ParamKind::Enum => {
                let choices = p.choices.as_deref().unwrap_or_default();
                if !(2..=16).contains(&choices.len()) {
                    self.err(format!("{at}.choices"), "2..16 choices");
                }
                for (k, c) in choices.iter().enumerate() {
                    if c.is_empty() || c.chars().count() > 8 || !printable(c) {
                        self.err(format!("{at}.choices[{k}]"), "choices are 1..8 characters");
                    }
                }
                self.whole_default(default, choices.len().saturating_sub(1), at);
            }
            ParamKind::Toggle => self.whole_default(default, 1, at),
            ParamKind::Setting(_) => {
                if p.kind.is_none() {
                    self.err(format!("{at}.kind"), "a setting needs kind = \"file\", \"folder\" or \"text\"");
                }
                if default.is_some_and(|d| !d.is_str()) {
                    self.err(format!("{at}.default"), "a setting's default is text");
                }
            }
        }
    }

    fn whole_default(&mut self, d: Option<&toml::Value>, max: usize, at: &str) {
        match d {
            None => {}
            Some(toml::Value::Integer(n)) if (0..=max as i64).contains(n) => {}
            Some(_) => self.err(format!("{at}.default"), format!("default must be a whole number 0..{max}")),
        }
    }

    // ---- [[jacks]] ----

    fn jacks(&mut self) {
        let m = self.m;
        if m.jacks.len() > MAX_JACKS {
            self.err("jacks", format!("{} jacks, at most {MAX_JACKS}", m.jacks.len()));
        }
        let (w, h) = (m.panel.width as f32, m.panel.height as f32);
        let mut seen = BTreeSet::new();
        let (dsp_in, dsp_out) = dsp::dsp_jacks(m);
        let routed: BTreeSet<u32> = m.routes.pass.iter().flatten().copied().collect();
        let blocks = dsp::resolve(m);
        for (i, j) in m.jacks.iter().enumerate() {
            let at = format!("jacks[{i}]");
            if j.id == apricott_common::control::DATA_JACK as u32 {
                self.err(format!("{at}.id"), "jack 200 is the automatic DATA port, don't declare it");
            } else if !(1..=199).contains(&j.id) {
                self.err(format!("{at}.id"), format!("{} must be 1..199", j.id));
            }
            if !seen.insert(j.id) {
                self.err(format!("{at}.id"), format!("jack {} is declared twice", j.id));
            }
            if j.label.chars().count() > 8 || !printable(&j.label) {
                self.err(format!("{at}.label"), "labels are up to 8 characters");
            }
            // written so NaN is outside too
            if !((JACK_MARGIN..=w - JACK_MARGIN).contains(&j.x) && (JACK_MARGIN..=h - JACK_MARGIN).contains(&j.y)) {
                self.err(format!("{at}.x"), format!("jack {} at ({}, {}) must be {JACK_MARGIN} px inside the {w}x{h} panel", j.id, j.x, j.y));
            }
            if j.signal == Signal::Data && j.dir == Dir::In {
                self.err(format!("{at}.dir"), "data jacks can only be outputs");
            }
            // control bindings
            let control_in = j.signal == Signal::Control && j.dir == Dir::In;
            let control_out = j.signal == Signal::Control && j.dir == Dir::Out;
            match (&j.on, control_in) {
                (Some(_), false) => self.err(format!("{at}.on"), "only control inputs have \"on\""),
                (None, true) => self.err(format!("{at}.on"), "a control input needs on = { action | hold | param }"),
                (Some(b), true) => {
                    let set: Vec<(&str, &String)> =
                        [("action", &b.action), ("hold", &b.hold), ("param", &b.param)].into_iter().filter_map(|(k, v)| Some((k, v.as_ref()?))).collect();
                    if set.len() != 1 {
                        self.err(format!("{at}.on"), "set exactly one of action, hold or param");
                    } else {
                        let (k, target) = set[0];
                        if let Err(e) = self.binding(k, target, &blocks) {
                            self.err(format!("{at}.on.{k}"), e);
                        }
                    }
                }
                (None, false) => {}
            }
            match (&j.from, control_out) {
                (Some(_), false) => self.err(format!("{at}.from"), "only control outputs have \"from\""),
                (None, true) => self.err(format!("{at}.from"), "a control output needs from = \"block.status\" or \"param:id\""),
                (Some(f), true) => {
                    if let Err(e) = self.source(f, &blocks) {
                        self.err(format!("{at}.from"), e);
                    }
                }
                (None, false) => {}
            }
            if j.signal == Signal::Audio {
                let dsp = dsp_in.contains(&j.id) || dsp_out.contains(&j.id);
                let pass = routed.contains(&j.id);
                if dsp && pass {
                    self.err(format!("{at}.id"), format!("jack {} is both a passthrough route and a DSP port", j.id));
                } else if !dsp && !pass {
                    self.warn(format!("{at}.id"), format!("jack {} isn't connected inside the module", j.id));
                }
            }
        }
        // spacing
        for (a, ja) in m.jacks.iter().enumerate() {
            for jb in &m.jacks[a + 1..] {
                if (ja.x - jb.x).hypot(ja.y - jb.y) < JACK_SPACING {
                    self.err(format!("jacks[{a}]"), format!("jacks {} and {} are closer than {JACK_SPACING} px", ja.id, jb.id));
                }
            }
        }
    }

    // A control input binding: action, hold or param.
    fn binding(&self, kind: &str, target: &str, blocks: &std::collections::BTreeMap<&str, dsp::Resolved<'_>>) -> Result<(), String> {
        match kind {
            "param" => match self.m.param(target).map(Param::kind) {
                Some(ParamKind::Number | ParamKind::Enum | ParamKind::Toggle) => Ok(()),
                Some(ParamKind::Setting(_)) => Err(format!("\"{target}\" is a setting, a control signal can't set it")),
                None => Err(format!("there's no param \"{target}\"")),
            },
            "hold" if !target.contains('.') => match self.m.param(target).map(Param::kind) {
                Some(ParamKind::Toggle) => Ok(()),
                Some(_) => Err(format!("hold needs a toggle param, \"{target}\" isn't one")),
                None => Err(format!("there's no param \"{target}\"")),
            },
            _ => {
                let (r, verb) = dsp::block_ref(blocks, target)?;
                let ok = if kind == "hold" { r.spec.holds.iter().any(|(h, _)| *h == verb) } else { r.spec.actions.contains(&verb) };
                if ok {
                    Ok(())
                } else {
                    let list: Vec<&str> = if kind == "hold" { r.spec.holds.iter().map(|(h, _)| *h).collect() } else { r.spec.actions.to_vec() };
                    let known = if list.is_empty() { "none".to_string() } else { list.join(", ") };
                    Err(format!("{} blocks have no {kind} \"{verb}\" ({known})", r.spec.name))
                }
            }
        }
    }

    // A control output or LED source: block gate/pulse/value or param:id.
    fn source(&self, f: &str, blocks: &std::collections::BTreeMap<&str, dsp::Resolved<'_>>) -> Result<(), String> {
        if let Some(id) = f.strip_prefix("param:") {
            return match self.m.param(id).map(Param::kind) {
                Some(ParamKind::Setting(_)) => Err(format!("\"{id}\" is a setting, not a signal")),
                Some(_) => Ok(()),
                None => Err(format!("there's no param \"{id}\"")),
            };
        }
        let (r, key) = dsp::block_ref(blocks, f)?;
        if r.spec.gates.contains(&key) || r.spec.pulses.contains(&key) || r.spec.values.contains(&key) {
            Ok(())
        } else {
            Err(format!("{} blocks have no gate, pulse or value \"{key}\"", r.spec.name))
        }
    }

    // ---- [[controls]] ----

    fn controls(&mut self, art: Option<&ArtIndex>) {
        let m = self.m;
        if m.controls.len() > MAX_CONTROLS {
            self.err("controls", format!("{} controls, at most {MAX_CONTROLS}", m.controls.len()));
        }
        let mut seen = BTreeSet::new();
        let mut boxes: Vec<(String, [f32; 4])> = Vec::new();
        for (i, c) in m.controls.iter().enumerate() {
            let at = format!("controls[{i}]");
            if !valid_control_id(&c.id) {
                self.err(format!("{at}.id"), format!("\"{}\": control ids are a-z, 0-9, - and _, starting with a letter", c.id));
            }
            if !seen.insert(c.id.as_str()) {
                self.err(format!("{at}.id"), format!("control \"{}\" is declared twice", c.id));
            }
            if c.label.as_ref().is_some_and(|l| l.chars().count() > 8 || !printable(l)) {
                self.err(format!("{at}.label"), "labels are up to 8 characters");
            }
            let nums = [Some(c.x), Some(c.y), c.w, c.h, c.size];
            if nums.iter().flatten().any(|v| !v.is_finite()) {
                self.err(format!("{at}.x"), format!("control \"{}\" has a position or size that isn't a number", c.id));
                continue;
            }
            self.control(c, &at);
            for (part, name) in &c.art {
                if !c.kind.art_parts().contains(&part.as_str()) {
                    let parts = c.kind.art_parts();
                    let known = if parts.is_empty() { "none".to_string() } else { parts.join(", ") };
                    self.err(format!("{at}.art.{part}"), format!("{}s have no art part \"{part}\" ({known})", c.kind.name()));
                } else if !crate::art::valid_name(name) {
                    self.err(format!("{at}.art.{part}"), format!("\"{name}\" isn't an asset name"));
                } else if art.is_some_and(|a| a.get(name).is_none()) {
                    self.warn(format!("{at}.art.{part}"), format!("art/{name}.svg not found, the built-in art is used"));
                }
            }
            if let Some(r) = control_box(c) {
                let (w, h) = (m.panel.width as f32, m.panel.height as f32);
                if !(r[0] >= 0.0 && r[1] >= 0.0 && r[0] + r[2] <= w && r[1] + r[3] <= h) {
                    self.err(format!("{at}.x"), format!("control \"{}\" sticks out of the {w}x{h} panel", c.id));
                }
                for (other, o) in &boxes {
                    if overlap(&r, o) {
                        self.warn(format!("{at}.x"), format!("control \"{}\" overlaps \"{other}\"", c.id));
                    }
                }
                for j in &m.jacks {
                    let jr = [j.x - 8.0, j.y - 8.0, 16.0, 16.0];
                    if overlap(&r, &jr) {
                        self.warn(format!("{at}.x"), format!("control \"{}\" overlaps jack {}", c.id, j.id));
                    }
                }
                boxes.push((c.id.clone(), r));
            }
        }
    }

    fn control(&mut self, c: &Control, at: &str) {
        let blocks = dsp::resolve(self.m);
        let need_wh = |v: &mut Self| {
            if !(c.w.is_some_and(|w| w > 0.0) && c.h.is_some_and(|h| h > 0.0)) {
                v.err(at, format!("a {} needs w and h", c.kind.name()));
            }
        };
        let param_kind = |v: &mut Self, ok: &dyn Fn(ParamKind) -> bool, want: &str| match c.param.as_deref() {
            None => v.err(format!("{at}.param"), format!("a {} needs param = {want}", c.kind.name())),
            Some(id) => match v.m.param(id) {
                None => v.err(format!("{at}.param"), format!("there's no param \"{id}\"")),
                Some(p) if !ok(p.kind()) => v.err(format!("{at}.param"), format!("a {} needs {want}, \"{id}\" isn't one", c.kind.name())),
                Some(_) => {}
            },
        };
        match c.kind {
            ControlKind::Knob => {
                if !c.size.is_some_and(|s| (20.0..=80.0).contains(&s)) {
                    self.err(format!("{at}.size"), "a knob needs size 20..80");
                }
                param_kind(self, &|k| matches!(k, ParamKind::Number | ParamKind::Enum), "a number or choice param");
            }
            ControlKind::Fader => {
                need_wh(self);
                param_kind(self, &|k| k == ParamKind::Number, "a number param");
            }
            ControlKind::Selector => {
                need_wh(self);
                param_kind(self, &|k| k == ParamKind::Enum, "a choice param");
            }
            ControlKind::Button => {
                need_wh(self);
                let set = [c.param.is_some(), c.action.is_some(), c.hold.is_some()].iter().filter(|x| **x).count();
                if set != 1 {
                    self.err(at, "a button needs exactly one of param (toggle), action or hold");
                } else if c.param.is_some() {
                    param_kind(self, &|k| k == ParamKind::Toggle, "a toggle param");
                } else if let Some(a) = &c.action {
                    if let Err(e) = self.binding("action", a, &blocks) {
                        self.err(format!("{at}.action"), e);
                    }
                } else if let Some(h) = &c.hold {
                    if let Err(e) = self.binding("hold", h, &blocks) {
                        self.err(format!("{at}.hold"), e);
                    }
                }
            }
            ControlKind::Lcd => {
                need_wh(self);
                if !c.h.is_some_and(|h| (12.0..=24.0).contains(&h)) {
                    self.err(format!("{at}.h"), "an LCD is 12..24 px high");
                }
                match c.text.clone() {
                    Some(t) => self.template(&format!("{at}.text"), &t),
                    None => self.err(format!("{at}.text"), "an LCD needs text"),
                }
            }
            ControlKind::Led => match c.source.as_deref() {
                None => self.err(format!("{at}.source"), "an LED needs source = a block gate or a toggle param"),
                Some(s) => {
                    let ok = if let Some(id) = s.strip_prefix("param:") {
                        self.m.param(id).is_some_and(|p| p.kind() == ParamKind::Toggle)
                    } else if let Some(p) = self.m.param(s) {
                        p.kind() == ParamKind::Toggle
                    } else {
                        dsp::block_ref(&blocks, s).is_ok_and(|(r, k)| r.spec.gates.contains(&k))
                    };
                    if !ok {
                        self.err(format!("{at}.source"), format!("\"{s}\" isn't a block gate or a toggle param"));
                    }
                }
            },
            ControlKind::Label => {
                if c.text.as_ref().is_none_or(|t| t.trim().is_empty()) {
                    self.err(format!("{at}.text"), "a label needs text");
                } else if c.text.as_ref().is_some_and(|t| t.chars().count() > MAX_LABEL_TEXT) {
                    self.err(format!("{at}.text"), format!("label text is up to {MAX_LABEL_TEXT} characters"));
                } else if let Some([x, _, lw, _]) = label_box(c) {
                    if x < 0.0 || x + lw > self.m.panel.width as f32 {
                        self.warn(format!("{at}.text"), format!("label \"{}\" may run off the panel", c.id));
                    }
                }
                if c.size.is_some_and(|s| s != 6.0 && s != 8.0) {
                    self.err(format!("{at}.size"), "label text is 6 or 8 px");
                }
            }
            ControlKind::Meter => {
                need_wh(self);
                if !c.segments.is_some_and(|n| (4..=32).contains(&n)) {
                    self.err(format!("{at}.segments"), "a meter needs segments 4..32");
                }
                let ok = c.source.as_deref().is_some_and(|s| dsp::block_ref(&blocks, s).is_ok_and(|(r, k)| r.spec.values.contains(&k)));
                if !ok {
                    self.err(format!("{at}.source"), "a meter needs source = a 0..1 block value like meter.level or a dynamics block's reduction");
                }
            }
            ControlKind::File => {
                need_wh(self);
                param_kind(self, &|k| matches!(k, ParamKind::Setting(crate::manifest::SettingKind::File | crate::manifest::SettingKind::Folder)), "a file or folder setting");
            }
            ControlKind::Scrub => {
                need_wh(self);
                let src = c.source.as_deref().map(|s| dsp::block_ref(&blocks, s));
                match src {
                    Some(Ok((r, k))) if r.spec.values.contains(&k) => {}
                    _ => self.err(format!("{at}.source"), "a scrub bar needs source = a 0..1 value like player.frac"),
                }
                match c.action.as_deref() {
                    Some(a) => {
                        if let Err(e) = self.binding("action", a, &blocks) {
                            self.err(format!("{at}.action"), e);
                        } else if !a.ends_with(".seek") {
                            self.err(format!("{at}.action"), "a scrub bar's action is a seek, like player.seek");
                        }
                    }
                    None => self.err(format!("{at}.action"), "a scrub bar needs action = \"player.seek\""),
                }
            }
        }
    }

    // ---- [routes] ----

    fn routes(&mut self) {
        let m = self.m;
        for (i, [a, b]) in m.routes.pass.iter().enumerate() {
            let at = format!("routes.pass[{i}]");
            match m.jack(*a) {
                Some(j) if j.dir == Dir::In && j.signal == Signal::Audio => {}
                Some(_) => self.err(&at, format!("jack {a} isn't an audio input")),
                None => self.err(&at, format!("there's no jack {a}")),
            }
            match m.jack(*b) {
                Some(j) if j.dir == Dir::Out && j.signal == Signal::Audio => {}
                Some(_) => self.err(&at, format!("jack {b} isn't an audio output")),
                None => self.err(&at, format!("there's no jack {b}")),
            }
        }
    }
}

/// A control's box [x, y, w, h] in base px (labels have none).
pub fn control_box(c: &Control) -> Option<[f32; 4]> {
    match c.kind {
        ControlKind::Knob => {
            let s = c.size.unwrap_or(36.0);
            Some([c.x - s / 2.0, c.y - s / 2.0, s, s])
        }
        ControlKind::Led => Some([c.x - LED_SIZE / 2.0, c.y - LED_SIZE / 2.0, LED_SIZE, LED_SIZE]),
        ControlKind::Label => None,
        _ => Some([c.x, c.y, c.w.unwrap_or(0.0), c.h.unwrap_or(0.0)]),
    }
}

// a nine-slice inset: a number, 0 or more
fn inset(v: f32) -> bool {
    v.is_finite() && v >= 0.0
}

/// About where a label's text sits [x, y, w, h], from its length and size.
pub fn label_box(c: &Control) -> Option<[f32; 4]> {
    let size = c.size.unwrap_or(6.0);
    let w = c.text.as_deref()?.chars().count().max(1) as f32 * size * 0.6;
    let x = match c.align.unwrap_or(crate::manifest::Align::Center) {
        crate::manifest::Align::Left => c.x,
        crate::manifest::Align::Center => c.x - w / 2.0,
        crate::manifest::Align::Right => c.x - w,
    };
    Some([x, c.y - size / 2.0, w, size])
}

fn overlap(a: &[f32; 4], b: &[f32; 4]) -> bool {
    a[0] < b[0] + b[2] && b[0] < a[0] + a[2] && a[1] < b[1] + b[3] && b[1] < a[1] + a[3]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mod_ids() {
        for ok in ["jason.tone-generator", "a.b", "x1.y-2.z"] {
            assert!(valid_mod_id(ok), "{ok}");
        }
        for bad in ["tone", "Me.tone", "a..b", "a.-b", "a.b-", ".ab", "a_b.c", "a.b c"] {
            assert!(!valid_mod_id(bad), "{bad}");
        }
    }
}
