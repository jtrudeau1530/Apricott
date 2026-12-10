use apricott_common::ipc::ClientMessage;
use apricott_common::profile;
use crate::state::{AppState, ProfileDialogMode, SaveStatus};

pub fn draw(ctx: &egui::Context, state: &mut AppState) {
    if !state.profile_dialog_open {
        return;
    }

    // rescan so racks added or deleted in the folder show up live
    let now = ctx.input(|i| i.time);
    if now - state.profile_list_read_at > 1.0 {
        state.profile_list = profile::list_profiles();
        state.profile_list_read_at = now;
    }
    ctx.request_repaint_after(std::time::Duration::from_secs(1));

    let mut open = true;
    let is_save_mode = state.profile_dialog_mode == ProfileDialogMode::Save;

    let title = if is_save_mode { "Save Profile" } else { "Load Profile" };

    egui::Window::new(title).order(egui::Order::Foreground)
        .open(&mut open)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .resizable(false)
        .collapsible(false)
        .fixed_size([360.0, 420.0])
        .frame(
            egui::Frame::window(&ctx.style())
                // opaque so cables don't show through
                .fill(egui::Color32::from_rgb(24, 26, 30))
                .inner_margin(egui::Margin::same(16))
                .corner_radius(egui::CornerRadius::same(8)),
        )
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(profiles_folder().display().to_string()).size(11.0).color(egui::Color32::from_gray(120)))
                    .on_hover_text("Where racks are saved (one .toml file each)");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Show in Files").clicked() {
                        show_in_files(&profiles_folder().join(format!("{}.toml", state.profile_name)));
                    }
                });
            });
            ui.add_space(6.0);
            if is_save_mode {
                ui.horizontal(|ui| {
                    let response = ui.add(
                        egui::TextEdit::singleline(&mut state.profile_save_name)
                            .desired_width(ui.available_width() - 70.0)
                            .hint_text("Profile name...")
                            .font(egui::TextStyle::Body),
                    );
                    if state.profile_save_name.is_empty() {
                        response.request_focus();
                    }

                    let can_save = !state.profile_save_name.trim().is_empty();
                    // Enter saves
                    let enter = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    let clicked = ui
                        .add_enabled(can_save, egui::Button::new("Save").min_size(egui::vec2(56.0, 0.0)))
                        .clicked();
                    if can_save && (clicked || enter) {
                        let name = state.profile_save_name.trim().to_string();
                        state.send_ipc_cmd(ClientMessage::SaveProfile { name: name.clone() });
                        state.profile_name = name;
                        state.profile_list = profile::list_profiles();
                        state.dirty = false;
                        state.save_status = SaveStatus::Saved;
                        state.saved_at = Some(ui.input(|i| i.time));
                        state.profile_dialog_open = false;
                    }
                });

                ui.add_space(8.0);
                ui.separator();
                ui.add_space(4.0);

                ui.label(
                    egui::RichText::new("Existing Profiles")
                        .size(13.0)
                        .color(egui::Color32::from_gray(150)),
                );
                ui.add_space(4.0);
            }

            if state.profile_list.is_empty() {
                ui.label(
                    egui::RichText::new("No saved profiles")
                        .size(13.0)
                        .color(egui::Color32::from_gray(120)),
                );
            } else {
                let default_profile = profile::get_default_profile();

                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let mut action_taken = false;
                        for name in state.profile_list.clone() {
                            let is_current = name == state.profile_name;
                            let is_default = default_profile.as_deref() == Some(name.as_str());

                            ui.horizontal(|ui| {
                                let star = if is_default { "\u{2605}" } else { "\u{2606}" };
                                let star_color = if is_default {
                                    egui::Color32::from_rgb(255, 200, 50)
                                } else {
                                    egui::Color32::from_gray(80)
                                };
                                let star_resp = ui.add(
                                    egui::Button::new(
                                        egui::RichText::new(star).size(16.0).color(star_color),
                                    )
                                    .frame(false),
                                );
                                if star_resp.clicked() {
                                    if is_default {
                                        profile::clear_default_profile();
                                    } else {
                                        profile::set_default_profile(&name);
                                    }
                                }
                                star_resp.on_hover_text(if is_default {
                                    "Click to unset as default"
                                } else {
                                    "Click to set as default (loads on startup)"
                                });

                                let label = if is_current {
                                    egui::RichText::new(&name).size(14.0).strong()
                                } else {
                                    egui::RichText::new(&name).size(14.0)
                                };

                                if ui
                                    .add(egui::SelectableLabel::new(is_current, label))
                                    .clicked()
                                {
                                    if is_save_mode {
                                        state.profile_save_name = name;
                                    } else {
                                        state.send_ipc_cmd(ClientMessage::LoadProfile {
                                            name: name.clone(),
                                        });
                                        state.profile_name = name;
                                        state.dirty = false;
                                        state.save_status = SaveStatus::Saved;
                                        state.saved_at = None;
                                        action_taken = true;
                                    }
                                }
                            });
                        }
                        if action_taken {
                            state.profile_dialog_open = false;
                        }
                    });
            }
        });

    if !open {
        state.profile_dialog_open = false;
    }
}

// absolute racks folder
fn profiles_folder() -> std::path::PathBuf {
    let d = profile::profiles_dir();
    std::fs::canonicalize(&d).unwrap_or(d)
}

// open the racks folder with `file` selected if it exists (FileManager1)
fn show_in_files(file: &std::path::Path) {
    let dir = profiles_folder();
    let enc = |p: &std::path::Path| {
        let mut out = String::from("file://");
        for b in p.to_string_lossy().bytes() {
            match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
                _ => out.push_str(&format!("%{b:02X}")),
            }
        }
        out
    };
    if file.is_file() {
        let ok = std::process::Command::new("dbus-send")
            .args(["--session", "--type=method_call", "--dest=org.freedesktop.FileManager1", "/org/freedesktop/FileManager1", "org.freedesktop.FileManager1.ShowItems"])
            .arg(format!("array:string:{}", enc(file)))
            .arg("string:")
            .status()
            .is_ok_and(|s| s.success());
        if ok {
            return;
        }
    }
    if let Err(e) = std::process::Command::new("xdg-open").arg(&dir).spawn() {
        log::warn!("can't open {}: {e}", dir.display());
    }
}
