use crate::state::{AppState, SaveStatus};

pub fn draw(ctx: &egui::Context, state: &AppState) {
    let screen = ctx.screen_rect();
    let margin = 12.0;

    let (label, color) = match state.save_status {
        SaveStatus::Saved => ("Saved", egui::Color32::from_rgb(80, 200, 100)),
        SaveStatus::Unsaved => ("Unsaved", egui::Color32::from_rgb(220, 200, 60)),
        SaveStatus::Saving => ("Saving...", egui::Color32::from_rgb(100, 180, 255)),
    };

    egui::Area::new(egui::Id::new("save_status_area"))
        .fixed_pos(egui::pos2(screen.max.x - 90.0 - margin, screen.max.y - 28.0 - margin))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            let (rect, _) = ui.allocate_exact_size(
                egui::vec2(90.0, 28.0),
                egui::Sense::hover(),
            );

            ui.painter().rect_filled(
                rect,
                14.0,
                egui::Color32::from_rgba_unmultiplied(30, 32, 36, 180),
            );

            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                label,
                egui::FontId::proportional(12.0),
                color,
            );
        });
}
