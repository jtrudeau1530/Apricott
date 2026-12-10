//! New rack, with a Save / Don't Save / Cancel prompt if there are unsaved changes.

use crate::state::AppState;

pub fn draw(ctx: &egui::Context, state: &mut AppState) {
    // the canvas has no size to pick, so just start fresh
    if state.new_rack_dialog_open {
        state.new_rack_dialog_open = false;
        state.clear_for_new(8, 2);
    }
    if !state.confirm_new_pending {
        return;
    }
    let mut close = false;
    let modal = egui::Modal::new(egui::Id::new("unsaved_changes")).show(ctx, |ui| {
        ui.set_width(320.0);
        ui.heading("Unsaved changes");
        ui.add_space(6.0);
        let name = if state.profile_name.is_empty() { "this rack".to_string() } else { format!("\"{}\"", state.profile_name) };
        ui.label(format!("Save changes to {name} before starting a new one?"));
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            if ui.button("Save").clicked() {
                state.save_current(ui.input(|i| i.time));
                // unnamed rack opens the save dialog, start new after that
                if !state.profile_dialog_open {
                    state.clear_for_new(8, 2);
                }
                close = true;
            }
            if ui.button("Don't Save").clicked() {
                state.clear_for_new(8, 2);
                close = true;
            }
            if ui.button("Cancel").clicked() {
                close = true;
            }
        });
    });
    if close || modal.should_close() {
        state.confirm_new_pending = false;
    }
}
