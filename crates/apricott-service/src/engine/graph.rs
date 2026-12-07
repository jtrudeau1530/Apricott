use std::collections::HashMap;

use apricott_common::id::{CableId, JackId, ModuleId};

/// What a node does with audio.
#[derive(Clone, Debug)]
pub enum NodeKind {
    /// ALSA hardware output (playback device).
    HardwareOutput { device_name: String },
    /// ALSA hardware input (capture device).
    HardwareInput { device_name: String },
    /// PulseAudio client playback stream (audio source into the graph).
    AppSource { client_id: u32 },
    /// PulseAudio client record stream (audio sink from the graph).
    AppSink { client_id: u32 },
    /// Module with a Lua processing script.
    LuaProcessor { script_id: u32 },
    /// Passthrough, input straight to output.
    Passthrough,
}

/// A node in the audio graph, one per rack module.
pub struct Node {
    pub module_id: ModuleId,
    pub kind: NodeKind,
    /// Edges feeding this node (indices into `AudioGraph::edges`).
    pub input_edges: Vec<usize>,
    /// Edges leaving this node.
    pub output_edges: Vec<usize>,
    /// Per-node parameters such as gain, by param_index.
    pub params: Vec<f32>,
}

/// An edge in the audio graph, one per cable.
pub struct Edge {
    pub cable_id: CableId,
    pub from_node: usize,
    pub from_jack: JackId,
    pub to_node: usize,
    pub to_jack: JackId,
    /// Buffer pool index holding this edge's audio.
    pub buffer_index: usize,
}

/// The audio graph, owned by the audio thread.
pub struct AudioGraph {
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    /// Processing order, topologically sorted (indices into `nodes`).
    pub processing_order: Vec<usize>,
    pub sample_rate: u32,
    pub block_size: u32,
}

impl AudioGraph {
    pub fn new(sample_rate: u32, block_size: u32) -> Self {
        Self {
            nodes: Vec::new(),
            edges: Vec::new(),
            processing_order: Vec::new(),
            sample_rate,
            block_size,
        }
    }

    /// Rebuild from a UI snapshot. Returns how many buffers the pool needs.
    pub fn rebuild_from_snapshot(&mut self, snapshot: GraphSnapshot) -> usize {
        self.nodes.clear();
        self.edges.clear();
        self.processing_order.clear();

        // ModuleId -> node index
        let mut module_to_node: HashMap<ModuleId, usize> = HashMap::new();
        // JackId -> node index
        let mut jack_to_node: HashMap<JackId, usize> = HashMap::new();

        for (i, sn) in snapshot.nodes.iter().enumerate() {
            module_to_node.insert(sn.module_id, i);
            for &jack_id in &sn.jack_ids {
                jack_to_node.insert(jack_id, i);
            }
            self.nodes.push(Node {
                module_id: sn.module_id,
                kind: sn.kind.clone(),
                input_edges: Vec::new(),
                output_edges: Vec::new(),
                params: sn.params.clone(),
            });
        }

        for (buf_idx, se) in snapshot.edges.iter().enumerate() {
            let from_node = match jack_to_node.get(&se.from_jack) {
                Some(&idx) => idx,
                None => continue, // orphan cable
            };
            let to_node = match jack_to_node.get(&se.to_jack) {
                Some(&idx) => idx,
                None => continue,
            };

            let edge_idx = self.edges.len();
            self.edges.push(Edge {
                cable_id: se.cable_id,
                from_node,
                from_jack: se.from_jack,
                to_node,
                to_jack: se.to_jack,
                buffer_index: buf_idx,
            });

            self.nodes[from_node].output_edges.push(edge_idx);
            self.nodes[to_node].input_edges.push(edge_idx);
        }

        if let Err(()) = self.topological_sort() {
            log::error!("Audio graph contains a cycle — processing order may be incorrect");
        }

        // one buffer per edge
        self.edges.len()
    }

    // Kahn's algorithm. Err(()) if there's a cycle.
    fn topological_sort(&mut self) -> Result<(), ()> {
        let n = self.nodes.len();
        let mut in_degree = vec![0u32; n];

        for edge in &self.edges {
            in_degree[edge.to_node] += 1;
        }

        let mut queue: Vec<usize> = (0..n).filter(|&i| in_degree[i] == 0).collect();
        self.processing_order.clear();

        while let Some(node_idx) = queue.pop() {
            self.processing_order.push(node_idx);

            for &edge_idx in &self.nodes[node_idx].output_edges {
                let target = self.edges[edge_idx].to_node;
                in_degree[target] -= 1;
                if in_degree[target] == 0 {
                    queue.push(target);
                }
            }
        }

        if self.processing_order.len() == n {
            Ok(())
        } else {
            // cycle: add the rest in any order so something still plays
            for i in 0..n {
                if !self.processing_order.contains(&i) {
                    self.processing_order.push(i);
                }
            }
            Err(())
        }
    }

    /// Set a parameter on a module's node.
    pub fn set_param(&mut self, module_id: ModuleId, param_index: u32, value: f32) {
        for node in &mut self.nodes {
            if node.module_id == module_id {
                let idx = param_index as usize;
                if idx >= node.params.len() {
                    node.params.resize(idx + 1, 0.0);
                }
                node.params[idx] = value;
                return;
            }
        }
    }
}

/// Snapshot of the graph topology sent to the audio thread. It replaces the
/// graph in one go, so there's never a half-updated graph.
#[derive(Clone)]
pub struct GraphSnapshot {
    pub nodes: Vec<SnapshotNode>,
    pub edges: Vec<SnapshotEdge>,
}

/// A node in the snapshot.
#[derive(Clone)]
pub struct SnapshotNode {
    pub module_id: ModuleId,
    pub kind: NodeKind,
    pub jack_ids: Vec<JackId>,
    pub params: Vec<f32>,
    /// Lua script source, read from disk on the UI thread.
    pub script_source: Option<String>,
}

/// An edge in the snapshot.
#[derive(Clone)]
pub struct SnapshotEdge {
    pub cable_id: CableId,
    pub from_jack: JackId,
    pub to_jack: JackId,
}
