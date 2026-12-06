//! WebGPU (the emdawnwebgpu ABI) backed by wgpu. See `docs/host.md`, "Rendering".
//!
//! The engine's WebGPU objects live in wasm memory (`emwgpuCreate*` exports allocate them); the
//! glue maps each object's address to a JS `GPU*` object. We map it to the matching wgpu object in
//! [`Objects`]. The device is created up front (like `WasmPlayer.js` does before boot) for the
//! winit window, and frames reach the window through `presentBrowserFrame`.

mod enums;
mod imports;
mod overlay;

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

use wasmtime::error::Context as _;

pub(crate) use imports::register;

/// How frames reach the window (`--present-mode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PresentMode {
    /// Wait for vertical blank (FIFO). Frame rates snap to refresh / n.
    #[default]
    Vsync,
    /// Replace the queued frame at each vblank: uncapped rendering, no tearing.
    Mailbox,
    /// Present immediately: uncapped, may tear.
    Immediate,
}

impl std::str::FromStr for PresentMode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "vsync" => Ok(Self::Vsync),
            "mailbox" => Ok(Self::Mailbox),
            "immediate" => Ok(Self::Immediate),
            _ => Err(format!(
                "unknown present mode {s:?} (vsync, mailbox, immediate)"
            )),
        }
    }
}

impl PresentMode {
    /// Whether this mode lets the frame rate exceed the display refresh rate.
    #[must_use]
    pub fn uncapped(self) -> bool {
        self != Self::Vsync
    }

    /// The wgpu mode to configure, falling back to `AutoNoVsync` when `supported` lacks the
    /// exact uncapped mode.
    #[must_use]
    pub fn to_wgpu(self, supported: &[wgpu::PresentMode]) -> wgpu::PresentMode {
        let want = match self {
            Self::Vsync => return wgpu::PresentMode::AutoVsync,
            Self::Mailbox => wgpu::PresentMode::Mailbox,
            Self::Immediate => wgpu::PresentMode::Immediate,
        };
        if supported.contains(&want) {
            want
        } else {
            wgpu::PresentMode::AutoNoVsync
        }
    }
}

/// Fast non-cryptographic hasher for `u32` WebGPU handle addresses (avoids SipHash on every draw).
#[derive(Default)]
pub(crate) struct U32Hasher(u64);

impl Hasher for U32Hasher {
    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = self.0.wrapping_mul(0x517c_c1b7_2722_0a95) ^ u64::from(b);
        }
    }
    #[inline]
    fn write_u32(&mut self, i: u32) {
        self.0 = u64::from(i).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
}

pub(crate) type FastMap<V> = HashMap<u32, V, BuildHasherDefault<U32Hasher>>;

/// The device, queue and window surface the engine renders with.
#[derive(Debug)]
pub struct Gpu {
    pub instance: wgpu::Instance,
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub surface: wgpu::Surface<'static>,
    /// Format `emwgpuGetPreferredFormat` reports (the canvas format in the browser).
    pub preferred_format: wgpu::TextureFormat,
    /// Last configuration the engine gave the surface, to reconfigure after `Outdated`.
    surface_config: Mutex<Option<wgpu::SurfaceConfiguration>>,
    /// Cached adapter display name and backend for the debug HUD.
    pub(crate) adapter_name: String,
    pub(crate) adapter_backend: String,
    /// Lazily-created Vello + Parley overlay renderer (TextBox + `--show-debug` HUD).
    pub(crate) overlay: Mutex<Option<overlay::OverlayRenderer>>,
    /// Rolling frame-timing tracker for the `--show-debug` HUD.
    pub(crate) frame_metrics: Mutex<overlay::FrameMetrics>,
    /// Last process RSS reading for the HUD: `(frame it was read on, MiB)`.
    pub(crate) rss_cache: Mutex<(u64, Option<u64>)>,
}

/// Features `WasmPlayer.js` requests when the adapter has them.
const WANTED_FEATURES: wgpu::Features = wgpu::Features::TEXTURE_COMPRESSION_BC
    .union(wgpu::Features::TEXTURE_COMPRESSION_BC_SLICED_3D)
    .union(wgpu::Features::TEXTURE_COMPRESSION_ETC2)
    .union(wgpu::Features::TEXTURE_COMPRESSION_ASTC)
    .union(wgpu::Features::RG11B10UFLOAT_RENDERABLE)
    .union(wgpu::Features::FLOAT32_FILTERABLE)
    .union(wgpu::Features::TIMESTAMP_QUERY);

impl Gpu {
    /// Create the device and a surface for `window` (blocking; call from the window thread).
    pub fn for_window(
        window: Arc<winit::window::Window>,
        display: winit::event_loop::OwnedDisplayHandle,
        io: &tokio::runtime::Handle,
    ) -> wasmtime::Result<Self> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_with_display_handle(
            Box::new(display),
        ));
        let surface = instance
            .create_surface(window)
            .map_err(|e| wasmtime::format_err!("creating window surface: {e}"))?;
        io.block_on(Self::new(instance, surface))
    }

    /// Pick a high-performance adapter for `surface` and create the device the way
    /// `WasmPlayer.js` does (`requestDevice({ requiredFeatures })`, default limits).
    pub async fn new(
        instance: wgpu::Instance,
        surface: wgpu::Surface<'static>,
    ) -> wasmtime::Result<Self> {
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                force_fallback_adapter: false,
                compatible_surface: Some(&surface),
                apply_limit_buckets: false,
            })
            .await
            .map_err(|e| wasmtime::format_err!("no WebGPU adapter: {e}"))?;
        let info = adapter.get_info();
        tracing::info!(
            "[WebGPU] adapter: {} ({:?}, {})",
            info.name,
            info.backend,
            info.driver
        );
        let have = adapter.features();
        wasmtime::ensure!(
            have.intersects(
                wgpu::Features::TEXTURE_COMPRESSION_BC | wgpu::Features::TEXTURE_COMPRESSION_ETC2
            ),
            "WebGPU requires BC or ETC2 texture compression"
        );
        let features = have & WANTED_FEATURES;
        tracing::info!("[WebGPU] requesting device features: {features:?}");
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("charon"),
                required_features: features,
                required_limits: adapter.limits(),
                ..Default::default()
            })
            .await
            .context("requestDevice")?;
        device.on_uncaptured_error(Arc::new(uncaptured_error));
        let caps = surface.get_capabilities(&adapter);
        let preferred_format = [
            wgpu::TextureFormat::Bgra8Unorm,
            wgpu::TextureFormat::Rgba8Unorm,
        ]
        .into_iter()
        .find(|f| caps.formats.contains(f))
        .context("surface supports neither bgra8unorm nor rgba8unorm")?;
        Ok(Self {
            instance,
            adapter,
            device,
            queue,
            surface,
            preferred_format,
            surface_config: Mutex::new(None),
            adapter_name: info.name,
            adapter_backend: format!("{:?}", info.backend),
            overlay: Mutex::new(None),
            frame_metrics: Mutex::new(overlay::FrameMetrics::default()),
            rss_cache: Mutex::new((0, None)),
        })
    }
}

static ERRORS: AtomicU64 = AtomicU64::new(0);

/// `device.onuncapturederror`: log, rate-limited (a broken pipeline errors every frame).
fn uncaptured_error(e: wgpu::Error) {
    let n = ERRORS.fetch_add(1, Ordering::Relaxed);
    if n < 20 || n.is_power_of_two() {
        tracing::error!("[WebGPU] uncaptured error #{}: {e}", n + 1);
    }
}

/// A wgpu object standing in for a JS `GPU*` object.
#[derive(Debug)]
#[allow(clippy::large_enum_variant)] // one table of mixed objects; passes are short-lived
pub(crate) enum Obj {
    Device,
    Queue,
    Surface,
    Buffer(wgpu::Buffer),
    Texture(wgpu::Texture),
    View(wgpu::TextureView),
    Sampler(wgpu::Sampler),
    BindGroupLayout(wgpu::BindGroupLayout),
    BindGroup(wgpu::BindGroup),
    PipelineLayout(wgpu::PipelineLayout),
    Shader(wgpu::ShaderModule),
    RenderPipeline(wgpu::RenderPipeline),
    ComputePipeline(wgpu::ComputePipeline),
    QuerySet(wgpu::QuerySet),
    Encoder(Option<wgpu::CommandEncoder>),
    CommandBuffer(Option<wgpu::CommandBuffer>),
    RenderPass(Option<wgpu::RenderPass<'static>>),
    ComputePass(Option<wgpu::ComputePass<'static>>),
}

/// Wasm object address → wgpu object (`WebGPU.Internals.jsObjects`).
#[derive(Debug, Default)]
pub(crate) struct Objects {
    pub map: FastMap<Obj>,
    /// Allocations handed out by `getConstMappedRange`, freed on unmap (`bufferOnUnmaps`).
    pub mapped: FastMap<Vec<u32>>,
    /// The device id `emscripten_webgpu_get_device` returns.
    pub device_id: Option<u32>,
}

/// Demand-driven wake-up signal for the `wgpu-poll` thread.
#[derive(Debug, Default)]
struct PollWake {
    seq: Mutex<u64>,
    cv: Condvar,
}

impl PollWake {
    fn notify(&self) {
        let mut s = crate::runtime::Runtime::lock(&self.seq);
        *s = s.wrapping_add(1);
        self.cv.notify_one();
    }
}

/// Renderer state shared by all threads.
#[derive(Debug, Default)]
pub struct GpuState {
    available: AtomicBool,
    gpu: OnceLock<Gpu>,
    pub(crate) objects: Mutex<Objects>,
    /// Where to save periodic captures of the presented frame (`--screenshot`).
    screenshot: OnceLock<PathBuf>,
    /// Whether the `--show-debug` Vello + Parley stats HUD is visible.
    show_debug: AtomicBool,
    /// Stops the poll thread at shutdown.
    stopping: Arc<AtomicBool>,
    /// Wakes the poll thread when GPU work or async maps are submitted.
    poll_wake: Arc<PollWake>,
}

impl GpuState {
    /// Whether a WebGPU device is offered to the engine (`Module.preinitializedWebGPUDevice`).
    pub fn available(&self) -> bool {
        self.available.load(Ordering::Relaxed)
    }

    /// Adapter metadata for `read_host_info_string` (`gpuVendor`, `gpuRenderer`).
    pub fn adapter_info(&self) -> Option<wgpu::AdapterInfo> {
        self.gpu.get().map(|g| g.adapter.get_info())
    }

    /// Wake the `wgpu-poll` thread when async GPU work (submits, `mapAsync`, shaders) is in flight.
    pub(crate) fn notify_poll(&self) {
        self.poll_wake.notify();
    }

    /// Offer `gpu` to the engine. Call before the engine starts.
    pub fn install(&self, gpu: Gpu) {
        if self.gpu.set(gpu).is_ok() {
            let device = self.gpu.get().map(|g| g.device.clone());
            // wgpu runs map/work-done callbacks from `poll`; the browser does it from its event
            // loop. Sleep when idle and poll promptly while submissions/maps are in flight.
            if let Some(device) = device {
                let stopping = Arc::clone(&self.stopping);
                let wake = Arc::clone(&self.poll_wake);
                let _ = std::thread::Builder::new()
                    .name("wgpu-poll".into())
                    .spawn(move || {
                        let mut seen = 0u64;
                        while !stopping.load(Ordering::Relaxed) {
                            let status = device.poll(wgpu::PollType::Poll);
                            let busy = matches!(status, Ok(wgpu::PollStatus::Poll));
                            if busy {
                                std::thread::sleep(std::time::Duration::from_millis(1));
                                continue;
                            }
                            let mut s = crate::runtime::Runtime::lock(&wake.seq);
                            if *s == seen && !stopping.load(Ordering::Relaxed) {
                                s = wake
                                    .cv
                                    .wait_timeout(s, std::time::Duration::from_millis(50))
                                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                                    .0;
                            }
                            seen = *s;
                        }
                    });
            }
            self.available.store(true, Ordering::SeqCst);
        }
    }

    /// Save the presented frame to `path` every couple of seconds.
    pub fn set_screenshot(&self, path: PathBuf) {
        let _ = self.screenshot.set(path);
    }

    /// Show or hide the Vello + Parley debug stats HUD (`--show-debug`).
    pub fn set_show_debug(&self, show: bool) {
        self.show_debug.store(show, Ordering::Relaxed);
    }

    /// Whether the debug stats HUD is currently enabled.
    pub fn show_debug(&self) -> bool {
        self.show_debug.load(Ordering::Relaxed)
    }

    pub(crate) fn screenshot_path(&self) -> Option<&Path> {
        self.screenshot.get().map(PathBuf::as_path)
    }

    /// Stop background GPU work before the process exits.
    pub fn shutdown(&self) {
        self.stopping.store(true, Ordering::SeqCst);
        self.poll_wake.notify();
    }

    pub(crate) fn gpu(&self) -> wasmtime::Result<&Gpu> {
        self.gpu.get().context("WebGPU used without a device")
    }

    pub(crate) fn lock(&self) -> std::sync::MutexGuard<'_, Objects> {
        crate::runtime::Runtime::lock(&self.objects)
    }
}

/// Copy `tex` (a presented frame) back to the CPU and write it to `path` as PNG.
pub(crate) fn capture(gpu: &Gpu, tex: &wgpu::Texture, path: &Path) -> wasmtime::Result<()> {
    let (w, h) = (tex.width(), tex.height());
    let bpr =
        (w * 4).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let buf = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("charon screenshot"),
        size: u64::from(bpr) * u64::from(h),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut enc = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    enc.copy_texture_to_buffer(
        tex.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buf,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bpr),
                rows_per_image: None,
            },
        },
        wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
    );
    gpu.queue.submit([enc.finish()]);
    let slice = buf.slice(..);
    slice.map_async(wgpu::MapMode::Read, |_| {});
    gpu.device
        .poll(wgpu::PollType::wait_indefinitely())
        .map_err(|e| wasmtime::format_err!("waiting for screenshot: {e}"))?;
    let bgra = matches!(
        tex.format(),
        wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb
    );
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    {
        let data = slice
            .get_mapped_range()
            .map_err(|e| wasmtime::format_err!("mapping screenshot: {e}"))?;
        for row in data.chunks(bpr as usize).take(h as usize) {
            for px in row[..(w * 4) as usize].as_chunks::<4>().0 {
                if bgra {
                    rgba.extend_from_slice(&[px[2], px[1], px[0], 255]);
                } else {
                    rgba.extend_from_slice(&[px[0], px[1], px[2], 255]);
                }
            }
        }
    }
    buf.unmap();
    let tmp = path.with_extension("tmp");
    {
        let file = std::io::BufWriter::new(std::fs::File::create(&tmp)?);
        let mut enc = png::Encoder::new(file, w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header()
            .map_err(|e| wasmtime::format_err!("png: {e}"))?
            .write_image_data(&rgba)
            .map_err(|e| wasmtime::format_err!("png: {e}"))?;
    }
    std::fs::rename(&tmp, path)?;
    Ok(())
}
