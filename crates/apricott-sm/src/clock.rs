//! Which device sets the audio clock (PipeWire's graph driver).

use std::collections::{BTreeSet, VecDeque};
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::graph::{Graph, Node, VIRTUAL_OUTPUT};
use crate::patch::{EndKind, Patch};

/// File name of the WirePlumber rules Apricott writes.
pub const RULES_FILE: &str = "91-apricott-clock.conf";

// priority.driver values; WirePlumber gives outputs ~600-1600 and inputs ~1700-2200
const PIN: u32 = 5000;
const WEBCAM: u32 = 1;

/// Which device should drive the graph.
#[derive(Debug, Deserialize, Clone, PartialEq, Default)]
#[serde(rename_all = "lowercase")]
pub enum ClockPin {
    /// Leave it to WirePlumber; no rules file.
    #[default]
    Off,
    /// The card output the rack's main output reaches.
    Auto,
    /// This output, by node.name.
    Device(String),
}

impl ClockPin {
    /// From the saved setting: "off", "auto" or an output's node.name.
    pub fn parse(s: &str) -> Self {
        match s.trim() {
            "" | "off" => ClockPin::Off,
            "auto" => ClockPin::Auto,
            name => ClockPin::Device(name.into()),
        }
    }

    pub fn as_str(&self) -> &str {
        match self {
            ClockPin::Off => "off",
            ClockPin::Auto => "auto",
            ClockPin::Device(name) => name,
        }
    }
}

/// A sound card output that can set the clock.
pub fn can_drive(n: &Node) -> bool {
    n.is_sink() && is_alsa(n) && !is_webcam(n)
}

pub fn is_webcam(n: &Node) -> bool {
    n.get("device.form-factor") == Some("webcam")
}

fn is_alsa(n: &Node) -> bool {
    n.get("device.api") == Some("alsa")
}

// node.group / node.link-group names; either can be a list
fn groups(n: &Node) -> Vec<&str> {
    ["node.group", "node.link-group"]
        .iter()
        .filter_map(|k| n.get(k))
        .flat_map(|v| v.split(|c: char| c == ',' || c == '[' || c == ']' || c == '"' || c.is_whitespace()))
        .filter(|g| !g.is_empty())
        .collect()
}

/// Nodes scheduled together with `id`: linked to it, or sharing a group.
pub fn component(g: &Graph, id: u32) -> BTreeSet<u32> {
    let mut seen = BTreeSet::from([id]);
    let mut todo = vec![id];
    while let Some(n) = todo.pop() {
        let mine = g.nodes.get(&n).map(groups).unwrap_or_default();
        let linked = g.links.values().filter_map(|l| match (l.out_node == n, l.in_node == n) {
            (true, _) => Some(l.in_node),
            (_, true) => Some(l.out_node),
            _ => None,
        });
        let grouped = g.nodes.values().filter(|o| groups(o).iter().any(|x| mine.contains(x))).map(|o| o.id);
        for p in linked.chain(grouped).collect::<Vec<_>>() {
            if g.nodes.contains_key(&p) && seen.insert(p) {
                todo.push(p);
            }
        }
    }
    seen
}

/// The driver PipeWire picks for these nodes: the highest priority.driver.
pub fn driver_in<'a>(g: &'a Graph, nodes: &BTreeSet<u32>) -> Option<&'a Node> {
    // PipeWire breaks ties by the order nodes came, which isn't visible here:
    // guess an output first, then by name, so the guess is at least stable
    nodes
        .iter()
        .filter_map(|i| g.nodes.get(i))
        .filter(|n| n.get("node.driver") == Some("true") && prio(n) > 0)
        .max_by_key(|n| (prio(n), n.is_sink(), std::cmp::Reverse(n.name().to_string())))
}

fn prio(n: &Node) -> i64 {
    n.get("priority.driver").and_then(|p| p.parse().ok()).unwrap_or(0)
}

/// The clock of Apricott's devices.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Clock {
    pub driver: Option<u32>,
    /// A card input drives, and a card output of another card follows it.
    pub cross_card: bool,
    /// Shown when that input is a webcam.
    pub notice: Option<String>,
}

/// The driver of Apricott Output's graph; `pin_set` leaves out the Settings hint.
pub fn check(g: &Graph, pin_set: bool) -> Clock {
    let Some(out) = g.nodes.values().find(|n| n.name() == VIRTUAL_OUTPUT) else { return Clock::default() };
    // PipeWire's node.driver-id isn't sent again when only the driver changes
    let nodes = component(g, out.id);
    let Some(d) = driver_in(g, &nodes) else { return Clock::default() };
    let card = d.get("device.id");
    let other = nodes.iter().filter_map(|i| g.nodes.get(i)).any(|n| n.is_sink() && is_alsa(n) && n.get("device.id") != card);
    let cross_card = d.is_source() && is_alsa(d) && other;
    let notice = (cross_card && is_webcam(d)).then(|| {
        let tip = if pin_set { "" } else { " Settings > Audio clock can fix this." };
        format!("Audio timing follows {} (a webcam): audio can sound robotic.{tip}", g.name_label(d.id))
    });
    Clock { driver: Some(d.id), cross_card, notice }
}

/// Why a chosen output can't be pinned, if it can't.
pub fn pin_problem(g: &Graph, name: &str) -> Option<&'static str> {
    if !safe_name(name) {
        return Some("not a device name");
    }
    match g.nodes.values().find(|n| n.name() == name) {
        Some(n) if can_drive(n) => None,
        Some(_) => Some("not a sound card output"),
        // unplugged: WirePlumber names card outputs alsa_output.*
        None if name.starts_with("alsa_output.") => None,
        None => Some("not a sound card output"),
    }
}

/// The output the clock should come from, by node.name.
pub fn wanted(g: &Graph, patch: &Patch, pin: &ClockPin) -> Option<String> {
    match pin {
        ClockPin::Off => None,
        ClockPin::Device(name) => pin_problem(g, name).is_none().then(|| name.clone()),
        ClockPin::Auto => main_output(g, patch),
    }
}

// card output the main output reaches through our devices; WirePlumber's top one if several
fn main_output(g: &Graph, patch: &Patch) -> Option<String> {
    // silenced paths count: they stay linked, so on the same clock
    let mut seen = BTreeSet::from([VIRTUAL_OUTPUT.to_string()]);
    let mut todo = VecDeque::from([VIRTUAL_OUTPUT.to_string()]);
    let mut found: Vec<&Node> = Vec::new();
    while let Some(from) = todo.pop_front() {
        let next = patch.wire.iter().filter(|w| w.from.kind == EndKind::Device && w.to.kind == EndKind::Device && w.from.name == from);
        for w in next {
            let to = &w.to.name;
            if !seen.insert(to.clone()) {
                continue;
            }
            if to.starts_with("apricott_") {
                todo.push_back(to.clone());
            } else if let Some(n) = g.nodes.values().find(|n| n.name() == to && can_drive(n)) {
                found.push(n);
            }
        }
    }
    found
        .into_iter()
        .max_by_key(|n| (prio(n), std::cmp::Reverse(n.name().to_string())))
        .map(|n| n.name().to_string())
        .filter(|n| safe_name(n))
}

/// Whether WirePlumber has read the pin (it reads the rules when it starts).
pub fn loaded(g: &Graph, pinned: &str) -> bool {
    g.nodes.values().any(|n| n.name() == pinned && n.get("priority.driver") == Some(&PIN.to_string()))
}

/// Some output still has a pin from rules WirePlumber read earlier.
pub fn any_pinned(g: &Graph) -> bool {
    g.nodes.values().any(|n| is_alsa(n) && n.get("priority.driver") == Some(&PIN.to_string()))
}

/// WirePlumber rules that keep webcams last and the pinned output first.
pub fn rules(pinned: &str) -> String {
    let mut s = String::from("# Written by Apricott: which device sets the audio clock. Read when WirePlumber starts. Delete this file to undo.\n");
    s.push_str("monitor.alsa.rules = [\n");
    s.push_str(&format!(
        "  {{ matches = [ {{ media.class = \"Audio/Source\", device.form-factor = \"webcam\" }} ] actions = {{ update-props = {{ priority.driver = {WEBCAM} }} }} }}\n"
    ));
    if safe_name(pinned) {
        s.push_str(&format!("  {{ matches = [ {{ node.name = \"{pinned}\" }} ] actions = {{ update-props = {{ priority.driver = {PIN} }} }} }}\n"));
    }
    s.push_str("]\n");
    s
}

/// Where WirePlumber looks for user drop-ins.
pub fn rules_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("wireplumber/wireplumber.conf.d").join(RULES_FILE))
}

/// Write `text` to `path` if it differs; true when the file changed.
pub fn write_rules(path: &Path, text: &str) -> std::io::Result<bool> {
    if std::fs::read_to_string(path).is_ok_and(|old| old == text) {
        return Ok(false);
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("conf.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)?;
    Ok(true)
}

/// Remove the rules file; true when there was one.
pub fn remove_rules(path: &Path) -> std::io::Result<bool> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

// node names go into the rules file quoted: keep to what WirePlumber makes
fn safe_name(n: &str) -> bool {
    !n.is_empty() && n.chars().all(|c| c.is_ascii_alphanumeric() || "_-.:".contains(c))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::patch::{VirtualDevice, Wire};
    use std::collections::BTreeMap;

    fn node(g: &mut Graph, id: u32, class: &str, name: &str, props: &[(&str, &str)]) {
        let mut p: BTreeMap<String, String> = props.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        p.insert("node.name".into(), name.into());
        g.nodes.insert(id, Node { id, class: class.into(), props: p });
    }

    fn card(g: &mut Graph, id: u32, class: &str, name: &str, card: &str, prio: &str) {
        node(g, id, class, name, &[("device.api", "alsa"), ("device.id", card), ("node.driver", "true"), ("priority.driver", prio)]);
    }

    fn link(g: &mut Graph, id: u32, from: u32, to: u32) {
        g.links.insert(id, crate::graph::Link { out_node: from, out_port: 0, in_node: to, in_port: 0 });
    }

    const OUT_A: &str = "alsa_output.usb-card_a";
    const OUT_B: &str = "alsa_output.pci-hdmi";

    // two USB cards with in+out, onboard in+out, an HDMI out, a USB mic, a webcam mic,
    // and Apricott's devices in their group
    fn desk() -> Graph {
        let mut g = Graph::default();
        card(&mut g, 148, "Audio/Sink", OUT_A, "145", "1109");
        card(&mut g, 46, "Audio/Source", "alsa_input.usb-card_a", "145", "2109");
        card(&mut g, 147, "Audio/Sink", "alsa_output.pci-onboard", "131", "1009");
        card(&mut g, 157, "Audio/Source", "alsa_input.pci-onboard", "131", "2009");
        card(&mut g, 160, "Audio/Sink", OUT_B, "132", "600");
        card(&mut g, 151, "Audio/Source", "alsa_input.usb-mic", "64", "2100");
        card(&mut g, 141, "Audio/Source", "alsa_input.usb-webcam", "48", "2109");
        g.nodes.get_mut(&141).unwrap().props.insert("device.form-factor".into(), "webcam".into());
        let ours = [("node.driver", "true"), ("node.group", "apricott")];
        node(&mut g, 49, "Audio/Sink", VIRTUAL_OUTPUT, &ours);
        node(&mut g, 50, "Audio/Sink", "apricott_amp_1_c0", &ours);
        node(&mut g, 51, "Audio/Sink", "apricott_amp_2_g0", &ours);
        node(&mut g, 52, "Audio/Sink", "apricott_amp_2_g1", &ours);
        g
    }

    // main output -> fader -> switch A -> card A, switch B -> HDMI
    fn rack(b_on: bool) -> Patch {
        let mut p = Patch::default();
        let w = |a: &str, b: &str| Wire::new((EndKind::Device, a, 0), (EndKind::Device, b, 0));
        p.wire = vec![
            w(VIRTUAL_OUTPUT, "apricott_amp_1_c0"),
            w("apricott_amp_1_c0", "apricott_amp_2_g0"),
            w("apricott_amp_1_c0", "apricott_amp_2_g1"),
            w("apricott_amp_2_g0", OUT_A),
            w("apricott_amp_2_g1", OUT_B),
        ];
        let vd = |name: &str, on: bool| VirtualDevice { name: name.into(), description: String::new(), sink: true, volume: Some(if on { 1.0 } else { 0.0 }) };
        p.virtual_devices = vec![vd("apricott_amp_2_g0", !b_on), vd("apricott_amp_2_g1", b_on)];
        p
    }

    #[test]
    fn only_card_outputs_drive() {
        let g = desk();
        let drives: Vec<u32> = g.nodes.values().filter(|n| can_drive(n)).map(|n| n.id).collect();
        assert_eq!(drives, vec![147, 148, 160]);
        assert_eq!(pin_problem(&g, OUT_A), None);
        assert_eq!(pin_problem(&g, "alsa_input.usb-webcam"), Some("not a sound card output"));
        assert_eq!(pin_problem(&g, "bluez_output.x"), Some("not a sound card output"));
        assert_eq!(pin_problem(&g, "alsa_output.unplugged"), None);
        assert_eq!(pin_problem(&g, "x\" } ]"), Some("not a device name"));
    }

    #[test]
    fn auto_follows_the_rack_to_the_card() {
        let g = desk();
        assert_eq!(wanted(&g, &rack(false), &ClockPin::Auto).as_deref(), Some(OUT_A));
        // the switch on B: A's path is silent but still linked, so the pin stays
        assert_eq!(wanted(&g, &rack(true), &ClockPin::Auto).as_deref(), Some(OUT_A));
        // a tie: the first name
        let mut g2 = desk();
        g2.nodes.get_mut(&160).unwrap().props.insert("priority.driver".into(), "1109".into());
        assert_eq!(wanted(&g2, &rack(false), &ClockPin::Auto).as_deref(), Some(OUT_B));
        assert_eq!(wanted(&g, &rack(false), &ClockPin::Off), None);
        assert_eq!(wanted(&g, &Patch::default(), &ClockPin::Auto), None);
        assert_eq!(wanted(&g, &rack(false), &ClockPin::Device("alsa_input.usb-webcam".into())), None);
        assert_eq!(wanted(&g, &rack(false), &ClockPin::Device(OUT_B.into())).as_deref(), Some(OUT_B));
    }

    #[test]
    fn notice_only_for_a_webcam_across_cards() {
        let mut g = desk();
        // webcam feeds a fader, the main output reaches card A
        link(&mut g, 1, 49, 50);
        link(&mut g, 2, 51, 148);
        link(&mut g, 3, 141, 50);
        let c = check(&g, false);
        assert_eq!((c.driver, c.cross_card), (Some(141), true));
        assert!(c.notice.as_deref().unwrap().ends_with("(a webcam): audio can sound robotic. Settings > Audio clock can fix this."), "{c:?}");
        // a setting is chosen: no Settings hint
        assert!(check(&g, true).notice.unwrap().ends_with("robotic."));
        // card A's own input driving card A's output: one clock
        g.links.remove(&3);
        link(&mut g, 4, 46, 50);
        assert_eq!(check(&g, false), Clock { driver: Some(46), cross_card: false, notice: None });
        // another card's input: logged, no notice
        g.links.remove(&4);
        link(&mut g, 5, 157, 50);
        assert_eq!(check(&g, false), Clock { driver: Some(157), cross_card: true, notice: None });
        // a webcam with no card output following: nothing to drift against
        g.links.remove(&5);
        g.links.remove(&2);
        link(&mut g, 3, 141, 50);
        assert_eq!(check(&g, false).notice, None);
        // after the pin: the output drives
        link(&mut g, 2, 51, 148);
        g.nodes.get_mut(&148).unwrap().props.insert("priority.driver".into(), "5000".into());
        assert_eq!(check(&g, false), Clock { driver: Some(148), cross_card: false, notice: None });
        assert!(loaded(&g, OUT_A) && !loaded(&g, OUT_B) && any_pinned(&g));
    }

    #[test]
    fn groups_and_link_groups_join() {
        let mut g = desk();
        // a loopback's two halves share a link-group; its capture half records the webcam
        node(&mut g, 70, "Stream/Input/Audio", "loop_in", &[("node.link-group", "loop-1")]);
        node(&mut g, 71, "Stream/Output/Audio", "loop_out", &[("node.link-group", "loop-1")]);
        link(&mut g, 6, 141, 70);
        link(&mut g, 7, 71, 50);
        assert_eq!(driver_in(&g, &component(&g, 49)).map(|n| n.id), Some(141));
        // a group list
        g.nodes.get_mut(&52).unwrap().props.insert("node.group".into(), "[ other apricott ]".into());
        assert!(component(&g, 49).contains(&52));
        // equal priorities: an output, then by name
        let set = BTreeSet::from([46, 141]);
        assert_eq!(driver_in(&g, &set).map(|n| n.id), Some(46));
        g.nodes.get_mut(&148).unwrap().props.insert("priority.driver".into(), "2109".into());
        let set = BTreeSet::from([46, 141, 148]);
        assert_eq!(driver_in(&g, &set).map(|n| n.id), Some(148));
    }

    #[test]
    fn rules_text() {
        let r = rules(OUT_A);
        assert!(r.contains(&format!(r#"{{ matches = [ {{ node.name = "{OUT_A}" }} ] actions = {{ update-props = {{ priority.driver = 5000 }} }} }}"#)), "{r}");
        assert!(r.contains(r#"{ media.class = "Audio/Source", device.form-factor = "webcam" }"#) && r.contains("priority.driver = 1 "));
        // no blanket rule over inputs
        assert_eq!(r.matches("matches").count(), 2);
        assert!(!rules("x\" } ] evil").contains("evil"));
    }

    #[test]
    fn setting_round_trip() {
        for s in ["off", "auto", OUT_A] {
            assert_eq!(ClockPin::parse(s).as_str(), s);
        }
        assert_eq!(ClockPin::parse(""), ClockPin::Off);
    }

    #[test]
    fn writes_and_removes() {
        let dir = std::env::temp_dir().join(format!("apricott-clock-test-{}", std::process::id()));
        let path = dir.join("wireplumber.conf.d").join(RULES_FILE);
        assert!(write_rules(&path, "a").unwrap());
        assert!(!write_rules(&path, "a").unwrap());
        assert!(write_rules(&path, "b").unwrap());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "b");
        assert!(remove_rules(&path).unwrap());
        assert!(!remove_rules(&path).unwrap());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
