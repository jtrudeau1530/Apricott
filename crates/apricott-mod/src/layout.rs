//! What the panel renderer draws: faceplate, LCD and controls with their art resolved.

use std::collections::BTreeMap;

use crate::art::ArtIndex;
use crate::manifest::{Align, ControlKind, Manifest};

/// Built-in faceplate and its nine-slice insets.
pub const FACEPLATE: &str = "panel/faceplate-no-lcd";
pub const FACEPLATE_INSETS: [f32; 4] = [16.0, 10.0, 16.0, 10.0];

/// The panel of one mod, in base px.
#[derive(Clone, Debug, PartialEq)]
pub struct PanelLayout {
    pub size: [i32; 2],
    /// Faceplate asset name (mod art is `mod:<id>/<name>`).
    pub faceplate: String,
    /// Nine-slice insets, None to draw the art at its own size.
    pub nine_slice: Option<[f32; 4]>,
    /// Standard LCD text template, None without the LCD.
    pub lcd: Option<String>,
    pub controls: Vec<ControlLayout>,
}

/// One control, ready to draw.
#[derive(Clone, Debug, PartialEq)]
pub struct ControlLayout {
    pub id: String,
    pub kind: ControlKind,
    /// [x, y, w, h]; a knob's or LED's box is centred on its x, y.
    pub rect: [f32; 4],
    pub label: Option<String>,
    pub param: Option<String>,
    pub action: Option<String>,
    pub hold: Option<String>,
    pub source: Option<String>,
    pub text: Option<String>,
    pub align: Align,
    pub segments: u32,
    pub red: bool,
    /// Text size of a label in base px (6 or 8).
    pub text_size: f32,
    /// Art part -> asset name, every part filled in.
    pub art: BTreeMap<String, String>,
}

/// Built-in art for a control part.
pub fn builtin_art(kind: ControlKind, part: &str, red: bool) -> &'static str {
    match (kind, part) {
        (ControlKind::Knob, "body") => "knob/body",
        (ControlKind::Knob, "pointer") => "knob/pointer",
        (ControlKind::Knob, "tick_major_on") => "knob/tick-major-lit",
        (ControlKind::Knob, "tick_major_off") => "knob/tick-major-unlit",
        (ControlKind::Knob, "tick_minor_on") => "knob/tick-minor-lit",
        (ControlKind::Knob, "tick_minor_off") => "knob/tick-minor-unlit",
        (ControlKind::Fader, "slot") => "fader/slot",
        (ControlKind::Fader, "cap") => "fader/cap",
        (ControlKind::Button, "up") => "button/up",
        (ControlKind::Button, "down") => "button/down",
        (ControlKind::Button, "latched") if red => "button/latched-red",
        (ControlKind::Button, "latched") => "button/latched-amber",
        (_, "window") => "lcd/window",
        // meters and scrub bars use the LED art until they get their own
        (_, "on") => "led/green-on",
        (_, "off") => "led/off",
        _ => "",
    }
}

/// Name a mod asset is registered under.
pub fn mod_art(id: &str, name: &str) -> String {
    format!("mod:{id}/{name}")
}

impl PanelLayout {
    /// Lay out `m`; art it names but doesn't have falls back to the built-in art.
    pub fn new(m: &Manifest, art: &ArtIndex) -> Self {
        let id = &m.info.id;
        let own_panel = m.panel.art.as_ref().filter(|a| art.get(a).is_some());
        let (faceplate, nine_slice) = match own_panel {
            Some(a) => (mod_art(id, a), m.panel.nine_slice),
            None => (FACEPLATE.to_string(), Some(FACEPLATE_INSETS)),
        };
        let lcd = m.panel.lcd.then(|| m.panel.lcd_text.clone().unwrap_or_else(|| "{title}".into()));
        let controls = m
            .controls
            .iter()
            .map(|c| {
                let red = c.red == Some(true);
                let art = c
                    .kind
                    .art_parts()
                    .iter()
                    .map(|part| {
                        let name = match c.art.get(*part).filter(|n| art.get(n).is_some()) {
                            Some(n) => mod_art(id, n),
                            None => builtin_art(c.kind, part, red).to_string(),
                        };
                        (part.to_string(), name)
                    })
                    .collect();
                let rect = crate::validate::control_box(c).unwrap_or([c.x, c.y, 0.0, 0.0]);
                ControlLayout {
                    id: c.id.clone(),
                    kind: c.kind,
                    rect,
                    label: c.label.clone(),
                    param: c.param.clone(),
                    action: c.action.clone(),
                    hold: c.hold.clone(),
                    source: c.source.clone(),
                    text: c.text.clone(),
                    align: c.align.unwrap_or(Align::Center),
                    segments: c.segments.unwrap_or(0),
                    red,
                    text_size: if c.kind == ControlKind::Label { c.size.unwrap_or(6.0) } else { 6.0 },
                    art,
                }
            })
            .collect();
        Self { size: [m.panel.width, m.panel.height], faceplate, nine_slice, lcd, controls }
    }
}
