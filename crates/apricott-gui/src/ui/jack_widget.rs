use crate::cable::interaction::{handle_jack_press, handle_cable_release, is_valid_drop_target};
use crate::cable::CableInteraction;
use apricott_common::id::JackId;
use apricott_common::jack::JackKind;
use crate::state::AppState;
use crate::theme;

pub fn draw_jack(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    state: &mut AppState,
    jack_id: JackId,
    _kind: JackKind,
    label: &str,
    center: egui::Pos2,
    scale: f32,
    module_type_name: &str,
    jack_style: u8,
    signal: apricott_common::jack::SignalKind,
    edge: i8,
) {
    let jack_size = 12.0 * scale;
    let jack_rect = egui::Rect::from_center_size(center, egui::vec2(jack_size, jack_size));

    // hit area a bit bigger than the jack
    let hit_rect = jack_rect.expand(theme::JACK_HIT_RADIUS * scale / 4.0);
    // a cable lying over the jack gets the press, not the jack
    let covered = !state.cable_interaction.is_dragging()
        && state.hover_cable.and_then(|c| state.cables.get(c)).is_some_and(|c| c.from_jack != jack_id && c.to_jack != jack_id);
    let sense = if covered { egui::Sense::hover() } else { egui::Sense::click_and_drag() };
    let response = ui.interact(hit_rect, egui::Id::new(jack_id), sense);
    if state.cables_hidden && response.hovered() {
        state.hover_jack = Some(jack_id);
    }

    let is_source = matches!(&state.cable_interaction,
        CableInteraction::DraggingNew { from_jack, .. } if *from_jack == jack_id)
        || matches!(&state.cable_interaction,
        CableInteraction::MovingExisting { anchor_jack, .. } if *anchor_jack == jack_id);

    let is_cable_dragging = state.cable_interaction.is_dragging();
    let is_valid_target = is_cable_dragging && !is_source && is_valid_drop_target(state, jack_id);

    let _ = (jack_style, module_type_name); // colour comes from the direction, not the module file

    // see-through when it's the source or a valid target
    let tint = if is_source {
        egui::Color32::from_rgba_unmultiplied(255, 255, 255, 120)
    } else if is_valid_target && response.hovered() {
        egui::Color32::from_rgba_unmultiplied(200, 255, 200, 255)
    } else if !is_cable_dragging && response.hovered() {
        // plain hover, nothing being dragged
        egui::Color32::from_rgba_unmultiplied(255, 255, 255, 180)
    } else {
        egui::Color32::WHITE
    };

    if signal == apricott_common::jack::SignalKind::Control {
        super::panel::draw_control_socket(painter, center, jack_size, super::panel::socket_color(_kind), tint);
    } else if signal == apricott_common::jack::SignalKind::Data && edge != 0 {
        super::panel::draw_edge_socket(painter, center, jack_size, edge, _kind, tint);
    } else if signal == apricott_common::jack::SignalKind::Data {
        super::panel::draw_data_socket(painter, center, jack_size, _kind, tint);
    } else {
        super::panel::draw_socket(painter, center, jack_size, super::panel::socket_color(_kind), tint);
    }

    draw_jack_label(painter, center, scale, label);

    // right-click recolours the cable, Alt+right-click the pair
    // control cables have no colour choice
    if response.secondary_clicked() && !is_cable_dragging && signal == apricott_common::jack::SignalKind::Audio {
        let mut jacks = vec![jack_id];
        if ui.ctx().input(|i| i.modifiers.alt) {
            if let Some(p) = crate::cable::interaction::partner_jack(state, jack_id) {
                jacks.push(p);
            }
        }
        let ids: Vec<_> = state
            .cables
            .iter()
            .filter(|(_, c)| jacks.contains(&c.from_jack) || jacks.contains(&c.to_jack))
            .map(|(id, _)| id)
            .collect();
        if !ids.is_empty() {
            let at = response.interact_pointer_pos().unwrap_or(center);
            state.color_popup = Some((ids, at));
        }
    }

    // cable starts on mouse down, no drag threshold
    let just_pressed = ui.ctx().input(|i| i.pointer.primary_pressed());
    if just_pressed && response.hovered() && !is_cable_dragging && !covered {
        // Shift pulls the plug out to drop anywhere, Alt grabs the stereo pair
        let (shift, alt) = ui.ctx().input(|i| (i.modifiers.shift, i.modifiers.alt));
        if alt {
            crate::cable::interaction::handle_pair_press(state, jack_id, center, shift);
        } else {
            handle_jack_press(state, jack_id, center, shift);
        }
    }

    if is_source {
        if let Some(pos) = ui.ctx().input(|i| i.pointer.hover_pos()) {
            crate::cable::interaction::update_drag_cursor(state, pos);
        }
    }

    // drop on this jack
    if response.hovered() && is_cable_dragging && !is_source {
        let released = ui.ctx().input(|i| i.pointer.any_released());
        // the canvas handles stereo pair drops
        if released && state.pair_drag.is_none() {
            handle_cable_release(state, Some(jack_id));
        }
    }
}

/// Sprite name of a module's jack style.
pub fn jack_sprite_name(module_type_name: &str, jack_style: u8) -> String {
    let dir_name = crate::registry::find_module_type(module_type_name)
        .map(|mt| {
            std::path::Path::new(&mt.asset_dir)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("unknown")
                .to_string()
        })
        .unwrap_or_else(|| "unknown".to_string());
    format!("mod_{}_jack_{:02}", dir_name, jack_style)
}

/// Jack label under a jack.
pub fn draw_jack_label(painter: &egui::Painter, center: egui::Pos2, scale: f32, label: &str) {
    let jack_size = 12.0 * scale;
    painter.text(
        egui::pos2(center.x, center.y + jack_size / 2.0 + 4.0 * scale),
        egui::Align2::CENTER_TOP,
        label,
        egui::FontId::proportional(6.0 * scale),
        egui::Color32::from_gray(200),
    );
}

/// Jack style from direction: 1 = input (orange), 2 = output (purple).
pub fn style_for(kind: JackKind) -> u8 {
    match kind {
        JackKind::Input => 1,
        JackKind::Output => 2,
    }
}
