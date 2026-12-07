//! Runs the Apricott session manager on its own thread, since PipeWire's loop is single-threaded.

use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use apricott_sm::patch::Patch;
use apricott_sm::session::{self, Control, Event, Mode, Options};

pub struct PwRouting {
    patch: Arc<Mutex<Patch>>,
    control: Arc<Mutex<Option<pipewire::channel::Sender<Control>>>>,
    events: mpsc::Receiver<Event>,
}

impl PwRouting {
    /// `expect_core`: refuse any PipeWire instance not of this name (sandbox).
    /// `initial`: patch to route by from the start, so a restart never moves apps.
    pub fn spawn(expect_core: Option<String>, initial: Patch) -> Self {
        let patch = Arc::new(Mutex::new(initial));
        let control: Arc<Mutex<Option<pipewire::channel::Sender<Control>>>> = Arc::new(Mutex::new(None));
        let (ev_tx, ev_rx) = mpsc::channel();
        let (patch_t, control_t) = (patch.clone(), control.clone());
        std::thread::Builder::new()
            .name("apricott-pipewire".into())
            .spawn(move || loop {
                let (tx, rx) = pipewire::channel::channel();
                // publish the sender before reading the patch so no update in between is
                // lost; it queues until the loop runs
                *control_t.lock().unwrap() = Some(tx);
                let opts = Options {
                    mode: Mode::Enforce,
                    watch: true,
                    print_changes: false,
                    expect_core: expect_core.clone(),
                    patch: Some(patch_t.lock().unwrap().clone()),
                    virtual_devices: true,
                };
                let result = session::run(opts, Some(rx), Some(ev_tx.clone()));
                *control_t.lock().unwrap() = None;
                match result {
                    Ok(()) => {
                        log::info!("PipeWire session ended");
                        break;
                    }
                    Err(e) => {
                        log::error!("PipeWire session: {e}; reconnecting in 2 s");
                        std::thread::sleep(Duration::from_secs(2));
                    }
                }
            })
            .expect("spawn PipeWire thread");
        PwRouting { patch, control, events: ev_rx }
    }

    /// Nodes to measure live levels on.
    pub fn set_meters(&self, names: Vec<String>) {
        if let Some(tx) = self.control.lock().unwrap().as_ref() {
            let _ = tx.send(Control::SetMeters(names));
        }
    }

    /// Hand a new patch to the session. No-op if unchanged.
    pub fn set_patch(&self, p: Patch) {
        let volumes_only;
        {
            let mut cur = self.patch.lock().unwrap();
            if *cur == p {
                return;
            }
            volumes_only = cur.wire == p.wire && cur.app == p.app && cur.virtual_devices.len() == p.virtual_devices.len();
            *cur = p.clone();
        }
        // fader moves and fades change only volumes, many times a second
        if volumes_only {
            log::debug!(
                "routing: volumes changed: {:?}",
                p.virtual_devices.iter().filter_map(|v| v.volume.map(|x| (v.name.as_str(), x))).collect::<Vec<_>>()
            );
        } else {
            log::info!("routing: {} wire(s), {} app rule(s)", p.wire.len(), p.app.len());
        }
        for w in &p.wire {
            log::debug!("  wire {:?}:{} {} -> {:?}:{} {}", w.from.kind, w.from.name, w.from.channel, w.to.kind, w.to.name, w.to.channel);
        }
        if let Some(tx) = self.control.lock().unwrap().as_ref() {
            let _ = tx.send(Control::SetPatch(p));
        }
    }

    pub fn poll(&self) -> Vec<Event> {
        self.events.try_iter().collect()
    }
}
