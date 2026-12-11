//! Host-drawn UI on top of the presented engine frame, rendered with Vello (`vello_cpu`) and
//! laid out with Parley:
//!
//! 1. The focused `TextBox` overlay (`set_text_box_overlay(1)`), using the font the engine asked
//!    for in `setup_font` (downloaded from the engine CDN), falling back to system sans-serif.
//! 2. The optional `--show-debug` stats HUD (FPS, frame-time graph, memory, GPU, engine counters).
//!
//! Each overlay is a [`Layer`]: rasterized on the CPU into a pixmap the size of its own rect,
//! uploaded to a texture, and alpha-blended over the swapchain texture with a viewport-sized quad.
//! Rasterizing only the overlay rects keeps the CPU cost to a few hundred thousand pixels at most,
//! and `vello_cpu` has no `wgpu` dependency, so the engine's `wgpu` version is unconstrained.

use std::borrow::Cow;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

use parley::fontique::{Blob, FontInfoOverride};
use parley::{
    Affinity, Alignment, AlignmentOptions, Cursor, FontContext, FontFamily, FontFamilyName,
    FontStyle, FontWeight, GenericFamily, Layout, LayoutContext, LineHeight, PositionedLayoutItem,
    Selection, StyleProperty,
};
use vello_cpu::kurbo::{Affine, BezPath, Point, Rect, RoundedRect, Shape, Stroke};
use vello_cpu::peniko::Color;
use vello_cpu::{Glyph, Pixmap, RenderContext, Resources};

/// Parley brush: straight-alpha sRGB RGBA8.
type Rgba = [u8; 4];

fn paint(c: Rgba) -> Color {
    Color::from_rgba8(c[0], c[1], c[2], c[3])
}

use crate::runtime::Runtime;
use crate::text_input::{LoadedFont, OverlaySnapshot};

const COMPOSITE_SHADER: &str = r"
struct Out {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs(@builtin(vertex_index) i: u32) -> Out {
    let x = f32((i & 1u) != 0u);
    let y = f32((i & 2u) != 0u);
    var out: Out;
    out.pos = vec4<f32>(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
    out.uv = vec2<f32>(x, y);
    return out;
}

@group(0) @binding(0) var tex: texture_2d<f32>;
@group(0) @binding(1) var samp: sampler;

@fragment
fn fs(in: Out) -> @location(0) vec4<f32> {
    return textureSample(tex, samp, in.uv);
}
";

/// Number of recent frame times kept for the graph and p99.
const FRAME_HISTORY_LEN: usize = 120;
/// How often the HUD's numbers refresh (the graph updates every frame).
const NUMBERS_REFRESH: Duration = Duration::from_millis(250);

// ---- Frame timing ----------------------------------------------------------------------------

/// Rolling frame-timing tracker, updated once per presented frame.
#[derive(Debug)]
pub(crate) struct FrameMetrics {
    last_frame: Option<Instant>,
    durations_ms: VecDeque<f32>,
    shown: Numbers,
    shown_at: Option<Instant>,
}

impl Default for FrameMetrics {
    fn default() -> Self {
        Self {
            last_frame: None,
            durations_ms: VecDeque::with_capacity(FRAME_HISTORY_LEN),
            shown: Numbers::default(),
            shown_at: None,
        }
    }
}

/// FPS figures shown as text (throttled to [`NUMBERS_REFRESH`] so they are readable).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Numbers {
    pub fps: f32,
    pub avg_ms: f32,
    pub p99_ms: f32,
}

#[derive(Debug, Clone)]
pub(crate) struct FrameTiming {
    pub numbers: Numbers,
    /// Oldest first; at most [`FRAME_HISTORY_LEN`] entries.
    pub history: Vec<f32>,
}

impl FrameMetrics {
    /// Record a newly presented frame.
    pub(crate) fn record(&mut self) -> FrameTiming {
        let now = Instant::now();
        if let Some(prev) = self.last_frame {
            if self.durations_ms.len() >= FRAME_HISTORY_LEN {
                self.durations_ms.pop_front();
            }
            self.durations_ms
                .push_back((now - prev).as_secs_f32() * 1000.0);
        }
        self.last_frame = Some(now);
        if self.shown_at.is_none_or(|t| now - t >= NUMBERS_REFRESH) {
            self.shown = summarize(&self.durations_ms);
            self.shown_at = Some(now);
        }
        FrameTiming {
            numbers: self.shown,
            history: self.durations_ms.iter().copied().collect(),
        }
    }
}

fn summarize(durations_ms: &VecDeque<f32>) -> Numbers {
    if durations_ms.is_empty() {
        return Numbers::default();
    }
    let n = durations_ms.len();
    let avg_ms = durations_ms.iter().sum::<f32>() / n as f32;
    let mut sorted: Vec<f32> = durations_ms.iter().copied().collect();
    sorted.sort_by(f32::total_cmp);
    Numbers {
        fps: if avg_ms > 0.001 { 1000.0 / avg_ms } else { 0.0 },
        avg_ms,
        // Nearest rank: the smallest sample with at least 99 % of samples at or below it.
        p99_ms: sorted[(n * 99).div_ceil(100) - 1],
    }
}

// ---- Debug snapshot --------------------------------------------------------------------------

/// Runtime statistics shown by the `--show-debug` HUD.
#[derive(Debug, Clone)]
pub(crate) struct DebugSnapshot {
    pub timing: FrameTiming,
    pub frames_total: u64,
    pub resolution: (u32, u32),
    pub adapter: String,
    pub backend: String,
    pub wasm_mem_mib: u64,
    pub rss_mib: Option<u64>,
    pub threads: usize,
    pub gpu_objects: usize,
    pub uptime: Duration,
}

impl DebugSnapshot {
    /// Gather the HUD's numbers for the frame about to be presented.
    pub(crate) fn collect(
        rt: &Runtime,
        gpu: &super::Gpu,
        frames_total: u64,
        size: (u32, u32),
    ) -> Self {
        let timing = Runtime::lock(&gpu.frame_metrics).record();
        // Reading /proc every frame is wasteful; refresh RSS every 30 frames.
        let rss_mib = {
            let mut cache = Runtime::lock(&gpu.rss_cache);
            if cache.0 == 0 || frames_total.saturating_sub(cache.0) >= 30 {
                *cache = (frames_total.max(1), process_rss_mib());
            }
            cache.1
        };
        Self {
            timing,
            frames_total,
            resolution: size,
            adapter: gpu.adapter_name.clone(),
            backend: gpu.adapter_backend.clone(),
            wasm_mem_mib: rt.mem.len() as u64 / (1024 * 1024),
            rss_mib,
            threads: Runtime::lock(&rt.threads).len(),
            gpu_objects: rt.gpu.lock().map.len(),
            uptime: rt.started.elapsed(),
        }
    }
}

/// Resident set size of this process in MiB (Linux `/proc/self/status`).
fn process_rss_mib() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let kib: u64 = status
        .lines()
        .find_map(|l| l.strip_prefix("VmRSS:"))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()?;
    Some(kib / 1024)
}

// ---- Renderer --------------------------------------------------------------------------------

/// A CPU-rasterized overlay region and the GPU texture it is uploaded to.
#[derive(Default)]
struct Layer {
    /// Destination rect in target pixels (`x, y, w, h`), set for this frame when visible.
    rect: Option<[u32; 4]>,
    pixmap: Option<Pixmap>,
    /// Texture, its bind group and its size.
    gpu: Option<(wgpu::Texture, wgpu::BindGroup, (u32, u32))>,
}

/// Vello CPU + Parley renderer for all host-drawn overlays.
pub(crate) struct OverlayRenderer {
    font_cx: FontContext,
    layout_cx: LayoutContext<Rgba>,
    ctx: RenderContext,
    resources: Resources,
    pipeline: wgpu::RenderPipeline,
    format: wgpu::TextureFormat,
    layer_format: wgpu::TextureFormat,
    bgl: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    text_box: Layer,
    hud: Layer,
    /// CPU time the previous `draw` took (shown in the HUD).
    last_cpu: Duration,
}

impl std::fmt::Debug for OverlayRenderer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OverlayRenderer")
            .field("format", &self.format)
            .finish_non_exhaustive()
    }
}

impl OverlayRenderer {
    pub(crate) fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("charon-overlay-composite"),
            source: wgpu::ShaderSource::Wgsl(COMPOSITE_SHADER.into()),
        });
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("charon-overlay-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("charon-overlay-layout"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("charon-overlay-pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    // vello_cpu produces premultiplied RGBA.
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("charon-overlay-sampler"),
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });
        Self {
            font_cx: FontContext::new(),
            layout_cx: LayoutContext::new(),
            ctx: RenderContext::new(1, 1),
            resources: Resources::new(),
            pipeline,
            format,
            // Pixels are sRGB-encoded; let an sRGB target decode/encode them symmetrically.
            layer_format: if format.remove_srgb_suffix() == format {
                wgpu::TextureFormat::Rgba8Unorm
            } else {
                wgpu::TextureFormat::Rgba8UnormSrgb
            },
            bgl,
            sampler,
            text_box: Layer::default(),
            hud: Layer::default(),
            last_cpu: Duration::ZERO,
        }
    }

    pub(crate) fn format(&self) -> wgpu::TextureFormat {
        self.format
    }

    /// Register faces downloaded by `setup_font` with Parley under their `rbx-<name>` family.
    pub(crate) fn register_fonts(&mut self, fonts: Vec<LoadedFont>) {
        for f in fonts {
            let info = FontInfoOverride {
                family_name: Some(&f.family),
                weight: Some(FontWeight::new(f.weight)),
                style: Some(if f.italic {
                    FontStyle::Italic
                } else {
                    FontStyle::Normal
                }),
                ..Default::default()
            };
            let faces = self
                .font_cx
                .collection
                .register_fonts(Blob::new(f.data), Some(info));
            tracing::debug!(
                "[Overlay] registered font {:?} ({} faces)",
                f.family,
                faces.len()
            );
        }
    }

    /// Draw the visible overlays onto `target` (recorded into `enc`).
    pub(crate) fn draw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        enc: &mut wgpu::CommandEncoder,
        target: &wgpu::Texture,
        text_box: Option<&OverlaySnapshot>,
        debug: Option<&DebugSnapshot>,
    ) {
        let started = Instant::now();
        let (tw, th) = (target.width(), target.height());
        self.text_box.rect = None;
        self.hud.rect = None;
        if let Some(snap) = text_box
            && let Some(rect) = clamp_rect(snap.rect, tw, th)
        {
            self.ctx.reset_and_resize(rect[2] as u16, rect[3] as u16);
            draw_text_box(
                &mut self.ctx,
                &mut self.resources,
                &mut self.font_cx,
                &mut self.layout_cx,
                snap,
                (f64::from(rect[0]), f64::from(rect[1])),
            );
            self.text_box.rect = Some(rect);
            self.rasterize_into(Layer::TEXT_BOX, device, queue);
        }
        if let Some(dbg) = debug {
            let hud = build_hud(&mut self.font_cx, &mut self.layout_cx, dbg, self.last_cpu);
            let pos = [HUD_X, HUD_Y, hud.width.ceil(), hud.height.ceil()];
            if let Some(rect) = clamp_rect(pos, tw, th) {
                self.ctx.reset_and_resize(rect[2] as u16, rect[3] as u16);
                draw_hud(&mut self.ctx, &mut self.resources, &hud, dbg);
                self.hud.rect = Some(rect);
                self.rasterize_into(Layer::HUD, device, queue);
            }
        }
        self.last_cpu = started.elapsed();
        if self.text_box.rect.is_none() && self.hud.rect.is_none() {
            return;
        }

        let view = target.create_view(&wgpu::TextureViewDescriptor::default());
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("charon-overlay-composite"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&self.pipeline);
        for layer in [&self.text_box, &self.hud] {
            if let (Some([x, y, w, h]), Some((_, bg, _))) = (layer.rect, &layer.gpu) {
                pass.set_viewport(x as f32, y as f32, w as f32, h as f32, 0.0, 1.0);
                pass.set_bind_group(0, bg, &[]);
                pass.draw(0..4, 0..1);
            }
        }
    }

    /// Rasterize the current `ctx` scene and upload it into `which` layer's texture.
    fn rasterize_into(&mut self, which: usize, device: &wgpu::Device, queue: &wgpu::Queue) {
        let (layer_format, bgl, sampler) = (self.layer_format, &self.bgl, &self.sampler);
        let layer = if which == Layer::TEXT_BOX {
            &mut self.text_box
        } else {
            &mut self.hud
        };
        let Some([_, _, w, h]) = layer.rect else {
            return;
        };
        let pixmap = match &mut layer.pixmap {
            Some(p) if (u32::from(p.width()), u32::from(p.height())) == (w, h) => p,
            slot => slot.insert(Pixmap::new(w as u16, h as u16)),
        };
        self.ctx.flush();
        self.ctx.render(&mut *pixmap, &mut self.resources);

        if layer.gpu.as_ref().is_none_or(|g| g.2 != (w, h)) {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("charon-overlay-layer"),
                size: wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: layer_format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("charon-overlay-bg"),
                layout: bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(sampler),
                    },
                ],
            });
            layer.gpu = Some((texture, bg, (w, h)));
        }
        let Some((texture, _, _)) = &layer.gpu else {
            return;
        };
        queue.write_texture(
            texture.as_image_copy(),
            pixmap.data_as_u8_slice(),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(w * 4),
                rows_per_image: Some(h),
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
    }
}

impl Layer {
    const TEXT_BOX: usize = 0;
    const HUD: usize = 1;
}

/// Round `[x, y, w, h]` out to whole pixels and clip it to the target; `None` when empty.
fn clamp_rect(r: [f32; 4], tw: u32, th: u32) -> Option<[u32; 4]> {
    if !r.iter().all(|v| v.is_finite()) {
        return None;
    }
    let x0 = r[0].floor().max(0.0) as u32;
    let y0 = r[1].floor().max(0.0) as u32;
    let x1 = ((r[0] + r[2]).ceil().max(0.0) as u32)
        .min(tw)
        .min(x0.saturating_add(u32::from(u16::MAX)));
    let y1 = ((r[1] + r[3]).ceil().max(0.0) as u32)
        .min(th)
        .min(y0.saturating_add(u32::from(u16::MAX)));
    (x1 > x0.saturating_add(1) && y1 > y0.saturating_add(1)).then(|| [x0, y0, x1 - x0, y1 - y0])
}

// ---- Focused TextBox -------------------------------------------------------------------------

/// Draw the text, selection and caret of the focused text box. `origin` is the layer's top-left
/// in target pixels; the snapshot's rect is in target pixels too.
fn draw_text_box(
    ctx: &mut RenderContext,
    res: &mut Resources,
    font_cx: &mut FontContext,
    layout_cx: &mut LayoutContext<Rgba>,
    snap: &OverlaySnapshot,
    origin: (f64, f64),
) {
    let w = f64::from(ctx.width());
    let h = f64::from(ctx.height());
    // Box rect relative to the (clipped) layer.
    let box_x = f64::from(snap.rect[0]) - origin.0;
    let box_y = f64::from(snap.rect[1]) - origin.1;
    let box_w = f64::from(snap.rect[2]);
    let box_h = f64::from(snap.rect[3]);
    let font_size = snap.font_size.clamp(6.0, 200.0);
    let text_color: Rgba = snap
        .color
        .map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8);

    let sans = FontFamilyName::Generic(GenericFamily::SansSerif);
    let families = match snap.font_family.as_deref() {
        Some(name) => vec![FontFamilyName::named(name), sans],
        None => vec![sans],
    };
    let mut builder = layout_cx.ranged_builder(font_cx, &snap.value, 1.0, true);
    builder.push_default(StyleProperty::FontFamily(FontFamily::List(Cow::Owned(
        families,
    ))));
    builder.push_default(StyleProperty::FontSize(font_size));
    builder.push_default(StyleProperty::FontWeight(FontWeight::new(snap.font_weight)));
    builder.push_default(StyleProperty::FontStyle(if snap.font_italic {
        FontStyle::Italic
    } else {
        FontStyle::Normal
    }));
    builder.push_default(StyleProperty::Brush(text_color));
    builder.push_default(StyleProperty::LineHeight(match snap.line_height {
        Some(px) => LineHeight::Absolute(px),
        None => LineHeight::FontSizeRelative(1.2),
    }));
    let mut layout: Layout<Rgba> = builder.build(&snap.value);

    let pad_x = 2.0f32;
    let inner_w = (box_w as f32 - pad_x * 2.0).max(1.0);
    let (alignment, align_factor) = match snap.h_align.as_str() {
        "center" => (Alignment::Center, 0.5),
        "right" | "flex-end" => (Alignment::End, 1.0),
        _ => (Alignment::Start, 0.0),
    };
    // Multiline text wraps and aligns inside the box; single-line text is aligned by hand below
    // so that text wider than the box can scroll instead.
    if snap.multiline {
        layout.set_alignment(alignment, AlignmentOptions::default());
    }
    layout.break_all_lines(snap.multiline.then_some(inner_w));

    let len = snap.value.len();
    let caret = Cursor::from_byte_index(&layout, snap.sel_end.min(len), Affinity::Downstream);
    let caret_box = caret.geometry(&layout, 1.0);

    // Scroll overflowing single-line text horizontally so the caret stays visible.
    let scroll_x = if snap.multiline {
        0.0
    } else if caret_box.x1 > f64::from(inner_w) {
        f64::from(inner_w) - caret_box.x1
    } else {
        f64::from((inner_w - layout.width()).max(0.0) * align_factor)
    };
    let content_h = f64::from(layout.height()).max(f64::from(font_size) * 1.2);
    let top = match snap.v_align.as_str() {
        "flex-start" | "top" => 0.0,
        "flex-end" | "bottom" => (box_h - content_h).max(0.0),
        _ => ((box_h - content_h) * 0.5).max(0.0),
    };
    let tx = (box_x + f64::from(pad_x) + scroll_x).round();
    let ty = (box_y + top).round();
    let to_layer = Affine::translate((tx, ty));

    ctx.push_clip_layer(&Rect::new(0.0, 0.0, w, h).to_path(0.1));

    let (lo, hi) = (
        snap.sel_start.min(snap.sel_end),
        snap.sel_start.max(snap.sel_end),
    );
    if lo < hi {
        let anchor = Cursor::from_byte_index(&layout, lo.min(len), Affinity::Downstream);
        let focus = Cursor::from_byte_index(&layout, hi.min(len), Affinity::Downstream);
        ctx.set_transform(to_layer);
        ctx.set_paint(Color::from_rgba8(66, 133, 244, 110));
        for (bbox, _) in Selection::new(anchor, focus).geometry(&layout) {
            ctx.fill_rect(&Rect::new(bbox.x0, bbox.y0, bbox.x1, bbox.y1));
        }
    }

    draw_layout(ctx, res, &layout, to_layer);

    ctx.set_transform(to_layer);
    ctx.set_paint(paint(text_color));
    let caret_h = (caret_box.y1 - caret_box.y0).max(f64::from(font_size));
    let cx = caret_box.x0.round();
    ctx.fill_rect(&Rect::new(
        cx,
        caret_box.y0,
        cx + 1.0,
        caret_box.y0 + caret_h,
    ));

    ctx.pop_layer();
}

// ---- --show-debug HUD ------------------------------------------------------------------------

const HUD_X: f32 = 12.0;
/// Below the engine's 58 px top bar so the HUD doesn't cover the menu and chat buttons.
const HUD_Y: f32 = 64.0;
const HUD_W: f64 = 300.0;
const HUD_PAD: f64 = 10.0;
const GRAPH_H: f64 = 36.0;
const GAP: f64 = 8.0;

struct Hud {
    header: Layout<Rgba>,
    body: Layout<Rgba>,
    accent: Rgba,
    width: f32,
    height: f32,
}

fn build_hud(
    font_cx: &mut FontContext,
    layout_cx: &mut LayoutContext<Rgba>,
    dbg: &DebugSnapshot,
    overlay_cpu: Duration,
) -> Hud {
    let n = dbg.timing.numbers;
    let accent = if n.fps >= 55.0 {
        [96, 232, 138, 255]
    } else if n.fps >= 30.0 {
        [245, 200, 76, 255]
    } else {
        [245, 96, 96, 255]
    };
    let label: Rgba = [148, 163, 184, 255];
    let value: Rgba = [241, 245, 249, 255];
    let inner_w = (HUD_W - HUD_PAD * 2.0) as f32;

    let header_text = format!(
        "{:.0} FPS  {:.1} ms  p99 {:.1} ms",
        n.fps, n.avg_ms, n.p99_ms
    );
    let mut builder = layout_cx.ranged_builder(font_cx, &header_text, 1.0, true);
    builder.push_default(StyleProperty::FontFamily(FontFamily::Single(
        FontFamilyName::Generic(GenericFamily::Monospace),
    )));
    builder.push_default(StyleProperty::FontSize(14.0));
    builder.push_default(StyleProperty::FontWeight(FontWeight::BOLD));
    builder.push_default(StyleProperty::Brush(accent));
    let mut header = builder.build(&header_text);
    header.break_all_lines(Some(inner_w));

    let secs = dbg.uptime.as_secs();
    let mem = match dbg.rss_mib {
        Some(rss) => format!("wasm {} MiB, RSS {rss} MiB", dbg.wasm_mem_mib),
        None => format!("wasm {} MiB", dbg.wasm_mem_mib),
    };
    let rows = [
        (
            "RES ",
            format!("{}x{} {}", dbg.resolution.0, dbg.resolution.1, dbg.backend),
        ),
        ("GPU ", dbg.adapter.clone()),
        ("MEM ", mem),
        (
            "ENG ",
            format!("{} threads, {} GPU objects", dbg.threads, dbg.gpu_objects),
        ),
        (
            "OVL ",
            format!(
                "{:.2} ms CPU (overlay raster + upload)",
                overlay_cpu.as_secs_f64() * 1000.0
            ),
        ),
        (
            "RUN ",
            format!(
                "{:02}:{:02}:{:02}, frame {}",
                secs / 3600,
                secs / 60 % 60,
                secs % 60,
                dbg.frames_total
            ),
        ),
    ];
    let mut text = String::new();
    let mut labels = Vec::with_capacity(rows.len());
    for (label_text, row) in &rows {
        if !text.is_empty() {
            text.push('\n');
        }
        labels.push(text.len()..text.len() + label_text.len());
        text.push_str(label_text);
        text.push_str(row);
    }
    let mut builder = layout_cx.ranged_builder(font_cx, &text, 1.0, true);
    builder.push_default(StyleProperty::FontFamily(FontFamily::Single(
        FontFamilyName::Generic(GenericFamily::Monospace),
    )));
    builder.push_default(StyleProperty::FontSize(12.0));
    builder.push_default(StyleProperty::Brush(value));
    builder.push_default(StyleProperty::LineHeight(LineHeight::FontSizeRelative(
        1.35,
    )));
    for range in labels {
        builder.push(StyleProperty::Brush(label), range);
    }
    let mut body = builder.build(&text);
    body.break_all_lines(Some(inner_w));

    let height =
        HUD_PAD * 2.0 + f64::from(header.height()) + GAP + GRAPH_H + GAP + f64::from(body.height());
    Hud {
        header,
        body,
        accent,
        width: HUD_W as f32,
        height: height as f32,
    }
}

fn draw_hud(ctx: &mut RenderContext, res: &mut Resources, hud: &Hud, dbg: &DebugSnapshot) {
    let w = f64::from(hud.width);
    let h = f64::from(hud.height);
    let card = RoundedRect::new(0.5, 0.5, w - 0.5, h - 0.5, 8.0).to_path(0.1);
    ctx.set_transform(Affine::IDENTITY);
    ctx.set_paint(Color::from_rgba8(12, 14, 20, 210));
    ctx.fill_path(&card);
    ctx.set_stroke(Stroke::new(1.0));
    ctx.set_paint(Color::from_rgba8(255, 255, 255, 40));
    ctx.stroke_path(&card);

    let x = HUD_PAD;
    let header_y = HUD_PAD;
    draw_layout(ctx, res, &hud.header, Affine::translate((x, header_y)));

    // Frame-time graph: one sample per column, 60 FPS reference line.
    let gx = x;
    let gy = header_y + f64::from(hud.header.height()) + GAP;
    let gw = w - HUD_PAD * 2.0;
    ctx.set_transform(Affine::IDENTITY);
    ctx.set_paint(Color::from_rgba8(255, 255, 255, 14));
    ctx.fill_path(&RoundedRect::new(gx, gy, gx + gw, gy + GRAPH_H, 4.0).to_path(0.1));

    let history = &dbg.timing.history;
    let y_max = f64::from(history.iter().copied().fold(0.0f32, f32::max)).clamp(33.4, 100.0);
    let y_of = |ms: f64| gy + GRAPH_H * (1.0 - ms.clamp(0.0, y_max) / y_max);
    let mut reference = BezPath::new();
    reference.move_to(Point::new(gx, y_of(1000.0 / 60.0).round() + 0.5));
    reference.line_to(Point::new(gx + gw, y_of(1000.0 / 60.0).round() + 0.5));
    ctx.set_stroke(Stroke::new(1.0));
    ctx.set_paint(Color::from_rgba8(148, 163, 184, 90));
    ctx.stroke_path(&reference);

    if history.len() >= 2 {
        let step = gw / (FRAME_HISTORY_LEN - 1) as f64;
        let x0 = gx + gw - step * (history.len() - 1) as f64;
        let mut line = BezPath::new();
        for (i, &ms) in history.iter().enumerate() {
            let p = Point::new(x0 + step * i as f64, y_of(f64::from(ms)));
            if i == 0 {
                line.move_to(p);
            } else {
                line.line_to(p);
            }
        }
        let mut area = line.clone();
        area.line_to(Point::new(gx + gw, gy + GRAPH_H));
        area.line_to(Point::new(x0, gy + GRAPH_H));
        area.close_path();
        ctx.set_paint(paint(hud.accent).with_alpha(0.18));
        ctx.fill_path(&area);
        ctx.set_stroke(Stroke::new(1.25));
        ctx.set_paint(paint(hud.accent));
        ctx.stroke_path(&line);
    }

    draw_layout(
        ctx,
        res,
        &hud.body,
        Affine::translate((x, gy + GRAPH_H + GAP)),
    );
}

/// Draw every glyph run of a Parley layout, positioned by `transform`.
fn draw_layout(
    ctx: &mut RenderContext,
    res: &mut Resources,
    layout: &Layout<Rgba>,
    transform: Affine,
) {
    ctx.set_transform(transform);
    for line in layout.lines() {
        for item in line.items() {
            let PositionedLayoutItem::GlyphRun(glyph_run) = item else {
                continue;
            };
            let run = glyph_run.run();
            let glyphs = glyph_run.positioned_glyphs().map(|g| Glyph {
                id: g.id,
                x: g.x,
                y: g.y,
            });
            ctx.set_paint(paint(glyph_run.style().brush));
            let skew = run
                .synthesis()
                .skew()
                .map(|deg| Affine::skew(f64::from(deg).to_radians().tan(), 0.0));
            let coords: Vec<i16> = run
                .normalized_coords()
                .iter()
                .map(|c| c.to_bits())
                .collect();
            let result = ctx
                .glyph_run(res, run.font())
                .font_size(run.font_size())
                .hint(skew.is_none())
                .glyph_transform(skew.unwrap_or(Affine::IDENTITY))
                .normalized_coords(&coords)
                .fill_glyphs(glyphs);
            if let Err(e) = result {
                tracing::debug!("[Overlay] glyph run failed: {e:?}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summarize_reports_average_fps_and_p99() {
        let d: VecDeque<f32> = [10.0, 10.0, 10.0, 50.0].into_iter().collect();
        let n = summarize(&d);
        assert!((n.avg_ms - 20.0).abs() < 1e-4);
        assert!((n.fps - 50.0).abs() < 1e-3);
        assert!(
            (n.p99_ms - 50.0).abs() < 1e-4,
            "one slow frame in four is above p99"
        );
        let mut d: VecDeque<f32> = std::iter::repeat_n(10.0, 99).collect();
        d.push_back(50.0);
        assert!(
            (summarize(&d).p99_ms - 10.0).abs() < 1e-4,
            "1 % of frames may be slower"
        );
        assert_eq!(summarize(&VecDeque::new()), Numbers::default());
    }

    #[test]
    fn clamp_rect_clips_to_target() {
        assert_eq!(
            clamp_rect([-5.0, 10.5, 50.0, 20.0], 100, 100),
            Some([0, 10, 45, 21])
        );
        assert_eq!(
            clamp_rect([90.0, 90.0, 50.0, 50.0], 100, 100),
            Some([90, 90, 10, 10])
        );
        assert_eq!(clamp_rect([200.0, 0.0, 10.0, 10.0], 100, 100), None);
        assert_eq!(clamp_rect([f32::NAN, 0.0, 10.0, 10.0], 100, 100), None);
    }

    proptest::proptest! {
        /// Whatever the engine sends, the clamped rect is non-empty and inside the target.
        #[test]
        fn clamp_rect_stays_inside(
            r in proptest::array::uniform4(proptest::num::f32::ANY),
            tw in 0u32..10_000,
            th in 0u32..10_000,
        ) {
            if let Some([x, y, w, h]) = clamp_rect(r, tw, th) {
                proptest::prop_assert!(w > 1 && h > 1);
                proptest::prop_assert!(x + w <= tw && y + h <= th);
            }
        }
    }
}
