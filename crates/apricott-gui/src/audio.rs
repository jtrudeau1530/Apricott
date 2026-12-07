use std::io::Cursor;
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TrySendError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rodio::{Decoder, OutputStream, Sink};

struct SoundData {
    jack_in: Arc<Vec<u8>>,
    jack_out: Arc<Vec<u8>>,
    module_in: Arc<Vec<u8>>,
    module_out: Arc<Vec<u8>>,
}

// a sound played late is worse than none
const MAX_SOUND_DELAY: Duration = Duration::from_millis(300);

struct PlayRequest {
    data: Arc<Vec<u8>>,
    volume: f32,
    at: Instant,
}

/// Short UI effect sounds, played on their own thread so the window never waits on audio.
pub struct UiSounds {
    // opened on first use; None after the sound thread couldn't start
    tx: Option<SyncSender<PlayRequest>>,
    started: bool,
    sounds: Option<SoundData>,
    /// Effect volume 0..=1, and mute.
    pub volume: f32,
    pub muted: bool,
}

const UI_SOUNDS_FILE: &str = "ui_sounds.toml";

impl UiSounds {
    pub fn new() -> Self {
        let sounds = Self::load_sounds();

        let (volume, muted) = Self::load_settings();
        Self {
            tx: None,
            started: false,
            sounds,
            volume,
            muted,
        }
    }

    // volume and mute are saved between sessions
    fn load_settings() -> (f32, bool) {
        let text = std::fs::read_to_string(apricott_common::profile::profiles_dir().join(UI_SOUNDS_FILE)).unwrap_or_default();
        let mut volume = 1.0;
        let mut muted = false;
        for line in text.lines() {
            if let Some((k, v)) = line.split_once('=') {
                match k.trim() {
                    "volume" => volume = v.trim().parse::<f32>().unwrap_or(1.0).clamp(0.0, 1.0),
                    "muted" => muted = v.trim() == "true",
                    _ => {}
                }
            }
        }
        (volume, muted)
    }

    pub fn save_settings(&self) {
        apricott_common::profile::write_setting(UI_SOUNDS_FILE, &format!("volume = {:.2}\nmuted = {}\n", self.volume, self.muted));
    }

    fn load_sounds() -> Option<SoundData> {
        let base = apricott_common::paths::asset("sounds");
        let load = |name: &str| -> Option<Vec<u8>> {
            let path = base.join(name);
            match std::fs::read(&path) {
                Ok(data) => Some(data),
                Err(e) => {
                    log::warn!("Failed to load sound {}: {e}", path.display());
                    None
                }
            }
        };

        Some(SoundData {
            jack_in: Arc::new(load("jack_in.wav")?),
            jack_out: Arc::new(load("jack_out.wav")?),
            module_in: Arc::new(load("module_in.wav")?),
            module_out: Arc::new(load("module_out.wav")?),
        })
    }

    fn play_buf(&mut self, data: &Arc<Vec<u8>>) {
        if self.muted || self.volume <= 0.0 {
            return;
        }
        if !self.started {
            self.started = true;
            self.tx = start_sound_thread();
        }
        let Some(tx) = &self.tx else { return };
        let req = PlayRequest { data: data.clone(), volume: self.volume, at: Instant::now() };
        match tx.try_send(req) {
            // full: the output is busy or still opening, skip this one
            Ok(()) | Err(TrySendError::Full(_)) => {}
            Err(TrySendError::Disconnected(_)) => self.tx = None,
        }
    }

    pub fn play_jack_in(&mut self) {
        if let Some(data) = self.sounds.as_ref().map(|s| s.jack_in.clone()) {
            self.play_buf(&data);
        }
    }

    pub fn play_jack_out(&mut self) {
        if let Some(data) = self.sounds.as_ref().map(|s| s.jack_out.clone()) {
            self.play_buf(&data);
        }
    }

    pub fn play_module_in(&mut self) {
        if let Some(data) = self.sounds.as_ref().map(|s| s.module_in.clone()) {
            self.play_buf(&data);
        }
    }

    pub fn play_module_out(&mut self) {
        if let Some(data) = self.sounds.as_ref().map(|s| s.module_out.clone()) {
            self.play_buf(&data);
        }
    }
}

fn start_sound_thread() -> Option<SyncSender<PlayRequest>> {
    let (tx, rx) = sync_channel(4);
    match std::thread::Builder::new().name("ui-sounds".into()).spawn(move || sound_thread(rx)) {
        Ok(_) => Some(tx),
        Err(e) => {
            log::warn!("UI sounds off: couldn't start the sound thread ({e})");
            None
        }
    }
}

// Opening the device can hang (a stuck PipeWire ALSA stream), so it happens
// here and never on the UI thread.
fn sound_thread(rx: Receiver<PlayRequest>) {
    let (_stream, handle) = match OutputStream::try_default() {
        Ok(out) => out,
        Err(e) => {
            log::warn!("UI sounds off: no audio output ({e})");
            return;
        }
    };
    while let Ok(req) = rx.recv() {
        if req.at.elapsed() > MAX_SOUND_DELAY {
            continue;
        }
        let Ok(source) = Decoder::new(Cursor::new(req.data.as_ref().clone())) else { continue };
        if let Ok(sink) = Sink::try_new(&handle) {
            sink.set_volume(req.volume);
            sink.append(source);
            sink.detach();
        }
    }
}

/// Names the sound stream in the mixer. Must run before any threads.
pub fn name_sound_stream() {
    const DESC: &str = "Apricott UI sounds";
    if std::env::var_os("PIPEWIRE_ALSA").is_none() {
        // read by the PipeWire ALSA plugin
        std::env::set_var(
            "PIPEWIRE_ALSA",
            format!("{{ application.name=\"Apricott\" node.description=\"{DESC}\" media.name=\"{DESC}\" }}"),
        );
    }
    if std::env::var_os("PULSE_PROP").is_none() {
        // read by the PulseAudio ALSA plugin
        std::env::set_var("PULSE_PROP", format!("application.name=Apricott media.name=\"{DESC}\""));
    }
}
