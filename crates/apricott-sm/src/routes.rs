//! Card ports (PipeWire Routes): what a device node offers and which one is active.

use pipewire as pw;
use pw::spa::pod::{deserialize::PodDeserializer, serialize::PodSerializer, Object, Property, Value, ValueArray};
use pw::spa::sys;
use std::collections::BTreeMap;

/// One port on a card, e.g. Microphone or Line In.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Route {
    pub index: i32,
    pub input: bool,
    /// Route name, e.g. "analog-input-linein".
    pub name: String,
    pub description: String,
    /// Plugged in, when the card can tell.
    pub available: Option<bool>,
    /// card.profile.device numbers it can be set on (EnumRoute).
    pub devices: Vec<i32>,
    /// Profiles it exists in (EnumRoute).
    pub profiles: Vec<i32>,
    /// The device it's active on (Route).
    pub device: Option<i32>,
}

/// A device node's ports and the active one, as the GUI shows them.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NodePorts {
    pub ports: Vec<PortChoice>,
    /// Name of the active port.
    pub active: Option<String>,
}

/// One port as the GUI shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortChoice {
    pub name: String,
    pub description: String,
    pub available: Option<bool>,
}

/// What a card device object reports (by its global id).
#[derive(Debug, Clone, Default)]
pub struct CardRoutes {
    /// All routes, by index (EnumRoute).
    pub all: BTreeMap<i32, Route>,
    /// Active route per card.profile.device (Route).
    pub active: BTreeMap<i32, Route>,
    /// Active profile index.
    pub profile: Option<i32>,
}

/// Read an EnumRoute or Route param.
pub fn parse_route(pod: &[u8]) -> Option<Route> {
    let Ok((_, Value::Object(obj))) = PodDeserializer::deserialize_any_from(pod) else { return None };
    let mut r = Route::default();
    let (mut index, mut direction) = (None, None);
    for p in obj.properties {
        match (p.key, p.value) {
            (k, Value::Int(i)) if k == sys::SPA_PARAM_ROUTE_index => index = Some(i),
            (k, Value::Id(d)) if k == sys::SPA_PARAM_ROUTE_direction => direction = Some(d.0),
            (k, Value::String(s)) if k == sys::SPA_PARAM_ROUTE_name => r.name = s,
            (k, Value::String(s)) if k == sys::SPA_PARAM_ROUTE_description => r.description = s,
            (k, Value::Id(a)) if k == sys::SPA_PARAM_ROUTE_available => {
                r.available = match a.0 {
                    sys::SPA_PARAM_AVAILABILITY_yes => Some(true),
                    sys::SPA_PARAM_AVAILABILITY_no => Some(false),
                    _ => None,
                }
            }
            (k, Value::ValueArray(ValueArray::Int(v))) if k == sys::SPA_PARAM_ROUTE_devices => r.devices = v,
            (k, Value::ValueArray(ValueArray::Int(v))) if k == sys::SPA_PARAM_ROUTE_profiles => r.profiles = v,
            (k, Value::Int(d)) if k == sys::SPA_PARAM_ROUTE_device => r.device = Some(d),
            _ => {}
        }
    }
    let (Some(index), Some(direction)) = (index, direction) else { return None };
    r.index = index;
    if r.name.is_empty() {
        return None;
    }
    r.input = direction == sys::SPA_DIRECTION_INPUT;
    Some(r)
}

/// Read the index out of a Profile param.
pub fn parse_profile_index(pod: &[u8]) -> Option<i32> {
    let Ok((_, Value::Object(obj))) = PodDeserializer::deserialize_any_from(pod) else { return None };
    obj.properties.into_iter().find_map(|p| match (p.key, p.value) {
        (k, Value::Int(i)) if k == sys::SPA_PARAM_PROFILE_index => Some(i),
        _ => None,
    })
}

impl CardRoutes {
    /// Ports a node on this card can use (active profile only).
    pub fn for_node(&self, dev: i32, input: bool) -> NodePorts {
        let ports = self
            .all
            .values()
            .filter(|r| r.input == input && r.devices.contains(&dev) && self.in_profile(r))
            .map(|r| PortChoice { name: r.name.clone(), description: r.description.clone(), available: r.available })
            .collect();
        let active = self.active.get(&dev).filter(|r| r.input == input).map(|r| r.name.clone());
        NodePorts { ports, active }
    }

    /// The route to set for `name` on `dev`, if this card has it in the active profile.
    pub fn find(&self, dev: i32, input: bool, name: &str) -> Option<&Route> {
        self.all.values().find(|r| r.input == input && r.name == name && r.devices.contains(&dev) && self.in_profile(r))
    }

    fn in_profile(&self, r: &Route) -> bool {
        match self.profile {
            Some(p) => r.profiles.is_empty() || r.profiles.contains(&p),
            None => true,
        }
    }
}

/// A Route param that makes `index` active on `dev`, saved like a desktop mixer would.
pub fn route_pod(index: i32, dev: i32) -> Option<Vec<u8>> {
    let obj = Object {
        type_: sys::SPA_TYPE_OBJECT_ParamRoute,
        id: sys::SPA_PARAM_Route,
        properties: vec![
            Property::new(sys::SPA_PARAM_ROUTE_index, Value::Int(index)),
            Property::new(sys::SPA_PARAM_ROUTE_device, Value::Int(dev)),
            Property::new(sys::SPA_PARAM_ROUTE_save, Value::Bool(true)),
        ],
    };
    let (cursor, _) = PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &Value::Object(obj)).ok()?;
    Some(cursor.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use pw::spa::utils::Id;

    fn enum_route(index: i32, name: &str, input: bool, avail: u32, devices: Vec<i32>, profiles: Vec<i32>) -> Vec<u8> {
        let dir = if input { sys::SPA_DIRECTION_INPUT } else { sys::SPA_DIRECTION_OUTPUT };
        let obj = Object {
            type_: sys::SPA_TYPE_OBJECT_ParamRoute,
            id: sys::SPA_PARAM_EnumRoute,
            properties: vec![
                Property::new(sys::SPA_PARAM_ROUTE_index, Value::Int(index)),
                Property::new(sys::SPA_PARAM_ROUTE_direction, Value::Id(Id(dir))),
                Property::new(sys::SPA_PARAM_ROUTE_name, Value::String(name.into())),
                Property::new(sys::SPA_PARAM_ROUTE_description, Value::String(format!("{name} desc"))),
                Property::new(sys::SPA_PARAM_ROUTE_priority, Value::Int(100)),
                Property::new(sys::SPA_PARAM_ROUTE_available, Value::Id(Id(avail))),
                Property::new(sys::SPA_PARAM_ROUTE_info, Value::Struct(vec![Value::Int(0)])),
                Property::new(sys::SPA_PARAM_ROUTE_profiles, Value::ValueArray(ValueArray::Int(profiles))),
                Property::new(sys::SPA_PARAM_ROUTE_devices, Value::ValueArray(ValueArray::Int(devices))),
            ],
        };
        PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &Value::Object(obj)).unwrap().0.into_inner()
    }

    #[test]
    fn parses_enum_route() {
        let r = parse_route(&enum_route(3, "analog-input-linein", true, sys::SPA_PARAM_AVAILABILITY_yes, vec![0], vec![1, 2])).unwrap();
        assert_eq!(r.index, 3);
        assert!(r.input);
        assert_eq!(r.name, "analog-input-linein");
        assert_eq!(r.available, Some(true));
        assert_eq!(r.devices, vec![0]);
        assert_eq!(r.profiles, vec![1, 2]);
        assert_eq!(r.device, None);
        let out = parse_route(&enum_route(0, "analog-output", false, sys::SPA_PARAM_AVAILABILITY_unknown, vec![1], vec![])).unwrap();
        assert!(!out.input);
        assert_eq!(out.available, None);
    }

    #[test]
    fn rejects_other_objects() {
        let obj = Object { type_: sys::SPA_TYPE_OBJECT_ParamProfile, id: sys::SPA_PARAM_Profile, properties: vec![Property::new(sys::SPA_PARAM_PROFILE_index, Value::Int(2))] };
        let pod = PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &Value::Object(obj)).unwrap().0.into_inner();
        assert_eq!(parse_route(&pod), None);
        assert_eq!(parse_profile_index(&pod), Some(2));
        assert_eq!(parse_route(&[]), None);
    }

    #[test]
    fn ports_for_a_node() {
        let mut c = CardRoutes::default();
        for (i, name, input, devs, profs) in [
            (0, "analog-input-front-mic", true, vec![1], vec![1]),
            (1, "analog-input-linein", true, vec![1], vec![1]),
            (2, "analog-output-lineout", false, vec![0], vec![1]),
            (3, "analog-input-other-profile", true, vec![1], vec![2]),
        ] {
            let r = parse_route(&enum_route(i, name, input, sys::SPA_PARAM_AVAILABILITY_no, devs, profs)).unwrap();
            c.all.insert(r.index, r);
        }
        c.profile = Some(1);
        let mut active = c.all[&1].clone();
        active.device = Some(1);
        c.active.insert(1, active);

        let p = c.for_node(1, true);
        let names: Vec<&str> = p.ports.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["analog-input-front-mic", "analog-input-linein"]);
        assert_eq!(p.active.as_deref(), Some("analog-input-linein"));
        assert_eq!(c.for_node(0, false).ports.len(), 1);
        assert_eq!(c.for_node(0, false).active, None);
        assert_eq!(c.find(1, true, "analog-input-front-mic").map(|r| r.index), Some(0));
        assert!(c.find(1, false, "analog-input-front-mic").is_none());
        assert!(c.find(0, true, "analog-input-front-mic").is_none());
        // only in another profile: never offered or set
        assert!(c.find(1, true, "analog-input-other-profile").is_none());
    }

    #[test]
    fn route_pod_round_trips() {
        let pod = route_pod(4, 1).unwrap();
        let Ok((_, Value::Object(obj))) = PodDeserializer::deserialize_any_from(&pod) else { panic!() };
        assert_eq!(obj.id, sys::SPA_PARAM_Route);
        assert!(obj.properties.iter().any(|p| p.key == sys::SPA_PARAM_ROUTE_index && p.value == Value::Int(4)));
        assert!(obj.properties.iter().any(|p| p.key == sys::SPA_PARAM_ROUTE_device && p.value == Value::Int(1)));
        assert!(obj.properties.iter().any(|p| p.key == sys::SPA_PARAM_ROUTE_save && p.value == Value::Bool(true)));
    }
}
