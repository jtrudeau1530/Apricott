use alsa::pcm::{Access, Format, HwParams, IO, PCM};
use alsa::{Direction, ValueOr};

/// An ALSA playback device.
pub struct AlsaPlayback {
    pub pcm: PCM,
    pub sample_rate: u32,
    pub channels: u32,
    pub period_size: u32,
}

impl AlsaPlayback {
    /// Open an ALSA playback device, e.g. "default" or "hw:0,0".
    pub fn open(
        device: &str,
        sample_rate: u32,
        channels: u32,
        period_size: u32,
    ) -> Result<Self, alsa::Error> {
        let pcm = PCM::new(device, Direction::Playback, false)?;

        {
            let hwp = HwParams::any(&pcm)?;
            hwp.set_access(Access::RWInterleaved)?;
            hwp.set_format(Format::FloatLE)?;
            hwp.set_channels(channels)?;
            hwp.set_rate(sample_rate, ValueOr::Nearest)?;
            hwp.set_period_size(period_size as i64, ValueOr::Nearest)?;
            // 4 periods of headroom
            hwp.set_buffer_size((period_size as i64) * 4)?;
            pcm.hw_params(&hwp)?;
        }

        let actual_rate = {
            let hwp = pcm.hw_params_current()?;
            hwp.get_rate()?
        };

        pcm.prepare()?;

        log::info!(
            "ALSA playback opened: device={device}, rate={actual_rate}, \
             channels={channels}, period={period_size}"
        );

        Ok(Self {
            pcm,
            sample_rate: actual_rate,
            channels,
            period_size,
        })
    }

    /// Write one block of interleaved f32 audio. Blocks until the device takes it,
    /// which is what times the audio thread.
    pub fn write_block(&self, data: &[f32]) -> Result<(), alsa::Error> {
        let io: IO<f32> = unsafe { self.pcm.io_unchecked() };
        match io.writei(data) {
            Ok(_frames) => Ok(()),
            Err(e) => {
                // recover from xruns
                self.pcm.recover(e.errno(), true)?;
                // retry once
                let _ = io.writei(data);
                Ok(())
            }
        }
    }
}

/// An ALSA capture device.
pub struct AlsaCapture {
    pub pcm: PCM,
    pub sample_rate: u32,
    pub channels: u32,
    pub period_size: u32,
}

impl AlsaCapture {
    /// Open an ALSA capture device, non-blocking so capture can't stall the audio
    /// thread when capture and playback run on different clocks.
    pub fn open(
        device: &str,
        sample_rate: u32,
        channels: u32,
        period_size: u32,
    ) -> Result<Self, alsa::Error> {
        let pcm = PCM::new(device, Direction::Capture, true)?; // non-blocking

        {
            let hwp = HwParams::any(&pcm)?;
            hwp.set_access(Access::RWInterleaved)?;
            hwp.set_format(Format::FloatLE)?;
            hwp.set_channels(channels)?;
            hwp.set_rate(sample_rate, ValueOr::Nearest)?;
            hwp.set_period_size(period_size as i64, ValueOr::Nearest)?;
            hwp.set_buffer_size((period_size as i64) * 4)?;
            pcm.hw_params(&hwp)?;
        }

        let actual_rate = {
            let hwp = pcm.hw_params_current()?;
            hwp.get_rate()?
        };

        pcm.prepare()?;
        // start capture explicitly so the HW buffer starts filling
        pcm.start()?;

        log::info!(
            "ALSA capture opened (non-blocking): device={device}, rate={actual_rate}, \
             channels={channels}, period={period_size}"
        );

        Ok(Self {
            pcm,
            sample_rate: actual_rate,
            channels,
            period_size,
        })
    }

    /// Read one block of interleaved f32 audio. Ok(false) if not enough data yet.
    pub fn read_block(&self, data: &mut [f32]) -> Result<bool, alsa::Error> {
        let io: IO<f32> = unsafe { self.pcm.io_unchecked() };
        match io.readi(data) {
            Ok(_frames) => Ok(true),
            Err(e) if e.errno() == 11 /* EAGAIN */ => {
                // no data yet: not an error, play silence
                Ok(false)
            }
            Err(e) => {
                self.pcm.recover(e.errno(), true)?;
                // try once more after recovery
                match io.readi(data) {
                    Ok(_) => Ok(true),
                    Err(_) => Ok(false),
                }
            }
        }
    }
}

/// Hardware ALSA playback devices: (alsa name, description).
pub fn list_playback_devices() -> Vec<(String, String)> {
    list_hw_devices(Direction::Playback)
}

/// Hardware ALSA capture devices.
pub fn list_capture_devices() -> Vec<(String, String)> {
    list_hw_devices(Direction::Capture)
}

// "default" first, then each physical sound card.
fn list_hw_devices(direction: Direction) -> Vec<(String, String)> {
    let mut result = Vec::new();

    // system default goes through PipeWire if it's running
    result.push(("default".to_string(), "System Default".to_string()));

    for card_result in alsa::card::Iter::new() {
        let card = match card_result {
            Ok(c) => c,
            Err(_) => continue,
        };

        let card_idx = card.get_index();
        let card_name = card.get_name().unwrap_or_else(|_| format!("Card {card_idx}"));

        // skip cards without this direction
        let dev_name = format!("hw:{card_idx}");
        if PCM::new(&dev_name, direction, false).is_err() {
            continue;
        }

        // plughw: converts format and rate for us
        let plug_name = format!("plughw:{card_idx}");
        result.push((plug_name, card_name));
    }

    result
}
