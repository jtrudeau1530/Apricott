//! The engine's process path never allocates: a whole graph runs 10 s under a counting allocator.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};

use apricott_mod::dsp::engine::{compile, Cells, Graph};
use apricott_mod::Manifest;

struct Counting;

static ALLOCS: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    static WATCH: Cell<bool> = const { Cell::new(false) };
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        if WATCH.with(Cell::get) {
            ALLOCS.fetch_add(1, Ordering::SeqCst);
        }
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        if WATCH.with(Cell::get) {
            ALLOCS.fetch_add(1, Ordering::SeqCst);
        }
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        if WATCH.with(Cell::get) {
            ALLOCS.fetch_add(1, Ordering::SeqCst);
        }
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static A: Counting = Counting;

#[test]
fn ten_seconds_without_allocating() {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/every-block.toml")).unwrap();
    let m = Manifest::parse(&text).unwrap();
    let d = compile(&m).unwrap().unwrap();
    let cells = Cells::new(d.params.iter().map(|_| 0.5));
    let mut g = Graph::new(&d, 48_000.0, cells.clone(), &mut |_| None);
    let rate = 48_000.0;
    let mut frames = 0usize;
    let mut cycle = 0usize;
    WATCH.with(|w| w.set(true));
    while frames < 10 * 48_000 {
        // params move, the rate changes once, cycle sizes vary
        cells.set(cycle % cells.len(), (cycle % 7) as f32 * 0.3);
        let n = [64, 128, 256, 1024][cycle % 4];
        for k in 0..g.inputs() {
            for (i, s) in g.input_mut(k).unwrap()[..n].iter_mut().enumerate() {
                *s = ((frames + i) as f32 * 0.01).sin();
            }
        }
        g.run(n, if frames > 5 * 48_000 { 44_100.0 } else { rate });
        let _ = g.status().get(0);
        frames += n;
        cycle += 1;
    }
    WATCH.with(|w| w.set(false));
    let n = ALLOCS.load(Ordering::SeqCst);
    assert_eq!(n, 0, "{n} allocations while processing");
}
