//! The `[dsp]` block graph: block catalog and structural checks.

pub mod blocks;
pub mod catalog;
pub mod engine;

use std::collections::{BTreeMap, BTreeSet};

use crate::manifest::{Block, Dir, Manifest, ParamKind, Signal};
use crate::validate::Problem;
use catalog::{BlockParam, BlockSpec, SetKind};

pub const MAX_BLOCKS: usize = 64;
/// DSP ports per direction on one mod node.
pub const MAX_PORTS: usize = 32;

/// One end of a wire.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Endpoint<'a> {
    /// `jack.N`
    Jack(u32),
    /// `<block>.<port>`
    Port { block: &'a str, port: &'a str },
}

/// Parse `jack.N` or `<block>.<port>`.
pub fn endpoint(s: &str) -> Result<Endpoint<'_>, String> {
    let (a, b) = s.split_once('.').ok_or_else(|| format!("\"{s}\" isn't jack.N or block.port"))?;
    if a == "jack" {
        return b.parse().map(Endpoint::Jack).map_err(|_| format!("\"{s}\": jack id must be a number"));
    }
    if a.is_empty() || b.is_empty() {
        return Err(format!("\"{s}\" isn't jack.N or block.port"));
    }
    Ok(Endpoint::Port { block: a, port: b })
}

/// Is `id` a valid block id?
pub fn valid_block_id(id: &str) -> bool {
    let b = id.as_bytes();
    !b.is_empty() && b.len() <= 16 && b[0].is_ascii_lowercase() && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_')
}

/// A block of the manifest with its spec and count.
pub struct Resolved<'a> {
    pub block: &'a Block,
    pub spec: &'static BlockSpec,
    pub count: i64,
}

/// Blocks with a known type, by id.
pub fn resolve(m: &Manifest) -> BTreeMap<&str, Resolved<'_>> {
    let mut out = BTreeMap::new();
    for b in m.dsp.iter().flat_map(|d| &d.blocks) {
        if let Some(spec) = catalog::block(&b.kind) {
            let count = spec.count_of(&b.set);
            out.entry(b.id.as_str()).or_insert(Resolved { block: b, spec, count });
        }
    }
    out
}

/// Split `<block>.<name>` and find the block.
pub fn block_ref<'a, 'm>(blocks: &'a BTreeMap<&str, Resolved<'m>>, s: &'a str) -> Result<(&'a Resolved<'m>, &'a str), String> {
    let (b, name) = s.split_once('.').ok_or_else(|| format!("\"{s}\" isn't block.name"))?;
    let r = blocks.get(b).ok_or_else(|| format!("there's no DSP block \"{b}\""))?;
    Ok((r, name))
}

// `<block>.<name>` of a manifest: block id, its spec and the name
fn spec_ref<'s>(m: &Manifest, s: &'s str) -> Option<(&'s str, &'static BlockSpec, &'s str)> {
    let (block, name) = s.split_once('.')?;
    Some((block, catalog::block(&m.block(block)?.kind)?, name))
}

/// The verb that ends a hold on `<block>.<verb>` (player.play -> player.stop).
pub fn hold_end(m: &Manifest, hold: &str) -> Option<String> {
    let (block, spec, verb) = spec_ref(m, hold)?;
    spec.holds.iter().find(|(start, _)| *start == verb).map(|(_, end)| format!("{block}.{end}"))
}

/// Is `<block>.<key>` a 0..1 value of its block?
pub fn is_value(m: &Manifest, key: &str) -> bool {
    spec_ref(m, key).is_some_and(|(_, spec, k)| spec.values.contains(&k))
}

/// Is `<block>.<verb>` an action of its block?
pub fn is_action(m: &Manifest, name: &str) -> bool {
    spec_ref(m, name).is_some_and(|(_, spec, verb)| spec.actions.contains(&verb))
}

/// Audio jacks used as DSP ports: (inputs, outputs).
pub fn dsp_jacks(m: &Manifest) -> (BTreeSet<u32>, BTreeSet<u32>) {
    let (mut ins, mut outs) = (BTreeSet::new(), BTreeSet::new());
    for w in m.dsp.iter().flat_map(|d| &d.wires) {
        if let Ok(Endpoint::Jack(n)) = endpoint(&w.from) {
            ins.insert(n);
        }
        for t in w.to.list() {
            if let Ok(Endpoint::Jack(n)) = endpoint(t) {
                outs.insert(n);
            }
        }
    }
    (ins, outs)
}

/// Problems with blocks, their settings and bindings, wires and loops.
pub fn check(m: &Manifest) -> Vec<Problem> {
    let mut p = Vec::new();
    let Some(dsp) = &m.dsp else { return p };
    if dsp.blocks.len() > MAX_BLOCKS {
        p.push(Problem::error("dsp.blocks", format!("{} blocks, at most {MAX_BLOCKS}", dsp.blocks.len())));
    }
    let mut seen = BTreeSet::new();
    for (i, b) in dsp.blocks.iter().enumerate() {
        let at = format!("dsp.blocks[{i}]");
        if !valid_block_id(&b.id) {
            p.push(Problem::error(format!("{at}.id"), format!("\"{}\": block ids are a-z, 0-9 and _, starting with a letter, up to 16", b.id)));
        }
        if !seen.insert(b.id.as_str()) {
            p.push(Problem::error(format!("{at}.id"), format!("block \"{}\" is declared twice", b.id)));
        }
        let Some(spec) = catalog::block(&b.kind) else {
            let names: Vec<&str> = catalog::BLOCKS.iter().map(|b| b.name).collect();
            p.push(Problem::error(format!("{at}.type"), format!("unknown block type \"{}\" (one of: {})", b.kind, names.join(", "))));
            continue;
        };
        check_block(m, b, spec, &at, &mut p);
    }

    let blocks = resolve(m);
    let (mut dsp_in, mut dsp_out) = (BTreeSet::new(), BTreeSet::new());
    // block -> blocks it feeds
    let mut edges: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for (i, w) in dsp.wires.iter().enumerate() {
        let at = format!("dsp.wires[{i}]");
        let from = match endpoint(&w.from) {
            Ok(e) => e,
            Err(e) => {
                p.push(Problem::error(format!("{at}.from"), e));
                continue;
            }
        };
        let from_ok = match from {
            Endpoint::Jack(n) => match m.jack(n) {
                Some(j) if j.dir == Dir::In && j.signal == Signal::Audio => {
                    dsp_in.insert(n);
                    true
                }
                Some(_) => {
                    p.push(Problem::error(format!("{at}.from"), format!("jack {n} isn't an audio input")));
                    false
                }
                None => {
                    p.push(Problem::error(format!("{at}.from"), format!("there's no jack {n}")));
                    false
                }
            },
            Endpoint::Port { block, port } => match blocks.get(block) {
                Some(r) if r.spec.output_names(r.count).iter().any(|o| o == port) => true,
                Some(r) => {
                    p.push(Problem::error(format!("{at}.from"), format!("{} block \"{block}\" has no output \"{port}\"", r.spec.name)));
                    false
                }
                None => {
                    if seen.contains(block) {
                        // unknown type, already reported
                    } else {
                        p.push(Problem::error(format!("{at}.from"), format!("there's no DSP block \"{block}\"")));
                    }
                    false
                }
            },
        };
        let targets = w.to.list();
        if targets.is_empty() {
            p.push(Problem::error(format!("{at}.to"), "wire goes nowhere"));
        }
        for (k, t) in targets.into_iter().enumerate() {
            let tat = if matches!(w.to, crate::manifest::Targets::Many(_)) { format!("{at}.to[{k}]") } else { format!("{at}.to") };
            match endpoint(t) {
                Err(e) => p.push(Problem::error(tat, e)),
                Ok(Endpoint::Jack(n)) => match m.jack(n) {
                    Some(j) if j.dir == Dir::Out && j.signal == Signal::Audio => {
                        dsp_out.insert(n);
                    }
                    Some(_) => p.push(Problem::error(tat, format!("jack {n} isn't an audio output"))),
                    None => p.push(Problem::error(tat, format!("there's no jack {n}"))),
                },
                Ok(Endpoint::Port { block, port }) => match blocks.get(block) {
                    Some(r) if r.spec.input_names(r.count).iter().any(|i| i == port) => {
                        if let (true, Endpoint::Port { block: fb, .. }) = (from_ok, from) {
                            edges.entry(fb).or_default().insert(block);
                        }
                    }
                    Some(r) => p.push(Problem::error(tat, format!("{} block \"{block}\" has no input \"{port}\"", r.spec.name))),
                    None if seen.contains(block) => {}
                    None => p.push(Problem::error(tat, format!("there's no DSP block \"{block}\""))),
                },
            }
        }
    }
    if dsp_in.len() > MAX_PORTS || dsp_out.len() > MAX_PORTS {
        p.push(Problem::error("dsp.wires", format!("at most {MAX_PORTS} DSP jacks each way")));
    }
    if let Some(cycle) = find_cycle(&edges) {
        p.push(Problem::error("dsp.wires", format!("routing loop: {}", cycle.join(" -> "))));
    }
    p
}

fn check_block(m: &Manifest, b: &Block, spec: &BlockSpec, at: &str, p: &mut Vec<Problem>) {
    for (k, v) in &b.set {
        let Some((_, kind)) = spec.sets.iter().find(|(name, _)| name == k) else {
            p.push(Problem::error(format!("{at}.set.{k}"), format!("{} blocks have no setting \"{k}\"", spec.name)));
            continue;
        };
        match kind {
            SetKind::Count { min, max, .. } => match v.as_integer() {
                Some(n) if (*min..=*max).contains(&n) => {}
                _ => p.push(Problem::error(format!("{at}.set.{k}"), format!("must be a whole number {min}..{max}"))),
            },
            SetKind::Setting(want) => match v.as_str().and_then(|id| m.param(id)) {
                Some(par) if par.kind() == ParamKind::Setting(*want) => {}
                _ => p.push(Problem::error(
                    format!("{at}.set.{k}"),
                    format!("must name a {} setting param", format!("{want:?}").to_lowercase()),
                )),
            },
        }
    }
    let count = spec.count_of(&b.set);
    let params = spec.param_names(count);
    let find = |k: &str| params.iter().find(|(n, ..)| n == k).map(|(_, kind, _)| *kind);
    for (k, target) in &b.bind {
        let path = format!("{at}.bind.{k}");
        let Some(kind) = find(k) else {
            p.push(Problem::error(path, format!("{} blocks have no param \"{k}\"", spec.name)));
            continue;
        };
        let Some(par) = m.param(target) else {
            p.push(Problem::error(path, format!("there's no param \"{target}\"")));
            continue;
        };
        let ok = match (kind, par.kind()) {
            (BlockParam::Number { .. }, ParamKind::Number) | (BlockParam::Toggle, ParamKind::Toggle) => true,
            (BlockParam::Enum(choices), ParamKind::Enum) => {
                let n = par.choices.as_ref().map_or(0, Vec::len);
                if n != choices.len() {
                    p.push(Problem::error(path.clone(), format!("param \"{target}\" needs {} choices ({})", choices.len(), choices.join(", "))));
                }
                true
            }
            _ => false,
        };
        if !ok {
            let want = match kind {
                BlockParam::Number { .. } => "a number",
                BlockParam::Enum(_) => "a choice",
                BlockParam::Toggle => "a toggle",
            };
            p.push(Problem::error(path, format!("{}.{k} needs {want} param, \"{target}\" isn't one", spec.name)));
        }
    }
    for (k, v) in &b.value {
        let path = format!("{at}.value.{k}");
        if b.bind.contains_key(k) {
            p.push(Problem::error(path, format!("\"{k}\" is both bound and fixed")));
            continue;
        }
        match find(k) {
            None => p.push(Problem::error(path, format!("{} blocks have no param \"{k}\"", spec.name))),
            Some(BlockParam::Number { min, max }) if !(min..=max).contains(v) => {
                p.push(Problem::error(path, format!("{v} is outside {}..{}", fmt_lim(min), fmt_lim(max))));
            }
            Some(BlockParam::Enum(c)) if !(v.fract() == 0.0 && *v >= 0.0 && (*v as usize) < c.len()) => {
                p.push(Problem::error(path, format!("must be a choice index 0..{}", c.len() - 1)));
            }
            Some(BlockParam::Toggle) if *v != 0.0 && *v != 1.0 => p.push(Problem::error(path, "must be 0 or 1")),
            Some(_) => {}
        }
    }
}

fn fmt_lim(v: f64) -> String {
    if v == f64::NEG_INFINITY { "-inf".into() } else { format!("{v}") }
}

// A loop in the block graph as block ids, first repeated at the end.
fn find_cycle<'a>(edges: &BTreeMap<&'a str, BTreeSet<&'a str>>) -> Option<Vec<&'a str>> {
    // 0 unvisited, 1 on the stack, 2 done
    let mut state: BTreeMap<&str, u8> = BTreeMap::new();
    fn visit<'a>(n: &'a str, edges: &BTreeMap<&'a str, BTreeSet<&'a str>>, state: &mut BTreeMap<&'a str, u8>, path: &mut Vec<&'a str>) -> Option<Vec<&'a str>> {
        state.insert(n, 1);
        path.push(n);
        for &next in edges.get(n).into_iter().flatten() {
            match state.get(next).copied().unwrap_or(0) {
                1 => {
                    let start = path.iter().position(|x| *x == next).unwrap_or(0);
                    let mut cycle = path[start..].to_vec();
                    cycle.push(next);
                    return Some(cycle);
                }
                0 => {
                    if let Some(c) = visit(next, edges, state, path) {
                        return Some(c);
                    }
                }
                _ => {}
            }
        }
        path.pop();
        state.insert(n, 2);
        None
    }
    for &n in edges.keys() {
        if state.get(n).copied().unwrap_or(0) == 0 {
            if let Some(c) = visit(n, edges, &mut state, &mut Vec::new()) {
                return Some(c);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoints() {
        assert_eq!(endpoint("jack.3"), Ok(Endpoint::Jack(3)));
        assert_eq!(endpoint("osc.out"), Ok(Endpoint::Port { block: "osc", port: "out" }));
        assert!(endpoint("jack.x").is_err());
        assert!(endpoint("osc").is_err());
    }

    #[test]
    fn numbered_ports() {
        let mix = catalog::block("mix").unwrap();
        assert_eq!(mix.input_names(3), ["in1", "in2", "in3"]);
        assert_eq!(mix.param_names(2).iter().map(|(n, ..)| n.as_str()).collect::<Vec<_>>(), ["g1", "g2", "master"]);
    }
}
