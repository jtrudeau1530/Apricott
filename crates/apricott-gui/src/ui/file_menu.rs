use apricott_common::profile::{self, Profile};
use crate::art;
use crate::state::{AppState, ProfileDialogMode};

pub fn draw(ctx: &egui::Context, state: &mut AppState) {
    let screen = ctx.screen_rect();
    let btn_size = 40.0;
    let btn_margin = 12.0;
    // right of the gear button
    let floppy_pos = egui::pos2(btn_margin + btn_size + 8.0, screen.max.y - btn_size - btn_margin);

    // floppy button
    egui::Area::new(egui::Id::new("file_menu_btn_area"))
        .fixed_pos(floppy_pos)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            let (btn_rect, btn_response) = ui.allocate_exact_size(
                egui::vec2(btn_size, btn_size),
                egui::Sense::click(),
            );

            let btn_art = if state.file_menu_open {
                "ui/file-button-open"
            } else if btn_response.hovered() {
                "ui/file-button-hover"
            } else {
                "ui/file-button"
            };
            art::draw(ui.painter(), btn_art, btn_rect, egui::Color32::WHITE);

            let icon_color = if state.file_menu_open {
                egui::Color32::from_rgb(100, 200, 255)
            } else if btn_response.hovered() {
                egui::Color32::WHITE
            } else {
                egui::Color32::from_gray(180)
            };
            ui.painter().text(
                btn_rect.center(),
                egui::Align2::CENTER_CENTER,
                "\u{1F4BE}",
                egui::FontId::proportional(22.0),
                icon_color,
            );

            if btn_response.clicked() {
                state.file_menu_open = !state.file_menu_open;
            }
        });

    if !state.file_menu_open {
        return;
    }

    // ---- menu popup ----
    let panel_width = 160.0;
    let item_height = 32.0;
    let items = 4;
    let panel_height = item_height * items as f32 + 16.0;
    let panel_pos = egui::pos2(
        floppy_pos.x,
        screen.max.y - btn_size - btn_margin - panel_height - 8.0,
    );

    let mut close_menu = false;

    egui::Area::new(egui::Id::new("file_menu_panel_area"))
        .fixed_pos(panel_pos)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            let (panel_rect, _) = ui.allocate_exact_size(
                egui::vec2(panel_width, panel_height),
                egui::Sense::click(),
            );

            let painter = ui.painter();
            painter.rect_filled(
                panel_rect,
                8.0,
                egui::Color32::from_rgba_unmultiplied(30, 32, 36, 240),
            );
            painter.rect_stroke(
                panel_rect,
                8.0,
                egui::Stroke::new(1.0, egui::Color32::from_gray(60)),
                egui::StrokeKind::Outside,
            );

            let mut y = panel_rect.min.y + 8.0;
            let x = panel_rect.min.x;

            let items_data = [
                ("New", "new"),
                ("Save", "save"),
                ("Save As...", "save_as"),
                ("Load", "load"),
            ];

            for (label, action) in &items_data {
                let item_rect = egui::Rect::from_min_size(
                    egui::pos2(x + 4.0, y),
                    egui::vec2(panel_width - 8.0, item_height),
                );

                let response = ui.interact(
                    item_rect,
                    egui::Id::new(("file_menu_item", *action)),
                    egui::Sense::click(),
                );

                if response.hovered() {
                    painter.rect_filled(
                        item_rect,
                        4.0,
                        egui::Color32::from_rgba_unmultiplied(80, 85, 95, 150),
                    );
                }

                painter.text(
                    egui::pos2(item_rect.min.x + 12.0, item_rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    label,
                    egui::FontId::proportional(14.0),
                    egui::Color32::from_gray(220),
                );

                if response.clicked() {
                    match *action {
                        "new" => {
                            if state.dirty {
                                state.confirm_new_pending = true;
                            } else {
                                state.clear_for_new(8, 2);
                            }
                        }
                        "save" => state.save_current(ui.input(|i| i.time)),
                        "save_as" => {
                            state.profile_list = profile::list_profiles();
                            state.profile_save_name.clear();
                            state.profile_dialog_mode = ProfileDialogMode::Save;
                            state.profile_dialog_open = true;
                        }
                        "load" => {
                            state.profile_list = profile::list_profiles();
                            state.profile_dialog_mode = ProfileDialogMode::Load;
                            state.profile_dialog_open = true;
                        }
                        _ => {}
                    }
                    close_menu = true;
                }

                y += item_height;
            }
        });

    if close_menu {
        state.file_menu_open = false;
    }

    // click outside closes it
    if ctx.input(|i| i.pointer.any_pressed()) {
        if let Some(pos) = ctx.input(|i| i.pointer.interact_pos()) {
            let btn_rect = egui::Rect::from_min_size(floppy_pos, egui::vec2(btn_size, btn_size));
            let panel_rect = egui::Rect::from_min_size(panel_pos, egui::vec2(panel_width, panel_height));
            if !btn_rect.contains(pos) && !panel_rect.contains(pos) {
                state.file_menu_open = false;
            }
        }
    }
}
