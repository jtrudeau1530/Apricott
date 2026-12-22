//! A PipeWire filter node with mono f32 DSP ports: all of the host's PipeWire FFI.

use std::cell::UnsafeCell;
use std::ffi::{c_void, CStr, CString};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Mutex};

use pipewire::spa::sys as spa_sys;
use pipewire::sys as pw_sys;

/// Audio of one cycle, as the filter's ports hold it.
pub struct Io<'a> {
    // this cycle's buffers, fetched once (null: none)
    ins: &'a [*mut f32],
    outs: &'a [*mut f32],
    frames: u32,
    rate: u32,
}

impl Io<'_> {
    pub fn frames(&self) -> usize {
        self.frames as usize
    }

    pub fn rate(&self) -> u32 {
        self.rate
    }

    /// Input port `k`; None when nothing is linked to it.
    pub fn input(&self, k: usize) -> Option<&[f32]> {
        let p = *self.ins.get(k)?;
        // SAFETY: fetched for this cycle in on_process; it holds `frames` floats and
        // stays valid until process() returns.
        (!p.is_null()).then(|| unsafe { std::slice::from_raw_parts(p, self.frames as usize) })
    }

    /// Output port `k`; None when PipeWire gives no buffer this cycle.
    pub fn output(&mut self, k: usize) -> Option<&mut [f32]> {
        let p = *self.outs.get(k)?;
        // SAFETY: as for input(); `&mut self` keeps one output slice alive at a time.
        (!p.is_null()).then(|| unsafe { std::slice::from_raw_parts_mut(p, self.frames as usize) })
    }
}

/// What runs on the audio thread each cycle. No allocation, locks or blocking calls.
pub trait Process: Send + 'static {
    fn process(&mut self, io: &mut Io);
}

/// Filter state and errors, readable from the main thread.
#[derive(Default)]
pub struct Shared {
    state: AtomicI32,
    error: Mutex<String>,
    /// process() panicked; the node outputs silence from then on.
    pub failed: AtomicBool,
}

impl Shared {
    pub fn state(&self) -> State {
        match self.state.load(Ordering::Relaxed) {
            -1 => State::Error,
            2 => State::Paused,
            3 => State::Streaming,
            _ => State::Connecting,
        }
    }

    pub fn error(&self) -> String {
        self.error.lock().map(|e| e.clone()).unwrap_or_default()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Connecting,
    Paused,
    Streaming,
    Error,
}

struct Callbacks<P> {
    proc: UnsafeCell<P>,
    shared: Arc<Shared>,
    ins: Vec<*mut c_void>,
    outs: Vec<*mut c_void>,
    // each cycle's buffers, only touched on the data thread
    bufs: UnsafeCell<(Vec<*mut f32>, Vec<*mut f32>)>,
}

/// A connected filter node. Dropping it destroys the node.
pub struct Filter<P: Process> {
    raw: *mut pw_sys::pw_filter,
    cb: *mut Callbacks<P>,
    hook: *mut spa_sys::spa_hook,
    events: *mut pw_sys::pw_filter_events,
    shared: Arc<Shared>,
}

// Build a pw_properties from pairs; PipeWire takes ownership.
fn properties(pairs: &[(&str, String)]) -> *mut pw_sys::pw_properties {
    // SAFETY: a null first key ends the (empty) vararg list; keys and values are
    // copied by pw_properties_set.
    unsafe {
        let p = pw_sys::pw_properties_new(ptr::null::<std::os::raw::c_char>());
        for (k, v) in pairs {
            if let (Ok(k), Ok(v)) = (CString::new(*k), CString::new(v.as_str())) {
                pw_sys::pw_properties_set(p, k.as_ptr(), v.as_ptr());
            }
        }
        p
    }
}

impl<P: Process> Filter<P> {
    /// Create and connect a filter node on `core` with the given node properties
    /// and ports (each a list of port properties), running `proc` in realtime.
    pub fn new(
        core: &pipewire::core::Core,
        name: &str,
        props: &[(&str, String)],
        inputs: &[Vec<(&str, String)>],
        outputs: &[Vec<(&str, String)>],
        proc: P,
    ) -> Result<Self, String> {
        let cname = CString::new(name).map_err(|e| e.to_string())?;
        let shared = Arc::new(Shared::default());
        // SAFETY: every pointer handed to PipeWire stays valid until Drop, which
        // destroys the filter before freeing them.
        unsafe {
            let raw = pw_sys::pw_filter_new(core.as_raw_ptr(), cname.as_ptr(), properties(props));
            if raw.is_null() {
                return Err(format!("can't create the filter: {}", std::io::Error::last_os_error()));
            }
            let add = |dir: spa_sys::spa_direction, p: &[(&str, String)]| {
                pw_sys::pw_filter_add_port(
                    raw,
                    dir,
                    pw_sys::pw_filter_port_flags_PW_FILTER_PORT_FLAG_MAP_BUFFERS,
                    std::mem::size_of::<u64>(),
                    properties(p),
                    ptr::null_mut(),
                    0,
                )
            };
            let ins: Vec<*mut c_void> = inputs.iter().map(|p| add(spa_sys::SPA_DIRECTION_INPUT, p)).collect();
            let outs: Vec<*mut c_void> = outputs.iter().map(|p| add(spa_sys::SPA_DIRECTION_OUTPUT, p)).collect();
            if ins.iter().chain(&outs).any(|p| p.is_null()) {
                pw_sys::pw_filter_destroy(raw);
                return Err("can't add the filter's ports".into());
            }
            let cb = Box::into_raw(Box::new(Callbacks {
                proc: UnsafeCell::new(proc),
                shared: shared.clone(),
                bufs: UnsafeCell::new((vec![ptr::null_mut(); ins.len()], vec![ptr::null_mut(); outs.len()])),
                ins,
                outs,
            }));
            let events = Box::into_raw(Box::new(pw_sys::pw_filter_events {
                version: pw_sys::PW_VERSION_FILTER_EVENTS,
                destroy: None,
                state_changed: Some(on_state_changed::<P>),
                io_changed: None,
                param_changed: None,
                add_buffer: None,
                remove_buffer: None,
                process: Some(on_process::<P>),
                drained: None,
                command: None,
            }));
            let hook = Box::into_raw(Box::new(std::mem::zeroed::<spa_sys::spa_hook>()));
            pw_sys::pw_filter_add_listener(raw, hook, events, cb as *mut c_void);
            let f = Filter { raw, cb, hook, events, shared };
            let res = pw_sys::pw_filter_connect(raw, pw_sys::pw_filter_flags_PW_FILTER_FLAG_RT_PROCESS, ptr::null_mut(), 0);
            if res < 0 {
                return Err(format!("can't connect the filter: {}", std::io::Error::from_raw_os_error(-res)));
            }
            Ok(f)
        }
    }

    pub fn shared(&self) -> &Arc<Shared> {
        &self.shared
    }
}

impl<P: Process> Drop for Filter<P> {
    fn drop(&mut self) {
        // SAFETY: destroy stops processing and drops the listener, so nothing
        // touches the callbacks, hook or events after it returns.
        unsafe {
            pw_sys::pw_filter_destroy(self.raw);
            drop(Box::from_raw(self.cb));
            drop(Box::from_raw(self.hook));
            drop(Box::from_raw(self.events));
        }
    }
}

unsafe extern "C" fn on_state_changed<P: Process>(
    data: *mut c_void,
    _old: pw_sys::pw_filter_state,
    state: pw_sys::pw_filter_state,
    error: *const std::os::raw::c_char,
) {
    // SAFETY: data is our Callbacks; only its Arc<Shared> is touched here (main thread).
    let shared = unsafe { &(*(data as *const Callbacks<P>)).shared };
    shared.state.store(state, Ordering::Relaxed);
    if !error.is_null() {
        let text = unsafe { CStr::from_ptr(error) }.to_string_lossy().into_owned();
        if let Ok(mut e) = shared.error.lock() {
            *e = text;
        }
    }
}

unsafe extern "C" fn on_process<P: Process>(data: *mut c_void, position: *mut spa_sys::spa_io_position) {
    let cb = data as *const Callbacks<P>;
    // SAFETY: position, when set, is valid for this cycle; ins/outs are never changed
    // after creation; proc is only ever borrowed here, on the data thread.
    unsafe {
        let Some(pos) = position.as_ref() else { return };
        let frames = pos.clock.duration.min(u32::MAX as u64) as u32;
        let rate = pos.clock.rate.denom;
        // a dsp buffer may be asked for once per port per cycle
        let bufs = &mut *(*cb).bufs.get();
        for (b, port) in bufs.0.iter_mut().zip(&(*cb).ins) {
            *b = pw_sys::pw_filter_get_dsp_buffer(*port, frames) as *mut f32;
        }
        for (b, port) in bufs.1.iter_mut().zip(&(*cb).outs) {
            *b = pw_sys::pw_filter_get_dsp_buffer(*port, frames) as *mut f32;
        }
        let outs = bufs.1.len();
        let mut io = Io { ins: &bufs.0, outs: &bufs.1, frames, rate };
        let shared: &Arc<Shared> = &(*cb).shared;
        let failed = &shared.failed;
        if !failed.load(Ordering::Relaxed) {
            let proc = &mut *(*cb).proc.get();
            if catch_unwind(AssertUnwindSafe(|| proc.process(&mut io))).is_ok() {
                return;
            }
            failed.store(true, Ordering::Relaxed);
        }
        for k in 0..outs {
            if let Some(o) = io.output(k) {
                o.fill(0.0);
            }
        }
    }
}
