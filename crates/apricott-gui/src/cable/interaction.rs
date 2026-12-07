use crate::cable::{CableInteraction, PairDrag};
use crate::cable::physics::CablePhysics;
use apricott_common::id::{CableId, JackId};
use apricott_common::jack::JackKind;
use crate::decor::Lifted;
use crate::state::AppState;

// ---- press and release ----

/// Press on a jack. `keep` (shift): dropped off a jack, the plug lies loose instead of the cable going.
pub fn handle_jack_press(state: &mut AppState, pressed_jack: JackId, jack_center: egui::Pos2, keep: bool) {
    if state.cable_interaction.is_dragging() {
        return;
    }

    // pulling the plugged end of a loose cable removes it and its clip stops
    if let Some(addr) = state.jack_addr(pressed_jack).filter(|a| state.decor.loose_anchor(*a)) {
        let gone: Vec<crate::decor::Loose> = state.decor.model.loose.iter().filter(|l| l.anchor == addr).cloned().collect();
        state.decor.model.loose.retain(|l| l.anchor != addr);
        for l in gone {
            state.decor.rekey(l.key, None);
        }
        state.send_decor();
        state.ui_sounds.play_jack_out();
        return;
    }

    if let Some((cable_id, anchor_jack, color_index, needs_kind, picked_from_end)) =
        find_cable_on_jack(state, pressed_jack)
    {
        let mut phys = state.cable_physics.remove(&cable_id);
        // picked from the to_jack end: reverse so node 0 is the anchor, last is the cursor
        if picked_from_end && phys.is_some() {
            phys.as_mut().unwrap().reverse();
        }
        state.drag_cable_physics = phys;
        lift(state, cable_id, anchor_jack, !picked_from_end, keep.then_some(jack_center));

        // the service unplugs it now, dropping it on a jack makes a new connection
        state.detach_cable(cable_id);
        state.ui_sounds.play_jack_out();
        state.cable_interaction = CableInteraction::MovingExisting {
            cable_id,
            anchor_jack,
            needs_kind,
            cursor_pos: jack_center,
            color_index,
        };
    } else {
        // new cable in the selected colour, control/data jacks get their own cable
        let color_index = match state.jacks.get(pressed_jack).map(|j| j.signal) {
            Some(apricott_common::jack::SignalKind::Control) => apricott_common::control::RIBBON,
            Some(apricott_common::jack::SignalKind::Data) => apricott_common::control::DATA_CABLE,
            _ => state.next_cable_color,
        };

        let seed = state.cable_seed;
        state.cable_seed = state.cable_seed.wrapping_add(1);
        state.drag_cable_physics = Some(CablePhysics::new(seed));

        state.cable_interaction = CableInteraction::DraggingNew {
            from_jack: pressed_jack,
            cursor_pos: jack_center,
            color_index,
        };
    }
}

/// Mouse released while dragging a cable.
pub fn handle_cable_release(state: &mut AppState, release_jack: Option<JackId>) {
    let interaction = std::mem::take(&mut state.cable_interaction);

    match interaction {
        CableInteraction::DraggingNew {
            from_jack,
            color_index,
            ..
        } => {
            if let Some(to_jack) = release_jack {
                try_connect(state, from_jack, to_jack, color_index);
            }
            // in case connect didn't take the drag physics
            state.drag_cable_physics = None;
        }
        CableInteraction::MovingExisting {
            anchor_jack,
            color_index,
            needs_kind,
            cursor_pos,
            ..
        } => {
            let mut plugged = None;
            if let Some(to_jack) = release_jack {
                plugged = if needs_kind == JackKind::Input {
                    try_connect(state, anchor_jack, to_jack, color_index)
                } else {
                    try_connect(state, to_jack, anchor_jack, color_index)
                };
            }
            state.drag_cable_physics = None;
            land_at(state, anchor_jack, plugged, Some(cursor_pos));
        }
        CableInteraction::Idle => {}
    }
}

/// Can the cable being dragged drop on this jack?
pub fn is_valid_drop_target(state: &AppState, target_jack: JackId) -> bool {
    match &state.cable_interaction {
        CableInteraction::Idle => false,
        CableInteraction::DraggingNew { from_jack, .. } => {
            can_connect(state, *from_jack, target_jack)
        }
        CableInteraction::MovingExisting {
            anchor_jack,
            needs_kind,
            ..
        } => {
            let target_info = match state.jacks.get(target_jack) {
                Some(info) => info,
                None => return false,
            };
            let anchor_info = match state.jacks.get(*anchor_jack) {
                Some(info) => info,
                None => return false,
            };

            if target_info.kind != *needs_kind || target_info.signal != anchor_info.signal {
                return false;
            }

            if target_info.module_id == anchor_info.module_id {
                return false;
            }

            !jack_has_cable(state, target_jack)
        }
    }
}

// ---- stereo pairs ----

/// The other jack of a stereo pair (1+2, 3+4, ..., same module and kind).
pub fn partner_jack(state: &AppState, jack: JackId) -> Option<JackId> {
    let info = state.jacks.get(jack)?;
    let m = state.modules.get(info.module_id)?;
    let j = m.jacks.iter().find(|x| x.id == jack)?;
    if j.signal != apricott_common::jack::SignalKind::Audio {
        return None; // control jacks aren't stereo pairs
    }
    let want = if j.jack_id_num % 2 == 1 { j.jack_id_num + 1 } else { j.jack_id_num - 1 };
    m.jacks.iter().find(|x| x.jack_id_num == want && x.kind == j.kind && x.signal == j.signal).map(|x| x.id)
}

fn is_first_of_pair(state: &AppState, jack: JackId) -> bool {
    state
        .jacks
        .get(jack)
        .and_then(|i| state.modules.get(i.module_id))
        .and_then(|m| m.jacks.iter().find(|x| x.id == jack))
        .is_some_and(|j| j.jack_id_num % 2 == 1)
}

/// Alt+press on a jack: grab its stereo pair together. Both unplugged: start
/// two new cables; both plugged: pick both up. Otherwise just this one.
pub fn handle_pair_press(state: &mut AppState, jack: JackId, jack_center: egui::Pos2, keep: bool) {
    if state.cable_interaction.is_dragging() {
        return;
    }
    let Some(partner) = partner_jack(state, jack) else {
        return handle_jack_press(state, jack, jack_center, keep);
    };
    let origin = state.rack_origin;
    let scale = state.rack.scale;
    let Some(p_pos) = state.jack_world_pos(partner, origin) else {
        return handle_jack_press(state, jack, jack_center, keep);
    };
    let offset = (p_pos - jack_center) / scale;
    let primary_first = is_first_of_pair(state, jack);
    let mine = find_cable_on_jack(state, jack).is_some();
    let theirs = find_cable_on_jack(state, partner);
    handle_jack_press(state, jack, jack_center, keep);
    match (mine, theirs) {
        (true, Some((cable_id, other, color_index, needs_kind, picked_from_end))) => {
            let mut phys = state.cable_physics.remove(&cable_id);
            if picked_from_end {
                if let Some(p) = phys.as_mut() {
                    p.reverse();
                }
            }
            lift(state, cable_id, other, !picked_from_end, keep.then_some(p_pos));
            state.detach_cable(cable_id);
            state.pair_drag = Some(PairDrag {
                anchor: other,
                needs_kind,
                color_index,
                offset,
                primary_first,
                cursor: p_pos,
                physics: phys.unwrap_or_else(|| CablePhysics::new(0)),
            });
        }
        (false, None) => {
            let needs_kind = match state.jacks.get(partner).map(|j| j.kind) {
                Some(JackKind::Output) => JackKind::Input,
                _ => JackKind::Output,
            };
            let seed = state.cable_seed;
            state.cable_seed = state.cable_seed.wrapping_add(1);
            state.pair_drag = Some(PairDrag {
                anchor: partner,
                needs_kind,
                color_index: state.next_cable_color,
                offset,
                primary_first,
                cursor: p_pos,
                physics: CablePhysics::new(seed),
            });
        }
        _ => {}
    }
}

/// Could the pair's partner cable plug into `target`?
pub fn pair_target_ok(state: &AppState, pd: &PairDrag, target: JackId) -> bool {
    let (Some(t), Some(a)) = (state.jacks.get(target), state.jacks.get(pd.anchor)) else { return false };
    t.kind == pd.needs_kind && t.module_id != a.module_id && !jack_has_cable(state, target)
}

/// Is `jack` on the same side of its pair (first/second) as the grabbed one?
pub fn same_side(state: &AppState, pd: &PairDrag, jack: JackId) -> bool {
    is_first_of_pair(state, jack) == pd.primary_first
}

/// Plug the partner cable into `target` (used on release).
pub fn connect_pair(state: &mut AppState, pd: PairDrag, target: JackId) {
    state.drag_cable_physics = Some(pd.physics);
    let plugged = try_connect(state, pd.anchor, target, pd.color_index);
    state.drag_cable_physics = None;
    land(state, pd.anchor, plugged);
}

// ---- lifted and loose cables ----

// remember a picked-up cable's clip stops; its key is stale until it's plugged in again
fn lift(state: &mut AppState, cable_id: CableId, anchor: JackId, picked_start: bool, keep_from: Option<egui::Pos2>) {
    let Some(key) = state.cable_key(cable_id) else { return };
    // shift: dropped back, it lies just below its jack
    let loose = keep_from.and_then(|p| {
        let color = state.cables.get(cable_id)?.color_index;
        Some((state.rack.to_canvas(p + egui::vec2(0.0, 14.0 * state.rack.scale), state.rack_origin), color))
    });
    if loose.is_some() || state.decor.is_clipped(key) {
        state.decor.lifted.retain(|l| l.anchor != anchor);
        state.decor.lifted.push(Lifted { key, anchor, picked_start, loose });
    }
}

// stops move to the new cable's key, or go if it wasn't plugged in
fn land(state: &mut AppState, anchor: JackId, plugged: Option<CableId>) {
    land_at(state, anchor, plugged, None);
}

/// Like `land`, but a loose cable not plugged in lies loose again at `at` (screen) or where it was.
pub fn land_at(state: &mut AppState, anchor: JackId, plugged: Option<CableId>, at: Option<egui::Pos2>) {
    let Some(i) = state.decor.lifted.iter().position(|l| l.anchor == anchor) else { return };
    let l = state.decor.lifted.remove(i);
    state.decor.lift_routes.retain(|r| r.0 != anchor);
    if let (None, Some((was, color)), Some(addr)) = (plugged, l.loose, state.jack_addr(anchor)) {
        let pos = at.map(|p| state.rack.to_canvas(p, state.rack_origin)).unwrap_or(was);
        state.decor.model.loose.push(crate::decor::Loose { key: l.key, anchor: addr, picked_start: l.picked_start, at: pos, color });
        state.ui_sounds.play_jack_in();
        state.send_decor();
        return;
    }
    let to = plugged.and_then(|id| state.cable_key(id));
    if state.decor.rekey(l.key, to) || l.loose.is_some() {
        state.send_decor();
    }
}

/// Pick up a loose plug; dropped off a jack it lies loose again.
pub fn pick_up_loose(state: &mut AppState, index: usize, at: egui::Pos2) -> bool {
    if state.cable_interaction.is_dragging() || index >= state.decor.model.loose.len() {
        return false;
    }
    let l = state.decor.model.loose[index].clone();
    let Some(anchor) = state.jack_at_addr(l.anchor) else { return false };
    let needs_kind = match state.jacks.get(anchor).map(|j| j.kind) {
        Some(JackKind::Output) => JackKind::Input,
        _ => JackKind::Output,
    };
    state.decor.model.loose.remove(index);
    state.decor.lifted.retain(|x| x.anchor != anchor);
    state.decor.lifted.push(Lifted { key: l.key, anchor, picked_start: l.picked_start, loose: Some((l.at, l.color)) });
    let seed = state.cable_seed;
    state.cable_seed = state.cable_seed.wrapping_add(1);
    state.drag_cable_physics = Some(CablePhysics::new(seed));
    state.cable_interaction = CableInteraction::MovingExisting {
        cable_id: CableId::default(),
        anchor_jack: anchor,
        needs_kind,
        cursor_pos: at,
        color_index: l.color,
    };
    state.ui_sounds.play_jack_out();
    true
}

/// Drop the stops of every cable still lifted (drag ended without plugging in).
pub fn drop_lifted(state: &mut AppState) {
    let anchors: Vec<JackId> = state.decor.lifted.iter().map(|l| l.anchor).collect();
    for a in anchors {
        land(state, a, None);
    }
}

pub fn cancel_cable_drag(state: &mut AppState) {
    drop_lifted(state);
    state.pair_drag = None;
    state.pair_snap = None;
    // a moved cable was already detached, so it's gone
    state.cable_interaction = CableInteraction::Idle;
    state.drag_cable_physics = None;
}

pub fn update_drag_cursor(state: &mut AppState, pos: egui::Pos2) {
    match &mut state.cable_interaction {
        CableInteraction::DraggingNew { cursor_pos, .. } => *cursor_pos = pos,
        CableInteraction::MovingExisting { cursor_pos, .. } => *cursor_pos = pos,
        CableInteraction::Idle => {}
    }
}

// ---- helpers ----

// (cable, other jack, colour, kind needed at the other end, grabbed the to_jack side)
fn find_cable_on_jack(
    state: &AppState,
    jack_id: JackId,
) -> Option<(CableId, JackId, usize, JackKind, bool)> {
    for (cable_id, cable) in &state.cables {
        if cable.from_jack == jack_id {
            return Some((cable_id, cable.to_jack, cable.color_index, JackKind::Output, false));
        }
        if cable.to_jack == jack_id {
            return Some((cable_id, cable.from_jack, cable.color_index, JackKind::Input, true));
        }
    }
    None
}

// loose plugs count too
fn jack_has_cable(state: &AppState, jack_id: JackId) -> bool {
    state
        .cables
        .iter()
        .any(|(_, c)| c.from_jack == jack_id || c.to_jack == jack_id)
        || state.jack_addr(jack_id).is_some_and(|a| state.decor.loose_anchor(a))
}

fn can_connect(state: &AppState, from: JackId, to: JackId) -> bool {
    let from_info = match state.jacks.get(from) {
        Some(info) => info,
        None => return false,
    };
    let to_info = match state.jacks.get(to) {
        Some(info) => info,
        None => return false,
    };

    // opposite kinds, same signal
    if from_info.kind == to_info.kind || from_info.signal != to_info.signal {
        return false;
    }

    if from_info.module_id == to_info.module_id {
        return false;
    }

    !jack_has_cable(state, to)
}

// either order works, returns the new cable
fn try_connect(state: &mut AppState, a: JackId, b: JackId, color_index: usize) -> Option<CableId> {
    let a_kind = state.jacks.get(a).map(|j| j.kind);
    let b_kind = state.jacks.get(b).map(|j| j.kind);

    match (a_kind, b_kind) {
        (Some(JackKind::Output), Some(JackKind::Input)) if !jack_has_cable(state, b) => state.connect(a, b, color_index),
        (Some(JackKind::Input), Some(JackKind::Output)) if !jack_has_cable(state, a) => state.connect(b, a, color_index),
        _ => None,
    }
}
