use crate::art;
use crate::state::AppState;
use crate::theme;

pub fn draw(ctx: &egui::Context, state: &mut AppState) {
    let screen = ctx.screen_rect();
    let btn_size = 40.0;
    let btn_margin = 12.0;
    let gear_pos = egui::pos2(btn_margin, screen.max.y - btn_size - btn_margin);

    // gear button
    egui::Area::new(egui::Id::new("settings_gear_area"))
        .fixed_pos(gear_pos)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            let (btn_rect, btn_response) = ui.allocate_exact_size(
                egui::vec2(btn_size, btn_size),
                egui::Sense::click(),
            );

            let btn_art = if state.settings_open {
                "ui/gear-button-open"
            } else if btn_response.hovered() {
                "ui/gear-button-hover"
            } else {
                "ui/gear-button"
            };
            art::draw(ui.painter(), btn_art, btn_rect, egui::Color32::WHITE);

            let gear_color = if state.settings_open {
                egui::Color32::from_rgb(100, 200, 255)
            } else if btn_response.hovered() {
                egui::Color32::WHITE
            } else {
                egui::Color32::from_gray(180)
            };
            ui.painter().text(
                btn_rect.center(),
                egui::Align2::CENTER_CENTER,
                "\u{2699}",
                egui::FontId::proportional(24.0),
                gear_color,
            );

            if btn_response.clicked() {
                state.settings_open = !state.settings_open;
            }
        });

    if !state.settings_open {
        return;
    }

    // ---- settings popup ----
    let panel_width = 200.0;
    let clock_note = clock_note(state);
    let note_w = panel_width - 24.0;
    let note_h = clock_note.as_ref().map_or(0.0, |t| {
        ctx.fonts(|f| f.layout(t.clone(), egui::FontId::proportional(10.0), egui::Color32::WHITE, note_w).size().y) + 6.0
    });
    // ends under the update check (the clock note pushes it down)
    let panel_height = 326.0 + note_h;
    let panel_pos = egui::pos2(
        btn_margin,
        screen.max.y - btn_size - btn_margin - panel_height - 8.0,
    );

    egui::Area::new(egui::Id::new("settings_panel_area"))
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

            painter.text(
                egui::pos2(panel_rect.min.x + 12.0, panel_rect.min.y + 16.0),
                egui::Align2::LEFT_CENTER,
                "Settings",
                egui::FontId::proportional(14.0),
                egui::Color32::WHITE,
            );

            painter.text(
                egui::pos2(panel_rect.min.x + 12.0, panel_rect.min.y + 44.0),
                egui::Align2::LEFT_CENTER,
                "Cable Color",
                egui::FontId::proportional(11.0),
                egui::Color32::from_gray(160),
            );

            // colour swatches
            let swatch_size = 22.0;
            let swatch_spacing = 6.0;
            let swatch_start_x = panel_rect.min.x + 12.0;
            let swatch_y = panel_rect.min.y + 58.0;

            for (i, name) in theme::COLOR_NAMES.iter().enumerate() {
                let x = swatch_start_x + (swatch_size + swatch_spacing) * i as f32;
                let swatch_rect = egui::Rect::from_min_size(
                    egui::pos2(x, swatch_y),
                    egui::vec2(swatch_size, swatch_size),
                );

                let swatch_response = ui.interact(
                    swatch_rect,
                    egui::Id::new(("cable_color_swatch", i)),
                    egui::Sense::click(),
                );

                art::draw(painter, &format!("cable-colour-swatch/{name}"), swatch_rect, egui::Color32::WHITE);

                if state.next_cable_color == i {
                    painter.rect_stroke(
                        swatch_rect.expand(2.0),
                        6.0,
                        egui::Stroke::new(2.0, egui::Color32::WHITE),
                        egui::StrokeKind::Outside,
                    );
                } else if swatch_response.hovered() {
                    painter.rect_stroke(
                        swatch_rect.expand(1.0),
                        5.0,
                        egui::Stroke::new(1.0, egui::Color32::from_gray(150)),
                        egui::StrokeKind::Outside,
                    );
                }

                if swatch_response.clicked() {
                    state.next_cable_color = i;
                }
            }

            let autosave_y = swatch_y + swatch_size + 16.0;
            painter.text(
                egui::pos2(panel_rect.min.x + 12.0, autosave_y),
                egui::Align2::LEFT_CENTER,
                "Autosave",
                egui::FontId::proportional(11.0),
                egui::Color32::from_gray(160),
            );

            let toggle_rect = egui::Rect::from_min_size(
                egui::pos2(panel_rect.min.x + 80.0, autosave_y - 8.0),
                egui::vec2(16.0, 16.0),
            );
            let toggle_response = ui.interact(
                toggle_rect,
                egui::Id::new("autosave_toggle"),
                egui::Sense::click(),
            );

            let check_art = if state.autosave_enabled {
                "ui/toggle-on"
            } else {
                "ui/toggle-off"
            };
            art::draw(painter, check_art, toggle_rect, egui::Color32::WHITE);
            if state.autosave_enabled {
                painter.text(
                    toggle_rect.center(),
                    egui::Align2::CENTER_CENTER,
                    "\u{2713}",
                    egui::FontId::proportional(12.0),
                    egui::Color32::WHITE,
                );
            }

            if toggle_response.clicked() {
                state.autosave_enabled = !state.autosave_enabled;
            }

            let tweaks_y = autosave_y + 24.0;
            let tweaks_btn_rect = egui::Rect::from_min_size(
                egui::pos2(panel_rect.min.x + 12.0, tweaks_y - 10.0),
                egui::vec2(panel_width - 24.0, 24.0),
            );
            let tweaks_response = ui.interact(
                tweaks_btn_rect,
                egui::Id::new("cable_tweaks_btn"),
                egui::Sense::click(),
            );

            let tweaks_art = if tweaks_response.hovered() {
                "ui/wide-button-hover"
            } else {
                "ui/wide-button"
            };
            art::draw9(painter, tweaks_art, tweaks_btn_rect, 1.0, [5.0; 4], egui::Color32::WHITE);
            painter.text(
                tweaks_btn_rect.center(),
                egui::Align2::CENTER_CENTER,
                "Cable Physics Tweaks",
                egui::FontId::proportional(11.0),
                egui::Color32::from_gray(200),
            );

            if tweaks_response.clicked() {
                state.cable_tweaks_open = !state.cable_tweaks_open;
            }

            // effect sounds, volume and mute are saved
            let fx_y = tweaks_y + 26.0;
            painter.text(
                egui::pos2(panel_rect.min.x + 12.0, fx_y),
                egui::Align2::LEFT_CENTER,
                "Effect sounds",
                egui::FontId::proportional(11.0),
                egui::Color32::from_gray(200),
            );
            let mute_rect = egui::Rect::from_min_size(egui::pos2(panel_rect.max.x - 70.0, fx_y - 10.0), egui::vec2(58.0, 20.0));
            let mut muted = state.ui_sounds.muted;
            let mute_changed = ui.put(mute_rect, egui::Checkbox::new(&mut muted, "Mute")).changed();
            let slider_rect = egui::Rect::from_min_size(egui::pos2(panel_rect.min.x + 12.0, fx_y + 12.0), egui::vec2(panel_width - 24.0, 20.0));
            let mut vol = state.ui_sounds.volume * 100.0;
            let slider = ui.put(
                slider_rect,
                egui::Slider::new(&mut vol, 0.0..=100.0).suffix("%").show_value(true).integer(),
            );
            if mute_changed || slider.changed() {
                state.ui_sounds.muted = muted;
                state.ui_sounds.volume = vol / 100.0;
            }
            if mute_changed || slider.drag_stopped() || (slider.changed() && !slider.dragged()) {
                state.ui_sounds.save_settings();
                state.ui_sounds.play_jack_in(); // preview at the new level
            }

            let clock_y = fx_y + 48.0;
            let label_rect = egui::Rect::from_min_size(egui::pos2(panel_rect.min.x + 12.0, clock_y - 8.0), egui::vec2(panel_width - 24.0, 16.0));
            ui.painter().text(
                egui::pos2(label_rect.min.x, clock_y),
                egui::Align2::LEFT_CENTER,
                "Audio clock",
                egui::FontId::proportional(11.0),
                egui::Color32::from_gray(200),
            );
            ui.interact(label_rect, egui::Id::new("audio_clock_label"), egui::Sense::hover()).on_hover_text(CLOCK_HELP);
            let combo_rect = egui::Rect::from_min_size(egui::pos2(panel_rect.min.x + 12.0, clock_y + 10.0), egui::vec2(panel_width - 24.0, 20.0));
            let mut pick: Option<String> = None;
            let choices = clock_choices(state);
            let current = choices.iter().find(|(v, _)| *v == state.clock.pin).map(|(_, l)| l.clone()).unwrap_or_else(|| state.clock.pin.clone());
            ui.allocate_new_ui(egui::UiBuilder::new().max_rect(combo_rect), |ui| {
                egui::ComboBox::from_id_salt("audio_clock")
                    .width(panel_width - 24.0)
                    .selected_text(current)
                    .show_ui(ui, |ui| {
                        for (value, label) in &choices {
                            if ui.selectable_label(*value == state.clock.pin, label).clicked() {
                                pick = Some(value.clone());
                            }
                        }
                    })
                    .response
                    .on_hover_text(CLOCK_HELP);
            });
            if let Some(p) = pick.filter(|p| *p != state.clock.pin) {
                state.clock.pin = p.clone();
                state.clock_pending = true;
                state.send_ipc_cmd(apricott_common::ipc::ClientMessage::SetClock { pin: p });
            }
            if let Some(note) = &clock_note {
                let note_rect = egui::Rect::from_min_size(egui::pos2(panel_rect.min.x + 12.0, clock_y + 36.0), egui::vec2(note_w, note_h));
                ui.allocate_new_ui(egui::UiBuilder::new().max_rect(note_rect).layout(egui::Layout::top_down(egui::Align::Min)), |ui| {
                    ui.add(egui::Label::new(egui::RichText::new(note).size(10.0).color(egui::Color32::from_gray(160))).wrap());
                });
            }
            updates(ui, state, panel_rect, clock_y + 48.0 + note_h);
        });

    // click outside closes it
    if ctx.input(|i| i.pointer.any_pressed()) {
        if let Some(pos) = ctx.input(|i| i.pointer.interact_pos()) {
            let gear_rect = egui::Rect::from_min_size(gear_pos, egui::vec2(btn_size, btn_size));
            let panel_rect = egui::Rect::from_min_size(panel_pos, egui::vec2(panel_width, panel_height));
            if !gear_rect.contains(pos) && !panel_rect.contains(pos) && !ctx.memory(|m| m.any_popup_open()) {
                state.settings_open = false;
            }
        }
    }
}

// ---- audio clock ----

const CLOCK_HELP: &str = "Which device sets the timing of all audio on this computer. If a webcam sets it, audio can sound robotic.\n\nWrites ~/.config/wireplumber/wireplumber.conf.d/91-apricott-clock.conf, which overrides priority rules in files that sort before it. Off removes the file.\n\nWirePlumber reads it when it starts: log out and back in, or run: systemctl --user restart wireplumber";

// (setting, label): off, auto, then each sound card output
fn clock_choices(state: &AppState) -> Vec<(String, String)> {
    let mut v = vec![("off".to_string(), "Off".to_string()), ("auto".to_string(), "Main output".to_string())];
    v.extend(state.alsa_playback_devices.iter().filter(|(name, _)| name.starts_with("alsa_output.")).map(|(n, d)| (n.clone(), d.clone())));
    v
}

// what the setting is doing; None while a new choice is on its way, or when off and nothing is left over
fn clock_note(state: &AppState) -> Option<String> {
    if state.clock_pending {
        return None;
    }
    let desc = |name: &str| state.alsa_playback_devices.iter().find(|(n, _)| n == name).map(|(_, d)| d.clone()).unwrap_or_else(|| name.to_string());
    match (state.clock.pin.as_str(), &state.clock.pinned) {
        ("off", _) if state.clock.loaded => Some("Off. The earlier setting stays until WirePlumber restarts: log out and back in.".into()),
        ("off", _) => None,
        (_, Some(p)) if state.clock.driving => Some(format!("Timing follows {}.", desc(p))),
        (_, Some(p)) if state.clock.loaded => Some(format!("Set to {}. It isn't setting the timing right now.", desc(p))),
        (_, Some(p)) => Some(format!("Set to {}. Applies to all audio on this computer once WirePlumber restarts: log out and back in.", desc(p))),
        ("auto", None) => Some("No sound card output on the main output's path right now.".into()),
        (_, None) => Some("This device isn't a sound card output.".into()),
    }
}

// ---- updates ----

// Daily check toggle, Check now, and what the last check found.
fn updates(ui: &mut egui::Ui, state: &mut AppState, panel_rect: egui::Rect, y: f32) {
    use apricott_common::ipc::ClientMessage;
    use apricott_common::update::UpdatePhase;

    let painter = ui.painter().clone();
    let left = panel_rect.min.x + 12.0;
    let width = panel_rect.width() - 24.0;
    painter.text(egui::pos2(left, y), egui::Align2::LEFT_CENTER, "Check for updates automatically", egui::FontId::proportional(11.0), egui::Color32::from_gray(160));
    let toggle_rect = egui::Rect::from_min_size(egui::pos2(panel_rect.max.x - 28.0, y - 8.0), egui::vec2(16.0, 16.0));
    let toggle = ui.interact(toggle_rect, egui::Id::new("update_checks_toggle"), egui::Sense::click());
    let on = state.update.checks_on;
    art::draw(&painter, if on { "ui/toggle-on" } else { "ui/toggle-off" }, toggle_rect, egui::Color32::WHITE);
    if on {
        painter.text(toggle_rect.center(), egui::Align2::CENTER_CENTER, "\u{2713}", egui::FontId::proportional(12.0), egui::Color32::WHITE);
    }
    if toggle.clicked() {
        state.update.checks_on = !on;
        state.send_ipc_cmd(ClientMessage::SetUpdateChecks { on: !on });
    }

    // busy downloading or installing counts as checking
    let checking = state.update.checking || state.update.phase.busy();
    let btn_rect = egui::Rect::from_min_size(egui::pos2(left, y + 12.0), egui::vec2(width, 24.0));
    let btn = ui.interact(btn_rect, egui::Id::new("update_check_now"), egui::Sense::click());
    art::draw9(&painter, if btn.hovered() && !checking { "ui/wide-button-hover" } else { "ui/wide-button" }, btn_rect, 1.0, [5.0; 4], egui::Color32::WHITE);
    painter.text(btn_rect.center(), egui::Align2::CENTER_CENTER, if state.update.checking { "Checking..." } else { "Check now" }, egui::FontId::proportional(11.0), egui::Color32::from_gray(200));
    if btn.clicked() && !checking {
        state.update.checking = true;
        state.send_ipc_cmd(ClientMessage::CheckForUpdate);
    }

    // only the answer to Check now; automatic checks show in the notice bar
    let line = match &state.update.phase {
        _ if !state.update.manual || state.update.checking => None,
        _ if !state.update.check_error.is_empty() => Some(state.update.check_error.clone()),
        UpdatePhase::UpToDate => Some(format!("Apricott {} is up to date.", state.update.current)),
        UpdatePhase::Available(r) => Some(format!("Apricott {} is available.", r.version)),
        _ => None,
    };
    if let Some(line) = line {
        let text = painter.layout(line, egui::FontId::proportional(11.0), egui::Color32::from_gray(160), width);
        painter.galley(egui::pos2(left, y + 42.0), text, egui::Color32::from_gray(160));
    }
}
