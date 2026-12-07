//! Bar under the toolbar listing routing notices from the service.

use crate::state::AppState;

pub fn draw(ctx: &egui::Context, state: &mut AppState) {
    if state.routing_notices.is_empty() {
        return;
    }
    egui::TopBottomPanel::top("routing_notices").show(ctx, |ui| {
        for line in &state.routing_notices {
            ui.label(egui::RichText::new(format!("\u{26a0} {line}")).color(egui::Color32::from_rgb(230, 180, 60)));
        }
    });
}
