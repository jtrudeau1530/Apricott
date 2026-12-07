//! Command-line front end to the Apricott session manager.
// modes:
//   apricott-sm                         print the live audio graph once
//   apricott-sm --watch                 print, then log every graph change
//   apricott-sm --patch P --dry-run     print what would be linked/unlinked
//   apricott-sm --patch P --dry-run --watch   ...and re-plan on every change
//   --expect-core NAME                  refuse to run unless on the PipeWire instance NAME
//   apricott-sm --patch P --enforce     actually create/remove links. CHANGES LIVE AUDIO.
//                                       only with WirePlumber's linking handed over (wireplumber/README.md)
// normally the session manager runs inside apricott-service

use apricott_sm::patch::Patch;
use apricott_sm::session::{self, Mode, Options};

fn main() -> anyhow::Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let a: Vec<String> = std::env::args().skip(1).collect();
    let patch = a.iter().position(|x| x == "--patch").and_then(|i| a.get(i + 1).cloned());
    let mode = if a.iter().any(|x| x == "--enforce") {
        Mode::Enforce
    } else if a.iter().any(|x| x == "--dry-run") {
        Mode::DryRun
    } else {
        Mode::Show
    };
    if mode != Mode::Show && patch.is_none() {
        anyhow::bail!("--dry-run/--enforce need --patch <file>");
    }
    let watch = a.iter().any(|x| x == "--watch") || mode == Mode::Enforce;
    let opts = Options {
        mode,
        watch,
        print_changes: watch,
        expect_core: a.iter().position(|x| x == "--expect-core").and_then(|i| a.get(i + 1).cloned()),
        patch: patch.map(|p| Patch::load(&p)).transpose()?,
        virtual_devices: false,
    };
    session::run(opts, None, None)
}
