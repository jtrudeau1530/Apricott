//! Update notice under the toolbar and the view that installs an update.

use apricott_common::ipc::ClientMessage;
use apricott_common::update::{self, InstallKind, Release, ServiceMode, UpdatePhase, UpdateStatus};
use egui::{Color32, RichText};

use crate::state::AppState;

const INFO: Color32 = Color32::from_rgb(140, 180, 240);
const WARN: Color32 = Color32::from_rgb(230, 180, 60);
const TEXT: Color32 = Color32::from_gray(220);
const DIM: Color32 = Color32::from_gray(150);

/// What the notice is about, so "Later" hides just that one.
pub fn notice_key(st: &UpdateStatus) -> String {
    match &st.phase {
        UpdatePhase::Available(r) => format!("available {}", r.version),
        UpdatePhase::Installed { version } => format!("installed {version}"),
        UpdatePhase::Failed { message, .. } => format!("failed {message}"),
        _ => String::new(),
    }
}

// ---- notice ----

/// Bar under the toolbar while there's an update to act on.
pub fn notice(ctx: &egui::Context, state: &mut AppState) {
    let st = &state.update;
    let key = notice_key(st);
    if !key.is_empty() && key == state.update_hidden {
        return;
    }
    let mine = env!("CARGO_PKG_VERSION");
    // (text, a failure, View update button, dismiss button)
    let (text, failed, view, ok) = match &st.phase {
        UpdatePhase::Available(r) if r.version != st.skipped => (format!("Apricott {} is available.", r.version), false, true, "Later"),
        UpdatePhase::Downloading { release, done } => (format!("Downloading Apricott {}: {}%", release.version, percent(*done, release.size)), false, true, ""),
        UpdatePhase::Verifying(r) => (format!("Checking the download of Apricott {}...", r.version), false, true, ""),
        UpdatePhase::Installing(r) => (format!("Installing Apricott {}...", r.version), false, true, ""),
        UpdatePhase::Installed { version } if version == mine => (format!("Apricott was updated to {version}."), false, false, "OK"),
        UpdatePhase::Installed { version } => (format!("The service was updated to {version}. Reopen this window to use the new version."), false, false, "OK"),
        UpdatePhase::Failed { message, release, .. } => (format!("Update failed: {message}"), true, release.is_some(), "Dismiss"),
        _ => return,
    };
    let mut open_view = false;
    let mut hide = false;
    egui::TopBottomPanel::top("update_notice")
        .frame(super::service_notice::bar_frame())
        .show(ctx, |ui| {
            // long failure messages wrap instead of running off the window
            ui.horizontal_wrapped(|ui| {
                let (icon, color) = if failed { ("\u{26a0}", WARN) } else { ("\u{2139}", INFO) };
                ui.label(RichText::new(icon).size(16.0).color(color));
                ui.label(RichText::new(text).color(if failed { WARN } else { TEXT }));
                if view && ui.button("View update").clicked() {
                    open_view = true;
                }
                if !ok.is_empty() && ui.button(ok).clicked() {
                    hide = true;
                }
            });
        });
    if open_view {
        state.update_open = true;
    }
    if hide {
        state.update_hidden = key;
    }
}

/// Shown instead of "service isn't running" while an update restarts it.
pub fn restarting_notice(ctx: &egui::Context, state: &AppState) {
    let text = match state.update.release() {
        Some(r) => format!("Installing Apricott {}. The rack reconnects when the service is back.", r.version),
        None => "Installing the update. The rack reconnects when the service is back.".to_string(),
    };
    egui::TopBottomPanel::top("service_notice")
        .frame(super::service_notice::bar_frame())
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("\u{2139}").size(16.0).color(INFO));
                ui.label(RichText::new(text).color(TEXT));
            });
        });
}

fn percent(done: u64, total: u64) -> u64 {
    (done * 100).checked_div(total).unwrap_or(0).min(100)
}

// ---- update view ----

enum Action {
    Install(String),
    Skip(String),
    Close,
}

/// The update, what installing it does, and the choices.
pub fn view(ctx: &egui::Context, state: &mut AppState) {
    if !state.update_open {
        return;
    }
    let st = state.update.clone();
    let Some(release) = st.release().cloned() else { return };
    let mut open = true;
    let mut action = None;
    egui::Window::new("Update Apricott")
        .order(egui::Order::Foreground)
        .open(&mut open)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .resizable(false)
        .collapsible(false)
        .min_width(440.0)
        .max_width(440.0)
        .frame(
            egui::Frame::window(&ctx.style())
                .fill(Color32::from_rgb(24, 26, 30))
                .inner_margin(egui::Margin::same(16))
                .corner_radius(egui::CornerRadius::same(8)),
        )
        .show(ctx, |ui| {
            egui::Grid::new("update_versions").num_columns(2).spacing([16.0, 4.0]).show(ui, |ui| {
                ui.label(RichText::new("Installed").color(DIM));
                ui.label(RichText::new(&st.current).color(TEXT));
                ui.end_row();
                ui.label(RichText::new("New").color(DIM));
                let date = if release.date.is_empty() { String::new() } else { format!("  ({})", release.date) };
                ui.label(RichText::new(format!("{}{date}", release.version)).color(TEXT).strong());
                ui.end_row();
                ui.label(RichText::new("Download").color(DIM));
                ui.label(RichText::new(format!("{} from {}", update::size_text(release.size), release.host)).color(TEXT));
                ui.end_row();
            });
            if !release.notes.is_empty() {
                ui.add_space(10.0);
                ui.label(RichText::new("What's new").color(DIM));
                egui::ScrollArea::vertical().max_height(140.0).show(ui, |ui| {
                    ui.label(RichText::new(&release.notes).color(TEXT));
                });
            }
            ui.add_space(8.0);
            ui.separator();
            ui.add_space(4.0);
            action = body(ui, &st, &release, state.update_started, state.packaged_gui);
        });
    if !open {
        action = Some(Action::Close);
    }
    match action {
        Some(Action::Install(version)) => {
            state.send_ipc_cmd(ClientMessage::InstallUpdate { version });
            state.update_started = true;
        }
        Some(Action::Skip(version)) => {
            state.send_ipc_cmd(ClientMessage::SkipUpdate { version: version.clone() });
            state.update.skipped = version;
            state.update_open = false;
        }
        Some(Action::Close) => state.update_open = false,
        None => {}
    }
}

// What installing does, in this setup, step by step.
fn install_steps(st: &UpdateStatus, packaged_gui: bool) -> Vec<String> {
    let cur = &st.current;
    let restart = match st.mode {
        ServiceMode::Systemd => "Restart WirePlumber and the Apricott service. Audio stops for a few seconds.".to_string(),
        ServiceMode::ByHand => "Restart WirePlumber, stop this Apricott service and start the new one in the background with the same options (not through systemd). Audio stops for a few seconds.".to_string(),
        ServiceMode::NoSystemd => "Stop this Apricott service and start the new one. Audio stops for a few seconds. A changed WirePlumber hook loads at your next login.".to_string(),
    };
    let window = if packaged_gui { "Close this window and open the new version. Racks and settings are kept." } else { "Racks and settings are kept. Reopen this window afterwards to use the new version." };
    vec![
        format!("Download the package to {} and check its size and SHA-256 checksum.", home_short(&st.cache)),
        format!("Keep a copy of {cur}, then run the package's installer. It replaces ~/.local/opt/apricott and updates the service file, WirePlumber hook and menu entry (edited ones are kept as .bak copies)."),
        restart,
        format!("If the new version doesn't start or stay up, put {cur} back and start it again."),
        window.to_string(),
    ]
}

// /home/me/.cache/... as ~/.cache/...
fn home_short(path: &str) -> String {
    match std::env::var("HOME").ok().filter(|h| !h.is_empty()).and_then(|h| path.strip_prefix(&h).map(str::to_string)) {
        Some(rest) if rest.starts_with('/') => format!("~{rest}"),
        _ => path.to_string(),
    }
}

fn body(ui: &mut egui::Ui, st: &UpdateStatus, release: &Release, started: bool, packaged_gui: bool) -> Option<Action> {
    if let InstallKind::Other { path } = &st.install {
        let how = if path.starts_with("/usr/") { "Update it with your package manager." } else { "Update your build, or install the release package." };
        ui.label(RichText::new(format!("This copy of Apricott runs from {path}, not from the release package, so it can't update itself. {how}")).color(TEXT));
        ui.add_space(10.0);
        return ui.button("Close").clicked().then_some(Action::Close);
    }
    if release.manual_only {
        ui.label(RichText::new(format!("Apricott {} can't install {} by itself. Download it from the website and run its install.sh:", st.current, release.version)).color(TEXT));
        ui.label(RichText::new(update::DOWNLOAD_PAGE).monospace().color(Color32::from_rgb(240, 200, 140)));
        ui.add_space(10.0);
        return ui.button("Close").clicked().then_some(Action::Close);
    }
    let mut action = None;
    match &st.phase {
        UpdatePhase::Downloading { done, .. } => {
            ui.label(RichText::new(format!("Downloading: {} of {}", update::size_text(*done), update::size_text(release.size))).color(TEXT));
            ui.add(egui::ProgressBar::new(percent(*done, release.size) as f32 / 100.0));
            ui.add_space(10.0);
            if ui.button("Hide").clicked() {
                action = Some(Action::Close);
            }
        }
        UpdatePhase::Verifying(_) | UpdatePhase::Installing(_) => {
            let what = match (&st.phase, packaged_gui) {
                (UpdatePhase::Verifying(_), _) => "Checking the download...",
                (_, true) => "Installing. Audio stops for a few seconds while the service restarts, then this window opens again.",
                (_, false) => "Installing. Audio stops for a few seconds while the service restarts. Reopen this window afterwards.",
            };
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new(what).color(TEXT));
            });
        }
        _ => {
            ui.label(RichText::new("Installing it will:").color(DIM));
            for step in install_steps(st, packaged_gui) {
                ui.label(RichText::new(format!("\u{2022} {step}")).color(TEXT));
            }
            ui.add_space(4.0);
            ui.label(RichText::new("If the download or a check fails, nothing is changed.").color(DIM));
            if let UpdatePhase::Failed { message, .. } = &st.phase {
                ui.add_space(6.0);
                ui.label(RichText::new(format!("Last try: {message}")).color(WARN));
            }
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                let label = if matches!(st.phase, UpdatePhase::Failed { .. }) { "Try again" } else { "Install and restart" };
                // one press, one install: off until the service answers
                if ui.add_enabled(!started, egui::Button::new(RichText::new(label).strong()).min_size(egui::vec2(140.0, 28.0))).clicked() {
                    action = Some(Action::Install(release.version.clone()));
                }
                if ui.add(egui::Button::new("Close").min_size(egui::vec2(70.0, 28.0))).clicked() {
                    action = Some(Action::Close);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(egui::Button::new("Skip this version").min_size(egui::vec2(0.0, 28.0))).clicked() {
                        action = Some(Action::Skip(release.version.clone()));
                    }
                });
            });
        }
    }
    action
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn later_hides_only_that_notice() {
        let r = Release { version: "0.3.0".into(), date: String::new(), notes: String::new(), size: 1, host: String::new(), manual_only: false };
        let mut st = UpdateStatus { phase: UpdatePhase::Available(r.clone()), ..Default::default() };
        let key = notice_key(&st);
        assert_eq!(key, "available 0.3.0");
        st.phase = UpdatePhase::Available(Release { version: "0.3.1".into(), ..r });
        assert_ne!(notice_key(&st), key);
        st.phase = UpdatePhase::UpToDate;
        assert_eq!(notice_key(&st), "");
    }

    #[test]
    fn steps_match_how_the_service_runs() {
        let mut st = UpdateStatus { current: "0.3.0".into(), cache: "/nowhere/apricott/updates".into(), ..Default::default() };
        let joined = |st: &UpdateStatus, packaged| install_steps(st, packaged).join(" ");
        assert!(joined(&st, true).contains("Restart WirePlumber and the Apricott service"));
        assert!(joined(&st, true).contains("put 0.3.0 back"));
        assert!(joined(&st, true).contains("/nowhere/apricott/updates"));
        st.mode = ServiceMode::ByHand;
        assert!(joined(&st, true).contains("not through systemd"));
        st.mode = ServiceMode::NoSystemd;
        assert!(!joined(&st, true).contains("Restart WirePlumber"));
        assert!(joined(&st, true).contains("Close this window and open the new version"));
        assert!(joined(&st, false).contains("Reopen this window afterwards"));
    }

    #[test]
    fn percent_never_divides_by_zero() {
        assert_eq!(percent(5, 0), 0);
        assert_eq!(percent(50, 200), 25);
        assert_eq!(percent(300, 200), 100);
    }
}
