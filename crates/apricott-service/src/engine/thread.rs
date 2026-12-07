use std::collections::HashMap;
use std::thread::{self, JoinHandle};

use rtrb::{Consumer, Producer};

use super::alsa_device::{AlsaCapture, AlsaPlayback};
use super::buffer::BufferPool;
use super::command::{EngineCommand, EngineStatus};
use super::graph::{AudioGraph, NodeKind};
use super::scripting::runtime::ScriptRuntime;
use crate::pulse::stream::PlaybackStreamReader;

const COMMAND_RING_SIZE: usize = 256;
const STATUS_RING_SIZE: usize = 1024;

/// The UI thread's handle to the audio thread.
pub struct EngineHandle {
    command_tx: Producer<EngineCommand>,
    status_rx: Consumer<EngineStatus>,
    thread: Option<JoinHandle<()>>,
}

impl EngineHandle {
    /// Spawn the real-time audio thread.
    pub fn spawn(
        device_name: &str,
        sample_rate: u32,
        block_size: u32,
        channels: u32,
    ) -> Result<Self, String> {
        let (cmd_tx, cmd_rx) = rtrb::RingBuffer::new(COMMAND_RING_SIZE);
        let (status_tx, status_rx) = rtrb::RingBuffer::new(STATUS_RING_SIZE);

        let device = device_name.to_string();
        let handle = thread::Builder::new()
            .name("apricott-audio".into())
            .spawn(move || {
                audio_thread_main(device, sample_rate, block_size, channels, cmd_rx, status_tx);
            })
            .map_err(|e| format!("Failed to spawn audio thread: {e}"))?;

        Ok(Self {
            command_tx: cmd_tx,
            status_rx,
            thread: Some(handle),
        })
    }

    /// Send a command to the audio thread without blocking.
    pub fn send(&mut self, cmd: EngineCommand) {
        if self.command_tx.push(cmd).is_err() {
            log::warn!("Engine command ring full, dropping command");
        }
    }

    /// Drain pending status messages from the audio thread.
    pub fn poll_status(&mut self) -> impl Iterator<Item = EngineStatus> + '_ {
        std::iter::from_fn(move || self.status_rx.pop().ok())
    }
}

impl Drop for EngineHandle {
    fn drop(&mut self) {
        let _ = self.command_tx.push(EngineCommand::Shutdown);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

// Main loop of the audio thread.
fn audio_thread_main(
    _default_device: String,
    sample_rate: u32,
    block_size: u32,
    channels: u32,
    mut cmd_rx: Consumer<EngineCommand>,
    mut status_tx: Producer<EngineStatus>,
) {
    let mut graph = AudioGraph::new(sample_rate, block_size);
    let mut buffer_pool = BufferPool::new(256, channels, block_size);
    let mut scripts = ScriptRuntime::new();
    let mut stream_readers: HashMap<u32, PlaybackStreamReader> = HashMap::new();

    // ALSA devices by name, opened and closed on graph rebuild
    let mut playback_devices: HashMap<String, AlsaPlayback> = HashMap::new();
    let mut capture_devices: HashMap<String, AlsaCapture> = HashMap::new();

    // interleaved buffer for ALSA reads and writes
    let mut interleaved_buf = vec![0.0f32; (block_size * channels) as usize];

    // scratch buffer for mixing
    let mut mix_scratch = super::buffer::AudioBuffer::new(channels, block_size);

    let _ = status_tx.push(EngineStatus::Running {
        sample_rate,
        block_size,
    });
    log::info!("Audio thread started: rate={sample_rate}, block={block_size}");

    // one block period, to sleep when no HW output sets the pace
    let block_duration = std::time::Duration::from_secs_f64(block_size as f64 / sample_rate as f64);

    let mut block_counter: u64 = 0;

    loop {
        // commands
        while let Ok(cmd) = cmd_rx.pop() {
            match cmd {
                EngineCommand::RebuildGraph(snapshot) => {
                    let mut active_script_ids = Vec::new();
                    for sn in &snapshot.nodes {
                        if let NodeKind::LuaProcessor { script_id } = &sn.kind {
                            active_script_ids.push(*script_id);
                            if let Some(ref source) = sn.script_source {
                                if let Err(e) = scripts.load_script(*script_id, source) {
                                    log::error!("Failed to load script: {e}");
                                }
                            }
                        }
                    }
                    scripts.retain_scripts(&active_script_ids);

                    update_alsa_devices(
                        &snapshot.nodes,
                        &mut playback_devices,
                        &mut capture_devices,
                        sample_rate,
                        channels,
                        block_size,
                    );

                    let buf_count = graph.rebuild_from_snapshot(*snapshot);
                    buffer_pool.ensure_capacity(buf_count);
                    log::debug!(
                        "Graph rebuilt: {} nodes, {} edges, {} playback, {} capture",
                        graph.nodes.len(),
                        graph.edges.len(),
                        playback_devices.len(),
                        capture_devices.len(),
                    );
                }
                EngineCommand::SetParameter {
                    module_id,
                    param_index,
                    value,
                } => {
                    graph.set_param(module_id, param_index, value);
                }
                EngineCommand::AddStreamReader { stream_id, reader } => {
                    log::debug!("Audio thread: added stream reader id={stream_id}");
                    stream_readers.insert(stream_id, reader);
                }
                EngineCommand::RemoveStreamReader { stream_id } => {
                    log::debug!("Audio thread: removed stream reader id={stream_id}");
                    stream_readers.remove(&stream_id);
                }
                EngineCommand::Shutdown => {
                    log::info!("Audio thread shutting down");
                    return;
                }
            }
        }

        // capture devices are read inside process_node

        buffer_pool.silence_all();

        for &node_idx in &graph.processing_order {
            process_node(
                node_idx,
                &graph,
                &mut buffer_pool,
                &mut mix_scratch,
                &scripts,
                &mut stream_readers,
                &mut capture_devices,
                &mut interleaved_buf,
                channels,
                block_size,
            );
        }

        // playback devices
        for node in &graph.nodes {
            if let NodeKind::HardwareOutput { device_name } = &node.kind {
                interleaved_buf.fill(0.0);
                for &edge_idx in &node.input_edges {
                    let buf = buffer_pool.get(graph.edges[edge_idx].buffer_index);
                    let frames = buf.frame_count as usize;
                    let chans = channels as usize;
                    for f in 0..frames {
                        for c in 0..chans.min(buf.channels as usize) {
                            interleaved_buf[f * chans + c] += buf.channel_slice(c as u32)[f];
                        }
                    }
                }

                if let Some(dev) = playback_devices.get(device_name.as_str()) {
                    if let Err(e) = dev.write_block(&interleaved_buf) {
                        log::warn!("ALSA playback error on {device_name}: {e}");
                        let _ = status_tx.push(EngineStatus::Xrun);
                    }
                }
            }
        }

        // with no HW output, sleep one block so we don't spin; otherwise
        // write_block sets the pace
        let has_hw_output = graph
            .nodes
            .iter()
            .any(|n| matches!(&n.kind, NodeKind::HardwareOutput { .. }));
        if !has_hw_output {
            std::thread::sleep(block_duration);
        }

        block_counter += 1;

        // level meters back to the UI
        if block_counter % 100 == 0 {
            for node in &graph.nodes {
                let peaks = compute_peak(node, &graph.edges, &buffer_pool);
                if peaks[0] > 0.0 || peaks[1] > 0.0 {
                    let _ = status_tx.push(EngineStatus::Levels {
                        module_id: node.module_id,
                        peaks,
                    });
                }
            }
        }
    }
}

// Open and close ALSA devices to match the graph.
fn update_alsa_devices(
    nodes: &[super::graph::SnapshotNode],
    playback_devices: &mut HashMap<String, AlsaPlayback>,
    capture_devices: &mut HashMap<String, AlsaCapture>,
    sample_rate: u32,
    channels: u32,
    block_size: u32,
) {
    use std::collections::HashSet;

    let mut needed_playback: HashSet<String> = HashSet::new();
    let mut needed_capture: HashSet<String> = HashSet::new();

    for sn in nodes {
        match &sn.kind {
            NodeKind::HardwareOutput { device_name } => {
                needed_playback.insert(device_name.clone());
            }
            NodeKind::HardwareInput { device_name } => {
                needed_capture.insert(device_name.clone());
            }
            _ => {}
        }
    }

    playback_devices.retain(|name, _| needed_playback.contains(name));
    capture_devices.retain(|name, _| needed_capture.contains(name));

    for name in &needed_playback {
        if !playback_devices.contains_key(name) {
            match AlsaPlayback::open(name, sample_rate, channels, block_size) {
                Ok(dev) => {
                    playback_devices.insert(name.clone(), dev);
                }
                Err(e) => {
                    log::error!("Failed to open ALSA playback '{name}': {e}");
                }
            }
        }
    }

    for name in &needed_capture {
        if !capture_devices.contains_key(name) {
            match AlsaCapture::open(name, sample_rate, channels, block_size) {
                Ok(dev) => {
                    capture_devices.insert(name.clone(), dev);
                }
                Err(e) => {
                    log::error!("Failed to open ALSA capture '{name}': {e}");
                }
            }
        }
    }
}

// Process one node.
fn process_node(
    node_idx: usize,
    graph: &AudioGraph,
    buffer_pool: &mut BufferPool,
    mix_scratch: &mut super::buffer::AudioBuffer,
    scripts: &ScriptRuntime,
    stream_readers: &mut HashMap<u32, PlaybackStreamReader>,
    capture_devices: &mut HashMap<String, AlsaCapture>,
    interleaved_buf: &mut [f32],
    channels: u32,
    block_size: u32,
) {
    let node = &graph.nodes[node_idx];

    match &node.kind {
        NodeKind::HardwareInput { device_name } => {
            // ALSA capture, non-blocking
            if let Some(dev) = capture_devices.get(device_name.as_str()) {
                interleaved_buf.iter_mut().for_each(|s| *s = 0.0);
                let got_data = dev.read_block(interleaved_buf).unwrap_or(false);
                if got_data {
                    mix_scratch.silence();
                    let frames = block_size as usize;
                    let chans = channels as usize;
                    for f in 0..frames {
                        for c in 0..chans {
                            mix_scratch.channel_slice_mut(c as u32)[f] =
                                interleaved_buf[f * chans + c];
                        }
                    }

                    for &edge_idx in &node.output_edges {
                        let out_buf = buffer_pool.get_mut(graph.edges[edge_idx].buffer_index);
                        out_buf.copy_from(mix_scratch);
                    }
                }
                // no data: output edges stay silent, they're already zeroed
            }
        }

        NodeKind::AppSource { client_id } => {
            if let Some(reader) = stream_readers.get_mut(client_id) {
                let samples_needed = (block_size * channels) as usize;
                interleaved_buf.iter_mut().for_each(|s| *s = 0.0);
                let mut read_count = 0;
                while read_count < samples_needed {
                    match reader.audio_rx.pop() {
                        Ok(sample) => {
                            interleaved_buf[read_count] = sample;
                            read_count += 1;
                        }
                        Err(_) => break,
                    }
                }

                mix_scratch.silence();
                let frames = block_size as usize;
                let chans = channels as usize;
                for f in 0..frames {
                    for c in 0..chans {
                        let idx = f * chans + c;
                        if idx < read_count {
                            mix_scratch.channel_slice_mut(c as u32)[f] = interleaved_buf[idx];
                        }
                    }
                }

                for &edge_idx in &node.output_edges {
                    let out_buf = buffer_pool.get_mut(graph.edges[edge_idx].buffer_index);
                    out_buf.copy_from(mix_scratch);
                }
            }
        }

        NodeKind::Passthrough => {
            mix_scratch.silence();
            for &edge_idx in &node.input_edges {
                let edge_buf = buffer_pool.get(graph.edges[edge_idx].buffer_index);
                mix_scratch.mix_from(edge_buf);
            }
            for &edge_idx in &node.output_edges {
                let out_buf = buffer_pool.get_mut(graph.edges[edge_idx].buffer_index);
                out_buf.copy_from(mix_scratch);
            }
        }

        NodeKind::LuaProcessor { script_id } => {
            mix_scratch.silence();
            for &edge_idx in &node.input_edges {
                let edge_buf = buffer_pool.get(graph.edges[edge_idx].buffer_index);
                mix_scratch.mix_from(edge_buf);
            }

            let input_refs: Vec<&[f32]> = (0..channels)
                .map(|ch| mix_scratch.channel_slice(ch))
                .collect();

            let mut output_data = vec![vec![0.0f32; block_size as usize]; channels as usize];
            let mut output_refs: Vec<&mut [f32]> =
                output_data.iter_mut().map(|v| v.as_mut_slice()).collect();

            if let Err(e) = scripts.process(
                *script_id,
                &input_refs,
                &mut output_refs,
                &node.params,
                block_size,
            ) {
                log::warn!("Lua process error: {e}");
                for &edge_idx in &node.output_edges {
                    let out_buf = buffer_pool.get_mut(graph.edges[edge_idx].buffer_index);
                    out_buf.copy_from(mix_scratch);
                }
                return;
            }

            for &edge_idx in &node.output_edges {
                let out_buf = buffer_pool.get_mut(graph.edges[edge_idx].buffer_index);
                for ch in 0..channels.min(out_buf.channels) {
                    let dst = out_buf.channel_slice_mut(ch);
                    let src = &output_data[ch as usize];
                    dst.copy_from_slice(src);
                }
            }
        }

        NodeKind::HardwareOutput { .. } | NodeKind::AppSink { .. } => {
            // HardwareOutput is written after all nodes run.
            // AppSink isn't done yet.
        }
    }
}

// Peak levels for a node.
fn compute_peak(
    node: &super::graph::Node,
    edges: &[super::graph::Edge],
    buffer_pool: &BufferPool,
) -> [f32; 2] {
    let edge_indices = if node.output_edges.is_empty() {
        &node.input_edges
    } else {
        &node.output_edges
    };

    let mut peaks = [0.0f32; 2];
    for &edge_idx in edge_indices {
        let buf = buffer_pool.get(edges[edge_idx].buffer_index);
        for ch in 0..2.min(buf.channels) {
            let slice = buf.channel_slice(ch);
            for &sample in slice {
                let abs = sample.abs();
                if abs > peaks[ch as usize] {
                    peaks[ch as usize] = abs;
                }
            }
        }
    }
    peaks
}
