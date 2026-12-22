//! Mod host: runs the DSP graphs of mod modules as PipeWire nodes for the service.

mod instance;
mod player;
mod pwfilter;
mod recorder;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io::{BufRead, Write};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use apricott_mod::hostproto::{line, FromHost, ToHost, PROTO};
use pipewire as pw;

use instance::Instance;

/// A command for a block on the audio thread.
#[derive(Clone, Copy, Debug)]
pub struct Cmd {
    pub block: u16,
    pub verb: u8,
    pub arg: f32,
}

const USAGE: &str = "\
Usage: apricott-modhost

Runs the DSP of Apricott mod modules as PipeWire nodes. Started by
apricott-service, which talks to it over stdin/stdout; not meant to be run
by hand.

Options:
  -h, --help       Print this help and exit
  -V, --version    Print the version and exit";

// ---- output to the service ----

// the service stopped reading: the main loop ends (recorders save first)
static GONE: AtomicBool = AtomicBool::new(false);

fn send(msg: &FromHost) {
    if GONE.load(Ordering::Relaxed) {
        return;
    }
    let mut out = std::io::stdout().lock();
    if out.write_all(line(msg).as_bytes()).and_then(|_| out.flush()).is_err() {
        GONE.store(true, Ordering::Relaxed);
    }
}

// ---- instances ----

struct Host {
    core: pw::core::CoreRc,
    instances: BTreeMap<u64, Instance>,
    last_poll: Instant,
}

impl Host {
    fn handle(&mut self, msg: ToHost) {
        match msg {
            ToHost::Instances { list } => {
                let wanted: BTreeMap<u64, _> = list.into_iter().map(|s| (s.uid, s)).collect();
                self.instances.retain(|uid, i| wanted.get(uid).is_some_and(|s| i.same_mod(s)));
                for (uid, spec) in wanted {
                    if let Some(i) = self.instances.get_mut(&uid) {
                        if i.spec.state != spec.state {
                            i.set_state(&spec.state);
                        }
                        continue;
                    }
                    match Instance::new(&self.core, spec) {
                        Ok(i) => {
                            self.instances.insert(uid, i);
                        }
                        Err(e) => {
                            log::error!("mod module {uid}: {e}");
                            send(&FromHost::Node { uid, name: None, ok: false, error: Some(e) });
                        }
                    }
                }
            }
            ToHost::Param { uid, id, value } => {
                if let Some(i) = self.instances.get_mut(&uid) {
                    i.set_param(&id, value.unwrap_or(f64::NEG_INFINITY));
                }
            }
            ToHost::Override { uid, id, value } => {
                if let Some(i) = self.instances.get_mut(&uid) {
                    i.set_override(&id, value);
                }
            }
            ToHost::Setting { uid, id, value } => {
                if let Some(i) = self.instances.get_mut(&uid) {
                    i.apply_setting(&id, value);
                }
            }
            ToHost::Action { uid, action } => {
                if let Some(i) = self.instances.get_mut(&uid) {
                    i.action(&action);
                }
            }
            ToHost::Ping { n } => send(&FromHost::Pong { n }),
            ToHost::Hello { .. } => {
                for i in self.instances.values_mut() {
                    i.resend();
                }
            }
            ToHost::Quit => {}
        }
    }

    fn poll(&mut self) {
        let dt = self.last_poll.elapsed().as_secs_f32().min(0.5);
        self.last_poll = Instant::now();
        for i in self.instances.values_mut() {
            for m in i.poll(dt) {
                send(&m);
            }
        }
    }
}

// The first line must be hello; it says which PipeWire instance to accept.
fn read_hello(stdin: &mut impl BufRead) -> Option<String> {
    let mut first = String::new();
    if stdin.read_line(&mut first).ok()? == 0 {
        std::process::exit(0);
    }
    match serde_json::from_str::<ToHost>(&first) {
        Ok(ToHost::Hello { proto, expect_core }) if proto == PROTO => expect_core,
        Ok(ToHost::Hello { proto, .. }) => {
            log::error!("protocol {proto} isn't supported (this host speaks {PROTO})");
            std::process::exit(2);
        }
        _ => {
            log::error!("expected hello first, got: {}", first.trim());
            std::process::exit(2);
        }
    }
}

fn main() {
    if let Some(a) = std::env::args().nth(1) {
        match a.as_str() {
            "-h" | "--help" => println!("{USAGE}"),
            "-V" | "--version" => println!("apricott-modhost {}", apricott_mod::APRICOTT_VERSION),
            other => {
                eprintln!("apricott-modhost: unknown option '{other}'\n\n{USAGE}");
                std::process::exit(2);
            }
        }
        return;
    }
    // stderr ends up in the service log, which has its own times
    env_logger::Builder::new()
        .filter_level(log::LevelFilter::Info)
        .parse_env("RUST_LOG")
        .format(|f, r| writeln!(f, "{}: {}", r.level(), r.args()))
        .init();

    // a stop, logout or Ctrl+C may signal the whole service group: the host
    // stops when the service closes its stdin, after recorders save their takes
    // SAFETY: setting a signal to be ignored has no handler to run.
    unsafe {
        libc::signal(libc::SIGTERM, libc::SIG_IGN);
        libc::signal(libc::SIGHUP, libc::SIG_IGN);
        libc::signal(libc::SIGINT, libc::SIG_IGN);
    }
    let mut stdin = std::io::stdin().lock();
    let expect_core = read_hello(&mut stdin).or_else(|| std::env::var("APRICOTT_EXPECT_CORE").ok().filter(|s| !s.is_empty()));
    drop(stdin);

    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None).unwrap_or_else(|e| fail(&format!("no PipeWire main loop: {e}")));
    let context = pw::context::ContextRc::new(&mainloop, None).unwrap_or_else(|e| fail(&format!("no PipeWire context: {e}")));
    let core = context.connect_rc(None).unwrap_or_else(|e| fail(&format!("can't connect to PipeWire: {e}")));

    // nothing is created until the core is known to be the expected one
    let ready = Rc::new(RefCell::new(false));
    let queue: Rc<RefCell<Vec<ToHost>>> = Rc::new(RefCell::new(Vec::new()));
    let host = Rc::new(RefCell::new(Host { core: core.clone(), instances: BTreeMap::new(), last_poll: Instant::now() }));

    let (ready_c, queue_c, host_c) = (ready.clone(), queue.clone(), host.clone());
    let ml_err = mainloop.clone();
    let _core_listener = core
        .add_listener_local()
        .info(move |info| {
            if *ready_c.borrow() {
                return;
            }
            let name = info.name().to_string();
            if let Some(want) = &expect_core {
                if &name != want {
                    log::error!("connected to PipeWire '{name}', expected '{want}' -- refusing to run");
                    std::process::exit(3);
                }
            }
            log::info!("connected to PipeWire instance '{name}'");
            *ready_c.borrow_mut() = true;
            send(&FromHost::Ready { core: name });
            for m in queue_c.borrow_mut().drain(..) {
                host_c.borrow_mut().handle(m);
            }
        })
        .error(move |id, _seq, res, msg| {
            if id == pw::core::PW_ID_CORE && res == -32 {
                // stop the loop: recorders save their files on the way out
                log::error!("PipeWire connection lost: {msg}");
                ml_err.quit();
                return;
            }
            log::warn!("PipeWire error on object {id} ({res}): {msg}");
        })
        .register();

    // commands from the service, read on their own thread
    let (tx, rx) = pw::channel::channel::<ToHost>();
    std::thread::Builder::new()
        .name("apricott-modhost-stdin".into())
        .spawn(move || {
            for l in std::io::stdin().lock().lines() {
                let Ok(l) = l else { break };
                if l.trim().is_empty() {
                    continue;
                }
                match serde_json::from_str::<ToHost>(&l) {
                    Ok(m) => {
                        if tx.send(m).is_err() {
                            return;
                        }
                    }
                    Err(e) => log::warn!("bad command from the service: {e}"),
                }
            }
            // stdin closed: the service is gone or wants us to stop
            let _ = tx.send(ToHost::Quit);
        })
        .expect("spawn stdin thread");

    let (ml, ready_r, queue_r, host_r) = (mainloop.clone(), ready.clone(), queue.clone(), host.clone());
    let _rx = rx.attach(mainloop.loop_(), move |msg| {
        if matches!(msg, ToHost::Quit) {
            ml.quit();
        } else if *ready_r.borrow() {
            host_r.borrow_mut().handle(msg);
        } else {
            queue_r.borrow_mut().push(msg);
        }
    });

    let host_t = host.clone();
    let ml_t = mainloop.clone();
    let timer = mainloop.loop_().add_timer(move |_| {
        if GONE.load(Ordering::Relaxed) {
            ml_t.quit();
            return;
        }
        host_t.borrow_mut().poll();
    });
    timer.update_timer(Some(Duration::from_millis(50)), Some(Duration::from_millis(50)));

    mainloop.run();
    // recorders save their files, nodes go away
    host.borrow_mut().instances.clear();
    log::info!("mod host stopped");
}

fn fail(msg: &str) -> ! {
    log::error!("{msg}");
    std::process::exit(1);
}

#[cfg(test)]
mod rt_alloc {
    //! The audio thread never allocates: whole graphs with players and recorders.

    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use apricott_mod::dsp::engine::{compile, Cells};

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

    const MODS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../mods");

    #[test]
    fn player_and_recorder_graphs_run_without_allocating() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_path_buf();
        for id in ["apricott.file-player", "apricott.recorder"] {
            let lm = apricott_mod::load_dir(&std::path::Path::new(MODS).join(id), &apricott_mod::Context::loader()).ok().unwrap();
            let desc = compile(&lm.manifest).unwrap().unwrap();
            let cells = Cells::new(desc.params.iter().map(|_| 0.0));
            let (mut g, mut players, mut recorders) = super::instance::build(&desc, cells.clone());
            let (mut tx, mut rx) = rtrb::RingBuffer::new(64);
            for p in &mut players {
                let wav = concat!(env!("CARGO_MANIFEST_DIR"), "/../../modkit-tests/fixtures/audio/tone-44k-s16.wav");
                p.load(wav, &lm.dir, &mut tx);
                std::thread::sleep(Duration::from_millis(200));
                p.action("play", None, &mut tx);
            }
            // loop on, so the player keeps going and wraps
            if let Some(i) = desc.param_index("loop") {
                cells.set(i, 1.0);
            }
            for r in &mut recorders {
                r.action("record", dir.clone(), "Alloc", super::recorder::Format::Wav24);
            }
            std::thread::sleep(Duration::from_millis(100));
            let mut peak = 0f32;
            WATCH.with(|w| w.set(true));
            for cycle in 0..400 {
                while let Ok(c) = rx.pop() {
                    g.action(c.block as usize, c.verb as usize, c.arg);
                }
                for k in 0..g.inputs() {
                    for s in &mut g.input_mut(k).unwrap()[..256] {
                        *s = 0.25;
                    }
                }
                g.run(256, if cycle > 200 { 44_100.0 } else { 48_000.0 });
                for k in 0..g.outputs() {
                    peak = g.output(k).unwrap()[..256].iter().fold(peak, |a, v| a.max(v.abs()));
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            WATCH.with(|w| w.set(false));
            assert_eq!(ALLOCS.load(Ordering::SeqCst), 0, "{id}");
            // the player really played
            assert!(g.outputs() == 0 || peak > 0.4, "{id}: peak {peak}");
            for r in &recorders {
                assert!(r.recording(), "{id}");
            }
            for r in &mut recorders {
                r.action("stop", dir.clone(), "Alloc", super::recorder::Format::Wav24);
            }
            drop(recorders);
            drop(players);
        }
    }
}
