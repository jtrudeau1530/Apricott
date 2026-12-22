//! Compiled block graphs: the compiler, the runtime graph and the block interface.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use crate::manifest::{Manifest, ParamKind};
use crate::validate::{Problem, Severity};

use super::catalog::{BlockParam, BlockSpec};
use super::{endpoint, resolve, Endpoint};

/// Largest cycle a graph processes in one go; longer cycles run in chunks.
pub const MAX_QUANTUM: usize = 8192;

/// One processing cycle.
#[derive(Clone, Copy, Debug)]
pub struct Ctx {
    pub rate: f32,
    pub frames: usize,
}

// ---- shared values ----

/// Live values shared between the main thread and the audio thread, as f32 bits.
pub struct Cells(Box<[AtomicU32]>);

impl Cells {
    pub fn new(values: impl IntoIterator<Item = f32>) -> Arc<Self> {
        Arc::new(Self(values.into_iter().map(|v| AtomicU32::new(v.to_bits())).collect()))
    }

    pub fn get(&self, i: usize) -> f32 {
        self.0.get(i).map_or(0.0, |c| f32::from_bits(c.load(Ordering::Relaxed)))
    }

    pub fn set(&self, i: usize, v: f32) {
        if let Some(c) = self.0.get(i) {
            c.store(v.to_bits(), Ordering::Relaxed);
        }
    }

    /// Raise a cell to `v` if higher (non-negative values only).
    pub fn raise(&self, i: usize, v: f32) {
        if let Some(c) = self.0.get(i) {
            // non-negative f32 bits sort like the numbers
            c.fetch_max(v.max(0.0).to_bits(), Ordering::Relaxed);
        }
    }

    /// Read a cell and put 0 back.
    pub fn take(&self, i: usize) -> f32 {
        self.0.get(i).map_or(0.0, |c| f32::from_bits(c.swap(0, Ordering::Relaxed)))
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

// ---- compiled description ----

/// Where a block input or an output jack takes its signal from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Src {
    /// A DSP input jack, by its index in [`GraphDesc::inputs`].
    Jack(usize),
    /// Output `port` of block `block` (an index into [`GraphDesc::blocks`]).
    Block { block: usize, port: usize },
}

/// Where a block param gets its value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ParamSrc {
    /// The block's own default.
    Default,
    Fixed(f32),
    /// A mod param, by its index in [`GraphDesc::params`].
    Bound(usize),
}

/// A block param, resolved.
#[derive(Clone, Debug, PartialEq)]
pub struct BlockParamDesc {
    pub name: String,
    pub src: ParamSrc,
    /// Smoothing time of the bound mod param (0 = none).
    pub smooth_ms: f32,
    /// The value when neither bound nor fixed.
    pub default: f32,
}

/// A block, resolved and in processing order.
#[derive(Clone, Debug)]
pub struct BlockDesc {
    pub id: String,
    pub spec: &'static BlockSpec,
    pub count: i64,
    pub set: BTreeMap<String, toml::Value>,
    /// Sources summed into each input port.
    pub inputs: Vec<Vec<Src>>,
    pub outputs: usize,
    /// In the spec's expanded order.
    pub params: Vec<BlockParamDesc>,
}

impl BlockDesc {
    /// Index of a param of this block's spec.
    pub fn param_index(&self, name: &str) -> Option<usize> {
        self.params.iter().position(|p| p.name == name)
    }
}

/// A mod's block graph, checked and sorted: pure data, no buffers yet.
#[derive(Clone, Debug)]
pub struct GraphDesc {
    /// DSP input jack ids, ascending (AUX0, AUX1, ...).
    pub inputs: Vec<u32>,
    /// DSP output jack ids, ascending.
    pub outputs: Vec<u32>,
    pub blocks: Vec<BlockDesc>,
    /// Sources summed into each output jack.
    pub out_sources: Vec<Vec<Src>>,
    /// Mod params the graph reads (numbers, choices, toggles), by id.
    pub params: Vec<String>,
}

impl GraphDesc {
    pub fn block_index(&self, id: &str) -> Option<usize> {
        self.blocks.iter().position(|b| b.id == id)
    }

    pub fn param_index(&self, id: &str) -> Option<usize> {
        self.params.iter().position(|p| p == id)
    }
}

/// Check and compile a mod's `[dsp]`. None when the mod has no DSP blocks.
pub fn compile(m: &Manifest) -> Result<Option<GraphDesc>, Vec<Problem>> {
    let Some(dsp) = m.dsp.as_ref().filter(|d| !d.blocks.is_empty()) else { return Ok(None) };
    let problems: Vec<Problem> = super::check(m).into_iter().filter(|p| p.severity == Severity::Error).collect();
    if !problems.is_empty() {
        return Err(problems);
    }
    let resolved = resolve(m);
    let (ins, outs) = super::dsp_jacks(m);
    let inputs: Vec<u32> = ins.into_iter().collect();
    let outputs: Vec<u32> = outs.into_iter().collect();
    let params: Vec<String> = m.params.iter().filter(|p| !matches!(p.kind(), ParamKind::Setting(_))).map(|p| p.id.clone()).collect();

    // topological order, stable by declaration order
    let declared: Vec<&str> = dsp.blocks.iter().map(|b| b.id.as_str()).collect();
    let mut feeds: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for w in &dsp.wires {
        if let Ok(Endpoint::Port { block: from, .. }) = endpoint(&w.from) {
            for t in w.to.list() {
                if let Ok(Endpoint::Port { block: to, .. }) = endpoint(t) {
                    feeds.entry(to).or_default().push(from);
                }
            }
        }
    }
    let mut order: Vec<&str> = Vec::new();
    let mut placed = std::collections::BTreeSet::new();
    while order.len() < declared.len() {
        let next = declared
            .iter()
            .find(|b| !placed.contains(*b) && feeds.get(*b).is_none_or(|f| f.iter().all(|x| placed.contains(x))))
            .copied();
        // check() already refused loops
        let Some(b) = next else { return Err(vec![Problem::error("dsp.wires", "routing loop")]) };
        placed.insert(b);
        order.push(b);
    }
    let index: BTreeMap<&str, usize> = order.iter().enumerate().map(|(i, b)| (*b, i)).collect();

    let mut blocks: Vec<BlockDesc> = order
        .iter()
        .map(|id| {
            let r = &resolved[id];
            let params = r
                .spec
                .param_names(r.count)
                .into_iter()
                .map(|(name, kind, default)| {
                    let (src, smooth_ms) = match (r.block.bind.get(&name), r.block.value.get(&name)) {
                        (Some(target), _) => {
                            let p = m.param(target).expect("checked");
                            let i = params.iter().position(|x| x == target).expect("checked");
                            let smooth = if matches!(kind, BlockParam::Number { .. }) { p.smooth_ms() as f32 } else { 0.0 };
                            (ParamSrc::Bound(i), smooth)
                        }
                        (None, Some(v)) => (ParamSrc::Fixed(*v as f32), 0.0),
                        (None, None) => (ParamSrc::Default, 0.0),
                    };
                    BlockParamDesc { name, src, smooth_ms, default }
                })
                .collect();
            BlockDesc {
                id: id.to_string(),
                spec: r.spec,
                count: r.count,
                set: r.block.set.clone(),
                inputs: vec![Vec::new(); r.spec.input_names(r.count).len()],
                outputs: r.spec.output_names(r.count).len(),
                params,
            }
        })
        .collect();

    let mut out_sources = vec![Vec::new(); outputs.len()];
    for w in &dsp.wires {
        let src = match endpoint(&w.from) {
            Ok(Endpoint::Jack(n)) => Src::Jack(inputs.iter().position(|j| *j == n).expect("checked")),
            Ok(Endpoint::Port { block, port }) => {
                let b = index[block];
                let p = blocks[b].spec.output_names(blocks[b].count).iter().position(|o| o == port).expect("checked");
                Src::Block { block: b, port: p }
            }
            Err(_) => continue,
        };
        for t in w.to.list() {
            match endpoint(t) {
                Ok(Endpoint::Jack(n)) => {
                    let k = outputs.iter().position(|j| *j == n).expect("checked");
                    out_sources[k].push(src);
                }
                Ok(Endpoint::Port { block, port }) => {
                    let b = index[block];
                    let p = blocks[b].spec.input_names(blocks[b].count).iter().position(|i| i == port).expect("checked");
                    blocks[b].inputs[p].push(src);
                }
                Err(_) => {}
            }
        }
    }
    Ok(Some(GraphDesc { inputs, outputs, blocks, out_sources, params }))
}

// ---- blocks ----

/// What a block is built with.
pub struct BlockInit<'a> {
    pub desc: &'a BlockDesc,
    pub rate: f32,
}

/// A running block. `process` and `action` run on the audio thread: no
/// allocation, no locks, no blocking calls.
pub trait Block: Send {
    /// Coefficients for a new sample rate.
    fn set_rate(&mut self, _rate: f32) {}
    /// `params` are the current targets in the spec's order; `ins` and `outs`
    /// hold at least `ctx.frames` samples.
    fn process(&mut self, ctx: &Ctx, params: &[f32], ins: &[Vec<f32>], outs: &mut [Vec<f32>]);
    /// A verb of the block's spec (index into `spec.actions`), with its argument.
    fn action(&mut self, _verb: usize, _arg: f32) {}
    /// Write status values into `out`, by the index of the key among the
    /// spec's distinct `all_status` keys.
    fn report(&mut self, _out: &StatusOut) {}
}

/// Where a block writes its status for the main thread.
pub struct StatusOut<'a> {
    cells: &'a Cells,
    base: usize,
}

impl StatusOut<'_> {
    /// Set the `k`th status value.
    pub fn set(&self, k: usize, v: f32) {
        self.cells.set(self.base + k, v);
    }

    /// Raise the `k`th status value (a peak the main thread takes).
    pub fn raise(&self, k: usize, v: f32) {
        self.cells.raise(self.base + k, v);
    }
}

/// Makes blocks the engine doesn't build itself (player, recorder).
pub type Factory<'a> = dyn FnMut(&BlockInit) -> Option<Box<dyn Block>> + 'a;

// ---- runtime graph ----

struct Node {
    block: Box<dyn Block>,
    inputs: Vec<Vec<Src>>,
    ins: Vec<Vec<f32>>,
    outs: Vec<Vec<f32>>,
    // (source, default) per param, and the targets read this cycle
    params: Vec<(ParamSrc, f32)>,
    values: Vec<f32>,
    status_base: usize,
}

/// A compiled graph with its buffers, ready for the audio thread.
pub struct Graph {
    nodes: Vec<Node>,
    jack_in: Vec<Vec<f32>>,
    jack_out: Vec<Vec<f32>>,
    out_sources: Vec<Vec<Src>>,
    cells: Arc<Cells>,
    status: Arc<Cells>,
    status_keys: Vec<String>,
    rate: f32,
}

impl Graph {
    /// Build buffers and blocks. `cells` holds one value per [`GraphDesc::params`].
    pub fn new(desc: &GraphDesc, rate: f32, cells: Arc<Cells>, factory: &mut Factory) -> Graph {
        let mut status_keys = Vec::new();
        let nodes = desc
            .blocks
            .iter()
            .map(|b| {
                let init = BlockInit { desc: b, rate };
                let block = factory(&init).or_else(|| super::blocks::build(&init)).unwrap_or_else(|| Box::new(super::blocks::Silence));
                let status_base = status_keys.len();
                for k in b.spec.all_status() {
                    let key = format!("{}.{k}", b.id);
                    if !status_keys[status_base..].contains(&key) {
                        status_keys.push(key);
                    }
                }
                let params: Vec<(ParamSrc, f32)> = b.params.iter().map(|p| (p.src, p.default)).collect();
                Node {
                    block,
                    inputs: b.inputs.clone(),
                    ins: vec![vec![0.0; MAX_QUANTUM]; b.inputs.len()],
                    outs: vec![vec![0.0; MAX_QUANTUM]; b.outputs],
                    values: params.iter().map(|(_, d)| *d).collect(),
                    params,
                    status_base,
                }
            })
            .collect();
        let status = Cells::new(status_keys.iter().map(|_| 0.0));
        Graph {
            nodes,
            jack_in: vec![vec![0.0; MAX_QUANTUM]; desc.inputs.len()],
            jack_out: vec![vec![0.0; MAX_QUANTUM]; desc.outputs.len()],
            out_sources: desc.out_sources.clone(),
            cells,
            status,
            status_keys,
            rate,
        }
    }

    /// Buffer for DSP input `k`; fill it before [`Graph::run`].
    pub fn input_mut(&mut self, k: usize) -> Option<&mut [f32]> {
        self.jack_in.get_mut(k).map(Vec::as_mut_slice)
    }

    /// DSP output `k` after [`Graph::run`].
    pub fn output(&self, k: usize) -> Option<&[f32]> {
        self.jack_out.get(k).map(Vec::as_slice)
    }

    pub fn inputs(&self) -> usize {
        self.jack_in.len()
    }

    pub fn outputs(&self) -> usize {
        self.jack_out.len()
    }

    /// Status keys (`<block>.<key>`) in the order of [`Graph::status`].
    pub fn status_keys(&self) -> &[String] {
        &self.status_keys
    }

    /// Status values written by the blocks.
    pub fn status(&self) -> Arc<Cells> {
        self.status.clone()
    }

    /// Run one cycle of `frames` (at most [`MAX_QUANTUM`]) at `rate`.
    pub fn run(&mut self, frames: usize, rate: f32) {
        let frames = frames.min(MAX_QUANTUM);
        if rate != self.rate && rate > 0.0 {
            self.rate = rate;
            for n in &mut self.nodes {
                n.block.set_rate(rate);
            }
        }
        let ctx = Ctx { rate: self.rate, frames };
        for i in 0..self.nodes.len() {
            let (done, rest) = self.nodes.split_at_mut(i);
            let node = &mut rest[0];
            for (buf, srcs) in node.ins.iter_mut().zip(&node.inputs) {
                gather(&mut buf[..frames], srcs, done, &self.jack_in);
            }
            for (v, (src, default)) in node.values.iter_mut().zip(&node.params) {
                *v = match *src {
                    ParamSrc::Default => *default,
                    ParamSrc::Fixed(f) => f,
                    ParamSrc::Bound(k) => self.cells.get(k),
                };
            }
            node.block.process(&ctx, &node.values, &node.ins, &mut node.outs);
            node.block.report(&StatusOut { cells: &self.status, base: node.status_base });
        }
        for (buf, srcs) in self.jack_out.iter_mut().zip(&self.out_sources) {
            gather(&mut buf[..frames], srcs, &self.nodes, &self.jack_in);
        }
    }

    /// Send a verb to block `block` (its index in the description).
    pub fn action(&mut self, block: usize, verb: usize, arg: f32) {
        if let Some(n) = self.nodes.get_mut(block) {
            n.block.action(verb, arg);
        }
    }
}

// Sum the sources into `buf` (silence when there are none).
fn gather(buf: &mut [f32], srcs: &[Src], nodes: &[Node], jack_in: &[Vec<f32>]) {
    let n = buf.len();
    let source = |s: &Src| -> &[f32] {
        match *s {
            Src::Jack(k) => &jack_in[k][..n],
            Src::Block { block, port } => &nodes[block].outs[port][..n],
        }
    };
    match srcs.split_first() {
        None => buf.fill(0.0),
        Some((first, rest)) => {
            buf.copy_from_slice(source(first));
            for s in rest {
                for (o, x) in buf.iter_mut().zip(source(s)) {
                    *o += x;
                }
            }
        }
    }
}
