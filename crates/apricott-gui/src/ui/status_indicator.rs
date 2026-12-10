use crate::art;
use crate::state::{AppState, SaveStatus};

// how long "Saved" stays up after a save, s
const SAVED_SHOW_SECS: f64 = 3.0;

pub fn draw(ctx: &egui::Context, state: &AppState) {
    let screen = ctx.screen_rect();
    let margin = 12.0;
    let now = ctx.input(|i| i.time);

    let left = state.saved_at.map_or(0.0, |t| SAVED_SHOW_SECS - (now - t));
    let (label, color, name) = match state.save_status {
        // only just after a save; nothing on startup or after a load
        SaveStatus::Saved if left > 0.0 => {
            // gone on time even if nothing else repaints
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(left));
            ("Saved", egui::Color32::from_rgb(80, 200, 100), "status/saved")
        }
        SaveStatus::Saved => return,
        SaveStatus::Unsaved => ("Unsaved", egui::Color32::from_rgb(220, 200, 60), "status/unsaved"),
        SaveStatus::Saving => ("Saving...", egui::Color32::from_rgb(100, 180, 255), "status/saving"),
    };

    egui::Area::new(egui::Id::new("save_status_area"))
        .fixed_pos(egui::pos2(screen.max.x - 90.0 - margin, screen.max.y - 28.0 - margin))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            let (rect, _) = ui.allocate_exact_size(
                egui::vec2(90.0, 28.0),
                egui::Sense::hover(),
            );

            art::draw(ui.painter(), name, rect, egui::Color32::WHITE);

            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                label,
                egui::FontId::proportional(12.0),
                color,
            );
        });
}
