use crate::state::AppState;

// ---- service not running ----

/// Bar over the rack while the service can't be reached.
pub fn draw(ctx: &egui::Context, state: &AppState) {
    if state.ipc.is_some() {
        return;
    }
    egui::TopBottomPanel::top("service_notice")
        .frame(egui::Frame::NONE.fill(egui::Color32::from_rgb(38, 44, 56)).inner_margin(egui::Margin::symmetric(12, 8)))
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("\u{2139}").size(16.0).color(egui::Color32::from_rgb(140, 180, 240)));
                ui.label(egui::RichText::new("Apricott service isn't running. Start it with:").color(egui::Color32::from_gray(220)));
                ui.label(egui::RichText::new("systemctl --user start apricott").monospace().color(egui::Color32::from_rgb(240, 200, 140)));
                ui.label(egui::RichText::new("(the rack connects by itself once it's up)").color(egui::Color32::from_gray(150)));
            });
        });
}

// ---- assets missing ----

/// Full-window error when the assets folder wasn't found.
pub fn assets_missing(ctx: &egui::Context, state: &AppState) {
    let tried = state.assets_error.as_deref().unwrap_or_default();
    egui::CentralPanel::default().show(ctx, |ui| {
        ui.add_space(40.0);
        ui.vertical_centered(|ui| {
            ui.heading("Apricott can't find its assets");
            ui.add_space(10.0);
            ui.label("The modules, images and sounds Apricott needs weren't found. Looked in:");
            ui.add_space(6.0);
            for p in tried.split(", ") {
                ui.label(egui::RichText::new(p).monospace().color(egui::Color32::from_gray(170)));
            }
            ui.add_space(10.0);
            ui.label("Reinstall Apricott, or set APRICOTT_DATA_DIR to the assets folder.");
        });
    });
}
