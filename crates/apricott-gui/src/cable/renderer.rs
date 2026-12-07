use egui::{Color32, Pos2, Stroke};

use crate::cable::physics::{self, CableMode};
use crate::cable::plug;
use crate::cable::routing::{route_path, route_paths};
use apricott_common::id::CableId;
use crate::state::AppState;
use crate::theme;

// ---- drawing ----

/// Draw every cable and any drag in progress. Returns the drawn polylines,
/// loose-plug hit spots and the hovered cable.
pub fn draw_cables(
    painter: &egui::Painter,
    state: &AppState,
    rack_origin: Pos2,
) -> (Vec<(CableId, Vec<Pos2>)>, Vec<(usize, Pos2, f32)>, Option<CableId>) {
    let scale = state.rack.scale;
    let connector_size = 12.0 * scale;
    let physics_mode = state.cable_tweaks.mode == CableMode::Physics;
    // control and data jacks always get their own cable look
    let look = |jack: Option<apricott_common::id::JackId>, ci: usize| {
        match jack.and_then(|j| state.jacks.get(j)).map(|j| j.signal) {
            Some(apricott_common::jack::SignalKind::Control) => apricott_common::control::RIBBON,
            Some(apricott_common::jack::SignalKind::Data) => apricott_common::control::DATA_CABLE,
            _ => ci,
        }
    };

    // clipped cables run through their clip slots, routed together so ones
    // sharing clips lie side by side instead of stacking
    let clipped: Vec<CableId> = state.cables.keys().filter(|id| state.decor.routes.contains_key(id)).collect();
    let routes: Vec<&[crate::cable::routing::RoutePt]> = clipped.iter().map(|id| state.decor.routes[id].as_slice()).collect();
    let mut routed: std::collections::HashMap<CableId, Vec<Pos2>> = clipped.into_iter().zip(route_paths(&routes, scale)).collect();
    let mut paths: Vec<(CableId, Vec<Pos2>, usize, [i8; 2])> = Vec::new();
    // a cable on a side-edge port leaves it straight out sideways first
    let lead = connector_size * 1.55; // out of the end of the side plug
    for (cable_id, cable) in &state.cables {
        let edges = [state.jack_edge(cable.from_jack), state.jack_edge(cable.to_jack)];
        let pts = if let Some(pts) = routed.remove(&cable_id) {
            pts
        } else if physics_mode {
            match state.cable_physics.get(&cable_id) {
                Some(phys) if phys.initialized && phys.nodes.len() >= 2 => path_from_nodes(&phys.nodes),
                _ => continue,
            }
        } else {
            let (Some(a), Some(b)) = (state.jack_world_pos(cable.from_jack, rack_origin), state.jack_world_pos(cable.to_jack, rack_origin)) else {
                continue;
            };
            bezier_path(a, b, scale)
        };
        let mut pts = pts;
        if pts.len() >= 2 {
            // drop the points near the plug, run straight out of its end,
            // then curve back into the rest
            if edges[0] != 0 {
                lead_out(&mut pts, edges[0], lead);
            }
            if edges[1] != 0 {
                pts.reverse();
                lead_out(&mut pts, edges[1], lead);
                pts.reverse();
            }
        }
        if pts.len() >= 2 {
            paths.push((cable_id, pts, look(Some(cable.from_jack), cable.color_index), edges));
        }
    }

    // cables raised by a click are drawn last (on top), in raise order
    {
        let top = &state.decor.model.cable_top;
        let rank = |id: CableId| state.cable_key(id).and_then(|k| top.iter().position(|x| *x == k)).map_or(0, |i| i + 1);
        paths.sort_by_key(|(id, ..)| rank(*id));
    }

    // cable being dragged: a re-plugged clipped cable keeps its clip stops,
    // only the stretch to the plug in hand follows the cursor
    let drag: Option<(Vec<Pos2>, usize)> = state.cable_interaction.color_index().and_then(|ci| {
        let ci = look(state.cable_interaction.from_jack(), ci);
        if let Some(route) = state.cable_interaction.from_jack().and_then(|j| state.decor.lift_route(j)) {
            Some((route_path(route, scale), ci))
        } else if physics_mode {
            state
                .drag_cable_physics
                .as_ref()
                .filter(|p| p.initialized && p.nodes.len() >= 2)
                .map(|p| (path_from_nodes(&p.nodes), ci))
        } else {
            let jack = state.cable_interaction.from_jack()?;
            let cursor = state.cable_interaction.cursor_pos()?;
            let anchor = state.jack_world_pos(jack, rack_origin)?;
            Some((bezier_path(anchor, cursor, scale), ci))
        }
    });

    // loose cables: from the plugged jack (through any clips) to the plug
    // lying on the canvas
    let loose: Vec<(Vec<Pos2>, &crate::decor::LooseDraw)> = state
        .decor
        .loose_draw
        .iter()
        .map(|l| {
            let pts = if l.route.len() > 2 { route_path(&l.route, scale) } else { bezier_path(l.route[0].0, l.route[l.route.len() - 1].0, scale) };
            (pts, l)
        })
        .filter(|(p, _)| p.len() >= 2)
        .collect();

    // Shift held: only the plugs sitting in jacks (no wires), so you can
    // still see which jacks are in use
    let plugs_only = state.cables_hidden;

    // wires first, then plugs on top
    for (_, pts, ci, _) in paths.iter().filter(|_| !plugs_only) {
        draw_tube(painter, pts, scale, *ci);
    }
    for (pts, l) in loose.iter().filter(|_| !plugs_only) {
        draw_tube(painter, pts, scale, l.color);
    }
    if let Some((pts, ci)) = drag.as_ref().filter(|_| !plugs_only) {
        draw_tube(painter, pts, scale, *ci);
    }
    for (_, pts, ci, edges) in &paths {
        if edges.iter().any(|e| *e != 0) {
            // side-edge ports: the plug seen side-on, pushed in sideways
            let rev: Vec<Pos2> = pts.iter().rev().copied().collect();
            for (end, path, e) in [(pts[0], pts.as_slice(), edges[0]), (pts[pts.len() - 1], rev.as_slice(), edges[1])] {
                if e != 0 {
                    plug::draw_side_plug(painter, end, egui::vec2(e as f32, 0.0), connector_size);
                } else {
                    plug::draw_plugged(painter, end, plug::leave_dir(path, connector_size * 1.2), connector_size, *ci);
                }
            }
        } else {
            draw_plugs(painter, pts, connector_size, *ci, false);
        }
    }
    // wires go over other cables' plugs: draw each wire again on top,
    // leaving out the stretch inside its own plugs
    for (_, pts, ci, _) in paths.iter().filter(|_| !plugs_only) {
        let mid = trim_ends(pts, connector_size * 1.7);
        if mid.len() >= 2 {
            draw_tube(painter, &mid, scale, *ci);
        }
    }
    // the cable under the pointer: a soft glow, drawn in front of the others
    let busy = state.cable_interaction.is_dragging() || !matches!(state.drag_state, crate::state::DragState::Idle);
    let hover = painter.ctx().input(|i| i.pointer.hover_pos()).filter(|_| !busy && !plugs_only);
    // not when the pointer is over a popup or panel
    let hover = hover.filter(|p| painter.ctx().layer_id_at(*p).is_none_or(|l| l.order == egui::Order::Background || l.order == egui::Order::Middle));
    let mut hovered: Option<CableId> = None;
    if let Some(at) = hover {
        let reach = (theme::CABLE_WIDTH * scale * 0.5 + 5.0).max(6.0);
        let on = theme::CABLE_WIDTH * scale * 0.5;
        let hits: Vec<_> = paths
            .iter()
            .map(|(id, pts, ci, e)| (id, pts, ci, e, dist_to_polyline(at, pts)))
            .filter(|x| x.4 <= reach)
            .collect();
        // right on several (a crossing): the one drawn on top; else nearest
        let near = hits
            .iter()
            .rev()
            .find(|x| x.4 <= on)
            .or_else(|| hits.iter().min_by(|a, b| a.4.total_cmp(&b.4)))
            .map(|(id, pts, ci, e, d)| (*id, *pts, *ci, *e, *d));
        if let Some((id, pts, ci, edges, _)) = near {
            hovered = Some(*id);
            // a cable on a side port keeps its side plug on top
            let trimmed;
            let pts: &Vec<Pos2> = if edges.iter().any(|e| *e != 0) {
                trimmed = trim_ends(pts, connector_size * 1.7);
                &trimmed
            } else {
                pts
            };
            let w = theme::CABLE_WIDTH * scale;
            painter.add(egui::Shape::line(pts.to_vec(), Stroke::new(w + 9.0 * scale.min(2.0), Color32::from_rgba_unmultiplied(255, 236, 200, 40))));
            painter.add(egui::Shape::line(pts.to_vec(), Stroke::new(w + 4.5 * scale.min(2.0), Color32::from_rgba_unmultiplied(255, 236, 200, 90))));
            draw_tube(painter, pts, scale, *ci);
            if edges.iter().all(|e| *e == 0) {
                draw_plugs(painter, pts, connector_size, *ci, false);
            }
        }
    }
    let mut hits = Vec::new();
    for (pts, l) in &loose {
        let (plugged, lying) = if l.loose_is_start { (pts.len() - 1, 0) } else { (0, pts.len() - 1) };
        let rev: Vec<Pos2> = pts.iter().rev().copied().collect();
        let (from_plug, from_lying) = if l.loose_is_start { (&rev, pts) } else { (pts, &rev) };
        plug::draw_plugged(painter, pts[plugged], plug::leave_dir(from_plug, connector_size * 1.2), connector_size, l.color);
        if plugs_only {
            continue;
        }
        let d = -plug::leave_dir(from_lying, connector_size * 1.2);
        plug::draw_loose(painter, pts[lying], d, connector_size, l.color);
        hits.push((l.index, pts[lying] + d * connector_size * 1.3, connector_size * 1.5));
    }
    if let Some((pts, ci)) = &drag {
        if pts.len() >= 2 {
            draw_plugs(painter, pts, connector_size, *ci, true);
        }
    }

    // stereo pair drag: the partner cable
    if let Some(pd) = &state.pair_drag {
        if let Some(anchor) = state.jack_world_pos(pd.anchor, rack_origin) {
            let pts = if let Some(route) = state.decor.lift_route(pd.anchor) {
                route_path(route, scale)
            } else if physics_mode && pd.physics.initialized && pd.physics.nodes.len() >= 2 {
                path_from_nodes(&pd.physics.nodes)
            } else {
                bezier_path(anchor, pd.cursor, scale)
            };
            draw_tube(painter, &pts, scale, pd.color_index);
            if pts.len() >= 2 {
                draw_plugs(painter, &pts, connector_size, pd.color_index, true);
            }
        }
    }

    (paths.into_iter().map(|(id, pts, _, _)| (id, pts)).collect(), hits, hovered)
}

// both end plugs, seen from above (in the hand too)
fn draw_plugs(painter: &egui::Painter, pts: &[Pos2], size: f32, ci: usize, in_hand: bool) {
    let rev: Vec<Pos2> = pts.iter().rev().copied().collect();
    plug::draw_plugged(painter, pts[0], plug::leave_dir(pts, size * 1.2), size, ci);
    // a plug in the hand looks the same as a plugged one
    let _ = in_hand;
    plug::draw_plugged(painter, pts[pts.len() - 1], plug::leave_dir(&rev, size * 1.2), size, ci);
}


// ---- paths ----

// a cable hanging between two points as one sagging cubic bezier
fn bezier_path(start: Pos2, end: Pos2, scale: f32) -> Vec<Pos2> {
    let dist = (end - start).length();
    let sag = (30.0 + dist * 0.15) * scale;
    // control points hang straight down from each end
    let cp1 = Pos2::new(start.x, start.y + sag);
    let cp2 = Pos2::new(end.x, end.y + sag);
    sample_beziers(&[[start, cp1, cp2, end]])
}

fn path_from_nodes(nodes: &[Pos2]) -> Vec<Pos2> {
    let segments = physics::catmull_rom_to_beziers(nodes);
    if segments.is_empty() {
        return nodes.to_vec();
    }
    sample_beziers(&segments)
}

fn sample_beziers(segments: &[[Pos2; 4]]) -> Vec<Pos2> {
    const STEPS: usize = 14;
    let mut pts = Vec::with_capacity(segments.len() * STEPS + 1);
    for (si, &[p0, p1, p2, p3]) in segments.iter().enumerate() {
        for i in 0..=STEPS {
            if si > 0 && i == 0 {
                continue; // shared with the previous segment's end
            }
            let t = i as f32 / STEPS as f32;
            let u = 1.0 - t;
            let w = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
            pts.push(Pos2::new(
                w[0] * p0.x + w[1] * p1.x + w[2] * p2.x + w[3] * p3.x,
                w[0] * p0.y + w[1] * p1.y + w[2] * p2.y + w[3] * p3.y,
            ));
        }
    }
    pts.dedup_by(|a, b| (*a - *b).length_sq() < 0.01);
    pts
}

// ---- cable looks ----

// shift along the upward-facing normal (negative `d` = down), so light always comes from above
fn offset_up(pts: &[Pos2], d: f32) -> Vec<Pos2> {
    let n = pts.len();
    (0..n)
        .map(|i| {
            let a = pts[i.saturating_sub(1)];
            let b = pts[(i + 1).min(n - 1)];
            let t = (b - a).normalized();
            // light from above and a little to the left, so the side
            // doesn't flip along near-vertical runs
            let mut nrm = egui::vec2(-t.y, t.x);
            if nrm.dot(egui::vec2(-0.35, -1.0)) < 0.0 {
                nrm = -nrm;
            }
            pts[i] + nrm * d
        })
        .collect()
}

fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

// rubber patch cord: shadow, dark outline, body, darker underside, highlight on top
fn draw_tube(painter: &egui::Painter, pts: &[Pos2], scale: f32, color_index: usize) {
    if pts.len() < 2 {
        return;
    }
    if color_index == apricott_common::control::RIBBON {
        return draw_ribbon(painter, pts, scale);
    }
    if color_index == apricott_common::control::DATA_CABLE {
        return draw_data_cable(painter, pts, scale);
    }
    let (edge, mid, core) = theme::CABLE_COLORS[color_index % theme::CABLE_COLORS.len()];
    let w = theme::CABLE_WIDTH * scale;
    let line = |p: Vec<Pos2>, width: f32, c: Color32| painter.add(egui::Shape::line(p, Stroke::new(width, c)));

    let shadow: Vec<Pos2> = pts.iter().map(|p| *p + egui::vec2(1.5, 3.0) * scale).collect();
    line(shadow, w + 2.0 * scale, Color32::from_black_alpha(90));
    line(pts.to_vec(), w + 2.0 * scale, edge);
    line(pts.to_vec(), w, mid);
    line(offset_up(pts, -w * 0.22), w * 0.38, mix(mid, edge, 0.45));
    line(offset_up(pts, w * 0.2), (w * 0.3).max(scale), core);
}

/// The four strand colours of a control cable: (edge, body, highlight).
pub const RIBBON_STRANDS: [(Color32, Color32, Color32); 4] = [
    (Color32::from_rgb(90, 18, 16), Color32::from_rgb(196, 48, 40), Color32::from_rgb(255, 120, 100)),
    (Color32::from_rgb(110, 90, 8), Color32::from_rgb(214, 182, 36), Color32::from_rgb(255, 236, 120)),
    (Color32::from_rgb(16, 76, 30), Color32::from_rgb(48, 160, 70), Color32::from_rgb(120, 226, 130)),
    (Color32::from_rgb(10, 50, 110), Color32::from_rgb(40, 110, 200), Color32::from_rgb(110, 176, 255)),
];

// shift sideways by `d` along each point's normal
fn offset_side(pts: &[Pos2], d: f32) -> Vec<Pos2> {
    (0..pts.len())
        .map(|i| {
            let a = pts[i.saturating_sub(1)];
            let b = pts[(i + 1).min(pts.len() - 1)];
            let t = (b - a).normalized();
            let n = if t.is_finite() { egui::vec2(-t.y, t.x) } else { egui::vec2(0.0, 1.0) };
            pts[i] + n * d
        })
        .collect()
}

// 4-pin control cable: four bonded peel-apart strands, each its own colour
fn draw_ribbon(painter: &egui::Painter, pts: &[Pos2], scale: f32) {
    let sw = theme::CABLE_WIDTH * scale * 0.42; // one strand
    let line = |p: Vec<Pos2>, width: f32, c: Color32| painter.add(egui::Shape::line(p, Stroke::new(width, c)));
    let shadow: Vec<Pos2> = pts.iter().map(|p| *p + egui::vec2(1.5, 3.0) * scale).collect();
    line(shadow, sw * 4.0 + 2.0 * scale, Color32::from_black_alpha(90));
    for (k, (edge, mid, core)) in RIBBON_STRANDS.iter().enumerate() {
        let off = (k as f32 - 1.5) * sw;
        let strand = offset_side(pts, off);
        line(strand.clone(), sw + 0.8 * scale, *edge);
        line(strand.clone(), sw * 0.8, *mid);
        line(offset_up(&strand, sw * 0.15), (sw * 0.28).max(0.8), *core);
    }
}

// data cable: thin, flat and grey, like a network cable
fn draw_data_cable(painter: &egui::Painter, pts: &[Pos2], scale: f32) {
    let w = theme::CABLE_WIDTH * scale * 0.55;
    let line = |p: Vec<Pos2>, width: f32, c: Color32| painter.add(egui::Shape::line(p, Stroke::new(width, c)));
    let shadow: Vec<Pos2> = pts.iter().map(|p| *p + egui::vec2(1.5, 3.0) * scale).collect();
    line(shadow, w + 1.5 * scale, Color32::from_black_alpha(80));
    line(pts.to_vec(), w + 1.2 * scale, Color32::from_rgb(70, 74, 82));
    line(pts.to_vec(), w, Color32::from_rgb(150, 154, 162));
    line(offset_up(pts, w * 0.18), (w * 0.22).max(0.8), Color32::from_rgb(200, 204, 210));
}

// ---- path helpers ----

// leave the first point straight sideways (`side` +1 right, -1 left) for
// `lead`, then curve into the rest
fn lead_out(pts: &mut Vec<Pos2>, side: i8, lead: f32) {
    let a = pts[0];
    let dir = egui::vec2(side as f32, 0.0);
    let out = a + dir * lead;
    // rejoin a little way along, heading the way the cable already goes there;
    // cubic tangent at both ends so no corners
    let reach = lead * 4.0;
    let mut k = 1;
    while k < pts.len() - 1 && pts[k].distance(a) < reach {
        k += 1;
    }
    let target = pts[k];
    let along = if k + 1 < pts.len() { pts[k + 1] - pts[k] } else { pts[k] - pts[k - 1] };
    let along = if along.length() > 0.01 { along.normalized() } else { (target - out).normalized() };
    let d = out.distance(target).max(1.0) * 0.4;
    let (p0, p1, p2, p3) = (out, out + dir * d, target - along * d, target);
    let curve: Vec<Pos2> = (1..16)
        .map(|i| {
            let t = i as f32 / 16.0;
            let u = 1.0 - t;
            let w = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
            Pos2::new(
                w[0] * p0.x + w[1] * p1.x + w[2] * p2.x + w[3] * p3.x,
                w[0] * p0.y + w[1] * p1.y + w[2] * p2.y + w[3] * p3.y,
            )
        })
        .collect();
    let rest: Vec<Pos2> = pts[k..].to_vec();
    pts.clear();
    pts.push(a);
    pts.push(out);
    pts.extend(curve);
    pts.extend(rest);
}

// drop the first and last `cut` of the length
fn trim_ends(pts: &[Pos2], cut: f32) -> Vec<Pos2> {
    let from_start = |pts: &[Pos2]| -> Vec<Pos2> {
        let mut acc = 0.0;
        for i in 1..pts.len() {
            let seg = pts[i - 1].distance(pts[i]);
            if acc + seg >= cut {
                let t = if seg > 0.0 { (cut - acc) / seg } else { 0.0 };
                let mut out = vec![pts[i - 1] + (pts[i] - pts[i - 1]) * t];
                out.extend_from_slice(&pts[i..]);
                return out;
            }
            acc += seg;
        }
        Vec::new()
    };
    let a = from_start(pts);
    let rev: Vec<Pos2> = a.into_iter().rev().collect();
    let b = from_start(&rev);
    b.into_iter().rev().collect()
}

fn dist_to_polyline(p: Pos2, pts: &[Pos2]) -> f32 {
    pts.windows(2)
        .map(|w| {
            let (a, b) = (w[0], w[1]);
            let ab = b - a;
            let t = if ab.length_sq() > 0.0 { ((p - a).dot(ab) / ab.length_sq()).clamp(0.0, 1.0) } else { 0.0 };
            p.distance(a + ab * t)
        })
        .fold(f32::MAX, f32::min)
}
