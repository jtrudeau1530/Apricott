//! The installed mods of this process, loaded once at startup.

use std::cell::RefCell;
use std::path::Path;
use std::sync::{Arc, OnceLock};

use apricott_common::module::ModuleType;

use crate::load::{Broken, LoadedMod};

/// At most this many "could not load" notices.
pub const MAX_NOTICES: usize = 3;

struct Registry {
    mods: Vec<Arc<LoadedMod>>,
    broken: Vec<Broken>,
}

static INSTALLED: OnceLock<Registry> = OnceLock::new();

thread_local! {
    // tests swap in their own mods per thread
    static LOCAL: RefCell<Option<Vec<Arc<LoadedMod>>>> = const { RefCell::new(None) };
}

/// Load the mods in `dir` (first call only). Returns (loaded, broken).
pub fn load(dir: &Path) -> (&'static [Arc<LoadedMod>], &'static [Broken]) {
    let r = INSTALLED.get_or_init(|| {
        let found = crate::load::load_installed(dir);
        Registry { mods: found.mods.into_iter().map(Arc::new).collect(), broken: found.broken }
    });
    (&r.mods, &r.broken)
}

/// Use these mods on this thread instead of the installed ones (tests).
#[doc(hidden)]
pub fn set_thread_mods(mods: Vec<LoadedMod>) {
    LOCAL.with(|l| *l.borrow_mut() = Some(mods.into_iter().map(Arc::new).collect()));
}

/// Every loaded mod.
pub fn mods() -> Vec<Arc<LoadedMod>> {
    if let Some(local) = LOCAL.with(|l| l.borrow().clone()) {
        return local;
    }
    INSTALLED.get().map(|r| r.mods.clone()).unwrap_or_default()
}

/// The mod behind a `mod:<id>` type name.
pub fn find(type_name: &str) -> Option<Arc<LoadedMod>> {
    let id = crate::manifest::mod_id(type_name)?;
    // looked up per module per frame, so no copy of the list
    if let Some(found) = LOCAL.with(|l| l.borrow().as_ref().map(|v| v.iter().find(|m| m.id() == id).cloned())) {
        return found;
    }
    INSTALLED.get()?.mods.iter().find(|m| m.id() == id).cloned()
}

/// Module types of every loaded mod.
pub fn module_types() -> Vec<ModuleType> {
    mods().iter().map(|m| m.module_type.clone()).collect()
}

/// Notices for mods that didn't load, at most [`MAX_NOTICES`].
pub fn broken_notices() -> Vec<String> {
    let Some(r) = INSTALLED.get() else { return Vec::new() };
    if r.broken.len() <= MAX_NOTICES {
        return r.broken.iter().map(Broken::notice).collect();
    }
    let mut out: Vec<String> = r.broken.iter().take(MAX_NOTICES - 1).map(Broken::notice).collect();
    out.push(format!("{} more mods could not load, see the log", r.broken.len() + 1 - MAX_NOTICES));
    out
}
