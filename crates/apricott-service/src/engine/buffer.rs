/// A block of planar audio: all of channel 0, then channel 1, and so on.
pub struct AudioBuffer {
    data: Vec<f32>,
    pub channels: u32,
    pub frame_count: u32,
}

impl AudioBuffer {
    pub fn new(channels: u32, frame_count: u32) -> Self {
        let len = (channels * frame_count) as usize;
        Self {
            data: vec![0.0; len],
            channels,
            frame_count,
        }
    }

    pub fn silence(&mut self) {
        self.data.fill(0.0);
    }

    pub fn channel_slice(&self, ch: u32) -> &[f32] {
        let start = (ch * self.frame_count) as usize;
        let end = start + self.frame_count as usize;
        &self.data[start..end]
    }

    pub fn channel_slice_mut(&mut self, ch: u32) -> &mut [f32] {
        let start = (ch * self.frame_count) as usize;
        let end = start + self.frame_count as usize;
        &mut self.data[start..end]
    }

    /// Sum another buffer into this one. Channels and frame_count must match.
    pub fn mix_from(&mut self, other: &AudioBuffer) {
        debug_assert_eq!(self.data.len(), other.data.len());
        for (dst, src) in self.data.iter_mut().zip(other.data.iter()) {
            *dst += *src;
        }
    }

    pub fn copy_from(&mut self, other: &AudioBuffer) {
        debug_assert_eq!(self.data.len(), other.data.len());
        self.data.copy_from_slice(&other.data);
    }

    /// Write this planar buffer into `out` as interleaved (for ALSA).
    pub fn to_interleaved(&self, out: &mut [f32]) {
        let frames = self.frame_count as usize;
        let chans = self.channels as usize;
        debug_assert!(out.len() >= frames * chans);
        for f in 0..frames {
            for c in 0..chans {
                out[f * chans + c] = self.data[c * frames + f];
            }
        }
    }

    /// Read interleaved samples into this planar buffer (from ALSA).
    pub fn from_interleaved(&mut self, input: &[f32]) {
        let frames = self.frame_count as usize;
        let chans = self.channels as usize;
        debug_assert!(input.len() >= frames * chans);
        for f in 0..frames {
            for c in 0..chans {
                self.data[c * frames + f] = input[f * chans + c];
            }
        }
    }
}

/// Pre-allocated buffers, one per edge in the audio graph.
pub struct BufferPool {
    buffers: Vec<AudioBuffer>,
    channels: u32,
    frame_count: u32,
}

impl BufferPool {
    pub fn new(count: usize, channels: u32, frame_count: u32) -> Self {
        let buffers = (0..count)
            .map(|_| AudioBuffer::new(channels, frame_count))
            .collect();
        Self {
            buffers,
            channels,
            frame_count,
        }
    }

    pub fn get(&self, index: usize) -> &AudioBuffer {
        &self.buffers[index]
    }

    pub fn get_mut(&mut self, index: usize) -> &mut AudioBuffer {
        &mut self.buffers[index]
    }

    pub fn silence_all(&mut self) {
        for buf in &mut self.buffers {
            buf.silence();
        }
    }

    /// Grow the pool to at least `min_count`. Only on graph rebuild, never mid-block.
    pub fn ensure_capacity(&mut self, min_count: usize) {
        while self.buffers.len() < min_count {
            self.buffers
                .push(AudioBuffer::new(self.channels, self.frame_count));
        }
    }

    pub fn len(&self) -> usize {
        self.buffers.len()
    }
}
