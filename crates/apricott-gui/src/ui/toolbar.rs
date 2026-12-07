use crate::state::AppState;

pub fn draw(ctx: &egui::Context, state: &mut AppState) {
    egui::TopBottomPanel::top("toolbar")
        .frame(egui::Frame::NONE.fill(egui::Color32::from_rgb(24, 26, 30)).inner_margin(egui::Margin::symmetric(8, 6)))
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                // logo sprite is 64x16
                let logo_height = 32.0;
                let logo_width = logo_height * (64.0 / 16.0);
                let (logo_rect, _) = ui.allocate_exact_size(
                    egui::vec2(logo_width, logo_height),
                    egui::Sense::hover(),
                );
                state.sprites.draw(ui.painter(), "logo", logo_rect, egui::Color32::WHITE);

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let catalog_label = if state.catalog_open { "Close Catalog" } else { "Catalog" };
                    let btn = ui.add(
                        egui::Button::new(
                            egui::RichText::new(catalog_label).size(16.0),
                        )
                        .min_size(egui::vec2(100.0, 32.0)),
                    );
                    if btn.clicked() {
                        state.catalog_open = !state.catalog_open;
                    }
                });
            });
        });
}
