//! Native audio output via `cpal`, porting FMOD's `audio-processor-fast.js` AudioWorklet path.
//!
//! FMOD's web mixer allocates a planar `f32` double buffer in shared wasm memory (`data_offset`,
//! `2 * channels * buffer_size` floats) and a 32-bit futex word (`sync_offset`). Whenever the
//! output callback finishes one half-buffer (`frame_pos == 0`), it writes `(buffer_flag ^ 1) + 1`
//! (`1` = fill half 0, `2` = fill half 1) to `sync_offset` and wakes FMOD's mixer thread with
//! `SharedMemory::atomic_notify`, then reads samples from `buffer_flag`.
//!
//! Because `cpal::Stream` is `!Send` on some platforms, a small control thread owns the active
//! stream and receives start/stop commands over a channel. The realtime audio callback does no
//! allocations, no locks and no wasm calls.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, Stream, StreamConfig};
use wasmtime::SharedMemory;

use crate::backend::EngineBackend;
use crate::mem::Mem;
use crate::runtime::Runtime;

/// Backend-agnostic handle for waking FMOD's `memory.atomic.wait32` sync slot.
#[derive(Clone)]
enum AudioNotify {
    Wasmtime(SharedMemory),
    Llvm(Arc<charon_llvm::LoadedModule>),
}

impl AudioNotify {
    fn from_rt(rt: &Runtime) -> Self {
        match &rt.backend {
            EngineBackend::Wasmtime { memory, .. } => Self::Wasmtime(memory.clone()),
            EngineBackend::Llvm { module } => Self::Llvm(Arc::clone(module)),
        }
    }

    fn notify_one(&self, addr: u32) {
        match self {
            Self::Wasmtime(m) => {
                let _ = m.atomic_notify(u64::from(addr), 1);
            }
            Self::Llvm(m) => {
                let _ = m.memory().atomic_notify(addr, 1);
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Fastpath {
    data_offset: u32,
    sync_offset: u32,
    channels: usize,
    buffer_size: usize,
}

#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Default)]
struct State {
    sample_rate: u32,
    channels: u16,
    device_name: String,
    fastpath: Option<Fastpath>,
    ready: bool,
    connected: bool,
    suspended: bool,
    started: bool,
    resumed_once: bool,
    ctl: Option<mpsc::Sender<Cmd>>,
}

enum Cmd {
    Start {
        fp: Fastpath,
        mem: Mem,
        memory: AudioNotify,
        callbacks: Arc<AtomicU64>,
        nonzero: Arc<AtomicU64>,
    },
    Stop,
}

/// Output silence while still consuming the engine's buffers (`--mute`), so the audio thread's
/// timing and the futex handshake are unchanged in benchmarks.
static MUTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Mute (or unmute) audio output.
pub fn set_muted(muted: bool) {
    MUTED.store(muted, Ordering::Relaxed);
}

/// Shared audio subsystem state on [`Runtime`].
#[derive(Default)]
pub struct Audio {
    state: Mutex<State>,
    callbacks: Arc<AtomicU64>,
    nonzero: Arc<AtomicU64>,
}

impl std::fmt::Debug for Audio {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Audio").finish_non_exhaustive()
    }
}

fn select_host() -> cpal::Host {
    #[cfg(target_os = "linux")]
    {
        if let Ok(host) = cpal::host_from_id(cpal::HostId::PipeWire) {
            return host;
        }
        let host = cpal::default_host();
        tracing::warn!(
            "[Audio] backend: {:?} (best-effort; PipeWire is the supported backend)",
            host.id()
        );
        host
    }
    #[cfg(not(target_os = "linux"))]
    {
        cpal::default_host()
    }
}

fn default_device_info() -> Option<(cpal::HostId, String, u32, u16)> {
    let host = select_host();
    let host_id = host.id();
    let dev = host.default_output_device()?;
    let cfg = dev.default_output_config().ok()?;
    let name = dev
        .description()
        .map_or_else(|_| "default".to_owned(), |d| d.name().to_owned());
    Some((host_id, name, cfg.sample_rate(), cfg.channels()))
}

impl Audio {
    /// Whether an output device is available (`AudioContext` + `AudioWorkletNode` feature check).
    pub fn probe_worklet(&self) -> i32 {
        i32::from(default_device_info().is_some())
    }

    /// Default output sample rate in Hz (`infocontext.sampleRate`).
    pub fn sample_rate(&self) -> i32 {
        let mut s = Runtime::lock(&self.state);
        if s.sample_rate == 0
            && let Some((_host, name, rate, ch)) = default_device_info()
        {
            s.device_name = name;
            s.sample_rate = rate;
            s.channels = ch.clamp(1, 2);
        }
        s.sample_rate as i32
    }

    /// Create the audio context and return its channel count (`maxChannelCount`).
    pub fn init_context(&self) -> i32 {
        let Some((host_id, name, rate, ch)) = default_device_info() else {
            tracing::warn!("[Audio] no default output device available");
            return 0;
        };
        let channels = ch.clamp(1, 2);
        tracing::info!(
            "[Audio] backend: {host_id:?}, output device: {name:?} ({rate} Hz, {ch} ch, using {channels} ch)"
        );
        let mut s = Runtime::lock(&self.state);
        s.device_name = name;
        s.sample_rate = rate;
        s.channels = channels;
        s.ready = false;
        i32::from(channels)
    }

    /// Confirm AudioWorklet support and return the context sample rate.
    pub fn init_worklet(&self) -> i32 {
        let rate = self.sample_rate();
        if rate > 0 { rate } else { -1 }
    }

    /// Configure shared-memory fastpath (`mSpeakerChannelCount`, `mSharedArrayBuffers = true`).
    pub fn setup_shared(&self, channels: u32) -> i32 {
        tracing::debug!("[Audio] setup_shared channels={channels}");
        1
    }

    /// Record the double-buffer and futex addresses in wasm linear memory (`mFastpathPayload`).
    pub fn set_fastpath(
        &self,
        rt: &Runtime,
        data_offset: u32,
        sync_offset: u32,
        channels: u32,
        buffer_size: u32,
    ) {
        tracing::info!(
            "[Audio] fastpath buffer: data={data_offset:#x} sync={sync_offset:#x} ch={channels} frames={buffer_size}"
        );
        let should_resume = {
            let mut s = Runtime::lock(&self.state);
            s.fastpath = Some(Fastpath {
                data_offset,
                sync_offset,
                channels: channels.max(1) as usize,
                buffer_size: buffer_size.max(1) as usize,
            });
            let first = !s.resumed_once;
            s.resumed_once = true;
            first
        };
        if should_resume {
            // Native host has no browser autoplay gate; trigger `Module.resume_audio()` once
            // FMOD has registered its fastpath buffer.
            rt.main_queue.post(Box::new(|store| {
                if let Err(e) = crate::embind::call(store, "resume_audio", &[]) {
                    tracing::debug!("[Audio] resume_audio() failed: {e:#}");
                }
                Ok(())
            }));
        }
        self.maybe_start(rt);
    }

    /// Mark the worklet processor as loaded (also resumes the context, like `addModule`).
    pub fn load_module(&self, rt: &Runtime) {
        tracing::debug!("[Audio] load_module");
        {
            let mut s = Runtime::lock(&self.state);
            s.ready = true;
            s.suspended = false;
        }
        self.maybe_start(rt);
    }

    /// Resume the audio context (`mContext && mContext.resume(), mWorkletNode`).
    pub fn resume(&self, rt: &Runtime) -> i32 {
        tracing::debug!("[Audio] resume");
        let ready = {
            let mut s = Runtime::lock(&self.state);
            s.suspended = false;
            s.ready
        };
        self.maybe_start(rt);
        i32::from(ready)
    }

    /// Suspend the audio context (`mContext && mContext.suspend()`).
    pub fn suspend(&self) {
        tracing::debug!("[Audio] suspend");
        let mut s = Runtime::lock(&self.state);
        s.suspended = true;
        s.started = false;
        if let Some(tx) = &s.ctl {
            let _ = tx.send(Cmd::Stop);
        }
    }

    /// Connect the worklet node and start audio playback once the fastpath payload is ready.
    pub fn connect(&self, rt: &Runtime) {
        tracing::debug!("[Audio] connect");
        Runtime::lock(&self.state).connected = true;
        self.maybe_start(rt);
    }

    fn maybe_start(&self, rt: &Runtime) {
        let (fp, tx) = {
            let mut s = Runtime::lock(&self.state);
            tracing::debug!(
                "[Audio] maybe_start: connected={} suspended={} ready={} started={} has_fp={}",
                s.connected,
                s.suspended,
                s.ready,
                s.started,
                s.fastpath.is_some()
            );
            if !s.connected || s.suspended || !s.ready || s.started {
                return;
            }
            let Some(fp) = s.fastpath else {
                return;
            };
            s.started = true;
            let tx = s.ctl.get_or_insert_with(spawn_ctl).clone();
            (fp, tx)
        };
        let _ = tx.send(Cmd::Start {
            fp,
            mem: rt.mem,
            memory: AudioNotify::from_rt(rt),
            callbacks: Arc::clone(&self.callbacks),
            nonzero: Arc::clone(&self.nonzero),
        });
    }

    /// Disconnect the worklet node (`mWorkletNode.disconnect()`).
    pub fn disconnect(&self) {
        tracing::debug!("[Audio] disconnect");
        let mut s = Runtime::lock(&self.state);
        s.connected = false;
        s.started = false;
        if let Some(tx) = &s.ctl {
            let _ = tx.send(Cmd::Stop);
        }
    }

    /// Close the audio context and stop playback.
    pub fn close(&self) {
        let mut s = Runtime::lock(&self.state);
        s.connected = false;
        s.suspended = false;
        s.started = false;
        if let Some(tx) = &s.ctl {
            let _ = tx.send(Cmd::Stop);
        }
        s.ready = false;
        s.fastpath = None;
        let cbs = self.callbacks.load(Ordering::Relaxed);
        let nz = self.nonzero.load(Ordering::Relaxed);
        if cbs > 0 {
            tracing::info!("[Audio] stopped ({cbs} callbacks, {nz} non-zero samples)");
        }
    }
}

fn spawn_ctl() -> mpsc::Sender<Cmd> {
    let (tx, rx) = mpsc::channel::<Cmd>();
    let _ = std::thread::Builder::new()
        .name("audio-ctl".into())
        .spawn(move || {
            let mut active: Option<Stream> = None;
            while let Ok(cmd) = rx.recv() {
                match cmd {
                    Cmd::Start {
                        fp,
                        mem,
                        memory,
                        callbacks,
                        nonzero,
                    } => {
                        active = None;
                        match start_stream(fp, mem, memory, callbacks, nonzero) {
                            Ok(stream) => active = Some(stream),
                            Err(e) => tracing::error!("[Audio] failed to start stream: {e:#}"),
                        }
                    }
                    Cmd::Stop => {
                        active = None;
                    }
                }
            }
            drop(active);
        });
    tx
}

struct Reader {
    fp: Fastpath,
    mem: Mem,
    memory: AudioNotify,
    buffer_flag: usize,
    frame_pos: usize,
    callbacks: Arc<AtomicU64>,
    nonzero: Arc<AtomicU64>,
}

impl Reader {
    fn fill_interleaved_f32(&mut self, out: &mut [f32], out_channels: usize) {
        let total_frames = out.len() / out_channels.max(1);
        let half_floats = self.fp.buffer_size * self.fp.channels;
        let mut written = 0;
        let mut nz = 0u64;

        while written < total_frames {
            if self.frame_pos == 0 {
                let next_half = ((self.buffer_flag ^ 1) + 1) as u32;
                let _ = self.mem.atomic_store_u32(self.fp.sync_offset, next_half);
                self.memory.notify_one(self.fp.sync_offset);
            }
            let n = (self.fp.buffer_size - self.frame_pos).min(total_frames - written);
            let half_base = self.buffer_flag * half_floats;
            for i in 0..n {
                let frame_idx = self.frame_pos + i;
                for ch in 0..out_channels {
                    let src_ch = ch.min(self.fp.channels - 1);
                    let float_idx = half_base + src_ch * self.fp.buffer_size + frame_idx;
                    let addr = self.fp.data_offset.wrapping_add((float_idx * 4) as u32);
                    let sample = self.mem.f32(addr).unwrap_or(0.0);
                    if sample.abs() > 1e-6 {
                        nz += 1;
                    }
                    out[(written + i) * out_channels + ch] = sample;
                }
            }
            written += n;
            self.frame_pos += n;
            if self.frame_pos >= self.fp.buffer_size {
                self.frame_pos = 0;
                self.buffer_flag ^= 1;
            }
        }
        if MUTED.load(Ordering::Relaxed) {
            out.fill(0.0);
        }
        let cb = self.callbacks.fetch_add(1, Ordering::Relaxed) + 1;
        let total_nz = self.nonzero.fetch_add(nz, Ordering::Relaxed) + nz;
        if cb == 1 {
            tracing::info!("[Audio] first callback ({total_frames} frames, {out_channels} ch)");
        } else if cb.is_multiple_of(500) {
            let sync_val = self.mem.atomic_load_u32(self.fp.sync_offset).unwrap_or(99);
            tracing::debug!(
                "[Audio] {cb} callbacks ({total_nz} non-zero samples, sync={sync_val})"
            );
        }
    }
}

fn start_stream(
    fp: Fastpath,
    mem: Mem,
    memory: AudioNotify,
    callbacks: Arc<AtomicU64>,
    nonzero: Arc<AtomicU64>,
) -> wasmtime::Result<Stream> {
    let host = select_host();
    let device = host
        .default_output_device()
        .ok_or_else(|| wasmtime::format_err!("no default output device"))?;
    let default_cfg = device
        .default_output_config()
        .map_err(|e| wasmtime::format_err!("default_output_config: {e}"))?;
    let fmt = default_cfg.sample_format();
    let config: StreamConfig = default_cfg.into();
    let out_channels = config.channels as usize;
    let err_fn = |err| tracing::warn!("[Audio] stream error: {err}");

    let mut reader = Reader {
        fp,
        mem,
        memory,
        buffer_flag: 0,
        frame_pos: 0,
        callbacks,
        nonzero,
    };

    let sample_rate = config.sample_rate;
    let channels = config.channels;
    let stream = match fmt {
        SampleFormat::F32 => device.build_output_stream(
            config,
            move |data: &mut [f32], _| reader.fill_interleaved_f32(data, out_channels),
            err_fn,
            None,
        ),
        SampleFormat::I16 => {
            let mut scratch = Vec::new();
            device.build_output_stream(
                config,
                move |data: &mut [i16], _| {
                    scratch.resize(data.len(), 0.0);
                    reader.fill_interleaved_f32(&mut scratch, out_channels);
                    for (d, s) in data.iter_mut().zip(&scratch) {
                        *d = (s.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16;
                    }
                },
                err_fn,
                None,
            )
        }
        SampleFormat::U16 => {
            let mut scratch = Vec::new();
            device.build_output_stream(
                config,
                move |data: &mut [u16], _| {
                    scratch.resize(data.len(), 0.0);
                    reader.fill_interleaved_f32(&mut scratch, out_channels);
                    for (d, s) in data.iter_mut().zip(&scratch) {
                        *d = ((s.clamp(-1.0, 1.0) * 0.5 + 0.5) * f32::from(u16::MAX)) as u16;
                    }
                },
                err_fn,
                None,
            )
        }
        other => wasmtime::bail!("unsupported sample format: {other:?}"),
    }
    .map_err(|e| wasmtime::format_err!("build_output_stream: {e}"))?;

    stream
        .play()
        .map_err(|e| wasmtime::format_err!("stream.play: {e}"))?;
    tracing::info!("[Audio] playback started ({sample_rate} Hz, {channels} ch, {fmt:?})");
    Ok(stream)
}
