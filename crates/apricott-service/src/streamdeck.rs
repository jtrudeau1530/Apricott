//! The Stream Deck + hardware, on its own thread.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ab_glyph::{Font, FontArc, PxScale, ScaleFont};
use elgato_streamdeck::info::Kind;
use elgato_streamdeck::{DeviceStateUpdate, StreamDeck};
use image::{DynamicImage, Rgb, RgbImage};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DeckEvent {
    KeyDown(u8),
    KeyUp(u8),
    DialTurn(u8, i8),
    DialDown(u8),
    DialUp(u8),
    /// The touch strip was tapped above dial n (0..3).
    StripTap(u8),
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct KeyView {
    pub label: String,
    /// Lit (toggle on / held).
    pub on: bool,
    /// A page jump (drawn differently).
    pub page: bool,
    /// Lit: this key's page is the one shown.
    pub current: bool,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct SectionView {
    pub title: String,
    pub value: String,
    pub level: Option<f32>,
    pub on: Option<bool>,
    /// A mark on the bar (0..1): where the slider sits.
    pub marker: Option<f32>,
    /// Two-view section: which view shows (0 / 1).
    pub view: Option<u8>,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct DeckView {
    pub keys: Vec<KeyView>,
    pub strip: Vec<SectionView>,
    pub brightness: u8,
}

// One opened deck and its thread.
struct Open {
    view_tx: mpsc::Sender<DeckView>,
    stop: Arc<AtomicBool>,
    alive: Arc<AtomicBool>,
}

#[derive(Default)]
struct Shared {
    // Stream Deck + units plugged in (serials)
    present: Vec<String>,
    // opened decks by serial
    open: std::collections::HashMap<String, Open>,
    // serials some Stream Deck + module has chosen
    wanted: std::collections::BTreeSet<String>,
}

/// All Stream Deck + units. Only decks a module chose are opened, so other
/// decks stay free for other apps.
pub struct Decks {
    shared: Arc<std::sync::Mutex<Shared>>,
    events: mpsc::Receiver<(String, DeckEvent)>,
    // last view sent to each deck and on which connection, so a reconnected
    // deck gets everything again
    last: std::collections::HashMap<String, (usize, DeckView)>,
    enabled: bool,
}

impl Decks {
    pub fn spawn() -> Self {
        let shared = Arc::new(std::sync::Mutex::new(Shared::default()));
        let (ev_tx, events) = mpsc::channel();
        // APRICOTT_NO_DECK=1 leaves Stream Decks alone, for test sandboxes that
        // share the real USB devices with the desktop
        let enabled = !std::env::var("APRICOTT_NO_DECK").is_ok_and(|v| v == "1");
        if enabled {
            let sh = shared.clone();
            std::thread::Builder::new().name("apricott-decks".into()).spawn(move || manage(sh, ev_tx)).ok();
        } else {
            log::info!("Stream Deck support off (APRICOTT_NO_DECK)");
        }
        Decks { shared, events, last: Default::default(), enabled }
    }

    /// Serials of plugged-in Stream Deck + units.
    pub fn present(&self) -> Vec<String> {
        self.shared.lock().map(|s| s.present.clone()).unwrap_or_default()
    }

    pub fn connected(&self, serial: &str) -> bool {
        self.shared.lock().is_ok_and(|s| s.open.get(serial).is_some_and(|o| o.alive.load(Ordering::Relaxed)))
    }

    /// The decks modules chose; others are closed or never opened.
    pub fn set_wanted(&mut self, wanted: std::collections::BTreeSet<String>) {
        if !self.enabled {
            return;
        }
        if let Ok(mut s) = self.shared.lock() {
            if s.wanted != wanted {
                s.wanted = wanted;
            }
        }
    }

    pub fn poll(&self) -> Vec<(String, DeckEvent)> {
        self.events.try_iter().collect()
    }

    /// What deck `serial` shows. Sent when it changes or after a reconnect.
    pub fn show(&mut self, serial: &str, v: DeckView) {
        let Ok(s) = self.shared.lock() else { return };
        let Some(o) = s.open.get(serial) else {
            self.last.remove(serial);
            return;
        };
        let conn = Arc::as_ptr(&o.alive) as usize;
        if self.last.get(serial).is_none_or(|(c, old)| *c != conn || *old != v) {
            if o.view_tx.send(v.clone()).is_ok() {
                self.last.insert(serial.to_string(), (conn, v));
            }
        }
    }
}

fn manage(shared: Arc<std::sync::Mutex<Shared>>, ev_tx: mpsc::Sender<(String, DeckEvent)>) {
    let mut api = match elgato_streamdeck::new_hidapi() {
        Ok(a) => a,
        Err(e) => return log::error!("Stream Deck: USB HID unavailable: {e}"),
    };
    let font = load_font().map(Arc::new);
    loop {
        let _ = elgato_streamdeck::refresh_device_list(&mut api);
        let mut present: Vec<String> =
            elgato_streamdeck::list_devices(&api).into_iter().filter(|(k, _)| *k == Kind::Plus).map(|(_, s)| s).collect();
        present.sort();
        let mut to_open = Vec::new();
        if let Ok(mut s) = shared.lock() {
            s.present = present.clone();
            // forget finished threads; stop unwanted decks
            s.open.retain(|_, o| o.alive.load(Ordering::Relaxed) || !o.stop.load(Ordering::Relaxed));
            let wanted = s.wanted.clone();
            for (serial, o) in s.open.iter() {
                if !wanted.contains(serial) {
                    o.stop.store(true, Ordering::Relaxed);
                }
            }
            s.open.retain(|serial, o| wanted.contains(serial) || o.alive.load(Ordering::Relaxed));
            for serial in present.iter().filter(|p| wanted.contains(*p) && !s.open.contains_key(*p)) {
                to_open.push(serial.clone());
            }
        }
        for serial in to_open {
            let (view_tx, view_rx) = mpsc::channel();
            let stop = Arc::new(AtomicBool::new(false));
            let alive = Arc::new(AtomicBool::new(true));
            if let Ok(mut s) = shared.lock() {
                s.open.insert(serial.clone(), Open { view_tx, stop: stop.clone(), alive: alive.clone() });
            }
            let (ev, f) = (ev_tx.clone(), font.clone());
            std::thread::Builder::new()
                .name("apricott-deck".into())
                .spawn(move || {
                    // the device must stay on the thread that opened it
                    match elgato_streamdeck::new_hidapi().map_err(|e| e.to_string()).and_then(|api| {
                        StreamDeck::connect(&api, Kind::Plus, &serial).map_err(|e| e.to_string())
                    }) {
                        Ok(deck) => {
                            log::info!("Stream Deck + connected ({serial})");
                            run_deck(Arc::new(deck), &serial, view_rx, ev, f, &stop);
                        }
                        Err(e) => {
                            log::warn!("Stream Deck + {serial} can't be opened ({e}); is another app using it?");
                            std::thread::sleep(Duration::from_secs(8)); // don't retry too often
                        }
                    }
                    alive.store(false, Ordering::Relaxed);
                    stop.store(true, Ordering::Relaxed);
                })
                .ok();
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}

#[cfg(test)]
fn find_plus() -> Option<(hidapi::HidApi, String)> {
    let api = elgato_streamdeck::new_hidapi().ok()?;
    let serial = elgato_streamdeck::list_devices(&api).into_iter().find(|(k, _)| *k == Kind::Plus).map(|(_, s)| s)?;
    Some((api, serial))
}

// One deck's loop: draw what's wanted and pass input on. Ends on unplug or
// when told to stop, then the deck is cleared.
fn run_deck(
    deck: Arc<StreamDeck>,
    serial: &str,
    view_rx: mpsc::Receiver<DeckView>,
    ev_tx: mpsc::Sender<(String, DeckEvent)>,
    font: Option<Arc<FontArc>>,
    stop: &AtomicBool,
) {
    let _ = deck.reset();
    // right after a reset the deck drops images, so draw everything again a
    // little later or it stays blank until something changes
    std::thread::sleep(Duration::from_millis(400));
    let reader = deck.get_reader();
    let mut view: Option<DeckView> = None;
    let mut shown: Option<DeckView> = None;
    let mut redraw_at = Some(Instant::now() + Duration::from_millis(1500));
    let mut last_ok = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        while let Ok(v) = view_rx.try_recv() {
            view = Some(v);
        }
        if redraw_at.is_some_and(|t| Instant::now() >= t) {
            redraw_at = None;
            shown = None;
        }
        if let (Some(v), Some(f)) = (&view, &font) {
            if shown.as_ref() != Some(v) {
                if let Err(e) = draw(&deck, shown.as_ref(), v, f) {
                    log::warn!("Stream Deck {serial} draw: {e}");
                    break;
                }
                shown = Some(v.clone());
            }
        }
        match reader.read(Some(Duration::from_millis(30))) {
            Ok(updates) => {
                last_ok = Instant::now();
                for u in updates {
                    let ev = match u {
                        DeviceStateUpdate::ButtonDown(k) => DeckEvent::KeyDown(k),
                        DeviceStateUpdate::ButtonUp(k) => DeckEvent::KeyUp(k),
                        DeviceStateUpdate::EncoderTwist(d, n) => DeckEvent::DialTurn(d, n),
                        DeviceStateUpdate::EncoderDown(d) => DeckEvent::DialDown(d),
                        DeviceStateUpdate::EncoderUp(d) => DeckEvent::DialUp(d),
                        DeviceStateUpdate::TouchScreenPress(x, _) | DeviceStateUpdate::TouchScreenLongPress(x, _) => {
                            DeckEvent::StripTap((x / 200).min(3) as u8)
                        }
                        _ => continue,
                    };
                    let _ = ev_tx.send((serial.to_string(), ev));
                }
            }
            Err(e) => {
                if last_ok.elapsed() > Duration::from_secs(1) && deck.serial_number().is_err() {
                    log::info!("Stream Deck + {serial} disconnected ({e})");
                    return;
                }
            }
        }
    }
    // no longer chosen by any module: leave it blank for other apps
    let _ = deck.reset();
    log::info!("Stream Deck + {serial} released");
}

fn load_font() -> Option<FontArc> {
    for p in [
        "/usr/share/fonts/TTF/DejaVuSans-Bold.ttf",
        "/usr/share/fonts/dejavu/DejaVuSans-Bold.ttf",
        "/usr/share/fonts/liberation/LiberationSans-Bold.ttf",
        "/usr/share/fonts/noto/NotoSans-Bold.ttf",
    ] {
        if let Ok(bytes) = std::fs::read(p) {
            if let Ok(f) = FontArc::try_from_vec(bytes) {
                return Some(f);
            }
        }
    }
    // no system font: use the bundled Patrick Hand (OFL)
    static BUNDLED: &[u8] = include_bytes!("../../../assets/fonts/PatrickHand-Regular.ttf");
    match FontArc::try_from_slice(BUNDLED) {
        Ok(f) => {
            log::debug!("Stream Deck: no system font, using the bundled one");
            Some(f)
        }
        Err(_) => {
            log::debug!("Stream Deck: no usable font; the deck stays blank");
            None
        }
    }
}

const AMBER: Rgb<u8> = Rgb([255, 176, 72]);
const DARK: Rgb<u8> = Rgb([22, 24, 28]);

fn draw(deck: &StreamDeck, old: Option<&DeckView>, v: &DeckView, font: &FontArc) -> Result<(), elgato_streamdeck::StreamDeckError> {
    if old.map(|o| o.brightness) != Some(v.brightness) {
        deck.set_brightness(v.brightness.clamp(5, 100))?;
    }
    for (i, k) in v.keys.iter().enumerate() {
        if old.and_then(|o| o.keys.get(i)) == Some(k) {
            continue;
        }
        deck.set_button_image(i as u8, DynamicImage::ImageRgb8(key_image(k, font)))?;
    }
    if old.map(|o| &o.strip) != Some(&v.strip) {
        let img = strip_image(&v.strip, font);
        let rect = elgato_streamdeck::images::ImageRect::from_image(DynamicImage::ImageRgb8(img))?;
        deck.write_lcd(0, 0, &rect)?;
    }
    deck.flush()
}

fn text_width(font: &FontArc, size: f32, text: &str) -> f32 {
    let f = font.as_scaled(PxScale::from(size));
    text.chars().map(|c| f.h_advance(f.glyph_id(c))).sum()
}

// Largest size (<= max) at which `text` fits `width`.
fn fit(font: &FontArc, text: &str, max: f32, width: f32) -> f32 {
    let w = text_width(font, max, text);
    if w <= width || w == 0.0 {
        max
    } else {
        (max * width / w).max(9.0)
    }
}

fn centred(img: &mut RgbImage, font: &FontArc, text: &str, cx: f32, cy: f32, size: f32, col: Rgb<u8>) {
    let w = text_width(font, size, text);
    let x = (cx - w / 2.0).round() as i32;
    let y = (cy - size / 2.0).round() as i32;
    imageproc::drawing::draw_text_mut(img, col, x, y, PxScale::from(size), font, text);
}

// Key image (120x120): label in the middle, wrapped if long. Lit keys are
// amber, page keys blue-grey with a bar under the label.
fn key_image(k: &KeyView, font: &FontArc) -> RgbImage {
    let (bg, fg) = if k.on || k.current {
        (Rgb([120, 74, 24]), Rgb([255, 236, 200]))
    } else if k.page {
        (Rgb([34, 44, 62]), Rgb([200, 215, 235]))
    } else {
        (DARK, Rgb([200, 200, 205]))
    };
    let mut img = RgbImage::from_pixel(120, 120, bg);
    let text = k.label.trim();
    let lines: Vec<String> = if text.len() > 9 && text.contains(' ') {
        let mid = text.len() / 2;
        let split = text.char_indices().filter(|(_, c)| *c == ' ').min_by_key(|(i, _)| i.abs_diff(mid)).map(|(i, _)| i).unwrap_or(mid);
        vec![text[..split].trim().to_string(), text[split..].trim().to_string()]
    } else {
        vec![text.to_string()]
    };
    let size = lines.iter().map(|l| fit(font, l, 30.0, 108.0)).fold(30.0, f32::min);
    let total = size * 1.1 * lines.len() as f32;
    for (i, l) in lines.iter().enumerate() {
        centred(&mut img, font, l, 60.0, 60.0 - total / 2.0 + size * 1.1 * (i as f32 + 0.5), size, fg);
    }
    if k.page {
        let c = if k.current { AMBER } else { Rgb([110, 140, 190]) };
        imageproc::drawing::draw_filled_rect_mut(&mut img, imageproc::rect::Rect::at(30, 100).of_size(60, 5), c);
    }
    img
}

// The touch strip (800x100): four 200-wide sections with a title, a value
// and a level bar or on/off light.
fn strip_image(sections: &[SectionView], font: &FontArc) -> RgbImage {
    let mut img = RgbImage::from_pixel(800, 100, Rgb([10, 11, 13]));
    for (i, s) in sections.iter().enumerate().take(4) {
        let x0 = i as f32 * 200.0;
        if i > 0 {
            imageproc::drawing::draw_filled_rect_mut(&mut img, imageproc::rect::Rect::at(x0 as i32, 8).of_size(2, 84), Rgb([40, 42, 48]));
        }
        if let Some(v) = s.view {
            // two dots, top right: which view shows (tap to switch)
            for k in 0..2u8 {
                let c = if k == v { Rgb([235, 235, 240]) } else { Rgb([70, 72, 80]) };
                imageproc::drawing::draw_filled_circle_mut(&mut img, (x0 as i32 + 178 + k as i32 * 10, 9), 3, c);
            }
        }
        let title_size = fit(font, &s.title, 20.0, 160.0);
        centred(&mut img, font, &s.title, x0 + 100.0, 18.0, title_size, Rgb([150, 155, 165]));
        let lit = s.on.unwrap_or(false);
        let val_col = if s.on.is_some() && !lit { Rgb([160, 160, 165]) } else { AMBER };
        let val_size = fit(font, &s.value, 34.0, 184.0);
        centred(&mut img, font, &s.value, x0 + 100.0, 52.0, val_size, val_col);
        if let Some(l) = s.level {
            let w = (176.0 * l.clamp(0.0, 1.0)).round() as u32;
            imageproc::drawing::draw_filled_rect_mut(&mut img, imageproc::rect::Rect::at(x0 as i32 + 12, 80).of_size(176, 8), Rgb([40, 42, 48]));
            if w > 0 {
                imageproc::drawing::draw_filled_rect_mut(&mut img, imageproc::rect::Rect::at(x0 as i32 + 12, 80).of_size(w, 8), AMBER);
            }
            if let Some(m) = s.marker {
                let x = x0 as i32 + 12 + (176.0 * m.clamp(0.0, 1.0)).round() as i32;
                imageproc::drawing::draw_filled_rect_mut(&mut img, imageproc::rect::Rect::at(x - 1, 76).of_size(3, 16), Rgb([235, 235, 240]));
            }
        } else if let Some(on) = s.on {
            let c = if on { Rgb([120, 240, 120]) } else { Rgb([50, 60, 50]) };
            imageproc::drawing::draw_filled_circle_mut(&mut img, (x0 as i32 + 100, 84), 6, c);
        }
    }
    img
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_keys_and_strip() {
        let Some(f) = load_font() else { return };
        let k = key_image(&KeyView { label: "Discord Mute".into(), on: true, page: false, current: false }, &f);
        assert_eq!(k.dimensions(), (120, 120));
        let s = strip_image(
            &vec![SectionView { title: "CH 1 level".into(), value: "-6.0 dB".into(), level: Some(0.4), on: None, marker: None, view: None }; 4],
            &f,
        );
        assert_eq!(s.dimensions(), (800, 100));
        // something amber was drawn (the bar)
        assert!(s.pixels().any(|p| *p == AMBER));
    }
}

#[cfg(test)]
mod preview {
    use super::*;

    // APRICOTT_DECK_PREVIEW=<dir> cargo test deck_preview: saves sample images.
    #[test]
    fn deck_preview() {
        let (Some(dir), Some(f)) = (std::env::var_os("APRICOTT_DECK_PREVIEW"), load_font()) else { return };
        let dir = std::path::PathBuf::from(dir);
        let keys = [
            KeyView { label: "Mute Discord".into(), on: true, page: false, current: false },
            KeyView { label: "GAME".into(), on: false, page: true, current: false },
            KeyView { label: "Mic".into(), on: false, page: false, current: false },
        ];
        for (i, k) in keys.iter().enumerate() {
            key_image(k, &f).save(dir.join(format!("key{i}.png"))).unwrap();
        }
        strip_image(
            &[
                SectionView { title: "Game level".into(), value: "-6.0 dB".into(), level: Some(0.42), on: None, marker: Some(0.6), view: Some(1) },
                SectionView { title: "Mic mute".into(), value: "MUTED".into(), level: None, on: Some(true), marker: None, view: None },
                SectionView { title: "DIAL 3".into(), value: "+0.25".into(), level: Some(0.625), on: None, marker: None, view: None },
                SectionView { title: "Discord".into(), value: "CLOSED".into(), level: None, on: Some(false), marker: None, view: None },
            ],
            &f,
        )
        .save(dir.join("strip.png"))
        .unwrap();
    }
}

#[cfg(test)]
mod hardware {
    use super::*;

    // Real Stream Deck + check, USB only:
    // cargo test -p apricott-service deck_hardware -- --ignored --nocapture
    #[test]
    #[ignore]
    fn deck_hardware() {
        let (api, serial) = find_plus().expect("no Stream Deck + found");
        let deck = StreamDeck::connect(&api, Kind::Plus, &serial).expect("open");
        println!("opened {serial}, firmware {:?}", deck.firmware_version());
        deck.reset().unwrap();
        let f = load_font().unwrap();
        let v = DeckView {
            keys: (1..=8).map(|i| KeyView { label: format!("KEY {i}"), on: i == 1, page: i == 8, current: false }).collect(),
            strip: (1..=4).map(|i| SectionView { title: format!("DIAL {i}"), value: "APRICOTT".into(), level: Some(i as f32 / 4.0), on: None, marker: None, view: None }).collect(),
            brightness: 60,
        };
        draw(&deck, None, &v, &f).unwrap();
        let reader = Arc::new(deck).get_reader();
        let end = Instant::now() + Duration::from_secs(8);
        let mut n = 0;
        while Instant::now() < end {
            if let Ok(u) = reader.read(Some(Duration::from_millis(50))) {
                for e in u {
                    println!("input: {e:?}");
                    n += 1;
                }
            }
        }
        println!("{n} input events");
    }
}
