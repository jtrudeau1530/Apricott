use std::process::Command;

/// Ensure the snd-aloop kernel module is loaded.
pub fn ensure_snd_aloop_loaded() -> Result<(), String> {
    let output = std::fs::read_to_string("/proc/modules")
        .map_err(|e| format!("Failed to read /proc/modules: {e}"))?;

    if output.contains("snd_aloop") {
        log::debug!("snd-aloop already loaded");
        return Ok(());
    }

    log::info!("Loading snd-aloop kernel module...");
    let status = Command::new("modprobe")
        .arg("snd-aloop")
        .status()
        .map_err(|e| format!("Failed to run modprobe: {e}"))?;

    if status.success() {
        Ok(())
    } else {
        Err("modprobe snd-aloop failed (may need root)".into())
    }
}

/// Find the ALSA card index for the Loopback device.
pub fn find_loopback_card() -> Option<u32> {
    let cards = std::fs::read_to_string("/proc/asound/cards").ok()?;
    for line in cards.lines() {
        if line.contains("Loopback") {
            let idx: u32 = line.trim().split_whitespace().next()?.parse().ok()?;
            return Some(idx);
        }
    }
    None
}
