mod app;
mod art;
mod audio;
mod cable;
mod decor;
mod ipc_client;
#[cfg(feature = "mods")]
mod mods;
mod rack;
mod registry;
mod sprite;
mod state;
mod theme;
mod ui;

use app::ApricottApp;

// window icon, built into the binary
fn app_icon() -> egui::IconData {
    let bytes = include_bytes!("../../../assets/icons/apricott-256.png");
    match image::load_from_memory(bytes) {
        Ok(img) => {
            let rgba = img.to_rgba8();
            let (width, height) = rgba.dimensions();
            egui::IconData { rgba: rgba.into_raw(), width, height }
        }
        Err(_) => egui::IconData::default(),
    }
}

// Only load real GPU Vulkan drivers: lavapipe drags in ~90 MiB of LLVM, and
// NVIDIA's is useless without an NVIDIA card. Must run before any threads.
fn limit_vulkan_drivers() {
    if std::env::var_os("VK_DRIVER_FILES").is_some() || std::env::var_os("VK_ICD_FILENAMES").is_some() {
        return;
    }
    let has_nvidia = std::path::Path::new("/dev/nvidia0").exists();
    let Ok(dir) = std::fs::read_dir("/usr/share/vulkan/icd.d") else { return };
    let mut files: Vec<String> = dir
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .filter(|p| {
            let n = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            !n.starts_with("lvp_") && (has_nvidia || !n.starts_with("nvidia"))
        })
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    files.sort();
    if !files.is_empty() {
        std::env::set_var("VK_DRIVER_FILES", files.join(":"));
    }
}

const USAGE: &str = "\
Usage: apricott-gui [OPTIONS]

Opens the Apricott rack. Audio routing runs in the background service
(systemctl --user start apricott); closing the rack never stops audio.

Options:
  -h, --help       Print this help and exit
  -V, --version    Print the version and exit

Environment:
  APRICOTT_DATA_DIR      Where the assets are (default: next to the binary,
                         /usr/share/apricott/assets, or ./assets)
  APRICOTT_PROFILES_DIR  Where racks are saved
                         (default: ~/.local/share/apricott/profiles)
  RUST_LOG               Log filter (e.g. info)";

const NO_DISPLAY: &str = "Apricott needs a graphical session (Wayland or X11)";

// Polls a future that's ready at once, as wgpu's native ones are.
fn block_on<F: std::future::Future>(fut: F) -> F::Output {
    let mut fut = std::pin::pin!(fut);
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    loop {
        if let std::task::Poll::Ready(v) = fut.as_mut().poll(&mut cx) {
            return v;
        }
        std::thread::yield_now();
    }
}

// The window's event loop can only be made once, so check for a usable
// GPU adapter up front instead of retrying after wgpu fails.
fn has_wgpu_adapter(backends: eframe::wgpu::Backends) -> bool {
    let instance = eframe::wgpu::Instance::new(&eframe::wgpu::InstanceDescriptor { backends, ..Default::default() });
    let adapter = block_on(instance.request_adapter(&eframe::wgpu::RequestAdapterOptions::default()));
    match adapter {
        Some(a) => {
            log::info!("GPU adapter: {}", a.get_info().name);
            true
        }
        None => false,
    }
}

// ---- command line ----

fn parse_args() {
    if let Some(a) = std::env::args().nth(1) {
        match a.as_str() {
            "-h" | "--help" => {
                println!("{USAGE}");
                std::process::exit(0);
            }
            "-V" | "--version" => {
                println!("apricott-gui {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            other => {
                eprintln!("apricott-gui: unknown option '{other}'\n\n{USAGE}");
                std::process::exit(2);
            }
        }
    }
}

fn has_display() -> bool {
    ["WAYLAND_DISPLAY", "WAYLAND_SOCKET", "DISPLAY"]
        .iter()
        .any(|k| std::env::var_os(k).is_some_and(|v| !v.is_empty()))
}

fn main() {
    parse_args();
    if !has_display() {
        eprintln!("{NO_DISPLAY}");
        std::process::exit(1);
    }
    limit_vulkan_drivers();
    audio::name_sound_stream();
    env_logger::init();

    let backends = eframe::wgpu::Backends::from_env().unwrap_or(eframe::wgpu::Backends::VULKAN);
    let renderer = if has_wgpu_adapter(backends) {
        eframe::Renderer::Wgpu
    } else {
        eprintln!("apricott-gui: no Vulkan device found, using OpenGL instead");
        eframe::Renderer::Glow
    };

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 800.0])
            .with_title("Apricott")
            // matches apricott.desktop, so the desktop shows Apricott's icon
            // in the title bar and taskbar (Wayland)
            .with_app_id("apricott")
            .with_icon(app_icon()),
        // Vulkan only: Mesa's OpenGL driver pulls in ~120 MiB of LLVM, RADV
        // doesn't. WGPU_BACKEND overrides. OpenGL only as a fallback.
        renderer,
        wgpu_options: eframe::egui_wgpu::WgpuConfiguration {
            wgpu_setup: eframe::egui_wgpu::WgpuSetup::CreateNew(eframe::egui_wgpu::WgpuSetupCreateNew {
                instance_descriptor: eframe::wgpu::InstanceDescriptor {
                    backends,
                    ..Default::default()
                },
                ..Default::default()
            }),
            ..Default::default()
        },
        ..Default::default()
    };

    let result = eframe::run_native(
        "Apricott",
        options,
        Box::new(|cc| Ok(Box::new(ApricottApp::new(cc)))),
    );
    if let Err(e) = result {
        // a display is set (checked above), so show what really went wrong,
        // e.g. a missing libXcursor
        eprintln!("Apricott couldn't open its window: {e}");
        std::process::exit(1);
    }
}
