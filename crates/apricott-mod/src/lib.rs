//! Apricott mod packages: manifest, validation, panel layout, instance state and package io.

pub mod art;
pub mod dsp;
pub mod files;
pub mod hostproto;
pub mod layout;
pub mod load;
pub mod manifest;
pub mod package;
pub mod registry;
pub mod state;
pub mod template;
pub mod validate;

pub use load::{load_dir, load_installed, to_module_type, Broken, Installed, LoadedMod};
pub use manifest::{Manifest, ParseError};
pub use validate::{Context, Problem, Severity};

/// The Apricott version mods are checked against (`min_apricott`).
pub const APRICOTT_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Ids under this prefix belong to Apricott's own mods.
pub const RESERVED_PREFIX: &str = "apricott.";
