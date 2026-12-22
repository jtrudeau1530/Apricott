//! Canvas decor: areas, notes and clips. Visual only, never changes routing.

use apricott_common::id::{JackId, ModuleId};
use apricott_common::module::{overlaps_sized, snap, MODULE_H, MODULE_W};

use super::rack_viewport;
use crate::art;
use crate::decor::{self, Area, Clip, DecorDrag, DecorItem, DecorRef, DecorTool, Held, Note, Part};
use crate::state::AppState;

// grab a cable within this many screen px of its middle
const CABLE_GRAB_RADIUS: f32 = 8.0;
// but not this close to its plugs, those are for re-patching
const CABLE_END_CLEAR: f32 = 24.0;
// a grabbed cable drops into a free slot this close
const SLOT_SNAP: f32 = 14.0;

fn module_at(state: &AppState, pos: egui::Pos2, origin: egui::Pos2) -> bool {
    state.modules.values().any(|m| state.rack.module_rect(m.pos, m.size, origin).contains(pos))
}

// ---- cable routes ----

// jack_world_pos already includes the module drag, don't add it again
fn live_jack_pos(state: &AppState, jack: JackId, origin: egui::Pos2) -> Option<egui::Pos2> {
    state.jack_world_pos(jack, origin)
}

// `r` (canvas px) overlaps a module not in `skip`, or a missing mod's space
fn clip_on_module(state: &AppState, r: [i32; 4], skip: &[ModuleId]) -> bool {
    state.taken_except(|id| skip.contains(&id)).any(|(p, sz)| overlaps_sized(p, sz, [r[0], r[1]], [r[2], r[3]]))
}

// change clip `i`, unless that puts it on a module
fn edit_clip(state: &mut AppState, i: usize, f: impl FnOnce(&mut Clip)) {
    let Some(mut c) = state.decor.model.clips.get(i).cloned() else { return };
    f(&mut c);
    if c == state.decor.model.clips[i] {
        return;
    }
    if clip_on_module(state, c.rect(), &[]) {
        state.ui_sounds.play_module_in();
        return;
    }
    state.decor.model.clips[i] = c;
    state.decor.changed = true;
}

/// Route every clipped cable this frame and drop clips of cables that are gone.
pub fn compute_routes(state: &mut AppState, origin: egui::Pos2, cursor: Option<egui::Pos2>) {
    state.decor.routes.clear();
    let keys: std::collections::HashMap<decor::CableKey, apricott_common::id::CableId> =
        state.cables.keys().filter_map(|id| state.cable_key(id).map(|k| (k, id))).collect();
    if !state.modules.is_empty() && !state.cable_interaction.is_dragging() {
        // a loose cable goes with its module, or when that jack gets a real cable
        let before = state.decor.model.loose.len();
        let alive: Vec<bool> = state
            .decor
            .model
            .loose
            .iter()
            .map(|l| {
                state.jack_at_addr(l.anchor).is_some_and(|j| !state.cables.values().any(|c| c.from_jack == j || c.to_jack == j))
            })
            .collect();
        let mut it = alive.iter();
        state.decor.model.loose.retain(|_| *it.next().unwrap_or(&true));
        if state.decor.model.loose.len() != before {
            state.decor.changed = true;
        }
        let loose_keys: Vec<decor::CableKey> = state.decor.model.loose.iter().map(|l| l.key).collect();
        for c in &mut state.decor.model.clips {
            c.held.retain(|h| keys.contains_key(&h.cable) || loose_keys.contains(&h.cable));
        }
    }
    compute_loose(state, origin);
    let scale = state.rack.scale;
    let grabbed = match &state.decor.drag {
        Some(DecorDrag::Cable { key, .. }) => Some(*key),
        _ => None,
    };
    for (key, id) in &keys {
        let mut pts: Vec<(egui::Pos2, egui::Vec2, u32, usize, [f32; 2])> = state
            .decor
            .model
            .clips
            .iter()
            .enumerate()
            .flat_map(|(ci, c)| {
                c.held
                    .iter()
                    .filter(|h| h.cable == *key)
                    .map(move |h| (decor::to_screen(c.slot_point(h.slot), origin, scale), c.pass_dir() * c.channel_half() * scale, h.seq, ci, c.bar_ends(h.slot).map(|e| e * scale)))
            })
            .collect();
        if pts.is_empty() && grabbed != Some(*key) {
            continue;
        }
        let Some(c) = state.cables.get(*id) else { continue };
        let (Some(a), Some(b)) = (live_jack_pos(state, c.from_jack, origin), live_jack_pos(state, c.to_jack, origin)) else {
            continue;
        };
        decor::order_points(a, b, &mut pts, |p| (p.2, p.0));
        if grabbed == Some(*key) {
            // grabbed point goes where it adds the least length
            let target = state.decor.slot_target.and_then(|(ci, s)| {
                state.decor.model.clips.get(ci).map(|c| (ci, decor::to_screen(c.slot_point(s), origin, scale), c.pass_dir() * c.channel_half() * scale, c.bar_ends(s).map(|e| e * scale)))
            });
            if let Some((tci, ..)) = target {
                pts.retain(|p| p.3 != tci); // already in this clip
            }
            if let Some((p, d, e)) = target.map(|t| (t.1, t.2, t.3)).or(cursor.map(|p| (p, egui::Vec2::ZERO, [0.0; 2]))) {
                let stops: Vec<egui::Pos2> = pts.iter().map(|x| x.0).collect();
                let i = decor::best_insert(a, b, &stops, p);
                pts.insert(i, (p, d, 0, usize::MAX, e));
            }
        }
        if pts.is_empty() {
            continue;
        }
        let mut route = vec![(a, egui::Vec2::ZERO, [0.0; 2])];
        route.extend(pts.into_iter().map(|p| (p.0, p.1, p.4)));
        route.push((b, egui::Vec2::ZERO, [0.0; 2]));
        state.decor.routes.insert(*id, route);
    }
    compute_lift_routes(state, origin);
}

// loose cables run from the plugged jack through their stops to the plug
fn compute_loose(state: &mut AppState, origin: egui::Pos2) {
    let scale = state.rack.scale;
    let mut out = Vec::new();
    for (index, l) in state.decor.model.loose.iter().enumerate() {
        let Some(jack) = state.jack_at_addr(l.anchor) else { continue };
        let Some(anchor) = live_jack_pos(state, jack, origin) else { continue };
        let plug = decor::to_screen(l.at, origin, scale);
        let (a, b) = if l.picked_start { (plug, anchor) } else { (anchor, plug) };
        let mut pts: Vec<(egui::Pos2, egui::Vec2, u32, [f32; 2])> = state
            .decor
            .model
            .clips
            .iter()
            .flat_map(|c| {
                c.held
                    .iter()
                    .filter(|h| h.cable == l.key)
                    .map(move |h| (decor::to_screen(c.slot_point(h.slot), origin, scale), c.pass_dir() * c.channel_half() * scale, h.seq, c.bar_ends(h.slot).map(|e| e * scale)))
            })
            .collect();
        decor::order_points(a, b, &mut pts, |p| (p.2, p.0));
        let mut route = vec![(a, egui::Vec2::ZERO, [0.0; 2])];
        route.extend(pts.into_iter().map(|p| (p.0, p.1, p.3)));
        route.push((b, egui::Vec2::ZERO, [0.0; 2]));
        out.push(decor::LooseDraw { index, route, loose_is_start: l.picked_start, up: state.jack_upright(jack), color: l.color });
    }
    state.decor.loose_draw = out;
}

// a clipped cable picked up by one plug keeps its stops
fn compute_lift_routes(state: &mut AppState, origin: egui::Pos2) {
    state.decor.lift_routes.clear();
    if !state.cable_interaction.is_dragging() {
        return;
    }
    let scale = state.rack.scale;
    let mut out = Vec::new();
    for l in &state.decor.lifted {
        let hand = if state.cable_interaction.from_jack() == Some(l.anchor) {
            state.cable_interaction.cursor_pos()
        } else {
            state.pair_drag.as_ref().filter(|pd| pd.anchor == l.anchor).map(|pd| pd.cursor)
        };
        let (Some(hand), Some(anchor)) = (hand, live_jack_pos(state, l.anchor, origin)) else { continue };
        let (a, b) = if l.picked_start { (hand, anchor) } else { (anchor, hand) };
        let mut pts: Vec<(egui::Pos2, egui::Vec2, u32, [f32; 2])> = state
            .decor
            .model
            .clips
            .iter()
            .flat_map(|c| {
                c.held
                    .iter()
                    .filter(|h| h.cable == l.key)
                    .map(move |h| (decor::to_screen(c.slot_point(h.slot), origin, scale), c.pass_dir() * c.channel_half() * scale, h.seq, c.bar_ends(h.slot).map(|e| e * scale)))
            })
            .collect();
        if pts.is_empty() {
            continue;
        }
        decor::order_points(a, b, &mut pts, |p| (p.2, p.0));
        let mut route = vec![(a, egui::Vec2::ZERO, [0.0; 2])];
        route.extend(pts.into_iter().map(|p| (p.0, p.1, p.3)));
        route.push((b, egui::Vec2::ZERO, [0.0; 2]));
        out.push((l.anchor, route));
    }
    state.decor.lift_routes = out;
}

fn loose_at(state: &AppState, pos: egui::Pos2) -> Option<usize> {
    state
        .decor
        .loose_hits
        .iter()
        .filter(|(_, c, r)| c.distance(pos) <= *r)
        .min_by(|a, b| a.1.distance(pos).total_cmp(&b.1.distance(pos)))
        .map(|h| h.0)
}

fn cable_ends(state: &AppState, key: decor::CableKey, origin: egui::Pos2) -> Option<(egui::Pos2, egui::Pos2)> {
    let id = state.cables.keys().find(|id| state.cable_key(*id) == Some(key))?;
    let c = state.cables.get(id)?;
    Some((live_jack_pos(state, c.from_jack, origin)?, live_jack_pos(state, c.to_jack, origin)?))
}

// new stops go where they add the least length, then get renumbered
fn add_stop(state: &mut AppState, key: decor::CableKey, ci: usize, slot: u8, from: Option<(usize, u32)>, origin: egui::Pos2) {
    let scale = state.rack.scale;
    let Some(clip) = state.decor.model.clips.get_mut(ci) else { return };
    if let Some(h) = clip.held.iter_mut().find(|h| h.cable == key) {
        h.slot = slot;
        return;
    }
    if let Some((_, seq)) = from.filter(|f| f.0 == ci && f.1 > 0) {
        clip.held.push(Held { slot, cable: key, seq });
        return;
    }
    let new_pt = decor::to_screen(clip.slot_point(slot), origin, scale);
    clip.held.push(Held { slot, cable: key, seq: 0 });
    let new_hi = clip.held.len() - 1;
    let Some((a, b)) = cable_ends(state, key, origin) else { return };
    let mut stops: Vec<(usize, usize, egui::Pos2, u32)> = state
        .decor
        .model
        .clips
        .iter()
        .enumerate()
        .flat_map(|(ci, c)| {
            c.held
                .iter()
                .enumerate()
                .filter(|(_, h)| h.cable == key)
                .map(move |(hi, h)| (ci, hi, decor::to_screen(c.slot_point(h.slot), origin, scale), h.seq))
        })
        .filter(|s| (s.0, s.1) != (ci, new_hi))
        .collect();
    decor::order_points(a, b, &mut stops, |s| (s.3, s.2));
    let pts: Vec<egui::Pos2> = stops.iter().map(|s| s.2).collect();
    let i = decor::best_insert(a, b, &pts, new_pt);
    stops.insert(i, (ci, new_hi, new_pt, 0));
    for (n, (sci, shi, _, _)) in stops.into_iter().enumerate() {
        if let Some(h) = state.decor.model.clips.get_mut(sci).and_then(|c| c.held.get_mut(shi)) {
            h.seq = n as u32 + 1;
        }
    }
}

// clipped cable in a groove at `p` as (clip, held index)
fn held_at(state: &AppState, p: egui::Pos2, origin: egui::Pos2) -> Option<(usize, usize)> {
    let scale = state.rack.scale;
    for (ci, c) in state.decor.model.clips.iter().enumerate().rev() {
        let [w, h] = c.size();
        let r = egui::Rect::from_min_size(decor::to_screen([c.pos[0] as f32, c.pos[1] as f32], origin, scale), egui::vec2(w, h) * scale);
        if !r.expand(2.0).contains(p) {
            continue;
        }
        for (hi, hd) in c.held.iter().enumerate() {
            let sp = decor::to_screen(c.slot_point(hd.slot), origin, scale);
            let along = if c.vertical { (p.y - sp.y).abs() } else { (p.x - sp.x).abs() };
            if along <= decor::SLOT_GAP * 0.5 * scale + 1.0 {
                return Some((ci, hi));
            }
        }
    }
    None
}

// ---- drawing ----

// grid-snapped [x, y, w, h] for an item dropped centred at `c`
fn place_rect(item: DecorItem, vertical: bool, c: [f32; 2]) -> [i32; 4] {
    let [w, h] = item.size(vertical);
    let at = snap([c[0] - w as f32 / 2.0, c[1] - h as f32 / 2.0]);
    [at[0], at[1], w, h]
}

/// Draw a catalog item at screen rect `r`.
pub fn draw_item(painter: &egui::Painter, item: DecorItem, vertical: bool, r: egui::Rect, scale: f32) {
    match item {
        DecorItem::Clip(n) => {
            let c = Clip { pos: [0, 0], slots: n, vertical, held: Vec::new() };
            decor::draw_clip_body(painter, &c, r.min, scale);
            decor::draw_clip_teeth(painter, &c, r.min, scale);
        }
        DecorItem::Area => {
            let [w, h] = item.size(false);
            decor::draw_area(painter, &Area { rect: [0, 0, w, h], color: 0, label: String::new() }, r, scale, false)
        }
        DecorItem::Note => {
            let [w, h] = item.size(false);
            decor::draw_note(painter, &Note::new([0, 0, w, h]), r, scale, false)
        }
    }
}

// where a dragged-in item would land
fn draw_place_ghost(painter: &egui::Painter, state: &AppState, origin: egui::Pos2, cursor: Option<egui::Pos2>, clips: bool) {
    let (Some(DecorDrag::Place { item, vertical }), Some(c)) = (&state.decor.drag, cursor) else { return };
    if matches!(item, DecorItem::Clip(_) | DecorItem::Note) != clips {
        return;
    }
    let scale = state.rack.scale;
    let r = place_rect(*item, *vertical, state.rack.to_canvas(c, origin));
    let sr = decor::screen_rect(r, origin, scale);
    draw_item(painter, *item, *vertical, sr, scale);
    draw_place_outline(painter, matches!(item, DecorItem::Clip(_)) && clip_on_module(state, r, &[]), sr);
}

// green where it can go, red where it can't
fn draw_place_outline(painter: &egui::Painter, blocked: bool, sr: egui::Rect) {
    let name = if blocked { "decor/place-blocked" } else { "decor/place-ok" };
    art::draw9(painter, name, sr.expand(2.0), 1.0, [5.0; 4], egui::Color32::WHITE);
}

/// Areas, plus the outline of one being drawn.
pub fn draw_under(painter: &egui::Painter, state: &AppState, origin: egui::Pos2, cursor: Option<egui::Pos2>) {
    let scale = state.rack.scale;
    let d = &state.decor;
    for (i, a) in d.model.areas.iter().enumerate() {
        decor::draw_area(painter, a, decor::screen_rect(a.rect, origin, scale), scale, d.is_selected(DecorRef::Area(i)));
    }
    if let (Some(DecorDrag::Create { tool, start }), Some(c)) = (&d.drag, cursor) {
        let r = decor::rect_from_drag(*start, state.rack.to_canvas(c, origin), decor::min_size(*tool));
        let sr = decor::screen_rect(r, origin, scale);
        let _ = tool;
        decor::draw_area(painter, &Area { rect: r, color: next_area_color(state), label: String::new() }, sr, scale, false);
    }
    draw_place_ghost(painter, state, origin, cursor, false);
}

/// Clip bodies, drawn before the cables.
pub fn draw_clip_bases(painter: &egui::Painter, state: &AppState, origin: egui::Pos2) {
    for c in &state.decor.model.clips {
        decor::draw_clip_body(painter, c, origin, state.rack.scale);
    }
}

/// Clip teeth, highlight and selection, and a clip being placed, over the cables.
pub fn draw_over(painter: &egui::Painter, state: &AppState, origin: egui::Pos2, cursor: Option<egui::Pos2>) {
    let scale = state.rack.scale;
    for (i, c) in state.decor.model.clips.iter().enumerate() {
        decor::draw_clip_teeth(painter, c, origin, scale);
        let hl = state.decor.slot_target.filter(|(ci, _)| *ci == i).map(|(_, s)| s);
        decor::draw_clip(painter, c, origin, scale, state.decor.is_selected(DecorRef::Clip(i)), hl);
    }
    draw_place_ghost(painter, state, origin, cursor, true);
}

/// Sticky notes, over the modules and under the cables.
pub fn draw_notes(painter: &egui::Painter, state: &AppState, origin: egui::Pos2) {
    let scale = state.rack.scale;
    for (i, n) in state.decor.model.notes.iter().enumerate() {
        decor::draw_note(painter, n, decor::screen_rect(n.rect, origin, scale), scale, state.decor.is_selected(DecorRef::Note(i)));
    }
}

/// R turns the clip being placed or held, or the selected or hovered one.
pub fn rotate_key(state: &mut AppState, cursor: Option<egui::Pos2>) {
    match &mut state.decor.drag {
        // a clip in the hand turns about the pointer, the slot held stays under it
        Some(DecorDrag::Move { what: DecorRef::Clip(i), grab, decor, carried, turned, .. }) if decor.is_empty() && carried.is_empty() => {
            if let Some(c) = state.decor.model.clips.get_mut(*i) {
                c.vertical = !c.vertical;
                *grab = [grab[1], grab[0]];
                *turned = !*turned;
                state.decor.changed = true;
            }
            return;
        }
        // not while anything else is in the hand
        Some(DecorDrag::Move { .. }) => return,
        Some(DecorDrag::Place { item: DecorItem::Clip(_), vertical }) => {
            *vertical = !*vertical;
            return;
        }
        _ => {}
    }
    let origin = state.rack_origin;
    let target = match state.decor.sel {
        Some(DecorRef::Clip(i)) => Some(i),
        _ => cursor.and_then(|p| match decor::hit(&state.decor, p, origin, state.rack.scale, false) {
            Some((DecorRef::Clip(i), _)) => Some(i),
            _ => None,
        }),
    };
    if let Some(i) = target {
        rotate_clip(state, i);
    }
}

// turn clip `i` about its centre, or about a corner if the centre puts it on a module
fn rotate_clip(state: &mut AppState, i: usize) {
    let Some(mut c) = state.decor.model.clips.get(i).cloned() else { return };
    let ([x, y], [w0, h0]) = (c.pos, c.size());
    c.rotate();
    let [w1, h1] = c.size();
    let (dx, dy) = ((w0 - w1).round() as i32, (h0 - h1).round() as i32);
    for p in [c.pos, [x, y], [x + dx, y], [x, y + dy], [x + dx, y + dy]] {
        c.pos = p;
        if !clip_on_module(state, c.rect(), &[]) {
            state.decor.model.clips[i] = c;
            state.decor.changed = true;
            return;
        }
    }
    state.ui_sounds.play_module_in();
}

fn next_area_color(state: &AppState) -> usize {
    state.decor.model.areas.len() % decor::AREA_COLORS.len()
}

/// Cursor shape over decor handles or with a tool.
pub fn hover_cursor(ctx: &egui::Context, state: &AppState, pos: egui::Pos2, origin: egui::Pos2) {
    if state.decor.tool.is_some() {
        ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
        return;
    }
    if loose_at(state, pos).is_some() {
        ctx.set_cursor_icon(egui::CursorIcon::Grab);
        return;
    }
    let over = module_at(state, pos, origin);
    let icon = match decor::hit(&state.decor, pos, origin, state.rack.scale, over).map(|h| h.1) {
        Some(Part::Resize(e)) => match e {
            [true, _, true, _] | [_, true, _, true] => egui::CursorIcon::ResizeNwSe,
            [true, _, _, true] | [_, true, true, _] => egui::CursorIcon::ResizeNeSw,
            [true, ..] | [_, true, ..] => egui::CursorIcon::ResizeHorizontal,
            _ => egui::CursorIcon::ResizeVertical,
        },
        Some(Part::Move) => egui::CursorIcon::Grab,
        Some(Part::Label) => egui::CursorIcon::PointingHand,
        // cables are grabbable over modules too
        _ if decor::cable_at(&state.decor.paths, pos, CABLE_GRAB_RADIUS, CABLE_END_CLEAR).is_some() => egui::CursorIcon::Grab,
        // blank space inside an area moves it
        Some(Part::Body) => egui::CursorIcon::Grab,
        _ => return,
    };
    ctx.set_cursor_icon(icon);
}

// ---- interaction ----

/// Start a primary drag. Returns true if decor took it.
pub fn drag_started(state: &mut AppState, pos: egui::Pos2, origin: egui::Pos2, additive: bool) -> bool {
    let canvas = state.rack.to_canvas(pos, origin);
    match state.decor.tool {
        Some(tool @ DecorTool::Area) => {
            state.decor.drag = Some(DecorDrag::Create { tool, start: canvas });
            return true;
        }
        None => {}
    }
    // pick up a loose plug
    if let Some(i) = loose_at(state, pos) {
        return crate::cable::interaction::pick_up_loose(state, i, pos);
    }
    // lift a cable out of that clip only
    if let Some((ci, hi)) = held_at(state, pos, origin) {
        let h = state.decor.model.clips[ci].held.remove(hi);
        state.decor.changed = true;
        state.decor.drag = Some(DecorDrag::Cable { key: h.cable, from: Some((ci, h.seq)) });
        state.ui_sounds.play_jack_out();
        return true;
    }
    let over = module_at(state, pos, origin);
    if let Some((what, part)) = decor::hit(&state.decor, pos, origin, state.rack.scale, over) {
        match part {
            Part::Resize(edges) => {
                // can't shrink past what's inside it
                let keep = state.decor.rect_of(what).and_then(|r| {
                    let mut boxes: Vec<[i32; 4]> = state.decor.inside(what).iter().filter_map(|(w, _)| state.decor.rect_of(*w)).collect();
                    boxes.extend(carried_modules(state, what, r, &state.decor.inside(what)).iter().map(|(id, p)| {
                        let sz = state.modules.get(*id).map(|m| m.size).unwrap_or([MODULE_W, MODULE_H]);
                        [p[0], p[1], sz[0], sz[1]]
                    }));
                    if boxes.is_empty() {
                        return None;
                    }
                    let k = boxes.iter().fold([i32::MAX, i32::MAX, i32::MIN, i32::MIN], |k, b| {
                        [k[0].min(b[0]), k[1].min(b[1]), k[2].max(b[0] + b[2]), k[3].max(b[1] + b[3])]
                    });
                    // header bar stays clear of the contents
                    let (side, top) = match what {
                        DecorRef::Area(_) => (0, decor::AREA_HEADER.ceil() as i32),
                        DecorRef::Clip(_) | DecorRef::Note(_) => (0, 0),
                    };
                    let k = [k[0] - side, k[1] - top, k[2] + side, k[3] + side];
                    Some([k[0].max(r[0]), k[1].max(r[1]), k[2].min(r[0] + r[2]), k[3].min(r[1] + r[3])])
                });
                state.decor.sel = Some(what);
                state.decor.drag = Some(DecorDrag::Resize { what, edges, keep });
                return true;
            }
            Part::Body if additive => {}
            Part::Body if matches!(what, DecorRef::Area(_))
                && decor::cable_at(&state.decor.paths, pos, CABLE_GRAB_RADIUS, CABLE_END_CLEAR).is_none() =>
            {
                start_move(state, what, canvas);
                return true;
            }
            Part::Move | Part::Label => {
                start_move(state, what, canvas);
                return true;
            }
            Part::Body => {}
        }
    }
    // a cable over a module wins
    if let Some(id) = decor::cable_at(&state.decor.paths, pos, CABLE_GRAB_RADIUS, CABLE_END_CLEAR) {
        if let Some(key) = state.cable_key(id) {
            // keeps its stops, dropping in a free slot adds one
            state.decor.drag = Some(DecorDrag::Cable { key, from: None });
            state.ui_sounds.play_jack_out();
            return true;
        }
    }
    false
}

// modules whose centre is inside `r`
fn carried_modules(state: &AppState, what: DecorRef, r: [i32; 4], _decor_in: &[(DecorRef, [i32; 2])]) -> Vec<(ModuleId, [i32; 2])> {
    let holders: Vec<[i32; 4]> = match what {
        DecorRef::Area(_) => vec![r],
        DecorRef::Clip(_) | DecorRef::Note(_) => Vec::new(),
    };
    state
        .modules
        .iter()
        .filter(|(_, m)| {
            let c = [m.pos[0] + m.size[0] / 2, m.pos[1] + m.size[1] / 2];
            holders.iter().any(|r| c[0] >= r[0] && c[0] < r[0] + r[2] && c[1] >= r[1] && c[1] < r[1] + r[3])
        })
        .map(|(id, m)| (id, m.pos))
        .collect()
}

// loose plugs lying on `r`
fn loose_on(state: &AppState, what: DecorRef, r: [i32; 4]) -> Vec<(usize, [f32; 2])> {
    match what {
        DecorRef::Clip(_) | DecorRef::Note(_) => Vec::new(),
        _ => state
            .decor
            .model
            .loose
            .iter()
            .enumerate()
            .filter(|(_, l)| l.at[0] >= r[0] as f32 && l.at[0] < (r[0] + r[2]) as f32 && l.at[1] >= r[1] as f32 && l.at[1] < (r[1] + r[3]) as f32)
            .map(|(i, l)| (i, l.at))
            .collect(),
    }
}

// an area carries what's inside it, a selection moves together
fn start_move(state: &mut AppState, what: DecorRef, canvas: [f32; 2]) {
    let Some(r) = state.decor.rect_of(what) else { return };
    let group = state.decor.is_selected(what);
    if !group {
        // unselected, it moves alone
        state.decor.select_only(what);
        state.selected.clear();
    } else {
        // the grabbed one leads
        if let Some(old) = state.decor.sel.filter(|o| *o != what) {
            state.decor.multi.push(old);
        }
        state.decor.sel = Some(what);
        state.decor.multi.retain(|x| *x != what);
    }
    let mut decor_in = state.decor.inside(what);
    let mut carried = carried_modules(state, what, r, &decor_in);
    let mut loose = loose_on(state, what, r);
    if group {
        for o in state.decor.multi.clone() {
            let Some(or) = state.decor.rect_of(o) else { continue };
            let inner = state.decor.inside(o);
            carried.extend(carried_modules(state, o, or, &inner));
            loose.extend(loose_on(state, o, or));
            decor_in.push((o, [or[0], or[1]]));
            decor_in.extend(inner);
        }
        for id in state.selected.iter() {
            if let Some(m) = state.modules.get(*id) {
                carried.push((*id, m.pos));
            }
        }
    }
    decor_in.retain(|(w, _)| *w != what);
    let mut seen = Vec::new();
    decor_in.retain(|(w, _)| if seen.contains(w) { false } else { seen.push(*w); true });
    let mut seen_m = Vec::new();
    carried.retain(|(id, _)| if seen_m.contains(id) { false } else { seen_m.push(*id); true });
    loose.sort_by_key(|(i, _)| *i);
    loose.dedup_by_key(|(i, _)| *i);
    state.decor.drag = Some(DecorDrag::Move {
        what,
        grab: [canvas[0] - r[0] as f32, canvas[1] - r[1] as f32],
        orig: [r[0], r[1]],
        carried,
        decor: decor_in,
        loose,
        turned: false,
    });
}

/// Move modules and selected decor together.
pub fn start_group_move(state: &mut AppState, pos: egui::Pos2, origin: egui::Pos2) -> bool {
    let Some(what) = state.decor.selection().first().copied() else { return false };
    let canvas = state.rack.to_canvas(pos, origin);
    start_move(state, what, canvas);
    state.decor.drag.is_some()
}

/// Delete selected decor and modules dropped on the trash.
pub fn trash_drag(state: &mut AppState) {
    let Some(DecorDrag::Move { what, orig, carried, decor, loose, turned, .. }) = state.decor.drag.take() else { return };
    restore_carried(state, &carried);
    move_back(state, what, orig, &decor, &loose, turned);
    let sel = state.decor.selection();
    state.decor.delete_many(sel);
    state.decor.changed = true;
    state.delete_selected();
    state.selected.clear();
}

/// Bring the clicked cable to the top.
pub fn raise_cable_at(state: &mut AppState, pos: egui::Pos2) {
    if let Some(id) = decor::cable_at(&state.decor.paths, pos, CABLE_GRAB_RADIUS, CABLE_END_CLEAR) {
        state.raise_cable(id);
    }
}

/// Add decor in box `b` to the selection. Areas must be fully inside.
pub fn box_select(state: &mut AppState, b: egui::Rect, origin: egui::Pos2) {
    let scale = state.rack.scale;
    let d = &state.decor;
    let refs: Vec<DecorRef> = (0..d.model.areas.len())
        .map(DecorRef::Area)
        .chain((0..d.model.clips.len()).map(DecorRef::Clip))
        .chain((0..d.model.notes.len()).map(DecorRef::Note))
        .filter(|w| {
            let Some(r) = d.rect_of(*w) else { return false };
            let sr = decor::screen_rect(r, origin, scale);
            match w {
                DecorRef::Area(_) => b.contains_rect(sr),
                _ => b.intersects(sr),
            }
        })
        .collect();
    for w in refs {
        if !state.decor.is_selected(w) {
            state.decor.toggle_selected(w);
        }
    }
}

// carried modules only moved on screen, put them back
fn restore_carried(state: &mut AppState, carried: &[(ModuleId, [i32; 2])]) {
    for (id, p) in carried {
        if let Some(m) = state.modules.get_mut(*id) {
            m.pos = *p;
        }
    }
}

// what stops a decor move landing: moved clips on a module, carried modules on anything left behind
fn move_conflicts(state: &AppState, what: DecorRef, orig: [i32; 2], turned: bool, carried: &[(ModuleId, [i32; 2])], decor: &[(DecorRef, [i32; 2])]) -> (Vec<[i32; 4]>, Vec<ModuleId>) {
    // not moved: nothing to refuse
    if state.decor.rect_of(what).is_none_or(|b| [b[0], b[1]] == orig && !turned) {
        return (vec![], vec![]);
    }
    let skip: Vec<ModuleId> = carried.iter().map(|(id, _)| *id).collect();
    let moving = |i: usize| DecorRef::Clip(i) == what || decor.iter().any(|(d, _)| *d == DecorRef::Clip(i));
    let (moved, still): (Vec<_>, Vec<_>) = state.decor.clip_boxes().into_iter().enumerate().partition(|(i, _)| moving(*i));
    let clips = moved
        .into_iter()
        .map(|(_, (p, sz))| [p[0], p[1], sz[0], sz[1]])
        .filter(|r| clip_on_module(state, *r, &skip))
        .collect();
    let left: Vec<_> = state.taken_except(|id| skip.contains(&id)).chain(still.into_iter().map(|(_, b)| b)).collect();
    let modules = skip
        .into_iter()
        .filter(|id| state.modules.get(*id).is_some_and(|m| left.iter().any(|(q, qs)| overlaps_sized(*q, *qs, m.pos, m.size))))
        .collect();
    (clips, modules)
}

/// Red marks on whatever stops the dragged decor landing: modules on `painter`, clips on `clip_painter`.
pub fn draw_move_blocked(painter: &egui::Painter, clip_painter: &egui::Painter, state: &AppState, origin: egui::Pos2) {
    let Some(DecorDrag::Move { what, orig, carried, decor, turned, .. }) = &state.decor.drag else { return };
    let (clips, modules) = move_conflicts(state, *what, *orig, *turned, carried, decor);
    let scale = state.rack.scale;
    for r in clips {
        draw_place_outline(clip_painter, true, decor::screen_rect(r, origin, scale));
    }
    for m in modules.iter().filter_map(|id| state.modules.get(*id)) {
        rack_viewport::draw_slot_glow(painter, "rack/slot-glow-occupied", state.rack.module_rect(m.pos, m.size, origin), scale);
    }
}

// the moved decor and carried modules land together, or it all goes back
fn commit_move(
    state: &mut AppState,
    what: DecorRef,
    orig: [i32; 2],
    carried: Vec<(ModuleId, [i32; 2])>,
    decor: Vec<(DecorRef, [i32; 2])>,
    loose: Vec<(usize, [f32; 2])>,
    turned: bool,
) {
    // the same test that draws the red outlines while dragging
    let (clips, modules) = move_conflicts(state, what, orig, turned, &carried, &decor);
    restore_carried(state, &carried);
    if !clips.is_empty() || !modules.is_empty() {
        move_back(state, what, orig, &decor, &loose, turned);
        state.ui_sounds.play_module_in();
        return;
    }
    let Some(b) = state.decor.rect_of(what) else { return };
    let delta = [b[0] - orig[0], b[1] - orig[1]];
    if delta == [0, 0] || carried.is_empty() {
        return;
    }
    let moves = carried.iter().map(|(id, p)| (*id, [p[0] + delta[0], p[1] + delta[1]])).collect();
    state.move_canvas(moves, true);
}

// everything back where it was
fn move_back(state: &mut AppState, what: DecorRef, orig: [i32; 2], decor: &[(DecorRef, [i32; 2])], loose: &[(usize, [f32; 2])], turned: bool) {
    if turned {
        if let DecorRef::Clip(i) = what {
            if let Some(c) = state.decor.model.clips.get_mut(i) {
                c.vertical = !c.vertical;
            }
        }
    }
    state.decor.set_pos(what, orig);
    for (w, o) in decor {
        state.decor.set_pos(*w, *o);
    }
    for (i, at) in loose {
        if let Some(l) = state.decor.model.loose.get_mut(*i) {
            l.at = *at;
        }
    }
}

/// Cancel a decor drag.
pub fn cancel_drag(state: &mut AppState) {
    if let Some(DecorDrag::Move { what, orig, carried, decor, loose, turned, .. }) = state.decor.drag.take() {
        commit_move(state, what, orig, carried, decor, loose, turned);
    }
}

/// Follow the pointer during a decor drag.
pub fn update_drag(state: &mut AppState, cursor: Option<egui::Pos2>, origin: egui::Pos2) {
    state.decor.slot_target = None;
    let Some(pos) = cursor else { return };
    let p = state.rack.to_canvas(pos, origin);
    let scale = state.rack.scale;
    let d = &mut state.decor;
    match &d.drag {
        Some(DecorDrag::Move { what, grab, orig, decor, carried, loose, .. }) => {
            let at = snap([p[0] - grab[0], p[1] - grab[1]]);
            let delta = [at[0] - orig[0], at[1] - orig[1]];
            let (what, decor, carried, loose) = (*what, decor.clone(), carried.clone(), loose.clone());
            d.set_pos(what, at);
            for (i, o) in loose {
                if let Some(l) = d.model.loose.get_mut(i) {
                    l.at = [o[0] + delta[0] as f32, o[1] + delta[1] as f32];
                }
            }
            // contents follow live, modules only on screen until the drop
            for (w, o) in decor {
                d.set_pos(w, [o[0] + delta[0], o[1] + delta[1]]);
            }
            d.changed = true;
            for (id, o) in carried {
                if let Some(m) = state.modules.get_mut(id) {
                    m.pos = [o[0] + delta[0], o[1] + delta[1]];
                }
            }
        }
        Some(DecorDrag::Resize { what, edges, keep }) => {
            let (edges, keep) = (*edges, *keep);
            let fit = |r: [i32; 4]| keep.map_or(r, |k| decor::keep_inside(r, edges, k));
            match *what {
                DecorRef::Area(i) => {
                    if let Some(a) = d.model.areas.get_mut(i) {
                        a.rect = fit(decor::resize_rect(a.rect, edges, p, decor::min_size(DecorTool::Area)));
                    }
                }
                DecorRef::Note(i) => {
                    if let Some(n) = d.model.notes.get_mut(i) {
                        // snap edges to the grid
                        n.rect = decor::resize_rect(n.rect, edges, p, decor::NOTE_MIN);
                    }
                }
                DecorRef::Clip(_) => {}
            }
            d.changed = true;
        }
        Some(DecorDrag::Cable { .. }) => {
            d.slot_target = d
                .model
                .clips
                .iter()
                .enumerate()
                .flat_map(|(ci, c)| {
                    (0..c.slots)
                        .filter(|s| c.slot_free(*s))
                        .map(move |s| (ci, s, decor::to_screen(c.slot_point(s), origin, scale).distance(pos)))
                })
                .filter(|x| x.2 <= SLOT_SNAP)
                .min_by(|a, b| a.2.total_cmp(&b.2))
                .map(|(ci, s, _)| (ci, s));
        }
        _ => {}
    }
}

/// Finish the decor drag.
pub fn finish_drag(state: &mut AppState, cursor: Option<egui::Pos2>, origin: egui::Pos2, canvas: egui::Rect) {
    let Some(drag) = state.decor.drag.take() else { return };
    match drag {
        DecorDrag::Create { tool, start } => {
            let Some(pos) = cursor else { return };
            let r = decor::rect_from_drag(start, state.rack.to_canvas(pos, origin), decor::min_size(tool));
            let color = next_area_color(state);
            state.decor.model.areas.push(Area { rect: r, color, label: String::new() });
            state.decor.select_only(DecorRef::Area(state.decor.model.areas.len() - 1));
            state.decor.tool = None;
            state.decor.changed = true;
        }
        DecorDrag::Move { what, orig, carried, decor, loose, turned, .. } => commit_move(state, what, orig, carried, decor, loose, turned),
        DecorDrag::Cable { key, from } => {
            // a dropped cable goes on top
            if let Some(id) = state.cables.keys().find(|c| state.cable_key(*c) == Some(key)) {
                state.raise_cable(id);
            }
            if let Some((ci, slot)) = state.decor.slot_target.take() {
                if ci < state.decor.model.clips.len() {
                    add_stop(state, key, ci, slot, from, origin);
                    state.ui_sounds.play_jack_in();
                }
            }
            state.decor.changed = true;
        }
        DecorDrag::Place { item, vertical } => {
            let Some(pos) = cursor.filter(|p| canvas.contains(*p)) else { return };
            let r = place_rect(item, vertical, state.rack.to_canvas(pos, origin));
            if matches!(item, DecorItem::Clip(_)) && clip_on_module(state, r, &[]) {
                state.ui_sounds.play_module_in();
                return;
            }
            let d = &mut state.decor;
            d.multi.clear();
            d.sel = Some(match item {
                DecorItem::Clip(slots) => {
                    d.model.clips.push(Clip { pos: [r[0], r[1]], slots, vertical, held: Vec::new() });
                    DecorRef::Clip(d.model.clips.len() - 1)
                }
                DecorItem::Area => {
                    let color = d.model.areas.len() % decor::AREA_COLORS.len();
                    d.model.areas.push(Area { rect: r, color, label: String::new() });
                    DecorRef::Area(d.model.areas.len() - 1)
                }
                DecorItem::Note => {
                    d.model.notes.push(Note::new(r));
                    DecorRef::Note(d.model.notes.len() - 1)
                }
            });
            d.changed = true;
            state.selected.clear();
        }
        _ => {}
    }
}

/// Primary click. Returns true if decor handled it.
pub fn clicked(state: &mut AppState, pos: egui::Pos2, origin: egui::Pos2, additive: bool) -> bool {
    if state.decor.tool.is_some() {
        return true;
    }
    let over = module_at(state, pos, origin);
    match decor::hit(&state.decor, pos, origin, state.rack.scale, over) {
        // Shift/Ctrl-click toggles selection
        Some((what, _)) if additive => {
            state.decor.toggle_selected(what);
            true
        }
        Some((DecorRef::Area(i), Part::Label)) => {
            state.decor.select_only(DecorRef::Area(i));
            let label = state.decor.model.areas[i].label.clone();
            state.decor.rename = Some((i, label, pos));
            state.selected.clear();
            true
        }
        Some((what, Part::Move | Part::Resize(_))) => {
            state.decor.select_only(what);
            state.selected.clear();
            true
        }
        Some((what, Part::Body)) => {
            // the click also clears the module selection
            state.decor.select_only(what);
            false
        }
        _ if additive => false,
        _ => {
            state.decor.clear_selection();
            false
        }
    }
}

/// Double-click opens the note under the pointer.
pub fn double_clicked(state: &mut AppState, pos: egui::Pos2, origin: egui::Pos2) -> bool {
    match decor::hit(&state.decor, pos, origin, state.rack.scale, false) {
        Some((DecorRef::Note(i), Part::Move | Part::Resize(_))) => {
            state.decor.select_only(DecorRef::Note(i));
            state.decor.note_edit = Some((i, pos));
            state.selected.clear();
            true
        }
        _ => false,
    }
}

/// Right-click menu for the decor under the pointer.
pub fn secondary_clicked(state: &mut AppState, pos: egui::Pos2, origin: egui::Pos2) -> bool {
    let over = module_at(state, pos, origin);
    match decor::hit(&state.decor, pos, origin, state.rack.scale, over) {
        Some((what, _)) => {
            if !state.decor.is_selected(what) {
                state.decor.select_only(what);
            }
            state.decor.menu = Some((what, pos));
            true
        }
        None => false,
    }
}

// ---- popups ----

/// Hint while the area tool is armed.
pub fn tool_hint(ctx: &egui::Context, state: &AppState) {
    let Some(tool) = state.decor.tool else { return };
    let what = match tool {
        DecorTool::Area => "an area",
    };
    egui::Area::new(egui::Id::new("decor_tool_hint"))
        .order(egui::Order::Foreground)
        .anchor(egui::Align2::RIGHT_TOP, egui::vec2(-10.0, 54.0))
        .interactable(false)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.label(egui::RichText::new(format!("Drag on the canvas to draw {what}  \u{00B7}  Esc cancels")).small());
            });
        });
}

/// Decor context menu and the area label editor.
pub fn popups(ctx: &egui::Context, state: &mut AppState) {
    if let Some((what, at)) = state.decor.menu {
        let mut close = false;
        let area = egui::Area::new(egui::Id::new("decor_menu"))
            .order(egui::Order::Foreground)
            .fixed_pos(at + egui::vec2(6.0, 6.0))
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_min_width(130.0);
                    let d = &mut state.decor;
                    match what {
                        DecorRef::Area(i) => {
                            ui.label("Area colour");
                            ui.horizontal(|ui| {
                                for (ci, col) in decor::AREA_COLORS.iter().enumerate() {
                                    let (r, resp) = ui.allocate_exact_size(egui::vec2(20.0, 20.0), egui::Sense::click());
                                    ui.painter().rect_filled(r.shrink(2.0), 3.0, *col);
                                    let current = d.model.areas.get(i).is_some_and(|a| a.color == ci);
                                    if resp.hovered() || current {
                                        ui.painter().rect_stroke(r, 3.0, egui::Stroke::new(1.5_f32, egui::Color32::WHITE), egui::StrokeKind::Inside);
                                    }
                                    if resp.clicked() {
                                        if let Some(a) = d.model.areas.get_mut(i) {
                                            a.color = ci;
                                            d.changed = true;
                                        }
                                        close = true;
                                    }
                                }
                            });
                            if ui.button("Rename\u{2026}").clicked() {
                                let label = d.model.areas.get(i).map(|a| a.label.clone()).unwrap_or_default();
                                d.rename = Some((i, label, at));
                                close = true;
                            }
                        }
                        DecorRef::Clip(i) => {
                            ui.label("Cable clip");
                            ui.horizontal(|ui| {
                                for n in decor::CLIP_SLOT_CHOICES {
                                    let cur = state.decor.model.clips.get(i).is_some_and(|c| c.slots == n);
                                    if ui.selectable_label(cur, format!("{n}")).clicked() {
                                        edit_clip(state, i, |c| c.set_slots(n));
                                    }
                                }
                                ui.label("slots");
                            });
                            if ui.button("Rotate  (R)").clicked() {
                                rotate_clip(state, i);
                            }
                        }
                        DecorRef::Note(i) => {
                            ui.label("Note");
                            if ui.button("Edit\u{2026}").clicked() {
                                d.note_edit = Some((i, at));
                                close = true;
                            }
                        }
                    }
                });
            });
        let outside = ctx.input(|i| i.pointer.any_pressed())
            && ctx.input(|i| i.pointer.interact_pos()).is_some_and(|p| !area.response.rect.contains(p))
            && !ctx.input(|i| i.pointer.secondary_pressed());
        if close || outside || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            state.decor.menu = None;
        }
    }

    if let Some((i, mut text, at)) = state.decor.rename.take() {
        let mut done = None;
        egui::Area::new(egui::Id::new("decor_rename"))
            .order(egui::Order::Foreground)
            .fixed_pos(at + egui::vec2(6.0, 6.0))
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.label("Area label");
                    ui.horizontal(|ui| {
                        let te = ui.add(egui::TextEdit::singleline(&mut text).desired_width(160.0).char_limit(40));
                        let fid = egui::Id::new("decor_rename_focused");
                        if ui.ctx().data(|d| d.get_temp::<bool>(fid).is_none()) {
                            te.request_focus();
                            ui.ctx().data_mut(|d| d.insert_temp(fid, true));
                        }
                        if te.lost_focus() {
                            done = Some(true); // Enter or click away keeps it
                        }
                        if ui.button("OK").clicked() {
                            done = Some(true);
                        }
                    });
                });
            });
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            done = Some(false);
        }
        if done.is_some() {
            ctx.data_mut(|d| d.remove::<bool>(egui::Id::new("decor_rename_focused")));
        }
        match done {
            Some(true) => {
                if let Some(a) = state.decor.model.areas.get_mut(i) {
                    a.label = text.trim().to_string();
                    state.decor.changed = true;
                }
            }
            Some(false) => {}
            None => state.decor.rename = Some((i, text, at)),
        }
    }

    note_editor(ctx, state);
}

// sticky note editor, saves as you type, Esc or click outside closes
fn note_editor(ctx: &egui::Context, state: &mut AppState) {
    let Some((i, at)) = state.decor.note_edit else { return };
    if i >= state.decor.model.notes.len() {
        state.decor.note_edit = None;
        return;
    }
    let fid = egui::Id::new("decor_note_edit_focused");
    let area = egui::Area::new(egui::Id::new("decor_note_edit"))
        .order(egui::Order::Foreground)
        .fixed_pos(at + egui::vec2(6.0, 6.0))
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                let d = &mut state.decor;
                let n = &mut d.model.notes[i];
                let before = n.clone();
                ui.label("Note");
                let te = ui.add(egui::TextEdit::multiline(&mut n.text).desired_width(220.0).desired_rows(4));
                if ui.ctx().data(|m| m.get_temp::<bool>(fid).is_none()) {
                    te.request_focus();
                    ui.ctx().data_mut(|m| m.insert_temp(fid, true));
                }
                ui.horizontal(|ui| {
                    ui.label("Size");
                    ui.add(egui::Slider::new(&mut n.text_size, decor::NOTE_TEXT_MIN..=decor::NOTE_TEXT_MAX).step_by(1.0));
                });
                ui.horizontal(|ui| {
                    for col in decor::NOTE_COLORS {
                        let (r, resp) = ui.allocate_exact_size(egui::vec2(20.0, 20.0), egui::Sense::click());
                        ui.painter().rect_filled(r.shrink(2.0), 3.0, egui::Color32::from_rgb(col[0], col[1], col[2]));
                        if resp.hovered() || n.color == col {
                            ui.painter().rect_stroke(r, 3.0, egui::Stroke::new(1.5_f32, egui::Color32::WHITE), egui::StrokeKind::Inside);
                        }
                        if resp.clicked() {
                            n.color = col;
                        }
                    }
                    ui.color_edit_button_srgb(&mut n.color).on_hover_text("Custom colour");
                });
                ui.horizontal(|ui| {
                    ui.label("Align");
                    for (v, t, tip) in [(0u8, "⬅", "Left"), (1, "↔", "Centre"), (2, "➡", "Right"), (3, "☰", "Justify")] {
                        if ui.selectable_label(n.align == v, t).on_hover_text(tip).clicked() {
                            n.align = v;
                        }
                    }
                    ui.separator();
                    for (v, t, tip) in [(0u8, "⬆", "Top"), (1, "↕", "Middle"), (2, "⬇", "Bottom")] {
                        if ui.selectable_label(n.valign == v, t).on_hover_text(tip).clicked() {
                            n.valign = v;
                        }
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Font");
                    let current = if n.font.is_empty() { "Sans".to_string() } else { n.font.clone() };
                    egui::ComboBox::from_id_salt("decor_note_font").selected_text(current.clone()).show_ui(ui, |ui| {
                        let extra = decor::NOTE_FONTS.get().cloned().unwrap_or_default();
                        for name in ["Sans".to_string(), "Mono".to_string()].into_iter().chain(extra) {
                            let family = decor::note_font_family(&name);
                            let text = egui::RichText::new(name.clone()).family(family);
                            if ui.selectable_label(current == name, text).clicked() {
                                n.font = if name == "Sans" { String::new() } else { name };
                            }
                        }
                    });
                });
                if *n != before {
                    d.changed = true;
                }
            });
        });
    // its own colour picker and font list don't count as outside
    let outside = ctx.input(|i| i.pointer.any_pressed())
        && ctx.input(|i| i.pointer.interact_pos()).is_some_and(|p| !area.response.rect.contains(p))
        && !ctx.memory(|m| m.any_popup_open());
    if outside || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        state.decor.note_edit = None;
        ctx.data_mut(|m| m.remove::<bool>(fid));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decor::Area;
    use apricott_common::module::default_size;

    #[test]
    fn an_area_cant_carry_a_module_onto_missing_mods_space() {
        crate::registry::load_modules(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/modules"));
        let mut state = AppState::new(crate::sprite::SpriteCache { sheets: Default::default(), regions: Default::default() });
        state.ui_sounds.muted = true;
        let mt = crate::registry::find_module_type("Amplifier").unwrap();
        let id = state.add_module_at(&mt, [0, 0]);
        state.reserved = vec![([400, 0], default_size())];
        state.decor.model.areas.push(Area { rect: [-16, -16, MODULE_W + 32, MODULE_H + 32], color: 0, label: String::new() });

        // the area and its module dragged onto the reserved space
        let what = DecorRef::Area(0);
        state.decor.set_pos(what, [384, -16]);
        state.modules[id].pos = [400, 0];
        let carried = vec![(id, [0, 0])];
        let (_, blocked) = move_conflicts(&state, what, [-16, -16], false, &carried, &[]);
        assert_eq!(blocked, vec![id]);
        commit_move(&mut state, what, [-16, -16], carried, vec![], vec![], false);
        assert_eq!(state.modules[id].pos, [0, 0]);
        assert_eq!(state.decor.rect_of(what).map(|r| [r[0], r[1]]), Some([-16, -16]));
    }

    #[test]
    fn a_clip_cant_go_on_missing_mods_space() {
        let mut state = AppState::new(crate::sprite::SpriteCache { sheets: Default::default(), regions: Default::default() });
        state.ui_sounds.muted = true;
        state.reserved = vec![([400, 0], default_size())];
        state.decor.model.clips.push(Clip { pos: [0, 0], slots: 4, vertical: false, held: Vec::new() });

        edit_clip(&mut state, 0, |c| c.pos = [400, 16]);
        assert_eq!(state.decor.model.clips[0].pos, [0, 0]);
        // still free to move elsewhere
        edit_clip(&mut state, 0, |c| c.pos = [16, 16]);
        assert_eq!(state.decor.model.clips[0].pos, [16, 16]);
    }
}
