//! Canvas decor (areas, clips, notes, loose cables): visual only, saved as JSON in the rack profile.

use std::collections::HashMap;

use apricott_common::id::{CableId, JackId, ModuleId};
use apricott_common::module::{GRID, MODULE_H, MODULE_W};
use egui::{Color32, Pos2, Rect, Stroke};
use serde::{Deserialize, Serialize};

// ---- model ----

/// A jack as the service addresses it: (module uid, jack number).
pub type JackAddr = (u64, u8);
/// A cable by its two jacks (cable ids aren't stable across reloads).
pub type CableKey = (JackAddr, JackAddr);

/// Slot counts a clip can have.
pub const CLIP_SLOT_CHOICES: [u8; 5] = [1, 2, 4, 12, 20];
// clip geometry in base px: slot pitch, end padding, bar thickness, slot width
pub const SLOT_PITCH: f32 = 12.0;
pub const CLIP_PAD: f32 = 6.0;
pub const CLIP_T: f32 = 15.0;
pub const SLOT_GAP: f32 = 8.0;
/// Height of an area's label strip (base px).
pub const AREA_HEADER: f32 = 14.0;

/// Muted fill colours for areas.
pub const AREA_COLORS: [Color32; 6] = [
    Color32::from_rgb(96, 128, 170),  // slate blue
    Color32::from_rgb(112, 150, 108), // sage
    Color32::from_rgb(206, 150, 80),  // amber
    Color32::from_rgb(170, 100, 112), // rose
    Color32::from_rgb(132, 112, 172), // violet
    Color32::from_rgb(84, 150, 150),  // teal
];

#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
pub struct Decor {
    #[serde(default)]
    pub areas: Vec<Area>,
    #[serde(default)]
    pub clips: Vec<Clip>,
    /// Cables unplugged at one end, the plug lying on the canvas.
    #[serde(default)]
    pub loose: Vec<Loose>,
    /// Sticky notes (drawn over modules and cables).
    #[serde(default)]
    pub notes: Vec<Note>,
    /// Cables raised by clicking, bottom to top; unlisted ones sit below.
    #[serde(default)]
    pub cable_top: Vec<CableKey>,
}

/// Sticky note colours: yellow, pink, blue, green, orange, purple, white, dark.
pub const NOTE_COLORS: [[u8; 3]; 8] = [
    [250, 225, 110],
    [245, 172, 192],
    [162, 202, 240],
    [176, 220, 150],
    [245, 182, 112],
    [196, 172, 230],
    [242, 242, 236],
    [52, 54, 60],
];
/// Note text size range (base px).
pub const NOTE_TEXT_MIN: f32 = 6.0;
pub const NOTE_TEXT_MAX: f32 = 48.0;
/// Smallest note (base px).
pub const NOTE_MIN: [i32; 2] = [16, 16];

/// Extra note font families loaded at startup (besides Sans and Mono).
pub static NOTE_FONTS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();

fn default_note_color() -> [u8; 3] {
    NOTE_COLORS[0]
}
fn default_note_text_size() -> f32 {
    10.0
}

/// A sticky note. `rect` = [x, y, w, h] in base px; empty `font` = handwriting.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Note {
    pub rect: [i32; 4],
    #[serde(default)]
    pub text: String,
    #[serde(default = "default_note_text_size")]
    pub text_size: f32,
    #[serde(default = "default_note_color")]
    pub color: [u8; 3],
    #[serde(default)]
    pub font: String,
    /// Horizontal: 0 left, 1 centre, 2 right, 3 justify.
    #[serde(default)]
    pub align: u8,
    /// Vertical: 0 top, 1 middle, 2 bottom.
    #[serde(default)]
    pub valign: u8,
}

impl Note {
    pub fn new(rect: [i32; 4]) -> Self {
        Self { rect, text: String::new(), text_size: default_note_text_size(), color: default_note_color(), font: HANDWRITING.into(), align: 0, valign: 0 }
    }
}

/// Default note font, bundled in assets/fonts.
pub const HANDWRITING: &str = "Patrick Hand";

/// egui family for a note font name: empty = handwriting, unknown = Sans.
pub fn note_font_family(name: &str) -> egui::FontFamily {
    let name = if name.is_empty() { HANDWRITING } else { name };
    match name {
        "Mono" => egui::FontFamily::Monospace,
        n if NOTE_FONTS.get().is_some_and(|f| f.iter().any(|x| x == n)) => egui::FontFamily::Name(n.into()),
        _ => egui::FontFamily::Proportional,
    }
}

/// A cable unplugged at one end (Shift+click its plug), clips and all.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Loose {
    /// Key from when it was plugged in; its clip stops still use it.
    pub key: CableKey,
    /// The end still plugged in.
    pub anchor: JackAddr,
    /// The loose plug is the cable's start (its output end).
    pub picked_start: bool,
    /// Where the loose plug lies (canvas base px).
    pub at: [f32; 2],
    #[serde(default)]
    pub color: usize,
}

/// A loose cable as drawn this frame: screen route from start to end.
#[derive(Clone, Debug)]
pub struct LooseDraw {
    pub index: usize,
    pub route: Vec<crate::cable::routing::RoutePt>,
    pub loose_is_start: bool,
    pub color: usize,
}

/// `rect` = [x, y, w, h] in canvas base px.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Area {
    pub rect: [i32; 4],
    #[serde(default)]
    pub color: usize,
    #[serde(default)]
    pub label: String,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Clip {
    pub pos: [i32; 2],
    pub slots: u8,
    #[serde(default)]
    pub vertical: bool,
    #[serde(default)]
    pub held: Vec<Held>,
}

/// A copied decor object (Ctrl+C), as it was.
#[derive(Clone, PartialEq, Debug)]
pub enum DecorCopy {
    Area(Area),
    Clip(Clip),
    Note(Note),
}

/// A cable sitting in a clip slot.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Held {
    pub slot: u8,
    pub cable: CableKey,
    /// Stop order along the cable (1, 2, ...); 0 = sorted by position.
    #[serde(default)]
    pub seq: u32,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DecorRef {
    Area(usize),
    Clip(usize),
    Note(usize),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DecorTool {
    Area,
}

/// Decor in the catalog, dragged onto the canvas to place it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DecorItem {
    Clip(u8),
    /// Default-size area, resizable once placed.
    Area,
    /// Square sticky note, a quarter module wide.
    Note,
}

/// The catalog's decor items (in order).
pub const CATALOG_ITEMS: [DecorItem; 7] = [
    DecorItem::Clip(1),
    DecorItem::Clip(2),
    DecorItem::Clip(4),
    DecorItem::Clip(12),
    DecorItem::Clip(20),
    DecorItem::Area,
    DecorItem::Note,
];

impl DecorItem {
    pub fn name(&self) -> String {
        match *self {
            DecorItem::Clip(n) => format!("Clip {n}"),
            DecorItem::Area => "Area".into(),
            DecorItem::Note => "Note".into(),
        }
    }

    pub fn description(&self) -> String {
        match *self {
            DecorItem::Clip(n) => format!("Cable clip, {n} slot{}", if n == 1 { "" } else { "s" }),
            DecorItem::Area => "Labelled area (resizable)".into(),
            DecorItem::Note => "Sticky note (resizable)".into(),
        }
    }

    /// [w, h] in canvas base px (a clip lying horizontally unless `vertical`).
    pub fn size(&self, vertical: bool) -> [i32; 2] {
        match *self {
            DecorItem::Clip(n) => {
                let [w, h] = Clip { pos: [0, 0], slots: n, vertical, held: Vec::new() }.size();
                [w.round() as i32, h.round() as i32]
            }
            DecorItem::Area => [2 * (MODULE_W + GRID) + GRID, MODULE_H + 2 * GRID],
            DecorItem::Note => [MODULE_W / 4, MODULE_W / 4],
        }
    }
}

// ---- editing state ----

/// Which part of a decor object the pointer is on.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Part {
    /// Edges being resized: left, right, top, bottom.
    Resize([bool; 4]),
    Move,
    Label,
    Body,
}

pub enum DecorDrag {
    /// Drawing a new area from `start` (canvas base px).
    Create { tool: DecorTool, start: [f32; 2] },
    /// Moving an object; `grab` = pointer minus its top-left (base px).
    /// Areas carry the modules and decor inside them.
    Move {
        what: DecorRef,
        grab: [f32; 2],
        orig: [i32; 2],
        carried: Vec<(ModuleId, [i32; 2])>,
        decor: Vec<(DecorRef, [i32; 2])>,
        /// Unplugged cables' plugs lying on it (index, start position).
        loose: Vec<(usize, [f32; 2])>,
    },
    /// `keep`: box (l, t, r, b) the edges can't move inside of, so contents fit.
    Resize { what: DecorRef, edges: [bool; 4], keep: Option<[i32; 4]> },
    /// A cable grabbed by its middle; `from` = (clip, seq) stop it came out of.
    Cable { key: CableKey, from: Option<(usize, u32)> },
    /// An item dragged from the catalog (clips: `vertical` = rotated).
    Place { item: DecorItem, vertical: bool },
}

/// Decor model plus its editing state (lives in `AppState::decor`).
pub struct DecorUi {
    pub model: Decor,
    pub sel: Option<DecorRef>,
    /// Extra selected objects besides `sel` (Shift/Ctrl-click, box select).
    pub multi: Vec<DecorRef>,
    pub tool: Option<DecorTool>,
    pub drag: Option<DecorDrag>,
    /// Context menu (right-click) for an object, at a screen position.
    pub menu: Option<(DecorRef, Pos2)>,
    /// Area label being edited: (area index, text, screen position).
    pub rename: Option<(usize, String, Pos2)>,
    /// Note being edited: (note index, screen position of the editor).
    pub note_edit: Option<(usize, Pos2)>,
    /// Model changed since it was last sent to the service.
    pub changed: bool,
    /// This frame: route of each clipped cable in screen px (jack, slots..., jack).
    pub routes: HashMap<CableId, Vec<crate::cable::routing::RoutePt>>,
    /// Last frame: each drawn cable's screen polyline (for grabbing).
    pub paths: Vec<(CableId, Vec<Pos2>)>,
    /// Clip slot (clip, slot) a grabbed cable would drop into.
    pub slot_target: Option<(usize, u8)>,
    /// Clipped cables picked up by one plug; stops stay under the old key until dropped.
    pub lifted: Vec<Lifted>,
    /// This frame: each lifted cable's route, keyed by its anchored jack.
    pub lift_routes: Vec<(JackId, Vec<crate::cable::routing::RoutePt>)>,
    /// This frame: loose cables to draw.
    pub loose_draw: Vec<LooseDraw>,
    /// Last frame: each loose plug's screen centre and grab radius.
    pub loose_hits: Vec<(usize, Pos2, f32)>,
}

/// A clipped cable whose plug is in hand.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Lifted {
    /// The cable's key before it was unplugged (its stops still use it).
    pub key: CableKey,
    /// The end that stays plugged in.
    pub anchor: JackId,
    /// The plug in hand is the cable's start (its output end).
    pub picked_start: bool,
    /// Where it lay loose and its colour; dropped off a jack it lies loose again.
    pub loose: Option<([f32; 2], usize)>,
}

impl Default for DecorUi {
    fn default() -> Self {
        Self {
            model: Decor::default(),
            sel: None,
            multi: Vec::new(),
            tool: None,
            drag: None,
            menu: None,
            rename: None,
            note_edit: None,
            changed: false,
            routes: HashMap::new(),
            paths: Vec::new(),
            slot_target: None,
            lifted: Vec::new(),
            lift_routes: Vec::new(),
            loose_draw: Vec::new(),
            loose_hits: Vec::new(),
        }
    }
}

impl DecorUi {
    /// Replace the model from the service's JSON (empty/invalid: nothing).
    pub fn load(&mut self, json: &str) {
        self.model = if json.trim().is_empty() {
            Decor::default()
        } else {
            serde_json::from_str(json).unwrap_or_else(|e| {
                log::warn!("decor: ignoring unreadable JSON: {e}");
                Decor::default()
            })
        };
        self.sel = None;
        self.multi.clear();
        self.drag = None;
        self.menu = None;
        self.rename = None;
        self.note_edit = None;
        self.changed = false;
        self.lifted.clear();
        self.lift_routes.clear();
    }

    /// This frame's route of the lifted cable anchored at `anchor`.
    pub fn lift_route(&self, anchor: JackId) -> Option<&[crate::cable::routing::RoutePt]> {
        self.lift_routes.iter().find(|r| r.0 == anchor).map(|r| r.1.as_slice())
    }

    /// Move cable `from`'s stops to `to`, or drop them if None. True if any changed.
    pub fn rekey(&mut self, from: CableKey, to: Option<CableKey>) -> bool {
        let mut hit = false;
        for c in &mut self.model.clips {
            let before = c.held.len();
            match to {
                Some(k) => c.held.iter_mut().filter(|h| h.cable == from).for_each(|h| {
                    h.cable = k;
                    hit = true;
                }),
                None => c.held.retain(|h| h.cable != from),
            }
            hit |= c.held.len() != before;
        }
        hit
    }

    /// Is jack `addr` holding a loose cable's plugged end?
    pub fn loose_anchor(&self, addr: JackAddr) -> bool {
        self.model.loose.iter().any(|l| l.anchor == addr)
    }

    /// Does cable `key` sit in any clip?
    pub fn is_clipped(&self, key: CableKey) -> bool {
        self.model.clips.iter().any(|c| c.held.iter().any(|h| h.cable == key))
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(&self.model).unwrap_or_default()
    }

    pub fn delete(&mut self, what: DecorRef) {
        match what {
            DecorRef::Area(i) if i < self.model.areas.len() => drop(self.model.areas.remove(i)),
            DecorRef::Clip(i) if i < self.model.clips.len() => drop(self.model.clips.remove(i)),
            DecorRef::Note(i) if i < self.model.notes.len() => drop(self.model.notes.remove(i)),
            _ => return,
        }
        self.sel = None;
        self.multi.clear();
        self.note_edit = None;
        self.menu = None;
        self.changed = true;
    }

    /// Is `r` selected (the main selection or one of several)?
    pub fn is_selected(&self, r: DecorRef) -> bool {
        self.sel == Some(r) || self.multi.contains(&r)
    }

    /// Everything selected.
    pub fn selection(&self) -> Vec<DecorRef> {
        let mut v: Vec<DecorRef> = self.sel.into_iter().collect();
        for r in &self.multi {
            if !v.contains(r) {
                v.push(*r);
            }
        }
        v
    }

    pub fn clear_selection(&mut self) {
        self.sel = None;
        self.multi.clear();
    }

    /// Select only `r`.
    pub fn select_only(&mut self, r: DecorRef) {
        self.sel = Some(r);
        self.multi.clear();
    }

    /// Shift/Ctrl-click: add `r` to the selection, or take it out.
    pub fn toggle_selected(&mut self, r: DecorRef) {
        if self.sel == Some(r) {
            self.sel = if self.multi.is_empty() { None } else { Some(self.multi.remove(0)) };
        } else if let Some(k) = self.multi.iter().position(|x| *x == r) {
            self.multi.remove(k);
        } else if self.sel.is_none() {
            self.sel = Some(r);
        } else {
            self.multi.push(r);
        }
    }

    /// Copies of the selected objects (clips come empty).
    pub fn copy_selection(&self) -> Vec<DecorCopy> {
        let m = &self.model;
        self.selection()
            .into_iter()
            .filter_map(|r| match r {
                DecorRef::Area(i) => m.areas.get(i).cloned().map(DecorCopy::Area),
                DecorRef::Clip(i) => m.clips.get(i).cloned().map(|mut c| {
                    c.held.clear();
                    DecorCopy::Clip(c)
                }),
                DecorRef::Note(i) => m.notes.get(i).cloned().map(DecorCopy::Note),
            })
            .collect()
    }

    /// Paste with the group's top-left at `at`, nudged right off taken corners.
    /// The pasted objects become the selection.
    pub fn paste(&mut self, items: &[DecorCopy], at: Option<[i32; 2]>) {
        let pos = |c: &DecorCopy| match c {
            DecorCopy::Area(a) => [a.rect[0], a.rect[1]],
            DecorCopy::Clip(c) => c.pos,
            DecorCopy::Note(n) => [n.rect[0], n.rect[1]],
        };
        let Some(min) = items.iter().map(pos).reduce(|a, b| [a[0].min(b[0]), a[1].min(b[1])]) else { return };
        let base = at.unwrap_or([min[0] + 2 * GRID, min[1] + 2 * GRID]);
        let mut d = [base[0] - min[0], base[1] - min[1]];
        let taken: Vec<[i32; 2]> = self.all_refs().into_iter().filter_map(|r| self.rect_of(r)).map(|r| [r[0], r[1]]).collect();
        for _ in 0..400 {
            if !items.iter().map(pos).any(|p| taken.contains(&[p[0] + d[0], p[1] + d[1]])) {
                break;
            }
            d[0] += GRID;
        }
        self.clear_selection();
        for it in items {
            let r = match it.clone() {
                DecorCopy::Area(a) => {
                    self.model.areas.push(a);
                    DecorRef::Area(self.model.areas.len() - 1)
                }
                DecorCopy::Clip(c) => {
                    self.model.clips.push(c);
                    DecorRef::Clip(self.model.clips.len() - 1)
                }
                DecorCopy::Note(n) => {
                    self.model.notes.push(n);
                    DecorRef::Note(self.model.notes.len() - 1)
                }
            };
            let p = pos(it);
            self.set_pos(r, [p[0] + d[0], p[1] + d[1]]);
            self.toggle_selected(r);
        }
        self.changed = true;
    }

    pub fn all_refs(&self) -> Vec<DecorRef> {
        (0..self.model.areas.len())
            .map(DecorRef::Area)
            .chain((0..self.model.clips.len()).map(DecorRef::Clip))
            .chain((0..self.model.notes.len()).map(DecorRef::Note))
            .collect()
    }

    /// Delete several objects, highest index first so indices stay valid.
    pub fn delete_many(&mut self, mut refs: Vec<DecorRef>) {
        let idx = |r: &DecorRef| match *r {
            DecorRef::Area(i) | DecorRef::Clip(i) | DecorRef::Note(i) => i,
        };
        refs.sort_by_key(|r| std::cmp::Reverse(idx(r)));
        refs.dedup();
        for r in refs {
            self.delete(r);
        }
    }

    /// Move an object's top-left to `at` (canvas base px).
    pub fn set_pos(&mut self, what: DecorRef, at: [i32; 2]) {
        match what {
            DecorRef::Area(i) => {
                if let Some(a) = self.model.areas.get_mut(i) {
                    a.rect[0] = at[0];
                    a.rect[1] = at[1];
                }
            }
            DecorRef::Clip(i) => {
                if let Some(c) = self.model.clips.get_mut(i) {
                    c.pos = at;
                }
            }
            DecorRef::Note(i) => {
                if let Some(n) = self.model.notes.get_mut(i) {
                    n.rect[0] = at[0];
                    n.rect[1] = at[1];
                }
            }
        }
    }

    /// Decor inside area `what` with positions: areas wholly inside, the rest by centre.
    pub fn inside(&self, what: DecorRef) -> Vec<(DecorRef, [i32; 2])> {
        if matches!(what, DecorRef::Clip(_) | DecorRef::Note(_)) {
            return Vec::new();
        }
        let Some(r) = self.rect_of(what) else { return Vec::new() };
        let centre_in = |o: [i32; 4]| {
            let c = [o[0] + o[2] / 2, o[1] + o[3] / 2];
            c[0] >= r[0] && c[0] < r[0] + r[2] && c[1] >= r[1] && c[1] < r[1] + r[3]
        };
        let within = |o: [i32; 4]| o[0] >= r[0] && o[1] >= r[1] && o[0] + o[2] <= r[0] + r[2] && o[1] + o[3] <= r[1] + r[3];
        let refs = (0..self.model.areas.len())
            .map(DecorRef::Area)
            .chain((0..self.model.clips.len()).map(DecorRef::Clip))
            .chain((0..self.model.notes.len()).map(DecorRef::Note));
        refs.filter(|w| *w != what).filter_map(|w| {
            let o = self.rect_of(w)?;
            let inside = if matches!(w, DecorRef::Area(_)) { within(o) } else { centre_in(o) };
            inside.then_some((w, [o[0], o[1]]))
        })
        .collect()
    }

    /// Canvas rect [x, y, w, h] of an object.
    pub fn rect_of(&self, what: DecorRef) -> Option<[i32; 4]> {
        match what {
            DecorRef::Area(i) => self.model.areas.get(i).map(|a| a.rect),
            DecorRef::Clip(i) => self.model.clips.get(i).map(|c| {
                let [w, h] = c.size();
                [c.pos[0], c.pos[1], w.round() as i32, h.round() as i32]
            }),
            DecorRef::Note(i) => self.model.notes.get(i).map(|n| n.rect),
        }
    }
}

// ---- clip geometry ----

impl Clip {
    pub fn length(&self) -> f32 {
        CLIP_PAD * 2.0 + self.slots as f32 * SLOT_PITCH
    }

    /// [w, h] in base px.
    pub fn size(&self) -> [f32; 2] {
        if self.vertical {
            [CLIP_T, self.length()]
        } else {
            [self.length(), CLIP_T]
        }
    }

    // base px point `u` along the bar and `v` across it (0..CLIP_T)
    fn local(&self, u: f32, v: f32) -> [f32; 2] {
        let (x, y) = (self.pos[0] as f32, self.pos[1] as f32);
        if self.vertical {
            [x + v, y + u]
        } else {
            [x + u, y + v]
        }
    }

    /// Centre of slot `i`'s channel (base px).
    pub fn slot_point(&self, i: u8) -> [f32; 2] {
        self.local(slot_u(i), CLIP_T * 0.5)
    }

    /// Half the straight run through a slot (base px): bar width plus a bit of clearance.
    pub fn channel_half(&self) -> f32 {
        CLIP_T * 0.5 + 3.0
    }

    /// Base px from slot `i` to each bar end: [towards `bar`, towards `-bar`] (see `RoutePt`).
    pub fn bar_ends(&self, i: u8) -> [f32; 2] {
        let (u, l) = (slot_u(i), self.length());
        if self.vertical { [l - u, u] } else { [u, l - u] }
    }

    /// Direction a cable runs through the slots (across the bar).
    pub fn pass_dir(&self) -> egui::Vec2 {
        if self.vertical { egui::vec2(1.0, 0.0) } else { egui::vec2(0.0, 1.0) }
    }

    pub fn slot_free(&self, i: u8) -> bool {
        i < self.slots && !self.held.iter().any(|h| h.slot == i)
    }

    /// Turn between horizontal and vertical around its centre.
    pub fn rotate(&mut self) {
        let [w0, h0] = self.size();
        self.vertical = !self.vertical;
        let [w1, h1] = self.size();
        // shift by half the size change, truncated so rotating back is exact
        self.pos[0] += ((w0 - w1) * 0.5).trunc() as i32;
        self.pos[1] += ((h0 - h1) * 0.5).trunc() as i32;
    }

    /// Change the slot count, dropping cables in slots that no longer exist.
    pub fn set_slots(&mut self, n: u8) {
        self.slots = n.max(1);
        let n = self.slots;
        self.held.retain(|h| h.slot < n);
    }
}

// ---- rect helpers ----

/// Minimum [w, h] of an area.
pub fn min_size(_tool: DecorTool) -> [i32; 2] {
    [GRID * 4, GRID * 2]
}

/// Snap a value to the grid.
pub fn snap1(v: f32) -> i32 {
    (v / GRID as f32).round() as i32 * GRID
}

/// Rectangle from two drag corners (base px), snapped, at least `min`.
pub fn rect_from_drag(a: [f32; 2], b: [f32; 2], min: [i32; 2]) -> [i32; 4] {
    let (x0, x1) = (snap1(a[0].min(b[0])), snap1(a[0].max(b[0])));
    let (y0, y1) = (snap1(a[1].min(b[1])), snap1(a[1].max(b[1])));
    [x0, y0, (x1 - x0).max(min[0]), (y1 - y0).max(min[1])]
}

/// Hold the moved edges of `r` back so the box `keep` (left, top, right,
/// bottom) stays inside it.
pub fn keep_inside(r: [i32; 4], edges: [bool; 4], keep: [i32; 4]) -> [i32; 4] {
    let (mut l, mut t, mut rr, mut b) = (r[0], r[1], r[0] + r[2], r[1] + r[3]);
    if edges[0] {
        l = l.min(keep[0]);
    }
    if edges[1] {
        rr = rr.max(keep[2]);
    }
    if edges[2] {
        t = t.min(keep[1]);
    }
    if edges[3] {
        b = b.max(keep[3]);
    }
    [l, t, rr - l, b - t]
}

/// Like `resize_rect` but unsnapped, for notes.
pub fn resize_rect_free(r: [i32; 4], edges: [bool; 4], p: [f32; 2], min: [i32; 2]) -> [i32; 4] {
    let (mut l, mut t, mut rr, mut b) = (r[0], r[1], r[0] + r[2], r[1] + r[3]);
    let (px, py) = (p[0].round() as i32, p[1].round() as i32);
    if edges[0] {
        l = px.min(rr - min[0]);
    }
    if edges[1] {
        rr = px.max(l + min[0]);
    }
    if edges[2] {
        t = py.min(b - min[1]);
    }
    if edges[3] {
        b = py.max(t + min[1]);
    }
    [l, t, rr - l, b - t]
}

/// Resize `r` by moving the chosen edges to the pointer `p` (base px).
pub fn resize_rect(r: [i32; 4], edges: [bool; 4], p: [f32; 2], min: [i32; 2]) -> [i32; 4] {
    let (mut l, mut t, mut rr, mut b) = (r[0], r[1], r[0] + r[2], r[1] + r[3]);
    if edges[0] {
        l = snap1(p[0]).min(rr - min[0]);
    }
    if edges[1] {
        rr = snap1(p[0]).max(l + min[0]);
    }
    if edges[2] {
        t = snap1(p[1]).min(b - min[1]);
    }
    if edges[3] {
        b = snap1(p[1]).max(t + min[1]);
    }
    [l, t, rr - l, b - t]
}

// ---- screen geometry and hit testing ----

pub fn screen_rect(r: [i32; 4], origin: Pos2, scale: f32) -> Rect {
    Rect::from_min_size(
        origin + egui::vec2(r[0] as f32, r[1] as f32) * scale,
        egui::vec2(r[2] as f32, r[3] as f32) * scale,
    )
}

pub fn to_screen(p: [f32; 2], origin: Pos2, scale: f32) -> Pos2 {
    origin + egui::vec2(p[0], p[1]) * scale
}

// edges of `r` within `m` screen px of `p`: left, right, top, bottom
fn near_edges(r: Rect, p: Pos2, m: f32) -> [bool; 4] {
    if !r.expand(m).contains(p) {
        return [false; 4];
    }
    [(p.x - r.min.x).abs() <= m, (p.x - r.max.x).abs() <= m, (p.y - r.min.y).abs() <= m, (p.y - r.max.y).abs() <= m]
}

/// Topmost decor part at screen point `p`; area bodies under a module don't count.
pub fn hit(ui: &DecorUi, p: Pos2, origin: Pos2, scale: f32, over_module: bool) -> Option<(DecorRef, Part)> {
    // notes lie on top of everything: right / bottom edges resize them
    for (i, n) in ui.model.notes.iter().enumerate().rev() {
        let r = screen_rect(n.rect, origin, scale);
        let e = near_edges(r, p, 4.0);
        if e[1] || e[3] {
            return Some((DecorRef::Note(i), Part::Resize([false, e[1], false, e[3]])));
        }
        if r.contains(p) {
            return Some((DecorRef::Note(i), Part::Move));
        }
    }
    for (i, c) in ui.model.clips.iter().enumerate().rev() {
        let [w, h] = c.size();
        let r = Rect::from_min_size(to_screen([c.pos[0] as f32, c.pos[1] as f32], origin, scale), egui::vec2(w, h) * scale);
        if r.expand(2.0).contains(p) {
            return Some((DecorRef::Clip(i), Part::Move));
        }
    }
    if over_module {
        return None;
    }
    let m = 6.0;
    for (i, a) in ui.model.areas.iter().enumerate().rev() {
        let r = screen_rect(a.rect, origin, scale);
        let e = near_edges(r, p, m);
        if e.iter().any(|x| *x) {
            return Some((DecorRef::Area(i), Part::Resize(e)));
        }
        if r.contains(p) {
            let header = Rect::from_min_max(r.min, egui::pos2(r.max.x, r.min.y + AREA_HEADER * scale));
            if header.contains(p) {
                let label = label_rect(a, r, scale);
                return Some((DecorRef::Area(i), if label.contains(p) { Part::Label } else { Part::Move }));
            }
            return Some((DecorRef::Area(i), Part::Body));
        }
    }
    None
}

fn label_font(scale: f32) -> egui::FontId {
    egui::FontId::monospace((AREA_HEADER * 0.62 * scale).clamp(8.0, 26.0))
}

fn label_text(a: &Area) -> &str {
    if a.label.is_empty() { "AREA" } else { &a.label }
}

// clicking the label renames the area
fn label_rect(a: &Area, r: Rect, scale: f32) -> Rect {
    let font = label_font(scale);
    let w = label_text(a).chars().count() as f32 * font.size * 0.62 + 8.0;
    Rect::from_min_size(r.min, egui::vec2(w.max(30.0).min(r.width()), AREA_HEADER * scale))
}

fn dist_sq_to_segment(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let t = if ab.length_sq() > 0.0 { ((p - a).dot(ab) / ab.length_sq()).clamp(0.0, 1.0) } else { 0.0 };
    (a + ab * t - p).length_sq()
}

/// Cable whose drawn middle (away from its plugs) passes within `radius` px of `p`.
pub fn cable_at(paths: &[(CableId, Vec<Pos2>)], p: Pos2, radius: f32, end_clear: f32) -> Option<CableId> {
    let hits: Vec<(CableId, f32)> = paths
        .iter()
        .filter(|(_, pts)| pts.len() >= 2)
        .filter(|(_, pts)| pts[0].distance(p) > end_clear && pts[pts.len() - 1].distance(p) > end_clear)
        .filter_map(|(id, pts)| {
            let d = pts.windows(2).map(|w| dist_sq_to_segment(p, w[0], w[1])).fold(f32::MAX, f32::min);
            (d <= radius * radius).then_some((*id, d))
        })
        .collect();
    // on a crossing pick the one drawn on top (paths are in draw order), else the nearest
    let inner = (radius * 0.5) * (radius * 0.5);
    hits.iter()
        .rev()
        .find(|(_, d)| *d <= inner)
        .or_else(|| hits.iter().min_by(|a, b| a.1.total_cmp(&b.1)))
        .map(|(id, _)| *id)
}

/// Order a cable's clip stops by `seq`, then by distance along start->end.
pub fn order_points<T>(start: Pos2, end: Pos2, pts: &mut [T], key: impl Fn(&T) -> (u32, Pos2)) {
    let dir = end - start;
    pts.sort_by(|a, b| {
        let (sa, pa) = key(a);
        let (sb, pb) = key(b);
        sa.cmp(&sb).then((pa - start).dot(dir).total_cmp(&(pb - start).dot(dir)))
    });
}

/// Index among `stops` (between ends `a` and `b`) where `p` adds the least length.
pub fn best_insert(a: Pos2, b: Pos2, stops: &[Pos2], p: Pos2) -> usize {
    let mut chain = Vec::with_capacity(stops.len() + 2);
    chain.push(a);
    chain.extend_from_slice(stops);
    chain.push(b);
    let cost = |i: usize| chain[i].distance(p) + p.distance(chain[i + 1]) - chain[i].distance(chain[i + 1]);
    (0..=stops.len()).min_by(|&i, &j| cost(i).total_cmp(&cost(j))).unwrap_or(0)
}

// ---- drawing ----

const AMBER: Color32 = Color32::from_rgb(240, 170, 90);

fn with_alpha(c: Color32, a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a)
}

pub fn draw_area(p: &egui::Painter, a: &Area, r: Rect, scale: f32, selected: bool) {
    let col = AREA_COLORS[a.color % AREA_COLORS.len()];
    let round = 4.0 * scale.min(2.0);
    p.rect_filled(r, round, with_alpha(col, 26));
    let header = Rect::from_min_max(r.min, egui::pos2(r.max.x, r.min.y + AREA_HEADER * scale));
    p.rect_filled(
        header,
        egui::CornerRadius { nw: round as u8, ne: round as u8, sw: 0, se: 0 },
        with_alpha(col, 44),
    );
    p.rect_stroke(r, round, Stroke::new(1.0_f32, with_alpha(col, 150)), egui::StrokeKind::Inside);
    p.text(
        header.left_center() + egui::vec2(4.0 * scale.min(2.0), 0.0),
        egui::Align2::LEFT_CENTER,
        label_text(a).to_uppercase(),
        label_font(scale),
        with_alpha(col.gamma_multiply(1.25), 235),
    );
    if selected {
        draw_selected(p, r);
    }
}

pub fn draw_selected(p: &egui::Painter, r: Rect) {
    p.rect_stroke(r.expand(2.0), 4.0, Stroke::new(2.0_f32, AMBER), egui::StrokeKind::Outside);
}

/// Text colour that reads on a note of colour `bg`.
pub fn note_text_color(bg: Color32) -> Color32 {
    let l = 0.299 * bg.r() as f32 + 0.587 * bg.g() as f32 + 0.114 * bg.b() as f32;
    if l > 140.0 { Color32::from_rgb(34, 34, 36) } else { Color32::from_rgb(236, 236, 232) }
}

/// A sticky note: paper colour, soft shadow, folded corner, wrapped and clipped text.
pub fn draw_note(p: &egui::Painter, n: &Note, r: Rect, scale: f32, selected: bool) {
    let s = scale.min(2.0);
    let bg = Color32::from_rgb(n.color[0], n.color[1], n.color[2]);
    let edge = bg.gamma_multiply(0.82);
    let edge = Color32::from_rgb(edge.r(), edge.g(), edge.b());
    p.rect_filled(r.translate(egui::vec2(1.0, 2.0) * s), 1.0, Color32::from_black_alpha(70));
    p.rect_filled(r, 1.0, bg);
    p.rect_stroke(r, 1.0, Stroke::new(1.0_f32, edge), egui::StrokeKind::Inside);
    // folded bottom-right corner
    let f = (r.width().min(r.height()) * 0.18).min(10.0 * s);
    if f >= 3.0 {
        let br = r.right_bottom();
        p.add(egui::Shape::convex_polygon(
            vec![br + egui::vec2(-f, 0.0), br + egui::vec2(0.0, -f), br + egui::vec2(-f, -f)],
            edge,
            Stroke::NONE,
        ));
    }
    if !n.text.is_empty() {
        let pad = (3.0 * scale).max(1.0);
        let inner = r.shrink(pad);
        let font = egui::FontId::new((n.text_size * scale).max(1.0), note_font_family(&n.font));
        let col = note_text_color(bg);
        let mut job = egui::text::LayoutJob::simple(n.text.clone(), font, col, inner.width().max(1.0));
        job.halign = match n.align {
            1 => egui::Align::Center,
            2 => egui::Align::RIGHT,
            _ => egui::Align::LEFT,
        };
        job.justify = n.align == 3;
        let galley = p.layout_job(job);
        let g = galley.rect;
        let x = match n.align {
            1 => inner.center().x - g.center().x,
            2 => inner.right() - g.right(),
            _ => inner.left() - g.left(),
        };
        let y = match n.valign {
            1 => inner.center().y - g.center().y,
            2 => inner.bottom() - g.bottom(),
            _ => inner.top() - g.top(),
        };
        p.with_clip_rect(inner.intersect(p.clip_rect())).galley(egui::pos2(x, y), galley, col);
    }
    if selected {
        draw_selected(p, r);
        // resize grip: two short diagonal lines at the bottom-right corner
        let br = r.right_bottom() - egui::vec2(2.0, 2.0);
        let st = Stroke::new(1.2_f32, AMBER);
        for k in [4.0, 8.0] {
            p.line_segment([br + egui::vec2(-k, 0.0), br + egui::vec2(0.0, -k)], st);
        }
    }
}

// slot centre along the bar, base px
fn slot_u(i: u8) -> f32 {
    CLIP_PAD + SLOT_PITCH * (i as f32 + 0.5)
}

/// Clip from above, the part drawn under the cables: shadow, bar and slot grooves.
pub fn draw_clip_base(p: &egui::Painter, c: &Clip, origin: Pos2, scale: f32) {
    let at = |u: f32, v: f32| to_screen(c.local(u, v), origin, scale);
    let rect = |u0: f32, v0: f32, u1: f32, v1: f32| Rect::from_two_pos(at(u0, v0), at(u1, v1));
    let len = c.length();
    let round = 3.0 * scale.min(2.5);
    let full = rect(0.0, 0.0, len, CLIP_T);
    let s = scale.min(2.0);
    // soft drop shadow (two layers)
    p.rect_filled(full.translate(egui::vec2(1.5, 3.0) * s).expand(1.5 * s), round * 1.4, Color32::from_black_alpha(45));
    p.rect_filled(full.translate(egui::vec2(1.0, 2.0) * s), round, Color32::from_black_alpha(110));
    // body with a dark rim
    p.rect_filled(full, round, Color32::from_rgb(20, 20, 23));
    p.rect_filled(full.shrink(0.8 * s), round, Color32::from_rgb(58, 60, 65));
    // grooves
    let hg = SLOT_GAP * 0.5;
    for i in 0..c.slots {
        let u = slot_u(i);
        p.rect_filled(rect(u - hg, -0.01, u + hg, CLIP_T + 0.01), 0.0, Color32::from_rgb(24, 24, 27));
        // the groove floor is a touch lighter in the middle
        p.rect_filled(rect(u - hg * 0.45, 0.0, u + hg * 0.45, CLIP_T), 0.0, Color32::from_rgb(31, 31, 35));
    }
}

/// Clip from above, the part drawn over the cables: teeth, retaining tabs,
/// groove shadows, drop highlight and selection.
pub fn draw_clip(p: &egui::Painter, c: &Clip, origin: Pos2, scale: f32, selected: bool, highlight: Option<u8>) {
    let at = |u: f32, v: f32| to_screen(c.local(u, v), origin, scale);
    let rect = |u0: f32, v0: f32, u1: f32, v1: f32| Rect::from_two_pos(at(u0, v0), at(u1, v1));
    let len = c.length();
    let hg = SLOT_GAP * 0.5;
    let full = rect(0.0, 0.0, len, CLIP_T);
    let px = (0.9 * scale).max(1.0);
    let light = Color32::from_rgb(112, 115, 122);
    let dark = Color32::from_rgb(26, 26, 29);
    let tooth_col = Color32::from_rgb(70, 72, 78);

    // raised teeth (the end caps are teeth too)
    let mut bounds = vec![0.0];
    for i in 0..c.slots {
        bounds.push(slot_u(i) - hg);
        bounds.push(slot_u(i) + hg);
    }
    bounds.push(len);
    for (k, pair) in bounds.chunks(2).enumerate() {
        let (u0, u1) = (pair[0], pair[1]);
        let first = k == 0;
        let last = k == bounds.len() / 2 - 1;
        let r = rect(u0 + if first { 0.9 } else { 0.0 }, 0.9, u1 - if last { 0.9 } else { 0.0 }, CLIP_T - 0.9);
        p.rect_filled(r, 1.6 * scale.min(2.5), tooth_col);
        // bevel: lit top / left, dark bottom / right (screen space)
        p.line_segment([r.left_top() + egui::vec2(1.0, 0.5), r.right_top() + egui::vec2(-1.0, 0.5)], Stroke::new(px, light));
        p.line_segment([r.left_top() + egui::vec2(0.5, 1.0), r.left_bottom() + egui::vec2(0.5, -1.0)], Stroke::new(px * 0.8, with_alpha(light, 150)));
        p.line_segment([r.left_bottom() + egui::vec2(1.0, -0.5), r.right_bottom() + egui::vec2(-1.0, -0.5)], Stroke::new(px, dark));
    }
    for i in 0..c.slots {
        let u = slot_u(i);
        let held = !c.slot_free(i);
        // shadow both groove walls so a clipped cable looks sunk in
        let wall = |u: f32| [at(u, 0.0), at(u, CLIP_T)];
        let a = if held { 120 } else { 160 };
        p.line_segment(wall(u - hg + 0.5), Stroke::new(px * 1.2, Color32::from_black_alpha(a)));
        p.line_segment(wall(u + hg - 0.5), Stroke::new(px * 1.2, Color32::from_black_alpha(a / 2)));
        // retaining tabs overlap the cable edges so it looks tucked in
        let tab = SLOT_GAP * 0.24;
        for (u0, u1) in [(u - hg - 0.6, u - hg + tab), (u + hg - tab, u + hg + 0.6)] {
            let r = rect(u0, CLIP_T * 0.3, u1, CLIP_T * 0.7);
            p.rect_filled(r.translate(egui::vec2(0.5, 1.0) * scale.min(2.0)), 1.2 * scale.min(2.5), Color32::from_black_alpha(90));
            p.rect_filled(r, 1.2 * scale.min(2.5), tooth_col);
            p.line_segment([r.left_top() + egui::vec2(0.5, 0.5), r.right_top() + egui::vec2(-0.5, 0.5)], Stroke::new(px * 0.8, light));
        }
        if highlight == Some(i) {
            p.rect_stroke(rect(u - hg, -1.0, u + hg, CLIP_T + 1.0), 2.0, Stroke::new(2.0_f32, Color32::from_rgb(140, 230, 140)), egui::StrokeKind::Outside);
        }
    }
    p.rect_stroke(full, 3.0 * scale.min(2.5), Stroke::new(1.0_f32, Color32::from_rgb(16, 16, 18)), egui::StrokeKind::Inside);
    if selected {
        draw_selected(p, full);
    }
}

// ---- tests ----

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_round_trip() {
        let d = Decor {
            areas: vec![Area { rect: [0, 0, 64, 32], color: 2, label: "Mics".into() }],
            clips: vec![Clip { pos: [16, 16], slots: 4, vertical: false, held: vec![Held { slot: 1, cable: ((7, 1), (9, 2)), seq: 1 }] }],
            loose: vec![Loose { key: ((7, 3), (9, 1)), anchor: (9, 1), picked_start: true, at: [40.0, 60.5], color: 2 }],
            notes: vec![Note { rect: [10, 20, 36, 36], text: "Mic\nchain".into(), text_size: 14.0, color: NOTE_COLORS[2], font: "Mono".into(), align: 1, valign: 2 }],
            cable_top: Vec::new(),
        };
        let s = serde_json::to_string(&d).unwrap();
        assert_eq!(serde_json::from_str::<Decor>(&s).unwrap(), d);
        assert_eq!(serde_json::from_str::<Decor>("{}").unwrap(), Decor::default());
    }

    #[test]
    fn notes_load_from_old_and_new_json() {
        // json without a notes field still loads
        let old = r#"{"areas":[{"rect":[0,0,64,32],"color":1,"label":"Mics"}],"boards":[],"clips":[],"loose":[]}"#;
        let d: Decor = serde_json::from_str(old).unwrap();
        assert_eq!(d.areas.len(), 1);
        assert!(d.notes.is_empty());
        // a note with only its rect gets the defaults
        let d: Decor = serde_json::from_str(r#"{"notes":[{"rect":[0,0,36,36]}]}"#).unwrap();
        // no saved font means handwriting
        assert_eq!(d.notes, vec![Note { font: String::new(), ..Note::new([0, 0, 36, 36]) }]);
        assert_eq!(note_font_family(""), note_font_family(HANDWRITING));
        let n = Note { rect: [5, 6, 50, 40], text: "hi\nthere".into(), text_size: 22.5, color: [1, 2, 3], font: "DejaVu Serif".into(), align: 3, valign: 1 };
        let d = Decor { notes: vec![n], ..Default::default() };
        assert_eq!(serde_json::from_str::<Decor>(&serde_json::to_string(&d).unwrap()).unwrap(), d);
        assert_eq!(DecorItem::Note.size(false), [MODULE_W / 4, MODULE_W / 4]);
    }

    #[test]
    fn note_resize_is_free_with_a_minimum() {
        let r = resize_rect_free([0, 0, 36, 36], [false, true, false, true], [53.4, 3.0], NOTE_MIN);
        assert_eq!(r, [0, 0, 53, 16]);
    }

    #[test]
    fn shrinking_slots_drops_cables() {
        let mut c = Clip { pos: [0, 0], slots: 4, vertical: false, held: vec![Held { slot: 3, cable: ((1, 1), (2, 1)), seq: 0 }] };
        c.set_slots(2);
        assert!(c.held.is_empty());
    }

    #[test]
    fn rotating_a_clip_keeps_its_centre() {
        let mut c = Clip { pos: [100, 200], slots: 4, vertical: false, held: Vec::new() };
        let centre = |c: &Clip| {
            let [w, h] = c.size();
            [c.pos[0] as f32 + w / 2.0, c.pos[1] as f32 + h / 2.0]
        };
        let before = centre(&c);
        c.rotate();
        assert!(c.vertical);
        let after = centre(&c);
        assert!((before[0] - after[0]).abs() <= 0.5 && (before[1] - after[1]).abs() <= 0.5);
        c.rotate();
        assert_eq!(c.pos, [100, 200]);
        assert!(!c.vertical);
    }

    #[test]
    fn new_stop_goes_where_it_adds_least_length() {
        let (a, b) = (Pos2::new(0.0, 0.0), Pos2::new(300.0, 0.0));
        let stops = [Pos2::new(100.0, 50.0), Pos2::new(200.0, 50.0)];
        assert_eq!(best_insert(a, b, &stops, Pos2::new(40.0, 20.0)), 0);
        assert_eq!(best_insert(a, b, &stops, Pos2::new(150.0, 60.0)), 1);
        assert_eq!(best_insert(a, b, &stops, Pos2::new(260.0, 20.0)), 2);
        assert_eq!(best_insert(a, b, &[], Pos2::new(5.0, 5.0)), 0);
    }

    #[test]
    fn stops_order_by_seq_then_along_the_cable() {
        let (a, b) = (Pos2::new(0.0, 0.0), Pos2::new(100.0, 0.0));
        // seq wins over position, even if the route doubles back
        let mut pts = vec![(1u32, Pos2::new(80.0, 0.0)), (2, Pos2::new(20.0, 0.0))];
        order_points(a, b, &mut pts, |p| *p);
        assert_eq!(pts[0].0, 1);
        // no seq: by distance along start->end
        let mut pts = vec![(0u32, Pos2::new(80.0, 0.0)), (0, Pos2::new(20.0, 0.0))];
        order_points(a, b, &mut pts, |p| *p);
        assert_eq!(pts[0].1.x, 20.0);
    }

    #[test]
    fn replugged_cable_keeps_its_stops_unplugged_loses_them() {
        let (old, new, other) = (((1, 1), (2, 1)), ((1, 1), (3, 1)), ((5, 1), (6, 1)));
        let clip = |held: Vec<Held>| Clip { pos: [0, 0], slots: 4, vertical: false, held };
        let mut ui = DecorUi::default();
        ui.model.clips = vec![
            clip(vec![Held { slot: 0, cable: old, seq: 1 }, Held { slot: 1, cable: other, seq: 1 }]),
            clip(vec![Held { slot: 2, cable: old, seq: 2 }]),
        ];
        assert!(ui.is_clipped(old));
        assert!(ui.rekey(old, Some(new)));
        assert!(!ui.is_clipped(old));
        let seqs: Vec<(u8, u32)> = ui.model.clips.iter().flat_map(|c| c.held.iter().filter(|h| h.cable == new).map(|h| (h.slot, h.seq))).collect();
        assert_eq!(seqs, vec![(0, 1), (2, 2)]);
        assert!(ui.rekey(new, None));
        assert!(!ui.is_clipped(new));
        assert!(ui.is_clipped(other));
        assert!(!ui.rekey(new, None));
    }

    #[test]
    fn resize_keeps_minimum() {
        let r = resize_rect([0, 0, 128, 64], [false, true, false, false], [5.0, 0.0], [64, 32]);
        assert_eq!(r, [0, 0, 64, 64]);
    }

    #[test]
    fn area_holds_what_lies_inside_it() {
        let mut ui = DecorUi::default();
        ui.model.areas.push(Area { rect: [0, 0, 400, 400], color: 0, label: String::new() });
        ui.model.areas.push(Area { rect: [16, 16, 64, 64], color: 0, label: String::new() }); // nested
        ui.model.areas.push(Area { rect: [380, 0, 64, 64], color: 0, label: String::new() }); // sticks out
        ui.model.clips.push(Clip { pos: [100, 100], slots: 4, vertical: false, held: Vec::new() });
        ui.model.clips.push(Clip { pos: [600, 100], slots: 4, vertical: false, held: Vec::new() });
        let inside: Vec<DecorRef> = ui.inside(DecorRef::Area(0)).into_iter().map(|x| x.0).collect();
        assert_eq!(inside, vec![DecorRef::Area(1), DecorRef::Clip(0)]);
        ui.set_pos(DecorRef::Clip(0), [116, 132]);
        assert_eq!(ui.model.clips[0].pos, [116, 132]);
    }

    #[test]
    fn resize_stops_at_what_is_inside() {
        // contents span x 100..300, y 50..200; dragging the right edge to
        // x = 150 stops at 300, the left edge to 250 stops at 100
        let keep = [100, 50, 300, 200];
        let r = resize_rect([0, 0, 400, 400], [false, true, false, false], [150.0, 0.0], [32, 32]);
        assert_eq!(keep_inside(r, [false, true, false, false], keep), [0, 0, 300, 400]);
        let r = resize_rect([0, 0, 400, 400], [true, false, false, false], [250.0, 0.0], [32, 32]);
        assert_eq!(keep_inside(r, [true, false, false, false], keep), [100, 0, 300, 400]);
    }
}
