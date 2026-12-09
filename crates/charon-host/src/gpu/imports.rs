//! The WebGPU imports, ported from the glue (`WebClient.js`, `WebGPU.*` / `wgpu*` functions).
//! Struct offsets are the glue's (wasm32 `webgpu.h` layouts).
//!
//! WebGPU reports errors through the device, not exceptions, so a failing import logs and returns
//! a zero value instead of trapping (`soft`). wgpu panics on some misuse; those are caught too.

// Parameter names mirror the WebGPU API (x, y, w, h, ...).
#![allow(clippy::many_single_char_names)]

use std::num::NonZeroU64;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicU64, Ordering};

use wasmtime::bail;
use wasmtime::error::Context as _;

use super::enums as e;
use super::{DeferredCommandBuffer, Obj, Objects, SubmitJob};
use crate::backend::{AsHostCx, HostCx, WasmFunc, get_export_typed};
use crate::imports::Reg;
use crate::mem::Mem;
use crate::runtime::{handle_call, host_alloc_cstr, host_free, host_malloc};

type R<T> = wasmtime::Result<T>;
type C<'a> = HostCx<'a>;

const UNDEFINED_U32: u32 = u32::MAX;
const WHOLE_SIZE: u64 = u64::MAX;

static FAILURES: AtomicU64 = AtomicU64::new(0);

/// Run an import body; on error or panic log (rate-limited) and return the zero value.
fn soft<T: Default>(name: &str, f: impl FnOnce() -> R<T>) -> R<T> {
    let r = match std::panic::catch_unwind(AssertUnwindSafe(f)) {
        Ok(r) => r,
        Err(p) => {
            let msg = p
                .downcast_ref::<String>()
                .map(String::as_str)
                .or_else(|| p.downcast_ref::<&str>().copied())
                .unwrap_or("panic");
            Err(wasmtime::format_err!("wgpu panicked: {msg}"))
        }
    };
    r.or_else(|e| {
        let n = FAILURES.fetch_add(1, Ordering::Relaxed);
        if n < 30 || n.is_power_of_two() {
            tracing::warn!("[WebGPU] {name} failed (#{}): {e:#}", n + 1);
        }
        Ok(T::default())
    })
}

macro_rules! gimp {
    ($r:expr, $name:literal, $f:ident ($($a:ident : $t:ty),*) $(-> $ret:ty)?) => {
        $crate::imp!($r, $name, |c $(, $a: $t)*| $(-> $ret)? {
            soft($name, || $f(&mut c $(, $a)*))
        });
    };
}

/// Borrow the wgpu object behind `id` from `map` without cloning its `Arc`.
macro_rules! obj_ref {
    ($map:expr, $id:expr, $v:ident) => {
        match $map.get(&$id) {
            Some(Obj::$v(x)) => x,
            _ => bail!("{:#x} is not a live {}", $id, stringify!($v)),
        }
    };
}

/// `Some(&T)` or `None` for id 0, borrowing from `map` without cloning.
macro_rules! opt_obj_ref {
    ($map:expr, $id:expr, $v:ident) => {
        if $id == 0 {
            None
        } else {
            Some(obj_ref!($map, $id, $v))
        }
    };
}

/// Clone of the wgpu object behind `id`.
macro_rules! obj {
    ($o:expr, $id:expr, $v:ident) => {
        obj_ref!($o.map, $id, $v).clone()
    };
}

/// `Some(clone)` or `None` for id 0.
macro_rules! opt_obj {
    ($o:expr, $id:expr, $v:ident) => {
        if $id == 0 {
            None
        } else {
            Some(obj!($o, $id, $v))
        }
    };
}

/// Run `$body` with `$x` bound to the open `RenderPass` behind `id` (disjoint from `$o.map`).
macro_rules! with_rp {
    ($o:expr, $id:expr, |$x:ident| $body:expr) => {
        if let Some((aid, $x)) = $o.active_rp.as_mut()
            && *aid == $id
        {
            $body
        } else if let Some($x) = $o.render_passes.get_mut(&$id) {
            $body
        } else {
            bail!("{:#x} is not an open RenderPass", $id);
        }
    };
}

/// Run `$body` with `$x` bound to the open `ComputePass` behind `id` (disjoint from `$o.map`).
macro_rules! with_cp {
    ($o:expr, $id:expr, |$x:ident| $body:expr) => {
        if let Some((aid, $x)) = $o.active_cp.as_mut()
            && *aid == $id
        {
            $body
        } else if let Some($x) = $o.compute_passes.get_mut(&$id) {
            $body
        } else {
            bail!("{:#x} is not an open ComputePass", $id);
        }
    };
}

/// Run `$body` with `$x` bound to the open `CommandEncoder` behind `id` (disjoint from `$o.map`).
macro_rules! with_enc {
    ($o:expr, $id:expr, |$x:ident| $body:expr) => {
        match $o.encoders.get_mut(&$id) {
            Some($x) => $body,
            None => bail!("{:#x} is not an open CommandEncoder", $id),
        }
    };
}

fn rt(c: &C<'_>) -> &'static crate::Runtime {
    c.data().rt
}

/// A typed export of this thread's instance.
fn export<P: wasmtime::WasmParams, Res: wasmtime::WasmResults>(
    store: &mut impl AsHostCx,
    name: &str,
) -> R<WasmFunc<P, Res>> {
    get_export_typed::<P, Res>(store, name)
}

/// Allocate the wasm-side object for a new `kind` (`emwgpuCreate<kind>(0)`), using cached
/// `TypedFunc` handles on [`crate::runtime::Exports`] to avoid per-call string lookups.
fn new_id(c: &mut C<'_>, kind: &str) -> R<u32> {
    let cached = c.data().ex.as_ref().and_then(|ex| {
        let g = &ex.gpu;
        match kind {
            "Queue" => g.create_queue.clone(),
            "Texture" => g.create_texture.clone(),
            "TextureView" => g.create_texture_view.clone(),
            "Sampler" => g.create_sampler.clone(),
            "QuerySet" => g.create_query_set.clone(),
            "BindGroupLayout" => g.create_bind_group_layout.clone(),
            "PipelineLayout" => g.create_pipeline_layout.clone(),
            "BindGroup" => g.create_bind_group.clone(),
            "ComputePipeline" => g.create_compute_pipeline.clone(),
            "RenderPipeline" => g.create_render_pipeline.clone(),
            "CommandEncoder" => g.create_command_encoder.clone(),
            "CommandBuffer" => g.create_command_buffer.clone(),
            "RenderPassEncoder" => g.create_render_pass_encoder.clone(),
            "ComputePassEncoder" => g.create_compute_pass_encoder.clone(),
            "Surface" => g.create_surface.clone(),
            _ => None,
        }
    });
    let f = match cached {
        Some(f) => f,
        None => export::<u32, u32>(c, &format!("emwgpuCreate{kind}"))?,
    };
    f.call(&mut *c, 0)
}

fn insert(c: &C<'_>, id: u32, obj: Obj) {
    c.data().rt.gpu.lock().map.insert(id, obj);
}

/// `makeStringFromStringView`.
fn sv(mem: Mem, at: u32) -> R<String> {
    let p = mem.u32(at)?;
    let n = mem.u32(at + 4)?;
    if p == 0 {
        Ok(String::new())
    } else if n == UNDEFINED_U32 {
        mem.cstr(p)
    } else {
        mem.str_n(p, n as usize)
    }
}

/// `makeStringFromOptionalStringView`.
fn opt_sv(mem: Mem, at: u32) -> R<Option<String>> {
    let p = mem.u32(at)?;
    let n = mem.u32(at + 4)?;
    if p == 0 {
        return Ok((n == 0).then(String::new));
    }
    sv(mem, at).map(Some)
}

fn opt_u32(v: u32) -> Option<u32> {
    (v != UNDEFINED_U32).then_some(v)
}

fn format(v: u32) -> R<wgpu::TextureFormat> {
    e::texture_format(v).with_context(|| format!("unsupported texture format {v}"))
}

fn extent(mem: Mem, at: u32) -> R<wgpu::Extent3d> {
    Ok(wgpu::Extent3d {
        width: mem.u32(at)?,
        height: mem.u32(at + 4)?,
        depth_or_array_layers: mem.u32(at + 8)?,
    })
}

fn color(mem: Mem, at: u32) -> R<wgpu::Color> {
    Ok(wgpu::Color {
        r: mem.f64(at)?,
        g: mem.f64(at + 8)?,
        b: mem.f64(at + 16)?,
        a: mem.f64(at + 24)?,
    })
}

/// An owned `WGPUTexelCopyTextureInfo`.
struct CopyTex {
    texture: wgpu::Texture,
    mip_level: u32,
    origin: wgpu::Origin3d,
    aspect: wgpu::TextureAspect,
}

impl CopyTex {
    fn info(&self) -> wgpu::TexelCopyTextureInfo<'_> {
        wgpu::TexelCopyTextureInfo {
            texture: &self.texture,
            mip_level: self.mip_level,
            origin: self.origin,
            aspect: self.aspect,
        }
    }
}

/// `makeTexelCopyTextureInfo`.
fn copy_texture(o: &Objects, mem: Mem, at: u32) -> R<CopyTex> {
    Ok(CopyTex {
        texture: obj!(o, mem.u32(at)?, Texture),
        mip_level: mem.u32(at + 4)?,
        origin: wgpu::Origin3d {
            x: mem.u32(at + 8)?,
            y: mem.u32(at + 12)?,
            z: mem.u32(at + 16)?,
        },
        aspect: e::texture_aspect(mem.u32(at + 20)?),
    })
}

/// `makeTexelCopyBufferLayout`.
fn copy_layout(mem: Mem, at: u32) -> R<wgpu::TexelCopyBufferLayout> {
    Ok(wgpu::TexelCopyBufferLayout {
        offset: mem.u64(at)?,
        bytes_per_row: opt_u32(mem.u32(at + 8)?),
        rows_per_image: opt_u32(mem.u32(at + 12)?),
    })
}

/// `makePipelineConstants`.
fn constants(mem: Mem, count: u32, at: u32) -> R<Vec<(String, f64)>> {
    (0..count)
        .map(|i| {
            let c = at + 24 * i;
            Ok((sv(mem, c + 4)?, mem.f64(c + 16)?))
        })
        .collect()
}

fn timestamp_writes(o: &Objects, mem: Mem, at: u32) -> R<Option<(wgpu::QuerySet, u32, u32)>> {
    if at == 0 {
        return Ok(None);
    }
    Ok(Some((
        obj!(o, mem.u32(at + 4)?, QuerySet),
        mem.u32(at + 8)?,
        mem.u32(at + 12)?,
    )))
}

// ---- device -------------------------------------------------------------------------------

/// `emscripten_webgpu_get_device`: wrap the preinitialised device (`WebGPU.importJsDevice`).
fn get_device(c: &mut C<'_>) -> R<u32> {
    let rt = rt(c);
    rt.gpu.gpu()?;
    let existing = rt.gpu.lock().device_id;
    let add_ref = export::<u32, ()>(c, "wgpuDeviceAddRef")?;
    let id = if let Some(id) = existing {
        id
    } else {
        let queue = new_id(c, "Queue")?;
        let device =
            export::<(u32, u32), u32>(c, "emwgpuCreateDevice")?.call(&mut *c, (0, queue))?;
        {
            let mut o = rt.gpu.lock();
            o.map.insert(queue, Obj::Queue);
            o.map.insert(device, Obj::Device);
            o.device_id = Some(device);
        }
        add_ref.call(&mut *c, device)?;
        tracing::info!("[WebGPU] engine took the preinitialised device");
        device
    };
    add_ref.call(&mut *c, id)?;
    Ok(id)
}

fn device_get_limits(c: &mut C<'_>, _dev: u32, out: u32) -> R<u32> {
    let rt = rt(c);
    let l = rt.gpu.gpu()?.device.limits();
    let mem = rt.mem;
    let u = |off: u32, v: u32| mem.set_u32(out + off, v);
    let w = |off: u32, v: u64| mem.set_u64(out + off, v);
    u(4, l.max_texture_dimension_1d)?;
    u(8, l.max_texture_dimension_2d)?;
    u(12, l.max_texture_dimension_3d)?;
    u(16, l.max_texture_array_layers)?;
    u(20, l.max_bind_groups)?;
    u(24, l.max_bind_groups + l.max_vertex_buffers)?;
    u(28, l.max_bindings_per_bind_group)?;
    u(32, l.max_dynamic_uniform_buffers_per_pipeline_layout)?;
    u(36, l.max_dynamic_storage_buffers_per_pipeline_layout)?;
    u(40, l.max_sampled_textures_per_shader_stage)?;
    u(44, l.max_samplers_per_shader_stage)?;
    u(48, l.max_storage_buffers_per_shader_stage)?;
    u(52, l.max_storage_textures_per_shader_stage)?;
    u(56, l.max_uniform_buffers_per_shader_stage)?;
    w(64, l.max_uniform_buffer_binding_size)?;
    w(72, l.max_storage_buffer_binding_size)?;
    u(80, l.min_uniform_buffer_offset_alignment)?;
    u(84, l.min_storage_buffer_offset_alignment)?;
    u(88, l.max_vertex_buffers)?;
    w(96, l.max_buffer_size)?;
    u(104, l.max_vertex_attributes)?;
    u(108, l.max_vertex_buffer_array_stride)?;
    u(112, l.max_inter_stage_shader_variables)?;
    u(116, l.max_color_attachments)?;
    u(120, l.max_color_attachment_bytes_per_sample)?;
    u(124, l.max_compute_workgroup_storage_size)?;
    u(128, l.max_compute_invocations_per_workgroup)?;
    u(132, l.max_compute_workgroup_size_x)?;
    u(136, l.max_compute_workgroup_size_y)?;
    u(140, l.max_compute_workgroup_size_z)?;
    u(144, l.max_compute_workgroups_per_dimension)?;
    u(148, l.max_immediate_size)?;
    // Optional `WGPUCompatibilityModeLimits` chain: per-stage storage limits.
    let chain = mem.u32(out)?;
    if chain != 0 {
        let cu = |off: u32, v: u32| mem.set_u32(chain + off, v);
        cu(8, l.max_storage_buffers_per_shader_stage)?;
        cu(12, l.max_storage_textures_per_shader_stage)?;
        cu(16, l.max_storage_buffers_per_shader_stage)?;
        cu(20, l.max_storage_textures_per_shader_stage)?;
    }
    Ok(1)
}

/// `wgpuDeviceGetAdapterInfo(device, out)`: the glue's `fillAdapterInfoStruct`.
///
/// Like the browser, the four strings share one `malloc` block (vendor, architecture, device,
/// description, then a NUL) that the engine frees through `vendor.data` in
/// `wgpuAdapterInfoFreeMembers`. `vendor` uses the browser's lowercase names; `description` is the
/// adapter name, `architecture` and `device` are empty (wgpu doesn't report them).
fn device_get_adapter_info(c: &mut C<'_>, _dev: u32, out: u32) -> R<u32> {
    let info = rt(c).gpu.gpu()?.adapter.get_info();
    let vendor = match info.vendor {
        0x10de => "nvidia".to_owned(),
        0x1002 | 0x1022 => "amd".to_owned(),
        0x8086 => "intel".to_owned(),
        0x106b => "apple".to_owned(),
        0x5143 => "qualcomm".to_owned(),
        0x13b5 => "arm".to_owned(),
        0 => String::new(),
        v => format!("{v:#06x}"),
    };
    let parts = [vendor.as_str(), "", "", info.name.as_str()];
    let mut bytes: Vec<u8> = parts.concat().into_bytes();
    bytes.push(0);
    let base = crate::runtime::host_alloc_bytes(c, &bytes)?;
    let mem = rt(c).mem;
    let mut at = base;
    for (i, p) in parts.iter().enumerate() {
        let len = u32::try_from(p.len())?;
        let sv = out + 4 + 8 * u32::try_from(i)?;
        mem.set_u32(sv, at)?;
        mem.set_u32(sv + 4, len)?;
        at += len;
    }
    mem.set_u32(out + 36, 2)?; // WGPUBackendType_WebGPU
    let fallback = matches!(info.device_type, wgpu::DeviceType::Cpu);
    mem.set_u32(out + 40, if fallback { 3 } else { 4 })?; // CPU / Unknown
    mem.set_u32(out + 44, 0)?; // vendorID (browsers hide it)
    mem.set_u32(out + 48, 0)?; // deviceID
    mem.set_u32(out + 52, info.subgroup_min_size)?;
    mem.set_u32(out + 56, info.subgroup_max_size)?;
    // Chained `WGPUAdapterPropertiesSubgroupMatrixConfigs` (sType 0x5003b): report none.
    let mut next = mem.u32(out)?;
    while next != 0 {
        if mem.u32(next + 4)? == 0x0005_003b {
            mem.set_u32(next + 8, 0)?;
            mem.set_u32(next + 12, 0)?;
        }
        next = mem.u32(next)?;
    }
    Ok(1)
}

fn device_has_feature(c: &mut C<'_>, _dev: u32, f: u32) -> R<u32> {
    if f == 1 {
        return Ok(1); // core-features-and-limits
    }
    let have = rt(c).gpu.gpu()?.device.features();
    Ok(u32::from(e::feature(f).is_some_and(|w| have.contains(w))))
}

fn get_preferred_format(c: &mut C<'_>) -> R<u32> {
    Ok(e::texture_format_id(rt(c).gpu.gpu()?.preferred_format))
}

// ---- buffers ------------------------------------------------------------------------------

fn create_buffer(c: &mut C<'_>, _dev: u32, desc: u32, out: u32) -> R<u32> {
    let rt = rt(c);
    let mem = rt.mem;
    let label = opt_sv(mem, desc + 4)?;
    let mapped = mem.u32(desc + 32)? != 0;
    let buf = rt.gpu.gpu()?.device.create_buffer(&wgpu::BufferDescriptor {
        label: label.as_deref(),
        usage: wgpu::BufferUsages::from_bits_truncate(wgpu::wgt::BufferUsagesBits([
            mem.u32(desc + 16)?,
            0,
        ])),
        size: mem.u64(desc + 24)?,
        mapped_at_creation: mapped,
    });
    let mut o = rt.gpu.lock();
    o.map.insert(out, Obj::Buffer(buf));
    if mapped {
        o.mapped.insert(out, Vec::new());
    }
    Ok(1)
}

fn buffer_get_size(c: &mut C<'_>, buf: u32) -> R<i64> {
    let rt = rt(c);
    let o = rt.gpu.lock();
    Ok(obj!(o, buf, Buffer).size() as i64)
}

fn buffer_map_async(c: &mut C<'_>, buf: u32, future: i64, mode: i64, off: u32, size: u32) -> R<()> {
    let rt = rt(c);
    let gpu = rt.gpu.gpu()?;
    let (b, pending_upload) = {
        let mut o = rt.gpu.lock();
        let b = obj!(o, buf, Buffer);
        o.mapped.insert(buf, Vec::new());
        (b, o.upload.take_pending(&gpu.device))
    };
    let start = u64::from(off);
    let end = if size == UNDEFINED_U32 {
        b.size()
    } else {
        start + u64::from(size)
    };
    let mode = if mode & 1 != 0 {
        wgpu::MapMode::Read
    } else {
        wgpu::MapMode::Write
    };
    c.data().keepalive_add(1);
    let queue = c.data().queue.clone();
    rt.gpu.map_async_started();
    rt.gpu.send_submit(SubmitJob::MapAsync {
        pending: pending_upload,
        buf: b,
        start,
        end,
        mode,
        callback: Box::new(move |res| {
            rt.gpu.map_async_finished();
            queue.post(Box::new(move |store| {
                store.data().keepalive_add(-1);
                let (status, msg) = match res {
                    Ok(()) => (1, None),
                    Err(e) => {
                        store.data().rt.gpu.lock().mapped.remove(&buf);
                        (3, Some(e.to_string()))
                    }
                };
                let msg_ptr = match &msg {
                    Some(m) => host_alloc_cstr(store, m)?,
                    None => 0,
                };
                let f = match store
                    .data()
                    .ex
                    .as_ref()
                    .and_then(|ex| ex.gpu.on_map_async_completed.clone())
                {
                    Some(f) => f,
                    None => export::<(f64, u32, u32), ()>(store, "emwgpuOnMapAsyncCompleted")?,
                };
                let r = f.call(&mut *store, (future as f64, status, msg_ptr));
                if msg_ptr != 0 {
                    host_free(store, msg_ptr)?;
                }
                handle_call(store, "emwgpuOnMapAsyncCompleted", r).map(|_| ())
            }));
        }),
    })?;
    Ok(())
}

fn buffer_get_const_mapped_range(c: &mut C<'_>, buf: u32, off: u32, size: u32) -> R<u32> {
    let rt = rt(c);
    let b = obj!(rt.gpu.lock(), buf, Buffer);
    let start = u64::from(off);
    let end = if size == UNDEFINED_U32 {
        b.size()
    } else {
        start + u64::from(size)
    };
    if end <= start {
        return Ok(0);
    }
    let data = {
        let view = b
            .slice(start..end)
            .get_mapped_range()
            .map_err(|e| wasmtime::format_err!("getMappedRange: {e}"))?;
        view.to_vec()
    };
    let p = host_malloc(c, u32::try_from(data.len())?)?;
    rt.mem.write_bytes(p, &data)?;
    rt.gpu.lock().mapped.entry(buf).or_default().push(p);
    Ok(p)
}

fn buffer_unmap(c: &mut C<'_>, buf: u32) -> R<()> {
    let rt = rt(c);
    let (b, ptrs) = {
        let mut o = rt.gpu.lock();
        let Some(ptrs) = o.mapped.remove(&buf) else {
            return Ok(());
        };
        (obj!(o, buf, Buffer), ptrs)
    };
    for p in ptrs {
        host_free(c, p)?;
    }
    b.unmap();
    Ok(())
}

// ---- textures, samplers -------------------------------------------------------------------

fn create_texture(c: &mut C<'_>, _dev: u32, desc: u32) -> R<u32> {
    let rt = rt(c);
    let mem = rt.mem;
    let chain = mem.u32(desc)?;
    let binding_dim = if chain == 0 {
        None
    } else {
        e::texture_view_dimension_or(mem.u32(chain + 8)?)
    };
    let label = opt_sv(mem, desc + 4)?;
    let view_formats = (0..mem.u32(desc + 52)?)
        .map(|i| format(mem.u32(mem.u32(desc + 56)? + 4 * i)?))
        .collect::<R<Vec<_>>>()?;
    let t = rt
        .gpu
        .gpu()?
        .device
        .create_texture(&wgpu::TextureDescriptor {
            label: label.as_deref(),
            size: extent(mem, desc + 28)?,
            mip_level_count: mem.u32(desc + 44)?,
            sample_count: mem.u32(desc + 48)?,
            dimension: e::texture_dimension(mem.u32(desc + 24)?),
            format: format(mem.u32(desc + 40)?)?,
            usage: wgpu::TextureUsages::from_bits_truncate(mem.u32(desc + 16)?),
            view_formats: &view_formats,
            texture_binding_view_dimension: binding_dim,
        });
    let id = new_id(c, "Texture")?;
    insert(c, id, Obj::Texture(t));
    Ok(id)
}

fn texture_create_view(c: &mut C<'_>, tex: u32, desc: u32) -> R<u32> {
    let rt = rt(c);
    let mem = rt.mem;
    let t = obj!(rt.gpu.lock(), tex, Texture);
    let label;
    let d = if desc == 0 {
        wgpu::TextureViewDescriptor::default()
    } else {
        label = opt_sv(mem, desc + 4)?;
        let usage = mem.u32(desc + 40)?;
        wgpu::TextureViewDescriptor {
            label: label.as_deref(),
            format: e::texture_format(mem.u32(desc + 12)?),
            dimension: e::texture_view_dimension_or(mem.u32(desc + 16)?),
            usage: (usage != 0).then(|| wgpu::TextureUsages::from_bits_truncate(usage)),
            aspect: e::texture_aspect(mem.u32(desc + 36)?),
            base_mip_level: mem.u32(desc + 20)?,
            mip_level_count: opt_u32(mem.u32(desc + 24)?),
            base_array_layer: mem.u32(desc + 28)?,
            array_layer_count: opt_u32(mem.u32(desc + 32)?),
            ..Default::default()
        }
    };
    let v = t.create_view(&d);
    let id = new_id(c, "TextureView")?;
    insert(c, id, Obj::View(v));
    Ok(id)
}

fn texture_get_depth_or_array_layers(c: &mut C<'_>, tex: u32) -> R<u32> {
    Ok(obj!(rt(c).gpu.lock(), tex, Texture).depth_or_array_layers())
}

fn texture_get_dimension(c: &mut C<'_>, tex: u32) -> R<u32> {
    Ok(match obj!(rt(c).gpu.lock(), tex, Texture).dimension() {
        wgpu::TextureDimension::D1 => 1,
        wgpu::TextureDimension::D2 => 2,
        wgpu::TextureDimension::D3 => 3,
    })
}

fn texture_get_usage(c: &mut C<'_>, tex: u32) -> R<i64> {
    Ok(i64::from(
        obj!(rt(c).gpu.lock(), tex, Texture).usage().bits(),
    ))
}

fn create_sampler(c: &mut C<'_>, _dev: u32, desc: u32) -> R<u32> {
    let rt = rt(c);
    let mem = rt.mem;
    let label;
    let d = if desc == 0 {
        wgpu::SamplerDescriptor::default()
    } else {
        label = opt_sv(mem, desc + 4)?;
        wgpu::SamplerDescriptor {
            label: label.as_deref(),
            address_mode_u: e::address_mode(mem.u32(desc + 12)?),
            address_mode_v: e::address_mode(mem.u32(desc + 16)?),
            address_mode_w: e::address_mode(mem.u32(desc + 20)?),
            mag_filter: e::filter_mode(mem.u32(desc + 24)?),
            min_filter: e::filter_mode(mem.u32(desc + 28)?),
            mipmap_filter: e::mipmap_filter_mode(mem.u32(desc + 32)?),
            lod_min_clamp: mem.f32(desc + 36)?,
            lod_max_clamp: mem.f32(desc + 40)?,
            compare: e::compare_function_or(mem.u32(desc + 44)?),
            anisotropy_clamp: mem.u16(desc + 48)?.max(1),
            border_color: None,
        }
    };
    let s = rt.gpu.gpu()?.device.create_sampler(&d);
    let id = new_id(c, "Sampler")?;
    insert(c, id, Obj::Sampler(s));
    Ok(id)
}

fn create_query_set(c: &mut C<'_>, _dev: u32, desc: u32) -> R<u32> {
    let rt = rt(c);
    let mem = rt.mem;
    let q = rt
        .gpu
        .gpu()?
        .device
        .create_query_set(&wgpu::QuerySetDescriptor {
            label: None,
            ty: e::query_type(mem.u32(desc + 12)?),
            count: mem.u32(desc + 16)?,
        });
    let id = new_id(c, "QuerySet")?;
    insert(c, id, Obj::QuerySet(q));
    Ok(id)
}

// ---- shaders, layouts, pipelines ----------------------------------------------------------

fn create_shader_module(c: &mut C<'_>, _dev: u32, desc: u32, out: u32) -> R<()> {
    let rt = rt(c);
    let mem = rt.mem;
    let chain = mem.u32(desc)?;
    let code = if chain != 0 && mem.u32(chain + 4)? == 2 {
        sv(mem, chain + 8)?
    } else {
        tracing::warn!("[WebGPU] shader module without WGSL source");
        String::new()
    };
    let label = opt_sv(mem, desc + 4)?;
    let m = rt
        .gpu
        .gpu()?
        .device
        .create_shader_module(wgpu::ShaderModuleDescriptor {
            label: label.as_deref(),
            source: wgpu::ShaderSource::Wgsl(code.into()),
        });
    insert(c, out, Obj::Shader(m));
    crate::status::record_shader_compiled();
    Ok(())
}

/// `getCompilationInfo()`: we report no messages (wgpu logs shader errors as uncaptured errors).
fn shader_get_compilation_info(c: &mut C<'_>, _module: u32, future: i64, out: u32) -> R<()> {
    let mem = rt(c).mem;
    mem.set_u32(out + 4, 0)?;
    mem.set_u32(out + 8, 0)?;
    c.data().keepalive_add(1);
    c.data().queue.post(Box::new(move |store| {
        store.data().keepalive_add(-1);
        let f = export::<(f64, u32, u32), ()>(store, "emwgpuOnCompilationInfoCompleted")?;
        let r = f.call(&mut *store, (future as f64, 1, out));
        handle_call(store, "emwgpuOnCompilationInfoCompleted", r).map(|_| ())
    }));
    Ok(())
}

fn create_bind_group_layout(c: &mut C<'_>, _dev: u32, desc: u32) -> R<u32> {
    let rt = rt(c);
    let mem = rt.mem;
    let label = opt_sv(mem, desc + 4)?;
    let n = mem.u32(desc + 12)?;
    let base = mem.u32(desc + 16)?;
    let mut entries = Vec::new();
    for i in 0..n {
        let en = base + 88 * i;
        let ty = if let Some(ty) = e::buffer_binding_type(mem.u32(en + 28)?) {
            wgpu::BindingType::Buffer {
                ty,
                has_dynamic_offset: mem.u32(en + 32)? != 0,
                min_binding_size: NonZeroU64::new(mem.u64(en + 40)?),
            }
        } else if let Some(ty) = e::sampler_binding_type(mem.u32(en + 52)?) {
            wgpu::BindingType::Sampler(ty)
        } else if let Some(sample_type) = e::texture_sample_type(mem.u32(en + 60)?) {
            wgpu::BindingType::Texture {
                sample_type,
                view_dimension: e::texture_view_dimension_or(mem.u32(en + 64)?)
                    .unwrap_or(wgpu::TextureViewDimension::D2),
                multisampled: mem.u32(en + 68)? != 0,
            }
        } else if let Some(access) = e::storage_texture_access(mem.u32(en + 76)?) {
            wgpu::BindingType::StorageTexture {
                access,
                format: format(mem.u32(en + 80)?)?,
                view_dimension: e::texture_view_dimension_or(mem.u32(en + 84)?)
                    .unwrap_or(wgpu::TextureViewDimension::D2),
            }
        } else {
            tracing::warn!("[WebGPU] bind group layout entry with no supported binding type");
            continue;
        };
        entries.push(wgpu::BindGroupLayoutEntry {
            binding: mem.u32(en + 4)?,
            visibility: wgpu::ShaderStages::from_bits_truncate(wgpu::wgt::ShaderStagesBits([
                mem.u32(en + 8)?,
                0,
            ])),
            ty,
            count: None,
        });
    }
    let l = rt
        .gpu
        .gpu()?
        .device
        .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: label.as_deref(),
            entries: &entries,
        });
    let id = new_id(c, "BindGroupLayout")?;
    insert(c, id, Obj::BindGroupLayout(l));
    Ok(id)
}

fn create_pipeline_layout(c: &mut C<'_>, _dev: u32, desc: u32) -> R<u32> {
    let rt = rt(c);
    let mem = rt.mem;
    let label = opt_sv(mem, desc + 4)?;
    let n = mem.u32(desc + 12)?;
    let base = mem.u32(desc + 16)?;
    let layouts = {
        let o = rt.gpu.lock();
        (0..n)
            .map(|i| Ok(opt_obj!(o, mem.u32(base + 4 * i)?, BindGroupLayout)))
            .collect::<R<Vec<_>>>()?
    };
    let refs: Vec<Option<&wgpu::BindGroupLayout>> = layouts.iter().map(Option::as_ref).collect();
    let l = rt
        .gpu
        .gpu()?
        .device
        .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: label.as_deref(),
            bind_group_layouts: &refs,
            immediate_size: mem.u32(desc + 20)?,
        });
    let id = new_id(c, "PipelineLayout")?;
    insert(c, id, Obj::PipelineLayout(l));
    Ok(id)
}

enum Resource {
    Buffer(wgpu::Buffer, u64, Option<NonZeroU64>),
    Sampler(wgpu::Sampler),
    View(wgpu::TextureView),
}

fn create_bind_group(c: &mut C<'_>, _dev: u32, desc: u32) -> R<u32> {
    let rt = rt(c);
    let mem = rt.mem;
    let label = opt_sv(mem, desc + 4)?;
    let n = mem.u32(desc + 16)?;
    let base = mem.u32(desc + 20)?;
    let (layout, resources) = {
        let o = rt.gpu.lock();
        let layout = obj!(o, mem.u32(desc + 12)?, BindGroupLayout);
        let mut res = Vec::with_capacity(n as usize);
        for i in 0..n {
            let en = base + 40 * i;
            let binding = mem.u32(en + 4)?;
            let buffer = mem.u32(en + 8)?;
            let sampler = mem.u32(en + 32)?;
            let view = mem.u32(en + 36)?;
            let r = if buffer != 0 {
                let size = mem.u64(en + 24)?;
                Resource::Buffer(
                    obj!(o, buffer, Buffer),
                    mem.u64(en + 16)?,
                    if size == WHOLE_SIZE {
                        None
                    } else {
                        NonZeroU64::new(size)
                    },
                )
            } else if sampler != 0 {
                Resource::Sampler(obj!(o, sampler, Sampler))
            } else if view != 0 {
                Resource::View(obj!(o, view, View))
            } else {
                bail!("bind group entry {binding} has no resource (external textures unsupported)");
            };
            res.push((binding, r));
        }
        (layout, res)
    };
    let entries: Vec<wgpu::BindGroupEntry<'_>> = resources
        .iter()
        .map(|(binding, r)| wgpu::BindGroupEntry {
            binding: *binding,
            resource: match r {
                Resource::Buffer(b, offset, size) => {
                    wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: b,
                        offset: *offset,
                        size: *size,
                    })
                }
                Resource::Sampler(s) => wgpu::BindingResource::Sampler(s),
                Resource::View(v) => wgpu::BindingResource::TextureView(v),
            },
        })
        .collect();
    let g = rt
        .gpu
        .gpu()?
        .device
        .create_bind_group(&wgpu::BindGroupDescriptor {
            label: label.as_deref(),
            layout: &layout,
            entries: &entries,
        });
    let id = new_id(c, "BindGroup")?;
    insert(c, id, Obj::BindGroup(g));
    Ok(id)
}

/// A programmable stage (`module`, `entryPoint`, `constants`) at `at`.
struct Stage {
    module: wgpu::ShaderModule,
    entry: Option<String>,
    constants: Vec<(String, f64)>,
}

fn stage(o: &Objects, mem: Mem, at: u32) -> R<Stage> {
    Ok(Stage {
        module: obj!(o, mem.u32(at + 4)?, Shader),
        entry: opt_sv(mem, at + 8)?,
        constants: constants(mem, mem.u32(at + 16)?, mem.u32(at + 20)?)?,
    })
}

fn create_compute_pipeline(c: &mut C<'_>, _dev: u32, desc: u32) -> R<u32> {
    let rt = rt(c);
    let mem = rt.mem;
    let label = opt_sv(mem, desc + 4)?;
    let (layout, st) = {
        let o = rt.gpu.lock();
        (
            opt_obj!(o, mem.u32(desc + 12)?, PipelineLayout),
            stage(&o, mem, desc + 16)?,
        )
    };
    let consts: Vec<(&str, f64)> = st.constants.iter().map(|(k, v)| (k.as_str(), *v)).collect();
    let p = rt
        .gpu
        .gpu()?
        .device
        .create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: label.as_deref(),
            layout: layout.as_ref(),
            module: &st.module,
            entry_point: st.entry.as_deref(),
            compilation_options: wgpu::PipelineCompilationOptions {
                constants: &consts,
                zero_initialize_workgroup_memory: true,
            },
            cache: None,
        });
    let id = new_id(c, "ComputePipeline")?;
    insert(c, id, Obj::ComputePipeline(p));
    crate::status::record_pipeline_compiled("compute");
    Ok(id)
}

fn blend_component(mem: Mem, at: u32) -> R<wgpu::BlendComponent> {
    Ok(wgpu::BlendComponent {
        operation: e::blend_operation(mem.u32(at)?),
        src_factor: e::blend_factor(mem.u32(at + 4)?).unwrap_or(wgpu::BlendFactor::One),
        dst_factor: e::blend_factor(mem.u32(at + 8)?).unwrap_or(wgpu::BlendFactor::Zero),
    })
}

fn stencil_face(mem: Mem, at: u32) -> R<wgpu::StencilFaceState> {
    Ok(wgpu::StencilFaceState {
        compare: e::compare_function_or(mem.u32(at)?).unwrap_or(wgpu::CompareFunction::Always),
        fail_op: e::stencil_operation(mem.u32(at + 4)?),
        depth_fail_op: e::stencil_operation(mem.u32(at + 8)?),
        pass_op: e::stencil_operation(mem.u32(at + 12)?),
    })
}

/// `makeRenderPipelineDesc`.
#[allow(clippy::too_many_lines)]
fn create_render_pipeline(c: &mut C<'_>, _dev: u32, desc: u32) -> R<u32> {
    let rt = rt(c);
    let mem = rt.mem;
    let label = opt_sv(mem, desc + 4)?;
    let frag_at = mem.u32(desc + 92)?;
    let (layout, vs, fs) = {
        let o = rt.gpu.lock();
        (
            opt_obj!(o, mem.u32(desc + 12)?, PipelineLayout),
            stage(&o, mem, desc + 16)?,
            if frag_at == 0 {
                None
            } else {
                Some(stage(&o, mem, frag_at)?)
            },
        )
    };

    // Vertex buffers (stride 24) and their attributes (stride 24).
    let nbuf = mem.u32(desc + 16 + 24)?;
    let bufs_at = mem.u32(desc + 16 + 28)?;
    let mut attrs: Vec<Vec<wgpu::VertexAttribute>> = Vec::new();
    let mut layouts_raw = Vec::new();
    for i in 0..nbuf {
        let b = bufs_at + 24 * i;
        let step = mem.u32(b + 4)?;
        let nattr = mem.u32(b + 16)?;
        if step == 0 && nattr == 0 {
            layouts_raw.push(None);
            attrs.push(Vec::new());
            continue;
        }
        let attr_at = mem.u32(b + 20)?;
        let list = (0..nattr)
            .map(|j| {
                let a = attr_at + 24 * j;
                let f = mem.u32(a + 4)?;
                Ok(wgpu::VertexAttribute {
                    format: e::vertex_format(f)
                        .with_context(|| format!("unsupported vertex format {f}"))?,
                    offset: mem.u64(a + 8)?,
                    shader_location: mem.u32(a + 16)?,
                })
            })
            .collect::<R<Vec<_>>>()?;
        attrs.push(list);
        layouts_raw.push(Some((mem.u64(b + 8)?, e::vertex_step_mode(step))));
    }
    let buffers: Vec<Option<wgpu::VertexBufferLayout<'_>>> = layouts_raw
        .iter()
        .zip(&attrs)
        .map(|(l, a)| {
            l.map(|(array_stride, step_mode)| wgpu::VertexBufferLayout {
                array_stride,
                step_mode,
                attributes: a,
            })
        })
        .collect();

    let p = desc + 48;
    let primitive = wgpu::PrimitiveState {
        topology: e::primitive_topology(mem.u32(p + 4)?),
        strip_index_format: e::index_format_or(mem.u32(p + 8)?),
        front_face: e::front_face(mem.u32(p + 12)?),
        cull_mode: e::cull_mode(mem.u32(p + 16)?),
        unclipped_depth: mem.u32(p + 20)? != 0,
        ..Default::default()
    };

    let ds_at = mem.u32(desc + 72)?;
    let depth_stencil = if ds_at == 0 {
        None
    } else {
        Some(wgpu::DepthStencilState {
            format: format(mem.u32(ds_at + 4)?)?,
            depth_write_enabled: Some(mem.u32(ds_at + 8)? != 0),
            depth_compare: e::compare_function_or(mem.u32(ds_at + 12)?),
            stencil: wgpu::StencilState {
                front: stencil_face(mem, ds_at + 16)?,
                back: stencil_face(mem, ds_at + 32)?,
                read_mask: mem.u32(ds_at + 48)?,
                write_mask: mem.u32(ds_at + 52)?,
            },
            bias: wgpu::DepthBiasState {
                constant: mem.i32(ds_at + 56)?,
                slope_scale: mem.f32(ds_at + 60)?,
                clamp: mem.f32(ds_at + 64)?,
            },
        })
    };

    let ms = desc + 76;
    let mask = mem.u32(ms + 8)?;
    let multisample = wgpu::MultisampleState {
        count: mem.u32(ms + 4)?.max(1),
        mask: if mask == u32::MAX {
            u64::MAX
        } else {
            u64::from(mask)
        },
        alpha_to_coverage_enabled: mem.u32(ms + 12)? != 0,
    };

    let targets = if frag_at == 0 {
        Vec::new()
    } else {
        let n = mem.u32(frag_at + 24)?;
        let at = mem.u32(frag_at + 28)?;
        (0..n)
            .map(|i| {
                let t = at + 24 * i;
                let Some(fmt) = e::texture_format(mem.u32(t + 4)?) else {
                    return Ok(None);
                };
                let blend_at = mem.u32(t + 8)?;
                let blend = if blend_at == 0 {
                    None
                } else {
                    Some(wgpu::BlendState {
                        color: blend_component(mem, blend_at)?,
                        alpha: blend_component(mem, blend_at + 12)?,
                    })
                };
                Ok(Some(wgpu::ColorTargetState {
                    format: fmt,
                    blend,
                    write_mask: wgpu::ColorWrites::from_bits_truncate(mem.u32(t + 16)?),
                }))
            })
            .collect::<R<Vec<_>>>()?
    };

    let vs_consts: Vec<(&str, f64)> = vs.constants.iter().map(|(k, v)| (k.as_str(), *v)).collect();
    let fs_consts: Vec<(&str, f64)> = fs.as_ref().map_or_else(Vec::new, |f| {
        f.constants.iter().map(|(k, v)| (k.as_str(), *v)).collect()
    });
    let pipeline = rt
        .gpu
        .gpu()?
        .device
        .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: label.as_deref(),
            layout: layout.as_ref(),
            vertex: wgpu::VertexState {
                module: &vs.module,
                entry_point: vs.entry.as_deref(),
                compilation_options: wgpu::PipelineCompilationOptions {
                    constants: &vs_consts,
                    zero_initialize_workgroup_memory: true,
                },
                buffers: &buffers,
            },
            primitive,
            depth_stencil,
            multisample,
            fragment: fs.as_ref().map(|f| wgpu::FragmentState {
                module: &f.module,
                entry_point: f.entry.as_deref(),
                compilation_options: wgpu::PipelineCompilationOptions {
                    constants: &fs_consts,
                    zero_initialize_workgroup_memory: true,
                },
                targets: &targets,
            }),
            multiview_mask: None,
            cache: None,
        });
    let id = new_id(c, "RenderPipeline")?;
    insert(c, id, Obj::RenderPipeline(pipeline));
    crate::status::record_pipeline_compiled("render");
    Ok(id)
}

// ---- command encoding ---------------------------------------------------------------------

fn create_command_encoder(c: &mut C<'_>, _dev: u32, desc: u32) -> R<u32> {
    let rt = rt(c);
    let label = if desc == 0 {
        None
    } else {
        opt_sv(rt.mem, desc + 4)?
    };
    let enc = rt
        .gpu
        .gpu()?
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: label.as_deref(),
        });
    let id = new_id(c, "CommandEncoder")?;
    rt.gpu.lock().encoders.insert(id, enc);
    Ok(id)
}

fn encoder_finish(c: &mut C<'_>, enc: u32, _desc: u32) -> R<u32> {
    let rt = rt(c);
    let e = rt
        .gpu
        .lock()
        .encoders
        .remove(&enc)
        .with_context(|| format!("{enc:#x} is not an open CommandEncoder"))?;
    // Defer `e.finish()` (Vulkan command validation + recording) to the `wgpu-submit` thread.
    let id = new_id(c, "CommandBuffer")?;
    insert(
        c,
        id,
        Obj::CommandBuffer(Some(DeferredCommandBuffer::Encoder(e))),
    );
    Ok(id)
}

#[allow(clippy::too_many_lines)]
fn begin_render_pass(c: &mut C<'_>, enc: u32, desc: u32) -> R<u32> {
    let rt = rt(c);
    let mem = rt.mem;
    let label = opt_sv(mem, desc + 4)?;
    let n = mem.u32(desc + 12)?;
    let at = mem.u32(desc + 16)?;
    let ds_at = mem.u32(desc + 20)?;
    let pass = {
        let mut o = rt.gpu.lock();
        // Color attachments (stride 56): view, depthSlice, resolveTarget, loadOp, storeOp, clear.
        let mut colors = Vec::new();
        for i in 0..n {
            let a = at + 56 * i;
            let view = mem.u32(a + 4)?;
            if view == 0 {
                colors.push(None);
                continue;
            }
            colors.push(Some((
                obj!(o, view, View),
                opt_u32(mem.u32(a + 8)?),
                opt_obj!(o, mem.u32(a + 12)?, View),
                wgpu::Operations {
                    load: e::load_op(mem.u32(a + 16)?, color(mem, a + 24)?),
                    store: e::store_op(mem.u32(a + 20)?),
                },
            )));
        }
        let depth = if ds_at == 0 {
            None
        } else {
            let ops = |load: u32, store: u32, read_only: u32| -> R<Option<(u32, wgpu::StoreOp)>> {
                let load = mem.u32(ds_at + load)?;
                Ok((mem.u32(ds_at + read_only)? == 0 && load != 0)
                    .then(|| (load, e::store_op(mem.u32(ds_at + store).unwrap_or(1)))))
            };
            let depth_clear = mem.f32(ds_at + 16)?;
            let stencil_clear = mem.u32(ds_at + 32)?;
            Some((
                obj!(o, mem.u32(ds_at + 4)?, View),
                ops(8, 12, 20)?.map(|(l, st)| wgpu::Operations {
                    load: e::load_op(l, depth_clear),
                    store: st,
                }),
                ops(24, 28, 36)?.map(|(l, st)| wgpu::Operations {
                    load: e::load_op(l, stencil_clear),
                    store: st,
                }),
            ))
        };
        let occlusion = opt_obj!(o, mem.u32(desc + 24)?, QuerySet);
        let ts = timestamp_writes(&o, mem, mem.u32(desc + 28)?)?;
        let color_refs: Vec<Option<wgpu::RenderPassColorAttachment<'_>>> = colors
            .iter()
            .map(|c| {
                c.as_ref().map(|(view, depth_slice, resolve, ops)| {
                    wgpu::RenderPassColorAttachment {
                        view,
                        depth_slice: *depth_slice,
                        resolve_target: resolve.as_ref(),
                        ops: *ops,
                    }
                })
            })
            .collect();
        let d = wgpu::RenderPassDescriptor {
            label: label.as_deref(),
            color_attachments: &color_refs,
            depth_stencil_attachment: depth.as_ref().map(|(view, depth_ops, stencil_ops)| {
                wgpu::RenderPassDepthStencilAttachment {
                    view,
                    depth_ops: *depth_ops,
                    stencil_ops: *stencil_ops,
                }
            }),
            timestamp_writes: ts
                .as_ref()
                .map(|(q, b, e)| wgpu::RenderPassTimestampWrites {
                    query_set: q,
                    beginning_of_pass_write_index: opt_u32(*b),
                    end_of_pass_write_index: opt_u32(*e),
                }),
            occlusion_query_set: occlusion.as_ref(),
            multiview_mask: None,
        };
        with_enc!(o, enc, |e| e.begin_render_pass(&d).forget_lifetime())
    };
    let id = new_id(c, "RenderPassEncoder")?;
    rt.gpu.lock().insert_rp(id, pass);
    Ok(id)
}

fn begin_compute_pass(c: &mut C<'_>, enc: u32, desc: u32) -> R<u32> {
    let rt = rt(c);
    let mem = rt.mem;
    let pass = {
        let mut o = rt.gpu.lock();
        let (label, ts) = if desc == 0 {
            (None, None)
        } else {
            (
                opt_sv(mem, desc + 4)?,
                timestamp_writes(&o, mem, mem.u32(desc + 12)?)?,
            )
        };
        let d = wgpu::ComputePassDescriptor {
            label: label.as_deref(),
            timestamp_writes: ts
                .as_ref()
                .map(|(q, b, e)| wgpu::ComputePassTimestampWrites {
                    query_set: q,
                    beginning_of_pass_write_index: opt_u32(*b),
                    end_of_pass_write_index: opt_u32(*e),
                }),
        };
        with_enc!(o, enc, |e| e.begin_compute_pass(&d).forget_lifetime())
    };
    let id = new_id(c, "ComputePassEncoder")?;
    rt.gpu.lock().insert_cp(id, pass);
    Ok(id)
}

fn copy_buffer_to_buffer(
    c: &mut C<'_>,
    enc: u32,
    src: u32,
    src_off: i64,
    dst: u32,
    dst_off: i64,
    size: i64,
) -> R<()> {
    let rt = rt(c);
    let mut guard = rt.gpu.lock();
    let o = &mut *guard;
    let (s, d) = (obj_ref!(o.map, src, Buffer), obj_ref!(o.map, dst, Buffer));
    let size = (size as u64 != WHOLE_SIZE).then_some(size as u64);
    with_enc!(o, enc, |e| e.copy_buffer_to_buffer(
        s,
        src_off as u64,
        d,
        dst_off as u64,
        size
    ));
    Ok(())
}

fn copy_texture_to_buffer(c: &mut C<'_>, enc: u32, src: u32, dst: u32, ext: u32) -> R<()> {
    let rt = rt(c);
    let mem = rt.mem;
    let mut guard = rt.gpu.lock();
    let o = &mut *guard;
    let s = copy_texture(o, mem, src)?;
    let buffer = obj_ref!(o.map, mem.u32(dst + 16)?, Buffer);
    let layout = copy_layout(mem, dst)?;
    let size = extent(mem, ext)?;
    with_enc!(o, enc, |e| e.copy_texture_to_buffer(
        s.info(),
        wgpu::TexelCopyBufferInfo { buffer, layout },
        size
    ));
    Ok(())
}

fn copy_texture_to_texture(c: &mut C<'_>, enc: u32, src: u32, dst: u32, ext: u32) -> R<()> {
    let rt = rt(c);
    let mem = rt.mem;
    let mut guard = rt.gpu.lock();
    let o = &mut *guard;
    let s = copy_texture(o, mem, src)?;
    let d = copy_texture(o, mem, dst)?;
    let size = extent(mem, ext)?;
    with_enc!(o, enc, |e| e.copy_texture_to_texture(
        s.info(),
        d.info(),
        size
    ));
    Ok(())
}

fn resolve_query_set(
    c: &mut C<'_>,
    enc: u32,
    qs: u32,
    first: u32,
    count: u32,
    dst: u32,
    off: i64,
) -> R<()> {
    let rt = rt(c);
    let mut guard = rt.gpu.lock();
    let o = &mut *guard;
    let (q, d) = (obj_ref!(o.map, qs, QuerySet), obj_ref!(o.map, dst, Buffer));
    with_enc!(o, enc, |e| e.resolve_query_set(
        q,
        first..first + count,
        d,
        off as u64
    ));
    Ok(())
}

fn encoder_push_debug_group(c: &mut C<'_>, enc: u32, label: u32) -> R<()> {
    let rt = rt(c);
    if !rt.gpu.debug_groups() {
        return Ok(());
    }
    let s = sv(rt.mem, label)?;
    let mut o = rt.gpu.lock();
    with_enc!(o, enc, |e| e.push_debug_group(&s));
    Ok(())
}

fn encoder_pop_debug_group(c: &mut C<'_>, enc: u32) -> R<()> {
    let rt = rt(c);
    if !rt.gpu.debug_groups() {
        return Ok(());
    }
    let mut o = rt.gpu.lock();
    with_enc!(o, enc, |e| e.pop_debug_group());
    Ok(())
}

enum DynOffsets {
    Stack([u32; 16], usize),
    Heap(Vec<u32>),
}

impl std::ops::Deref for DynOffsets {
    type Target = [u32];

    #[inline]
    fn deref(&self) -> &[u32] {
        match self {
            Self::Stack(buf, len) => &buf[..*len],
            Self::Heap(v) => v,
        }
    }
}

fn dynamic_offsets(mem: Mem, n: u32, at: u32) -> R<DynOffsets> {
    let len = n as usize;
    if len <= 16 {
        let mut buf = [0u32; 16];
        for (i, slot) in buf.iter_mut().take(len).enumerate() {
            *slot = mem.u32(at + 4 * (i as u32))?;
        }
        Ok(DynOffsets::Stack(buf, len))
    } else {
        Ok(DynOffsets::Heap(
            (0..n)
                .map(|i| mem.u32(at + 4 * i))
                .collect::<R<Vec<u32>>>()?,
        ))
    }
}

/// `buffer.slice(offset..offset+size)`, `None` when the range is empty (wgpu panics on those).
fn slice_bounds(b: &wgpu::Buffer, off: i64, size: i64) -> Option<std::ops::Range<u64>> {
    let start = off as u64;
    let end = if size == -1 {
        b.size()
    } else {
        start.checked_add(size as u64)?
    };
    (end > start && end <= b.size()).then_some(start..end)
}

// ---- render pass --------------------------------------------------------------------------

fn rp_set_pipeline(c: &mut C<'_>, pass: u32, pipe: u32) -> R<()> {
    let rt = rt(c);
    let mut guard = rt.gpu.lock();
    let o = &mut *guard;
    let p = obj_ref!(o.map, pipe, RenderPipeline);
    with_rp!(o, pass, |rp| rp.set_pipeline(p));
    Ok(())
}

fn rp_set_bind_group(c: &mut C<'_>, pass: u32, index: u32, group: u32, n: u32, at: u32) -> R<()> {
    let rt = rt(c);
    let offsets = dynamic_offsets(rt.mem, n, at)?;
    let mut guard = rt.gpu.lock();
    let o = &mut *guard;
    let g = opt_obj_ref!(o.map, group, BindGroup);
    with_rp!(o, pass, |rp| rp.set_bind_group(index, g, &offsets));
    Ok(())
}

fn rp_set_index_buffer(c: &mut C<'_>, pass: u32, buf: u32, fmt: u32, off: i64, size: i64) -> R<()> {
    let rt = rt(c);
    let mut guard = rt.gpu.lock();
    let o = &mut *guard;
    let b = obj_ref!(o.map, buf, Buffer);
    let Some(range) = slice_bounds(b, off, size) else {
        return Ok(());
    };
    let fmt = e::index_format_or(fmt).unwrap_or(wgpu::IndexFormat::Uint16);
    with_rp!(o, pass, |rp| rp.set_index_buffer(b.slice(range), fmt));
    Ok(())
}

fn rp_set_vertex_buffer(
    c: &mut C<'_>,
    pass: u32,
    slot: u32,
    buf: u32,
    off: i64,
    size: i64,
) -> R<()> {
    if buf == 0 {
        return Ok(());
    }
    let rt = rt(c);
    let mut guard = rt.gpu.lock();
    let o = &mut *guard;
    let b = obj_ref!(o.map, buf, Buffer);
    let Some(range) = slice_bounds(b, off, size) else {
        return Ok(());
    };
    with_rp!(o, pass, |rp| rp.set_vertex_buffer(slot, b.slice(range)));
    Ok(())
}

fn rp_draw(c: &mut C<'_>, pass: u32, vc: u32, ic: u32, fv: u32, fi: u32) -> R<()> {
    let rt = rt(c);
    let mut o = rt.gpu.lock();
    with_rp!(o, pass, |rp| rp.draw(fv..fv + vc, fi..fi + ic));
    Ok(())
}

fn rp_draw_indexed(
    c: &mut C<'_>,
    pass: u32,
    ic: u32,
    inst: u32,
    first: u32,
    base: i32,
    fi: u32,
) -> R<()> {
    let rt = rt(c);
    let mut o = rt.gpu.lock();
    with_rp!(o, pass, |rp| rp.draw_indexed(
        first..first + ic,
        base,
        fi..fi + inst
    ));
    Ok(())
}

fn rp_set_scissor_rect(c: &mut C<'_>, pass: u32, x: u32, y: u32, w: u32, h: u32) -> R<()> {
    let rt = rt(c);
    let mut o = rt.gpu.lock();
    with_rp!(o, pass, |rp| rp.set_scissor_rect(x, y, w, h));
    Ok(())
}

fn rp_set_viewport(
    c: &mut C<'_>,
    pass: u32,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    min: f32,
    max: f32,
) -> R<()> {
    let rt = rt(c);
    let mut o = rt.gpu.lock();
    with_rp!(o, pass, |rp| rp.set_viewport(x, y, w, h, min, max));
    Ok(())
}

fn rp_set_stencil_reference(c: &mut C<'_>, pass: u32, r: u32) -> R<()> {
    let rt = rt(c);
    let mut o = rt.gpu.lock();
    with_rp!(o, pass, |rp| rp.set_stencil_reference(r));
    Ok(())
}

fn rp_push_debug_group(c: &mut C<'_>, pass: u32, label: u32) -> R<()> {
    let rt = rt(c);
    if !rt.gpu.debug_groups() {
        return Ok(());
    }
    let s = sv(rt.mem, label)?;
    let mut o = rt.gpu.lock();
    with_rp!(o, pass, |rp| rp.push_debug_group(&s));
    Ok(())
}

fn rp_pop_debug_group(c: &mut C<'_>, pass: u32) -> R<()> {
    let rt = rt(c);
    if !rt.gpu.debug_groups() {
        return Ok(());
    }
    let mut o = rt.gpu.lock();
    with_rp!(o, pass, |rp| rp.pop_debug_group());
    Ok(())
}

fn rp_end(c: &mut C<'_>, pass: u32) -> R<()> {
    let rt = rt(c);
    rt.gpu.lock().end_rp(pass);
    Ok(())
}

// ---- compute pass -------------------------------------------------------------------------

fn cp_set_pipeline(c: &mut C<'_>, pass: u32, pipe: u32) -> R<()> {
    let rt = rt(c);
    let mut guard = rt.gpu.lock();
    let o = &mut *guard;
    let p = obj_ref!(o.map, pipe, ComputePipeline);
    with_cp!(o, pass, |cp| cp.set_pipeline(p));
    Ok(())
}

fn cp_set_bind_group(c: &mut C<'_>, pass: u32, index: u32, group: u32, n: u32, at: u32) -> R<()> {
    let rt = rt(c);
    let offsets = dynamic_offsets(rt.mem, n, at)?;
    let mut guard = rt.gpu.lock();
    let o = &mut *guard;
    let g = opt_obj_ref!(o.map, group, BindGroup);
    with_cp!(o, pass, |cp| cp.set_bind_group(index, g, &offsets));
    Ok(())
}

fn cp_dispatch(c: &mut C<'_>, pass: u32, x: u32, y: u32, z: u32) -> R<()> {
    let rt = rt(c);
    let mut o = rt.gpu.lock();
    with_cp!(o, pass, |cp| cp.dispatch_workgroups(x, y, z));
    Ok(())
}

fn cp_push_debug_group(c: &mut C<'_>, pass: u32, label: u32) -> R<()> {
    let rt = rt(c);
    if !rt.gpu.debug_groups() {
        return Ok(());
    }
    let s = sv(rt.mem, label)?;
    let mut o = rt.gpu.lock();
    with_cp!(o, pass, |cp| cp.push_debug_group(&s));
    Ok(())
}

fn cp_pop_debug_group(c: &mut C<'_>, pass: u32) -> R<()> {
    let rt = rt(c);
    if !rt.gpu.debug_groups() {
        return Ok(());
    }
    let mut o = rt.gpu.lock();
    with_cp!(o, pass, |cp| cp.pop_debug_group());
    Ok(())
}

fn cp_end(c: &mut C<'_>, pass: u32) -> R<()> {
    let rt = rt(c);
    rt.gpu.lock().end_cp(pass);
    Ok(())
}

// ---- queue --------------------------------------------------------------------------------

fn queue_submit(c: &mut C<'_>, _queue: u32, n: u32, at: u32) -> R<()> {
    let rt = rt(c);
    let mem = rt.mem;
    let gpu = rt.gpu.gpu()?;
    let (pending, bufs) = {
        let mut o = rt.gpu.lock();
        let pending = o.upload.take_pending(&gpu.device);
        let mut v = Vec::with_capacity(n as usize);
        for i in 0..n {
            let id = mem.u32(at + 4 * i)?;
            if let Some(Obj::CommandBuffer(cb)) = o.map.get_mut(&id) {
                v.extend(cb.take());
            }
        }
        (pending, v)
    };
    if pending.is_none() && bufs.is_empty() {
        return Ok(());
    }
    rt.gpu.send_submit(SubmitJob::QueueSubmit { pending, bufs })
}

fn queue_write_buffer(
    c: &mut C<'_>,
    _queue: u32,
    buf: u32,
    off: i64,
    data: u32,
    size: u32,
) -> R<()> {
    if size == 0 {
        return Ok(());
    }
    let rt = rt(c);
    let gpu = rt.gpu.gpu()?;
    let mut guard = rt.gpu.lock();
    let o = &mut *guard;
    let b = obj_ref!(o.map, buf, Buffer);
    o.upload
        .write_buffer(&gpu.device, rt.mem, b, off as u64, data, size)
}

fn queue_write_texture(
    c: &mut C<'_>,
    _queue: u32,
    dst: u32,
    data: u32,
    size: u32,
    layout: u32,
    ext: u32,
) -> R<()> {
    let rt = rt(c);
    let mem = rt.mem;
    let layout = copy_layout(mem, layout)?;
    let ext = extent(mem, ext)?;
    let gpu = rt.gpu.gpu()?;
    let (d, pending) = {
        let mut guard = rt.gpu.lock();
        let o = &mut *guard;
        let d = copy_texture(o, mem, dst)?;
        if o.upload
            .try_write_texture(&gpu.device, mem, d.info(), data, size, layout, ext)?
        {
            return Ok(());
        }
        // Unaligned bytes_per_row or oversized texture: send through `wgpu-submit` after any
        // pending ring uploads so WebGPU queue-timeline order is preserved without stalling.
        (d, o.upload.take_pending(&gpu.device))
    };
    let bytes = mem.read_bytes(data, size as usize)?;
    rt.gpu.send_submit(SubmitJob::WriteTexture {
        pending,
        tex: d.texture,
        mip_level: d.mip_level,
        origin: d.origin,
        aspect: d.aspect,
        bytes,
        layout,
        ext,
    })
}

// ---- surface and presentation -------------------------------------------------------------

fn instance_create_surface(c: &mut C<'_>, _instance: u32, _desc: u32) -> R<u32> {
    rt(c).gpu.gpu()?;
    let id = new_id(c, "Surface")?;
    insert(c, id, Obj::Surface);
    Ok(id)
}

fn surface_configure(c: &mut C<'_>, _surface: u32, cfg: u32) -> R<()> {
    let rt = rt(c);
    let mem = rt.mem;
    let gpu = rt.gpu.gpu()?;
    let caps = gpu.surface.get_capabilities(&gpu.adapter);
    let (mut w, mut h) = (mem.u32(cfg + 24)?, mem.u32(cfg + 28)?);
    if w == 0 || h == 0 {
        (w, h) = crate::platform::canvas_size();
    }
    let alpha = e::composite_alpha_mode(mem.u32(cfg + 40)?);
    let mut usage = wgpu::TextureUsages::from_bits_truncate(mem.u32(cfg + 16)?)
        | wgpu::TextureUsages::COPY_DST
        | wgpu::TextureUsages::RENDER_ATTACHMENT;
    if caps.usages.contains(wgpu::TextureUsages::COPY_SRC) {
        usage |= wgpu::TextureUsages::COPY_SRC;
    }
    let config = wgpu::SurfaceConfiguration {
        usage,
        format: format(mem.u32(cfg + 8)?)?,
        width: w.max(1),
        height: h.max(1),
        present_mode: rt.config.present_mode.to_wgpu(&caps.present_modes),
        desired_maximum_frame_latency: 2,
        alpha_mode: if caps.alpha_modes.contains(&alpha) {
            alpha
        } else {
            wgpu::CompositeAlphaMode::Auto
        },
        view_formats: Vec::new(),
        color_space: wgpu::SurfaceColorSpace::Auto,
    };
    tracing::info!(
        "[WebGPU] surface configured: {}x{} {:?} {:?} (requested {:?})",
        config.width,
        config.height,
        config.format,
        config.present_mode,
        rt.config.present_mode
    );
    crate::timeline::mark(
        "surface",
        serde_json::json!({
            "width": config.width,
            "height": config.height,
            "present_mode": format!("{:?}", config.present_mode),
            "requested": format!("{:?}", rt.config.present_mode),
            "supported": caps.present_modes.iter().map(|m| format!("{m:?}")).collect::<Vec<_>>(),
        }),
    );
    rt.gpu.flush_submit();
    gpu.surface.configure(&gpu.device, &config);
    *crate::runtime::Runtime::lock(&gpu.surface_config) = Some(config);
    Ok(())
}

/// `presentBrowserFrame(device, texture, commandBuffer)`: hand off the frame's unfinished
/// command buffer, upload ring, and presentation to the 1-frame-pipelined `wgpu-submit` thread.
fn present_browser_frame(c: &mut C<'_>, _dev: u32, tex: u32, cmd: u32) -> R<()> {
    static FRAMES: AtomicU64 = AtomicU64::new(0);
    let rt = rt(c);
    let gpu = rt.gpu.gpu()?;
    let (src, cb, pending) = {
        let mut o = rt.gpu.lock();
        let src = obj!(o, tex, Texture);
        let cb = match o.map.get_mut(&cmd) {
            Some(Obj::CommandBuffer(cb)) => cb.take(),
            _ => None,
        };
        let pending = o.upload.take_pending(&gpu.device);
        (src, cb, pending)
    };
    let n = FRAMES.fetch_add(1, Ordering::Relaxed);
    let screenshot = rt
        .gpu
        .screenshot_path()
        .filter(|_| n == 30 || (n > 0 && n.is_multiple_of(120)))
        .map(std::path::Path::to_path_buf);
    let text_box = rt.text_input.overlay_snapshot();
    let show_debug = rt.gpu.show_debug();
    rt.gpu.send_present(SubmitJob::Present {
        rt,
        src,
        cb,
        pending,
        frame_num: n,
        text_box,
        show_debug,
        screenshot,
    })
}

// ---- object lifetime ----------------------------------------------------------------------

fn delete(c: &mut C<'_>, id: u32) -> R<()> {
    let rt = rt(c);
    let mut o = rt.gpu.lock();
    if !matches!(o.map.get(&id), Some(Obj::Device | Obj::Queue)) {
        o.map.remove(&id);
        o.mapped.remove(&id);
        o.encoders.remove(&id);
        o.end_rp(id);
        o.end_cp(id);
    }
    Ok(())
}

fn device_destroy(_c: &mut C<'_>, _dev: u32) -> R<()> {
    tracing::warn!("[WebGPU] engine destroyed the device; ignoring");
    Ok(())
}

pub(crate) fn register(r: &mut Reg<'_>) -> wasmtime::Result<()> {
    gimp!(r, "emscripten_webgpu_get_device", get_device() -> u32);
    gimp!(
        r,
        "wgpuDeviceGetLimits",
        device_get_limits(dev: u32, out: u32) -> u32
    );
    gimp!(
        r,
        "wgpuDeviceGetAdapterInfo",
        device_get_adapter_info(dev: u32, out: u32) -> u32
    );
    gimp!(
        r,
        "wgpuDeviceHasFeature",
        device_has_feature(dev: u32, f: u32) -> u32
    );
    gimp!(r, "emwgpuGetPreferredFormat", get_preferred_format() -> u32);
    gimp!(r, "emwgpuDeviceDestroy", device_destroy(dev: u32));
    gimp!(r, "emwgpuDelete", delete(id: u32));

    gimp!(
        r,
        "emwgpuDeviceCreateBuffer",
        create_buffer(dev: u32, desc: u32, out: u32) -> u32
    );
    gimp!(r, "wgpuBufferGetSize", buffer_get_size(buf: u32) -> i64);
    gimp!(
        r,
        "emwgpuBufferMapAsync",
        buffer_map_async(buf: u32, future: i64, mode: i64, off: u32, size: u32)
    );
    gimp!(
        r,
        "emwgpuBufferGetConstMappedRange",
        buffer_get_const_mapped_range(buf: u32, off: u32, size: u32) -> u32
    );
    gimp!(r, "emwgpuBufferUnmap", buffer_unmap(buf: u32));

    gimp!(
        r,
        "wgpuDeviceCreateTexture",
        create_texture(dev: u32, desc: u32) -> u32
    );
    gimp!(
        r,
        "wgpuTextureCreateView",
        texture_create_view(tex: u32, desc: u32) -> u32
    );
    gimp!(
        r,
        "wgpuTextureGetDepthOrArrayLayers",
        texture_get_depth_or_array_layers(tex: u32) -> u32
    );
    gimp!(
        r,
        "wgpuTextureGetDimension",
        texture_get_dimension(tex: u32) -> u32
    );
    gimp!(r, "wgpuTextureGetUsage", texture_get_usage(tex: u32) -> i64);
    gimp!(
        r,
        "wgpuDeviceCreateSampler",
        create_sampler(dev: u32, desc: u32) -> u32
    );
    gimp!(
        r,
        "wgpuDeviceCreateQuerySet",
        create_query_set(dev: u32, desc: u32) -> u32
    );

    gimp!(
        r,
        "emwgpuDeviceCreateShaderModule",
        create_shader_module(dev: u32, desc: u32, out: u32)
    );
    gimp!(
        r,
        "emwgpuShaderModuleGetCompilationInfo",
        shader_get_compilation_info(module: u32, future: i64, out: u32)
    );
    gimp!(
        r,
        "wgpuDeviceCreateBindGroupLayout",
        create_bind_group_layout(dev: u32, desc: u32) -> u32
    );
    gimp!(
        r,
        "wgpuDeviceCreatePipelineLayout",
        create_pipeline_layout(dev: u32, desc: u32) -> u32
    );
    gimp!(
        r,
        "wgpuDeviceCreateBindGroup",
        create_bind_group(dev: u32, desc: u32) -> u32
    );
    gimp!(
        r,
        "wgpuDeviceCreateComputePipeline",
        create_compute_pipeline(dev: u32, desc: u32) -> u32
    );
    gimp!(
        r,
        "wgpuDeviceCreateRenderPipeline",
        create_render_pipeline(dev: u32, desc: u32) -> u32
    );

    gimp!(
        r,
        "wgpuDeviceCreateCommandEncoder",
        create_command_encoder(dev: u32, desc: u32) -> u32
    );
    gimp!(
        r,
        "wgpuCommandEncoderFinish",
        encoder_finish(enc: u32, desc: u32) -> u32
    );
    gimp!(
        r,
        "wgpuCommandEncoderBeginRenderPass",
        begin_render_pass(enc: u32, desc: u32) -> u32
    );
    gimp!(
        r,
        "wgpuCommandEncoderBeginComputePass",
        begin_compute_pass(enc: u32, desc: u32) -> u32
    );
    gimp!(
        r,
        "wgpuCommandEncoderCopyBufferToBuffer",
        copy_buffer_to_buffer(enc: u32, src: u32, so: i64, dst: u32, d_off: i64, size: i64)
    );
    gimp!(
        r,
        "wgpuCommandEncoderCopyTextureToBuffer",
        copy_texture_to_buffer(enc: u32, src: u32, dst: u32, ext: u32)
    );
    gimp!(
        r,
        "wgpuCommandEncoderCopyTextureToTexture",
        copy_texture_to_texture(enc: u32, src: u32, dst: u32, ext: u32)
    );
    gimp!(
        r,
        "wgpuCommandEncoderResolveQuerySet",
        resolve_query_set(enc: u32, qs: u32, first: u32, count: u32, dst: u32, off: i64)
    );
    gimp!(
        r,
        "wgpuCommandEncoderPushDebugGroup",
        encoder_push_debug_group(enc: u32, label: u32)
    );
    gimp!(
        r,
        "wgpuCommandEncoderPopDebugGroup",
        encoder_pop_debug_group(enc: u32)
    );

    gimp!(
        r,
        "wgpuRenderPassEncoderSetPipeline",
        rp_set_pipeline(pass: u32, pipe: u32)
    );
    gimp!(
        r,
        "wgpuRenderPassEncoderSetBindGroup",
        rp_set_bind_group(pass: u32, index: u32, group: u32, n: u32, at: u32)
    );
    gimp!(
        r,
        "wgpuRenderPassEncoderSetIndexBuffer",
        rp_set_index_buffer(pass: u32, buf: u32, fmt: u32, off: i64, size: i64)
    );
    gimp!(
        r,
        "wgpuRenderPassEncoderSetVertexBuffer",
        rp_set_vertex_buffer(pass: u32, slot: u32, buf: u32, off: i64, size: i64)
    );
    gimp!(
        r,
        "wgpuRenderPassEncoderDraw",
        rp_draw(pass: u32, vc: u32, ic: u32, fv: u32, fi: u32)
    );
    gimp!(
        r,
        "wgpuRenderPassEncoderDrawIndexed",
        rp_draw_indexed(pass: u32, ic: u32, inst: u32, first: u32, base: i32, fi: u32)
    );
    gimp!(
        r,
        "wgpuRenderPassEncoderSetScissorRect",
        rp_set_scissor_rect(pass: u32, x: u32, y: u32, w: u32, h: u32)
    );
    gimp!(
        r,
        "wgpuRenderPassEncoderSetViewport",
        rp_set_viewport(pass: u32, x: f32, y: f32, w: f32, h: f32, min: f32, max: f32)
    );
    gimp!(
        r,
        "wgpuRenderPassEncoderSetStencilReference",
        rp_set_stencil_reference(pass: u32, v: u32)
    );
    gimp!(
        r,
        "wgpuRenderPassEncoderPushDebugGroup",
        rp_push_debug_group(pass: u32, label: u32)
    );
    gimp!(
        r,
        "wgpuRenderPassEncoderPopDebugGroup",
        rp_pop_debug_group(pass: u32)
    );
    gimp!(r, "wgpuRenderPassEncoderEnd", rp_end(pass: u32));

    gimp!(
        r,
        "wgpuComputePassEncoderSetPipeline",
        cp_set_pipeline(pass: u32, pipe: u32)
    );
    gimp!(
        r,
        "wgpuComputePassEncoderSetBindGroup",
        cp_set_bind_group(pass: u32, index: u32, group: u32, n: u32, at: u32)
    );
    gimp!(
        r,
        "wgpuComputePassEncoderDispatchWorkgroups",
        cp_dispatch(pass: u32, x: u32, y: u32, z: u32)
    );
    gimp!(
        r,
        "wgpuComputePassEncoderPushDebugGroup",
        cp_push_debug_group(pass: u32, label: u32)
    );
    gimp!(
        r,
        "wgpuComputePassEncoderPopDebugGroup",
        cp_pop_debug_group(pass: u32)
    );
    gimp!(r, "wgpuComputePassEncoderEnd", cp_end(pass: u32));

    gimp!(
        r,
        "wgpuQueueSubmit",
        queue_submit(queue: u32, n: u32, at: u32)
    );
    gimp!(
        r,
        "wgpuQueueWriteBuffer",
        queue_write_buffer(queue: u32, buf: u32, off: i64, data: u32, size: u32)
    );
    gimp!(
        r,
        "wgpuQueueWriteTexture",
        queue_write_texture(queue: u32, dst: u32, data: u32, size: u32, layout: u32, ext: u32)
    );

    gimp!(
        r,
        "wgpuInstanceCreateSurface",
        instance_create_surface(instance: u32, desc: u32) -> u32
    );
    gimp!(
        r,
        "wgpuSurfaceConfigure",
        surface_configure(surface: u32, cfg: u32)
    );
    gimp!(
        r,
        "presentBrowserFrame",
        present_browser_frame(dev: u32, tex: u32, cmd: u32)
    );
    Ok(())
}
