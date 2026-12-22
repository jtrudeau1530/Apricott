//! Custom modules from mod packages, loaded once at startup.

/// Load the installed mods and their art, logging what loaded and what didn't.
pub fn load() {
    let dir = apricott_common::paths::mods_dir();
    let (mods, broken) = apricott_mod::registry::load(&dir);
    log::info!("mods: {} loaded from {}", mods.len(), dir.display());
    for m in mods {
        let n = crate::art::register_mod_art(m.id(), &m.dir, &m.art);
        if n < m.art.assets.len() {
            log::warn!("mods: {} has {} art files that didn't load; built-in art is used instead", m.id(), m.art.assets.len() - n);
        }
    }
    for b in broken {
        log::warn!("{}", b.notice());
    }
}
