//! Module LCD: 5x7 dot-matrix text drawn into the panel's screen window.

/// The screen window in the 64x256 panel art (inside its bezel).
pub const LCD_ART: [f32; 4] = [4.5, 6.5, 59.5, 18.5]; // x0, y0, x1, y1
/// Screen background.
pub const WINDOW: egui::Color32 = egui::Color32::from_rgb(24, 30, 22);

const LIT: egui::Color32 = egui::Color32::from_rgb(255, 176, 72);
const OFF: egui::Color32 = egui::Color32::from_rgb(40, 44, 34);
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
    // unlit dots only when big enough not to muddy the text
    let show_off = dot >= 2.5;

    let r = dot * 0.44;
    for c in 0..cells {
        let rows = glyph(shown.get(c).copied().unwrap_or(' '));
        for (ry, bits) in rows.iter().enumerate() {
            for cx in 0..5 {
                let on = bits & (0b10000 >> cx) != 0;
                let p = egui::pos2(x0 + c as f32 * cell_w + cx as f32 * dot + dot / 2.0, y0 + ry as f32 * dot + dot / 2.0);
                if !on && !show_off {
                    continue;
                }
                let sq = egui::Rect::from_center_size(p, egui::vec2(r * 2.0, r * 2.0));
                painter.rect_filled(sq, 0.0, if on { LIT } else { OFF });
            }
        }
    }
}

// 5x7 glyphs, one byte per row, bit 4 = leftmost dot, upper case only
fn glyph(c: char) -> [u8; 7] {
    match c {
        ' ' => [0, 0, 0, 0, 0, 0, 0],
        'A' => [0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
        'B' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110],
        'C' => [0b01110, 0b10001, 0b10000, 0b10000, 0b10000, 0b10001, 0b01110],
        'D' => [0b11100, 0b10010, 0b10001, 0b10001, 0b10001, 0b10010, 0b11100],
        'E' => [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111],
        'F' => [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000],
        'G' => [0b01110, 0b10001, 0b10000, 0b10111, 0b10001, 0b10001, 0b01111],
        'H' => [0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
        'I' => [0b01110, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        'J' => [0b00111, 0b00010, 0b00010, 0b00010, 0b00010, 0b10010, 0b01100],
        'K' => [0b10001, 0b10010, 0b10100, 0b11000, 0b10100, 0b10010, 0b10001],
        'L' => [0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111],
        'M' => [0b10001, 0b11011, 0b10101, 0b10101, 0b10001, 0b10001, 0b10001],
        'N' => [0b10001, 0b10001, 0b11001, 0b10101, 0b10011, 0b10001, 0b10001],
        'O' => [0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
        'P' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000],
        'Q' => [0b01110, 0b10001, 0b10001, 0b10001, 0b10101, 0b10010, 0b01101],
        'R' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001],
        'S' => [0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110],
        'T' => [0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100],
        'U' => [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
        'V' => [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100],
        'W' => [0b10001, 0b10001, 0b10001, 0b10101, 0b10101, 0b10101, 0b01010],
        'X' => [0b10001, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001, 0b10001],
        'Y' => [0b10001, 0b10001, 0b10001, 0b01010, 0b00100, 0b00100, 0b00100],
        'Z' => [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0b11111],
        '0' => [0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110],
        '1' => [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        '2' => [0b01110, 0b10001, 0b00001, 0b00010, 0b00100, 0b01000, 0b11111],
        '3' => [0b11111, 0b00010, 0b00100, 0b00010, 0b00001, 0b10001, 0b01110],
        '4' => [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010],
        '5' => [0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110],
        '6' => [0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110],
        '7' => [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000],
        '8' => [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110],
        '9' => [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100],
        '-' => [0, 0, 0, 0b11111, 0, 0, 0],
        '_' => [0, 0, 0, 0, 0, 0, 0b11111],
        '.' => [0, 0, 0, 0, 0, 0b01100, 0b01100],
        ',' => [0, 0, 0, 0, 0b01100, 0b00100, 0b01000],
        ':' => [0, 0b01100, 0b01100, 0, 0b01100, 0b01100, 0],
        '/' => [0, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0],
        '(' => [0b00010, 0b00100, 0b01000, 0b01000, 0b01000, 0b00100, 0b00010],
        ')' => [0b01000, 0b00100, 0b00010, 0b00010, 0b00010, 0b00100, 0b01000],
        '[' => [0b01110, 0b01000, 0b01000, 0b01000, 0b01000, 0b01000, 0b01110],
        ']' => [0b01110, 0b00010, 0b00010, 0b00010, 0b00010, 0b00010, 0b01110],
        '+' => [0, 0b00100, 0b00100, 0b11111, 0b00100, 0b00100, 0],
        '\'' => [0b01100, 0b00100, 0b01000, 0, 0, 0, 0],
        '&' => [0b01100, 0b10010, 0b10100, 0b01000, 0b10101, 0b10010, 0b01101],
        '!' => [0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0, 0b00100],
        '?' => [0b01110, 0b10001, 0b00001, 0b00010, 0b00100, 0, 0b00100],
        '#' => [0b01010, 0b01010, 0b11111, 0b01010, 0b11111, 0b01010, 0b01010],
        '<' => [0b00010, 0b00100, 0b01000, 0b10000, 0b01000, 0b00100, 0b00010],
        '>' => [0b01000, 0b00100, 0b00010, 0b00001, 0b00010, 0b00100, 0b01000],
        '=' => [0, 0, 0b11111, 0, 0b11111, 0, 0],
        '*' => [0, 0b00100, 0b10101, 0b01110, 0b10101, 0b00100, 0],
        // anything else gets a dim block
        _ => [0, 0b11111, 0b11111, 0b11111, 0b11111, 0b11111, 0],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_printable_ascii_letter_and_digit_has_a_real_glyph() {
        let block = glyph('\u{1}');
        for c in ('A'..='Z').chain('0'..='9') {
            assert_ne!(glyph(c), block, "{c}");
        }
    }

    #[test]
    fn glyph_rows_fit_five_dots() {
        for c in (32u8..127).map(|b| b as char) {
            assert!(glyph(c.to_ascii_uppercase()).iter().all(|r| *r < 32), "{c}");
        }
    }
}
