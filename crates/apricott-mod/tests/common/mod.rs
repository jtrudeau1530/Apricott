//! Helpers shared by the integration tests: repo paths, scratch folders and a running graph.

// each test file uses only some of these
#![allow(dead_code)]

use std::f64::consts::PI;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use apricott_mod::dsp::engine::{compile, Cells, Graph, GraphDesc};
use apricott_mod::Manifest;

pub const RATE: f32 = 48_000.0;

// ---- files ----

pub fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// A first-party mod's folder.
pub fn mod_dir(id: &str) -> PathBuf {
    repo().join("mods").join(id)
}

/// A first-party mod's manifest.
pub fn first_party(id: &str) -> Manifest {
    let text = std::fs::read_to_string(mod_dir(id).join("mod.toml")).unwrap();
    Manifest::parse(&text).unwrap_or_else(|e| panic!("{id}: {e}"))
}

/// A fresh empty dir under the target dir.
pub fn scratch(name: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join("apricott-mod-tests").join(name);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

pub fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let dest = to.join(e.file_name());
        if e.path().is_dir() {
            copy_dir(&e.path(), &dest);
        } else {
            std::fs::copy(e.path(), dest).unwrap();
        }
    }
}

// ---- a running graph ----

pub struct Rig {
    pub desc: GraphDesc,
    pub graph: Graph,
    pub cells: Arc<Cells>,
}

impl Rig {
    /// The manifest at its default params, then `set`.
    pub fn from(m: &Manifest, set: &[(&str, f64)]) -> Rig {
        let desc = compile(m).unwrap_or_else(|p| panic!("{p:?}")).expect("has dsp");
        let values = desc.params.iter().map(|p| {
            set.iter().find(|(k, _)| k == p).map_or_else(|| m.param(p).unwrap().default_value(), |(_, v)| *v) as f32
        });
        let cells = Cells::new(values);
        let graph = Graph::new(&desc, RATE, cells.clone(), &mut |_| None);
        Rig { desc, graph, cells }
    }

    /// A first-party mod, as `from`.
    pub fn of(id: &str, set: &[(&str, f64)]) -> Rig {
        Rig::from(&first_party(id), set)
    }

    pub fn set(&self, id: &str, v: f64) {
        self.cells.set(self.desc.param_index(id).unwrap(), v as f32);
    }

    /// Run `frames`; input jack j gets input(j, frame); every output jack's samples.
    pub fn run(&mut self, frames: usize, input: impl Fn(u32, usize) -> f32) -> Vec<Vec<f32>> {
        let mut outs = vec![Vec::with_capacity(frames); self.graph.outputs()];
        let mut t = 0;
        while t < frames {
            let n = 256.min(frames - t);
            for (k, jack) in self.desc.inputs.clone().into_iter().enumerate() {
                for (i, s) in self.graph.input_mut(k).unwrap()[..n].iter_mut().enumerate() {
                    *s = input(jack, t + i);
                }
            }
            self.graph.run(n, RATE);
            for (k, o) in outs.iter_mut().enumerate() {
                o.extend_from_slice(&self.graph.output(k).unwrap()[..n]);
            }
            t += n;
        }
        outs
    }

    /// Index of output jack `id` in what run() returns.
    pub fn out(&self, id: u32) -> usize {
        self.desc.outputs.iter().position(|j| *j == id).unwrap()
    }

    pub fn status(&self, key: &str) -> f32 {
        let k = self.graph.status_keys().iter().position(|s| s == key).unwrap();
        self.graph.status().get(k)
    }
}

// ---- measuring ----

pub fn sine(freq: f64, amp: f64) -> impl Fn(usize) -> f32 {
    move |i| (amp * (2.0 * PI * freq * i as f64 / RATE as f64).sin()) as f32
}

pub fn db(v: f64) -> f64 {
    20.0 * v.abs().max(1e-12).log10()
}

pub fn peak(x: &[f32]) -> f64 {
    x.iter().fold(0f64, |m, v| m.max(v.abs() as f64))
}
