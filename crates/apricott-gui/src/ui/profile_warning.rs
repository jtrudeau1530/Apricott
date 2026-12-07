use crate::state::AppState;

pub fn draw(ctx: &egui::Context, state: &mut AppState) {
    let missing = match &state.profile_warning {
        Some(m) if !m.is_empty() => m.clone(),
        _ => return,
    };

    let mut dismiss = false;

    egui::Window::new("Missing Modules").order(egui::Order::Foreground)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .resizable(false)
        .collapsible(false)
        .frame(
            egui::Frame::window(&ctx.style())
                .fill(egui::Color32::from_rgba_unmultiplied(40, 24, 24, 245))
                .inner_margin(egui::Margin::same(16))
                .corner_radius(egui::CornerRadius::same(8)),
        )
        .show(ctx, |ui| {
            ui.label(
                egui::RichText::new("The following modules were not found and were skipped:")
                    .size(14.0)
                    .color(egui::Color32::from_gray(220)),
            );
            ui.add_space(8.0);
            for name in &missing {
                ui.label(
                    egui::RichText::new(format!("  \u{2022} {name}"))
                        .size(13.0)
                        .color(egui::Color32::from_rgb(255, 180, 140)),
                );
            }
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if ui
                    .add(egui::Button::new("OK").min_size(egui::vec2(80.0, 28.0)))
                    .clicked()
                {
                    dismiss = true;
                }
            });
        });

    if dismiss {
        state.profile_warning = None;
    }
}
