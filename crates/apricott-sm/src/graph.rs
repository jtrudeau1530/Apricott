//! Mirror of the live PipeWire audio graph, built from registry events.

use std::collections::BTreeMap;

pub type Props = BTreeMap<String, String>;

/// node.name of Apricott's virtual output ("Apricott Output" in every app's list):
/// the system default output; carries every app without its own App Source.
pub const VIRTUAL_OUTPUT: &str = "apricott_output";
/// node.name of Apricott's virtual input ("Apricott Input"): the system
/// default input; what every app without its own App Sink hears.
pub const VIRTUAL_INPUT: &str = "apricott_input";
/// What volume mixers and apps show for the virtual output.
pub const VIRTUAL_OUTPUT_DESC: &str = "Apricott Output";
/// What volume mixers and apps show for the virtual input.
pub const VIRTUAL_INPUT_DESC: &str = "Apricott Input";

/// media.class of mod nodes: not Audio/*, so desktop mixers and pulse leave them alone.
pub const DSP_CLASS: &str = "Apricott/Module";

#[derive(Debug, Clone)]
pub struct Node {
    pub id: u32,
    pub class: String,
    /// Full properties (registry summary first, replaced by bound node info).
    pub props: Props,
}

impl Node {
    pub fn get(&self, k: &str) -> Option<&str> {
        self.props.get(k).map(String::as_str)
    }
    pub fn name(&self) -> &str {
        self.get("node.name").unwrap_or("")
    }
    pub fn is_app_playback(&self) -> bool {
        self.class == "Stream/Output/Audio"
    }
    pub fn is_app_capture(&self) -> bool {
        self.class == "Stream/Input/Audio"
    }
    pub fn is_sink(&self) -> bool {
        self.class.starts_with("Audio/Sink")
    }
    pub fn is_source(&self) -> bool {
        self.class.starts_with("Audio/Source")
    }
    /// A mod module's DSP node, run by the mod host.
    pub fn is_apricott_dsp(&self) -> bool {
        self.class == DSP_CLASS || self.get("apricott.dsp") == Some("true")
    }
    /// One of Apricott's own virtual devices.
    pub fn is_apricott_virtual(&self) -> bool {
        self.get("apricott.virtual") == Some("true") || self.name().starts_with("apricott_")
    }
    /// Human label: app name for streams, description for devices.
    pub fn label(&self) -> String {
        let s = self
            .get("application.name")
            .or_else(|| self.get("node.description"))
            .or_else(|| self.get("node.nick"))
            .unwrap_or_else(|| self.name());
        format!("[{}] {}", self.id, s)
    }
}

#[derive(Debug, Clone)]
pub struct Port {
    pub id: u32,
    pub node: u32,
    pub name: String,
    pub direction: String,
    pub channel: Option<String>,
    pub monitor: bool,
}

#[derive(Debug, Clone)]
pub struct Link {
    pub out_node: u32,
    pub out_port: u32,
    pub in_node: u32,
    pub in_port: u32,
}

#[derive(Default)]
pub struct Graph {
    pub nodes: BTreeMap<u32, Node>,
    pub ports: BTreeMap<u32, Port>,
    pub links: BTreeMap<u32, Link>,
    /// node.name of the system default output / input (metadata
    /// "default.audio.sink" / "default.audio.source").
    pub default_sink: Option<String>,
    pub default_source: Option<String>,
    /// Device each app stream asked for itself (target.object or a move), by node id.
    pub requested: BTreeMap<u32, String>,
}

impl Graph {
    pub fn label(&self, id: u32) -> String {
        self.nodes.get(&id).map(Node::label).unwrap_or_else(|| format!("[{id}] (non-audio)"))
    }

    /// Human label without the id, for messages shown to the user.
    pub fn name_label(&self, id: u32) -> String {
        self.nodes
            .get(&id)
            .map(|n| {
                n.get("application.name")
                    .or_else(|| n.get("node.description"))
                    .or_else(|| n.get("node.nick"))
                    .unwrap_or_else(|| n.name())
                    .to_string()
            })
            .unwrap_or_else(|| format!("node {id}"))
    }

    pub fn port_name(&self, id: u32) -> String {
        self.ports.get(&id).map(|p| p.name.clone()).unwrap_or_else(|| id.to_string())
    }

    /// Find a device by node.name: exact match first, else WirePlumber's de-duplicated
    /// `name.N` (a bouncing USB device can come back as `...analog-stereo.4`).
    pub fn node_by_name(&self, name: &str) -> Option<&Node> {
        if let Some(n) = self.nodes.values().find(|n| n.name() == name) {
            return Some(n);
        }
        self.nodes
            .values()
            .filter(|n| !n.class.starts_with("Stream/"))
            .filter(|n| {
                n.name()
                    .strip_prefix(name)
                    .and_then(|rest| rest.strip_prefix('.'))
                    .is_some_and(|suffix| !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit()))
            })
            // newest node wins if several exist
            .max_by_key(|n| n.id)
    }

    /// The node an app's own device request refers to (name, serial or id).
    pub fn resolve_request(&self, v: &str) -> Option<&Node> {
        self.nodes
            .values()
            .find(|n| !n.class.starts_with("Stream/") && (n.name() == v || n.get("object.serial") == Some(v) || n.id.to_string() == v))
    }

    /// Resolve a patch device name: a node.name, or "default" for the system default
    /// output/input, falling back to the best device present.
    pub fn resolve_device(&self, name: &str, sink: bool) -> Option<&Node> {
        if name == "default" {
            // "default" means a real device: if our own virtual device is the default, use the best real one
            let d = if sink { &self.default_sink } else { &self.default_source };
            return d
                .as_deref()
                .and_then(|n| self.node_by_name(n))
                .filter(|n| (if sink { n.is_sink() } else { n.is_source() }) && !n.is_apricott_virtual())
                .or_else(|| self.fallback_device(sink));
        }
        self.node_by_name(name)
    }

    /// Best device when none of a stream's patched devices exist (an unrouted stream can
    /// hang its app). Highest `priority.session` wins, then lowest id.
    pub fn fallback_device(&self, for_playback: bool) -> Option<&Node> {
        let dir = if for_playback { "in" } else { "out" };
        self.nodes
            .values()
            .filter(|n| if for_playback { n.is_sink() } else { n.is_source() })
            .filter(|n| !n.is_apricott_virtual())
            .filter(|n| !self.ports_of(n.id, dir).is_empty())
            .max_by_key(|n| {
                let prio: i64 = n.get("priority.session").and_then(|p| p.parse().ok()).unwrap_or(0);
                (prio, std::cmp::Reverse(n.id))
            })
    }

    /// Ports audio comes out of when a device is a cable's source: a sink's monitor,
    /// else its normal output ports.
    pub fn out_ports(&self, node: u32) -> Vec<&Port> {
        if self.nodes.get(&node).is_some_and(Node::is_sink) {
            return self.ports.values().filter(|p| p.node == node && p.direction == "out" && p.monitor).collect();
        }
        self.ports_of(node, "out")
    }

    pub fn ports_of(&self, node: u32, direction: &str) -> Vec<&Port> {
        let is_sink = self.nodes.get(&node).map(Node::is_sink).unwrap_or(false);
        self.ports
            .values()
            .filter(|p| p.node == node && p.direction == direction && !(p.monitor && is_sink))
            .collect()
    }

    pub fn print(&self) {
        type Pred = fn(&Node) -> bool;
        let groups: [(&str, Pred); 4] = [
            ("Applications (playback)", Node::is_app_playback),
            ("Applications (recording)", Node::is_app_capture),
            ("Outputs (sinks)", Node::is_sink),
            ("Inputs (sources)", Node::is_source),
        ];
        for (title, pred) in groups {
            println!("\n== {title}");
            for n in self.nodes.values().filter(|n| pred(n)) {
                let mut extra = String::new();
                if let Some(b) = n.get("application.process.binary") {
                    extra.push_str(&format!(" binary={b}"));
                }
                if let Some(p) = n.get("application.process.id") {
                    extra.push_str(&format!(" pid={p}"));
                }
                if let Some(a) = n.get("pipewire.access.portal.app_id") {
                    extra.push_str(&format!(" app_id={a}"));
                }
                println!("  {}  <{}>{}", n.label(), n.name(), extra);
            }
        }
        println!("\n== Audio links (output -> input)");
        let mut pairs: BTreeMap<(u32, u32), Vec<String>> = BTreeMap::new();
        for l in self.links.values() {
            if !self.nodes.contains_key(&l.out_node) && !self.nodes.contains_key(&l.in_node) {
                continue;
            }
            pairs
                .entry((l.out_node, l.in_node))
                .or_default()
                .push(format!("{}->{}", self.port_name(l.out_port), self.port_name(l.in_port)));
        }
        for ((o, i), ports) in pairs {
            println!("  {}  ->  {}   {}", self.label(o), self.label(i), ports.join(", "));
        }
        println!();
    }
}
