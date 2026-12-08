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
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, mpsc};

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
        let x = u64::from(i).wrapping_mul(0x517c_c1b7_2722_0a95);
        self.0 = x ^ (x >> 32);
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

/// Size of each persistent host staging buffer chunk (4 MiB).
const UPLOAD_CHUNK_SIZE: u64 = 4 * 1024 * 1024;
/// Maximum number of idle mapped staging chunks retained between frames (64 MiB max).
const MAX_FREE_CHUNKS: usize = 16;

/// Persistently mapped 4 MiB host-visible staging chunk.
///
/// Mapping once on acquisition eliminates per-call `get_mapped_range_mut()` locking in `wgpu-core`
/// (which was previously called >1.5M times in 34s on `town`), while writing straight into the
/// mapped slice avoids an extra CPU copy and keeps `wgpu-submit` free of `wgpu-core` lock
/// contention with `create_bind_group`.
struct UploadChunk {
    buf: wgpu::Buffer,
    view: Option<wgpu::BufferViewMut>,
    offset: u64,
}

impl std::fmt::Debug for UploadChunk {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UploadChunk")
            .field("offset", &self.offset)
            .finish_non_exhaustive()
    }
}

/// Coalesced copy operation recorded on the render thread and encoded once per submit batch.
#[derive(Debug)]
enum UploadOp {
    CopyBuf {
        src: wgpu::Buffer,
        src_off: u64,
        dst: wgpu::Buffer,
        dst_off: u64,
        len: u64,
    },
    CopyTex {
        src: wgpu::Buffer,
        src_off: u64,
        bytes_per_row: Option<u32>,
        rows_per_image: Option<u32>,
        dst_tex: wgpu::Texture,
        mip_level: u32,
        origin: wgpu::Origin3d,
        aspect: wgpu::TextureAspect,
        ext: wgpu::Extent3d,
    },
}

/// Persistently mapped, write-coalescing staging ring for `queue.writeBuffer` / `writeTexture`.
#[derive(Debug, Default)]
pub(crate) struct UploadRing {
    active: Option<UploadChunk>,
    closed: Vec<wgpu::Buffer>,
    ops: Vec<UploadOp>,
    free_gpu: Arc<Mutex<Vec<wgpu::Buffer>>>,
}

/// Finished upload `CommandBuffer` + staging chunks to remap asynchronously after `queue.submit`.
pub(crate) struct PendingUploads {
    cb: wgpu::CommandBuffer,
    chunks: Vec<wgpu::Buffer>,
    free_gpu: Arc<Mutex<Vec<wgpu::Buffer>>>,
}

pub(crate) struct PendingRecycle {
    chunks: Vec<wgpu::Buffer>,
    free_gpu: Arc<Mutex<Vec<wgpu::Buffer>>>,
}

impl PendingUploads {
    pub(crate) fn finish(self, _device: &wgpu::Device) -> (wgpu::CommandBuffer, PendingRecycle) {
        (
            self.cb,
            PendingRecycle {
                chunks: self.chunks,
                free_gpu: self.free_gpu,
            },
        )
    }
}

impl PendingRecycle {
    /// Request async write-remapping of the submitted staging chunks so they return to the ring
    /// on the next `device.poll`. Call immediately *after* `queue.submit`.
    pub(crate) fn recycle(self) {
        for buf in self.chunks {
            let free = Arc::clone(&self.free_gpu);
            let b = buf.clone();
            buf.slice(..).map_async(wgpu::MapMode::Write, move |res| {
                if res.is_ok() {
                    let mut guard = crate::runtime::Runtime::lock(&free);
                    if guard.len() < MAX_FREE_CHUNKS {
                        guard.push(b);
                    }
                }
            });
        }
    }
}

#[inline]
const fn align_up(v: u64, align: u64) -> u64 {
    (v + align - 1) & !(align - 1)
}

impl UploadRing {
    fn acquire_chunk(&self, device: &wgpu::Device) -> UploadChunk {
        let buf = crate::runtime::Runtime::lock(&self.free_gpu)
            .pop()
            .unwrap_or_else(|| {
                device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("charon-upload-ring"),
                    size: UPLOAD_CHUNK_SIZE,
                    usage: wgpu::BufferUsages::MAP_WRITE | wgpu::BufferUsages::COPY_SRC,
                    mapped_at_creation: true,
                })
            });
        let view = buf.slice(..).get_mapped_range_mut().ok();
        UploadChunk {
            buf,
            view,
            offset: 0,
        }
    }

    fn close_active(&mut self) {
        if let Some(mut chunk) = self.active.take() {
            drop(chunk.view.take());
            if chunk.offset > 0 {
                chunk.buf.unmap();
                self.closed.push(chunk.buf);
            } else {
                let mut g = crate::runtime::Runtime::lock(&self.free_gpu);
                if g.len() < MAX_FREE_CHUNKS {
                    g.push(chunk.buf);
                }
            }
        }
    }

    /// Stage `size` bytes from wasm memory `src_addr` directly into the persistently mapped active
    /// staging chunk and record (or coalesce) a `copy_buffer_to_buffer`.
    pub(crate) fn write_buffer(
        &mut self,
        device: &wgpu::Device,
        mem: crate::mem::Mem,
        dst: &wgpu::Buffer,
        dst_off: u64,
        src_addr: u32,
        size: u32,
    ) -> wasmtime::Result<()> {
        let len = u64::from(size);
        let n = size as usize;
        if len > UPLOAD_CHUNK_SIZE {
            let padded = align_up(len, wgpu::MAP_ALIGNMENT);
            let buf = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("charon-upload-oversize"),
                size: padded,
                usage: wgpu::BufferUsages::MAP_WRITE | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: true,
            });
            let mapped_len = align_up(len, wgpu::COPY_BUFFER_ALIGNMENT);
            if let Ok(mut view) = buf.slice(..mapped_len).get_mapped_range_mut() {
                mem.read_into_buffer_view_at(src_addr, &mut view, 0, n)?;
            }
            buf.unmap();
            self.ops.push(UploadOp::CopyBuf {
                src: buf,
                src_off: 0,
                dst: dst.clone(),
                dst_off,
                len,
            });
            return Ok(());
        }

        // Fast path: coalesce contiguous writes to the same destination buffer into a single span
        // (avoids redundant Arc clones and Vulkan copy_buffer_to_buffer commands).
        if let Some(chunk) = self.active.as_mut()
            && chunk.offset + len <= UPLOAD_CHUNK_SIZE
            && let Some(UploadOp::CopyBuf {
                src: prev_src,
                src_off: prev_src_off,
                dst: prev_dst,
                dst_off: prev_off,
                len: prev_len,
            }) = self.ops.last_mut()
            && prev_dst == dst
            && *prev_off + *prev_len == dst_off
            && *prev_src == chunk.buf
            && *prev_src_off + *prev_len == chunk.offset
        {
            let start = chunk.offset;
            if let Some(view) = chunk.view.as_mut() {
                mem.read_into_buffer_view_at(src_addr, view, start as usize, n)?;
            } else {
                let mapped_len = align_up(len, wgpu::COPY_BUFFER_ALIGNMENT);
                let mut view = chunk
                    .buf
                    .slice(start..start + mapped_len)
                    .get_mapped_range_mut()
                    .map_err(|e| wasmtime::format_err!("upload map range: {e}"))?;
                mem.read_into_buffer_view_at(src_addr, &mut view, 0, n)?;
            }
            chunk.offset = start + len;
            *prev_len += len;
            return Ok(());
        }

        let need_new = match &self.active {
            Some(c) => align_up(c.offset, wgpu::COPY_BUFFER_ALIGNMENT) + len > UPLOAD_CHUNK_SIZE,
            None => true,
        };
        if need_new {
            self.close_active();
            self.active = Some(self.acquire_chunk(device));
        }
        let chunk = self
            .active
            .as_mut()
            .unwrap_or_else(|| unreachable!("active chunk exists"));
        let start = align_up(chunk.offset, wgpu::COPY_BUFFER_ALIGNMENT);
        if let Some(view) = chunk.view.as_mut() {
            mem.read_into_buffer_view_at(src_addr, view, start as usize, n)?;
        } else {
            let mapped_len = align_up(len, wgpu::COPY_BUFFER_ALIGNMENT);
            let mut view = chunk
                .buf
                .slice(start..start + mapped_len)
                .get_mapped_range_mut()
                .map_err(|e| wasmtime::format_err!("upload map range: {e}"))?;
            mem.read_into_buffer_view_at(src_addr, &mut view, 0, n)?;
        }
        chunk.offset = start + len;
        self.ops.push(UploadOp::CopyBuf {
            src: chunk.buf.clone(),
            src_off: start,
            dst: dst.clone(),
            dst_off,
            len,
        });
        Ok(())
    }

    /// Stage an aligned texture upload directly into the persistently mapped staging chunk.
    /// Returns `Ok(false)` when `bytes_per_row` requires row padding (caller falls back to
    /// `SubmitJob::WriteTexture`).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn try_write_texture(
        &mut self,
        device: &wgpu::Device,
        mem: crate::mem::Mem,
        dst: wgpu::TexelCopyTextureInfo<'_>,
        src_addr: u32,
        size: u32,
        layout: wgpu::TexelCopyBufferLayout,
        ext: wgpu::Extent3d,
    ) -> wasmtime::Result<bool> {
        let single_row = ext.height <= 1 && ext.depth_or_array_layers <= 1;
        let aligned_bpr = match layout.bytes_per_row {
            None => single_row,
            Some(bpr) => bpr.is_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT),
        };
        if !aligned_bpr || size == 0 {
            return Ok(false);
        }
        let data_off = layout.offset;
        let Some(copy_len) = u64::from(size).checked_sub(data_off) else {
            return Ok(false);
        };
        let Some(src_start) = u32::try_from(data_off)
            .ok()
            .and_then(|o| src_addr.checked_add(o))
        else {
            return Ok(false);
        };
        if copy_len > UPLOAD_CHUNK_SIZE {
            return Ok(false);
        }
        let need_new = match &self.active {
            Some(c) => align_up(c.offset, 512) + copy_len > UPLOAD_CHUNK_SIZE,
            None => true,
        };
        if need_new {
            self.close_active();
            self.active = Some(self.acquire_chunk(device));
        }
        let chunk = self
            .active
            .as_mut()
            .unwrap_or_else(|| unreachable!("active chunk exists"));
        let start = align_up(chunk.offset, 512);
        let n = copy_len as usize;
        if let Some(view) = chunk.view.as_mut() {
            mem.read_into_buffer_view_at(src_start, view, start as usize, n)?;
        } else {
            let mapped_len = align_up(copy_len, wgpu::COPY_BUFFER_ALIGNMENT);
            let mut view = chunk
                .buf
                .slice(start..start + mapped_len)
                .get_mapped_range_mut()
                .map_err(|e| wasmtime::format_err!("upload tex map range: {e}"))?;
            mem.read_into_buffer_view_at(src_start, &mut view, 0, n)?;
        }
        chunk.offset = start + copy_len;
        self.ops.push(UploadOp::CopyTex {
            src: chunk.buf.clone(),
            src_off: start,
            bytes_per_row: layout.bytes_per_row,
            rows_per_image: layout.rows_per_image,
            dst_tex: dst.texture.clone(),
            mip_level: dst.mip_level,
            origin: dst.origin,
            aspect: dst.aspect,
            ext,
        });
        Ok(true)
    }

    /// Unmap staged chunks, encode all coalesced copies into one `CommandBuffer` on the render
    /// thread (avoiding `wgpu-core` lock contention with `create_bind_group` on `wgpu-submit`),
    /// and return it for FIFO submission.
    pub(crate) fn take_pending(&mut self, device: &wgpu::Device) -> Option<PendingUploads> {
        if self.ops.is_empty() {
            return None;
        }
        self.close_active();
        let chunks = std::mem::take(&mut self.closed);
        let ops = std::mem::take(&mut self.ops);
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("charon-upload"),
        });
        for op in ops {
            match op {
                UploadOp::CopyBuf {
                    src,
                    src_off,
                    dst,
                    dst_off,
                    len,
                } => {
                    enc.copy_buffer_to_buffer(&src, src_off, &dst, dst_off, len);
                }
                UploadOp::CopyTex {
                    src,
                    src_off,
                    bytes_per_row,
                    rows_per_image,
                    dst_tex,
                    mip_level,
                    origin,
                    aspect,
                    ext,
                } => {
                    enc.copy_buffer_to_texture(
                        wgpu::TexelCopyBufferInfo {
                            buffer: &src,
                            layout: wgpu::TexelCopyBufferLayout {
                                offset: src_off,
                                bytes_per_row,
                                rows_per_image,
                            },
                        },
                        wgpu::TexelCopyTextureInfo {
                            texture: &dst_tex,
                            mip_level,
                            origin,
                            aspect,
                        },
                        ext,
                    );
                }
            }
        }
        Some(PendingUploads {
            cb: enc.finish(),
            chunks,
            free_gpu: Arc::clone(&self.free_gpu),
        })
    }
}

/// Command buffer whose `CommandEncoder::finish()` is deferred to the `wgpu-submit` thread so the
/// engine render thread does not pay synchronous Vulkan command-buffer recording overhead.
#[derive(Debug)]
pub(crate) enum DeferredCommandBuffer {
    Encoder(wgpu::CommandEncoder),
    #[allow(dead_code)]
    Buffer(wgpu::CommandBuffer),
}

impl DeferredCommandBuffer {
    pub(crate) fn finish(self) -> wgpu::CommandBuffer {
        match self {
            Self::Encoder(e) => e.finish(),
            Self::Buffer(b) => b,
        }
    }
}

/// A wgpu object standing in for a JS `GPU*` object.
///
/// Short-lived open encoders and passes live in separate fields on [`Objects`] so `Obj` stays
/// compact and pass methods can borrow resources from `Objects::map` with zero `Arc` clones.
#[derive(Debug)]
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
    CommandBuffer(Option<DeferredCommandBuffer>),
}

/// Wasm object address → wgpu object (`WebGPU.Internals.jsObjects`).
#[derive(Debug, Default)]
pub(crate) struct Objects {
    pub map: FastMap<Obj>,
    /// Fast-path slot for the single open render pass (99.9% of frames have ≤ 1 open at once).
    pub active_rp: Option<(u32, wgpu::RenderPass<'static>)>,
    pub render_passes: FastMap<wgpu::RenderPass<'static>>,
    /// Fast-path slot for the single open compute pass.
    pub active_cp: Option<(u32, wgpu::ComputePass<'static>)>,
    pub compute_passes: FastMap<wgpu::ComputePass<'static>>,
    /// Open command encoders (split out of `map` so copy/begin_pass can borrow `map`).
    pub encoders: FastMap<wgpu::CommandEncoder>,
    /// Persistent host upload staging ring.
    pub upload: UploadRing,
    /// Allocations handed out by `getConstMappedRange`, freed on unmap (`bufferOnUnmaps`).
    pub mapped: FastMap<Vec<u32>>,
    /// The device id `emscripten_webgpu_get_device` returns.
    pub device_id: Option<u32>,
}

impl Objects {
    #[inline]
    pub(crate) fn insert_rp(&mut self, id: u32, pass: wgpu::RenderPass<'static>) {
        if self.active_rp.is_none() {
            self.active_rp = Some((id, pass));
        } else {
            self.render_passes.insert(id, pass);
        }
    }

    #[inline]
    pub(crate) fn end_rp(&mut self, id: u32) {
        if self.active_rp.as_ref().is_some_and(|(aid, _)| *aid == id) {
            self.active_rp = None;
        } else {
            self.render_passes.remove(&id);
        }
    }

    #[inline]
    pub(crate) fn insert_cp(&mut self, id: u32, pass: wgpu::ComputePass<'static>) {
        if self.active_cp.is_none() {
            self.active_cp = Some((id, pass));
        } else {
            self.compute_passes.insert(id, pass);
        }
    }

    #[inline]
    pub(crate) fn end_cp(&mut self, id: u32) {
        if self.active_cp.as_ref().is_some_and(|(aid, _)| *aid == id) {
            self.active_cp = None;
        } else {
            self.compute_passes.remove(&id);
        }
    }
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

/// Work item executed in strict FIFO WebGPU queue order on the dedicated `wgpu-submit` thread.
pub(crate) enum SubmitJob {
    QueueSubmit {
        pending: Option<PendingUploads>,
        bufs: Vec<DeferredCommandBuffer>,
    },
    WriteTexture {
        pending: Option<PendingUploads>,
        tex: wgpu::Texture,
        mip_level: u32,
        origin: wgpu::Origin3d,
        aspect: wgpu::TextureAspect,
        bytes: Vec<u8>,
        layout: wgpu::TexelCopyBufferLayout,
        ext: wgpu::Extent3d,
    },
    MapAsync {
        pending: Option<PendingUploads>,
        buf: wgpu::Buffer,
        start: u64,
        end: u64,
        mode: wgpu::MapMode,
        callback: Box<dyn FnOnce(Result<(), wgpu::BufferAsyncError>) + Send>,
    },
    Present {
        rt: &'static crate::Runtime,
        src: wgpu::Texture,
        cb: Option<DeferredCommandBuffer>,
        pending: Option<PendingUploads>,
        frame_num: u64,
        text_box: Option<crate::text_input::OverlaySnapshot>,
        show_debug: bool,
        screenshot: Option<PathBuf>,
    },
    Barrier(mpsc::SyncSender<()>),
}

/// 1-frame-in-flight throttle for `Present` jobs so frame N+1 overlaps with frame N's
/// `CommandEncoder::finish()` + `queue.submit()` + `queue.present()` without unbounded latency.
#[derive(Debug, Default)]
struct PresentThrottle {
    in_flight: Mutex<u32>,
    cv: Condvar,
}

impl PresentThrottle {
    fn acquire(&self) {
        let mut n = crate::runtime::Runtime::lock(&self.in_flight);
        while *n >= 1 {
            n = self
                .cv
                .wait(n)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        *n += 1;
    }

    fn release(&self) {
        let mut n = crate::runtime::Runtime::lock(&self.in_flight);
        *n = n.saturating_sub(1);
        self.cv.notify_one();
    }
}

/// Renderer state shared by all threads.
#[derive(Debug, Default)]
pub struct GpuState {
    available: AtomicBool,
    gpu: OnceLock<Arc<Gpu>>,
    submit_tx: OnceLock<mpsc::Sender<SubmitJob>>,
    present_throttle: Arc<PresentThrottle>,
    pub(crate) objects: Mutex<Objects>,
    /// Where to save periodic captures of the presented frame (`--screenshot`).
    screenshot: OnceLock<PathBuf>,
    /// Whether the `--show-debug` Vello + Parley stats HUD is visible.
    show_debug: AtomicBool,
    /// Whether WebGPU debug group markers (`pushDebugGroup`/`popDebugGroup`) are forwarded.
    debug_groups: AtomicBool,
    /// Number of in-flight `mapAsync` calls; `wgpu-poll` sleeps unless this is > 0.
    pending_maps: Arc<AtomicU32>,
    /// Stops the poll thread at shutdown.
    stopping: Arc<AtomicBool>,
    /// Wakes the poll thread when a `mapAsync` call starts or shutdown is requested.
    poll_wake: Arc<PollWake>,
}

fn run_submit_job(gpu: &Gpu, job: SubmitJob, throttle: &PresentThrottle) {
    match job {
        SubmitJob::QueueSubmit { pending, bufs } => {
            let _span =
                tracing::trace_span!(target: "charon::prof", "queue_submit", n = bufs.len())
                    .entered();
            let mut all = Vec::with_capacity(bufs.len() + usize::from(pending.is_some()));
            let recycle = pending.map(|p| {
                let (cb, rec) = p.finish(&gpu.device);
                all.push(cb);
                rec
            });
            for b in bufs {
                all.push(b.finish());
            }
            gpu.queue.submit(all);
            if let Some(rec) = recycle {
                rec.recycle();
            }
        }
        SubmitJob::WriteTexture {
            pending,
            tex,
            mip_level,
            origin,
            aspect,
            bytes,
            layout,
            ext,
        } => {
            if let Some(p) = pending {
                let (cb, rec) = p.finish(&gpu.device);
                gpu.queue.submit([cb]);
                rec.recycle();
            }
            let dst = wgpu::TexelCopyTextureInfo {
                texture: &tex,
                mip_level,
                origin,
                aspect,
            };
            gpu.queue.write_texture(dst, &bytes, layout, ext);
        }
        SubmitJob::MapAsync {
            pending,
            buf,
            start,
            end,
            mode,
            callback,
        } => {
            if let Some(p) = pending {
                let (cb, rec) = p.finish(&gpu.device);
                gpu.queue.submit([cb]);
                rec.recycle();
            }
            buf.slice(start..end).map_async(mode, callback);
        }
        SubmitJob::Present {
            rt,
            src,
            cb,
            pending,
            frame_num,
            text_box,
            show_debug,
            screenshot,
        } => {
            let res = std::panic::catch_unwind(AssertUnwindSafe(|| {
                run_present_job(
                    gpu,
                    rt,
                    &src,
                    cb,
                    pending,
                    frame_num,
                    text_box.as_ref(),
                    show_debug,
                    screenshot.as_deref(),
                );
            }));
            throttle.release();
            if let Err(p) = res {
                let msg = p
                    .downcast_ref::<String>()
                    .map(String::as_str)
                    .or_else(|| p.downcast_ref::<&str>().copied())
                    .unwrap_or("panic");
                tracing::warn!("[WebGPU] async present panicked: {msg}");
            }
        }
        SubmitJob::Barrier(ack) => {
            let _ = ack.send(());
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_present_job(
    gpu: &Gpu,
    rt: &'static crate::Runtime,
    src: &wgpu::Texture,
    cb: Option<DeferredCommandBuffer>,
    pending: Option<PendingUploads>,
    n: u64,
    text_box: Option<&crate::text_input::OverlaySnapshot>,
    show_debug: bool,
    screenshot: Option<&Path>,
) {
    let frame = match gpu.surface.get_current_texture() {
        wgpu::CurrentSurfaceTexture::Success(t) | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
        wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
            submit_pending_and_cb(gpu, pending, cb);
            if let Some(cfg) = crate::runtime::Runtime::lock(&gpu.surface_config).as_ref() {
                gpu.surface.configure(&gpu.device, cfg);
            }
            return;
        }
        other => {
            submit_pending_and_cb(gpu, pending, cb);
            tracing::debug!("[WebGPU] no surface texture this frame: {other:?}");
            return;
        }
    };
    let mut enc = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    let size = wgpu::Extent3d {
        width: src.width().min(frame.texture.width()),
        height: src.height().min(frame.texture.height()),
        depth_or_array_layers: 1,
    };
    enc.copy_texture_to_texture(src.as_image_copy(), frame.texture.as_image_copy(), size);
    let debug = show_debug.then(|| {
        overlay::DebugSnapshot::collect(
            rt,
            gpu,
            n + 1,
            (frame.texture.width(), frame.texture.height()),
        )
    });
    if text_box.is_some() || debug.is_some() {
        let mut guard = crate::runtime::Runtime::lock(&gpu.overlay);
        let fmt = frame.texture.format();
        let ov = match guard.as_mut() {
            Some(o) if o.format() == fmt => o,
            _ => guard.insert(overlay::OverlayRenderer::new(&gpu.device, fmt)),
        };
        ov.register_fonts(rt.text_input.take_loaded_fonts());
        ov.draw(
            &gpu.device,
            &gpu.queue,
            &mut enc,
            &frame.texture,
            text_box,
            debug.as_ref(),
        );
    }
    let copy_cb = enc.finish();
    match (pending, cb) {
        (Some(pending), Some(frame_cb)) => {
            let (upload_cb, recycle) = pending.finish(&gpu.device);
            let frame_cb = frame_cb.finish();
            gpu.queue.submit([upload_cb, frame_cb, copy_cb]);
            recycle.recycle();
        }
        (Some(pending), None) => {
            let (upload_cb, recycle) = pending.finish(&gpu.device);
            gpu.queue.submit([upload_cb, copy_cb]);
            recycle.recycle();
        }
        (None, Some(frame_cb)) => {
            let frame_cb = frame_cb.finish();
            gpu.queue.submit([frame_cb, copy_cb]);
        }
        (None, None) => {
            gpu.queue.submit([copy_cb]);
        }
    }
    if let Some(path) = screenshot {
        let cap_tex = if frame
            .texture
            .usage()
            .contains(wgpu::TextureUsages::COPY_SRC)
        {
            &frame.texture
        } else {
            src
        };
        match capture(gpu, cap_tex, path) {
            Ok(()) => tracing::debug!("[WebGPU] frame {n} saved to {}", path.display()),
            Err(e) => tracing::warn!("[WebGPU] screenshot failed: {e:#}"),
        }
    }
    {
        let _span = tracing::trace_span!(target: "charon::prof", "present").entered();
        gpu.queue.present(frame);
    }
    let _ = gpu.device.poll(wgpu::PollType::Poll);
    crate::timeline::frame();
    crate::prof::frame_mark();
    if n == 0 {
        tracing::info!(
            "[WebGPU] first frame presented ({}x{})",
            size.width,
            size.height
        );
        crate::status::record_first_frame(size.width, size.height);
    } else if (n + 1).is_power_of_two() && n >= 63 {
        tracing::info!("[WebGPU] {} frames presented", n + 1);
    }
}

fn submit_pending_and_cb(
    gpu: &Gpu,
    pending: Option<PendingUploads>,
    cb: Option<DeferredCommandBuffer>,
) {
    match (pending, cb) {
        (Some(pending), Some(cb)) => {
            let (upload_cb, recycle) = pending.finish(&gpu.device);
            gpu.queue.submit([upload_cb, cb.finish()]);
            recycle.recycle();
        }
        (Some(pending), None) => {
            let (upload_cb, recycle) = pending.finish(&gpu.device);
            gpu.queue.submit([upload_cb]);
            recycle.recycle();
        }
        (None, Some(cb)) => {
            gpu.queue.submit([cb.finish()]);
        }
        (None, None) => {}
    }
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

    /// Forward `pushDebugGroup`/`popDebugGroup` markers to `wgpu` (`--gpu-debug-groups`).
    pub fn set_debug_groups(&self, enabled: bool) {
        self.debug_groups.store(enabled, Ordering::Relaxed);
    }

    /// Whether WebGPU debug groups are enabled.
    #[inline]
    pub fn debug_groups(&self) -> bool {
        self.debug_groups.load(Ordering::Relaxed)
    }

    /// Track an in-flight `buffer.mapAsync` and wake `wgpu-poll`.
    pub(crate) fn map_async_started(&self) {
        self.pending_maps.fetch_add(1, Ordering::Release);
        self.poll_wake.notify();
    }

    /// Mark an in-flight `buffer.mapAsync` as completed.
    pub(crate) fn map_async_finished(&self) {
        self.pending_maps.fetch_sub(1, Ordering::Release);
    }

    /// Enqueue a FIFO job onto the `wgpu-submit` thread.
    pub(crate) fn send_submit(&self, job: SubmitJob) -> wasmtime::Result<()> {
        let tx = self
            .submit_tx
            .get()
            .context("wgpu-submit worker not started")?;
        tx.send(job)
            .map_err(|_| wasmtime::format_err!("wgpu-submit worker exited"))
    }

    /// Enqueue a `Present` job, throttling to at most 1 frame in flight on `wgpu-submit`.
    pub(crate) fn send_present(&self, job: SubmitJob) -> wasmtime::Result<()> {
        self.present_throttle.acquire();
        if let Err(e) = self.send_submit(job) {
            self.present_throttle.release();
            return Err(e);
        }
        Ok(())
    }

    /// Wait until all previously queued `wgpu-submit` jobs have completed.
    pub(crate) fn flush_submit(&self) {
        if let Some(tx) = self.submit_tx.get() {
            let (ack_tx, ack_rx) = mpsc::sync_channel(1);
            if tx.send(SubmitJob::Barrier(ack_tx)).is_ok() {
                let _ = ack_rx.recv();
            }
        }
    }

    /// Offer `gpu` to the engine. Call before the engine starts.
    pub fn install(&self, gpu: Gpu) {
        let gpu = Arc::new(gpu);
        if self.gpu.set(Arc::clone(&gpu)).is_ok() {
            let (tx, rx) = mpsc::channel::<SubmitJob>();
            let _ = self.submit_tx.set(tx);
            let submit_gpu = Arc::clone(&gpu);
            let throttle = Arc::clone(&self.present_throttle);
            let _ = std::thread::Builder::new()
                .name("wgpu-submit".into())
                .spawn(move || {
                    while let Ok(job) = rx.recv() {
                        let is_present = matches!(job, SubmitJob::Present { .. });
                        let res = std::panic::catch_unwind(AssertUnwindSafe(|| {
                            run_submit_job(&submit_gpu, job, &throttle);
                        }));
                        if let Err(p) = res {
                            if is_present {
                                throttle.release();
                            }
                            let msg = p
                                .downcast_ref::<String>()
                                .map(String::as_str)
                                .or_else(|| p.downcast_ref::<&str>().copied())
                                .unwrap_or("panic");
                            tracing::warn!("[WebGPU] wgpu-submit job panicked: {msg}");
                        }
                    }
                });

            let device = gpu.device.clone();
            // Routine resource/upload-ring polling happens once per frame on `wgpu-submit` right
            // after `queue.present`. This background thread stays asleep unless a `buffer.mapAsync`
            // is in flight, then blocks on `PollType::Wait` instead of spinning every 1 ms.
            let stopping = Arc::clone(&self.stopping);
            let wake = Arc::clone(&self.poll_wake);
            let pending_maps = Arc::clone(&self.pending_maps);
            let _ = std::thread::Builder::new()
                .name("wgpu-poll".into())
                .spawn(move || {
                    let mut seen = 0u64;
                    while !stopping.load(Ordering::Relaxed) {
                        if pending_maps.load(Ordering::Acquire) > 0 {
                            let _ = device.poll(wgpu::PollType::Wait {
                                submission_index: None,
                                timeout: Some(std::time::Duration::from_millis(50)),
                            });
                            continue;
                        }
                        let mut s = crate::runtime::Runtime::lock(&wake.seq);
                        while *s == seen
                            && pending_maps.load(Ordering::Acquire) == 0
                            && !stopping.load(Ordering::Relaxed)
                        {
                            s = wake
                                .cv
                                .wait(s)
                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                        }
                        seen = *s;
                    }
                });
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
        self.flush_submit();
        self.stopping.store(true, Ordering::SeqCst);
        self.poll_wake.notify();
    }

    pub(crate) fn gpu(&self) -> wasmtime::Result<&Gpu> {
        self.gpu
            .get()
            .map(Arc::as_ref)
            .context("WebGPU used without a device")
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
