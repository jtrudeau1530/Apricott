//! Module LCD: 5x7 dot-matrix text drawn into the panel's screen window.

use crate::art;

/// The screen window in the 64x256 panel art (inside its bezel).
pub const LCD_ART: [f32; 4] = [4.5, 10.5, 59.5, 22.5]; // x0, y0, x1, y1

const LIT: egui::Color32 = egui::Color32::from_rgb(255, 176, 72);
/// Scroll speed in characters per second.
const SCROLL_CPS: f64 = 4.0;

/// LCD window of a module drawn in `rect` (screen).
pub fn lcd_rect(rect: egui::Rect) -> egui::Rect {
    let sx = rect.width() / crate::theme::MODULE_BASE_WIDTH * (apricott_common::module::MODULE_W as f32 / 64.0);
    let sy = rect.height() / apricott_common::module::MODULE_H as f32;
    egui::Rect::from_min_max(
        egui::pos2(rect.min.x + LCD_ART[0] * sx, rect.min.y + LCD_ART[1] * sy),
        egui::pos2(rect.min.x + LCD_ART[2] * sx, rect.min.y + LCD_ART[3] * sy),
    )
}

/// Draw `text` on an LCD window. `time` drives the scrolling.
pub fn draw(painter: &egui::Painter, lcd: egui::Rect, text: &str, time: f64) {
    // same char size on every module, about 12 fit, longer text scrolls
    let dot = lcd.height() / 10.4;
    let cell_w = dot * 6.0;
    let cells = ((lcd.width() - dot) / cell_w).floor().max(1.0) as usize;
    let used_w = cells as f32 * cell_w - dot;
    let x0 = lcd.center().x - used_w / 2.0;
    let y0 = lcd.center().y - dot * 3.5;

    let chars: Vec<char> = text.to_uppercase().chars().collect();
    let shown: Vec<char> = if chars.len() <= cells {
        // centred
        let pad = (cells - chars.len()) / 2;
        std::iter::repeat(' ').take(pad).chain(chars.iter().copied()).collect()
    } else {
        // text, a few blanks, text again
        let mut ring = chars.clone();
        ring.extend("   ".chars());
        let start = (time * SCROLL_CPS) as usize % ring.len();
        (0..cells).map(|i| ring[(start + i) % ring.len()]).collect()
    };

    if dot < 2.3 {
        // zoomed out the dots blur, so use a plain font instead
        let size = (cell_w / 0.6).min(dot * 8.0);
        if size < 2.5 {
            return;
        }
        for (c, ch) in shown.iter().enumerate() {
            let centre = egui::pos2(x0 + c as f32 * cell_w + dot * 2.5, lcd.center().y);
            painter.text(centre, egui::Align2::CENTER_CENTER, ch.to_string(), egui::FontId::monospace(size), LIT);
        }
        return;
    }
    // each character is its glyph from the art, 5x7 dots
    for c in 0..cells {
        let ch = shown.get(c).copied().unwrap_or(' ');
        let name = format!("lcd/glyph-{:02x}", ch as u32);
        let name = if art::has(&name) { name.as_str() } else { "lcd/glyph-unknown" };
        let r = egui::Rect::from_min_size(egui::pos2(x0 + c as f32 * cell_w, y0), egui::vec2(5.0, 7.0) * dot);
        art::draw(painter, name, r, egui::Color32::WHITE);
    }
}
