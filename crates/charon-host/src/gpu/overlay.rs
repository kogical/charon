//! Renders the focused text-input overlay (`set_text_box_overlay(1)`) on top of the presented
//! frame.
//!
//! When a `TextBox` is focused, `WebClient.wasm` hides its own rendered text and relies on the
//! host's HTML `<input>` / `<textarea>` overlay (`zIndex = 100`) to display the text, selection
//! and caret. We rasterize that text with `ab_glyph` into a small RGBA texture and composite it
//! onto the frame in `presentBrowserFrame`.

use ab_glyph::{Font, FontVec, PxScale, ScaleFont};

use crate::text_input::OverlaySnapshot;

const SHADER: &str = r"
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

const FONT_CANDIDATES: &[&str] = &[
    "/usr/share/fonts/liberation/LiberationSans-Regular.ttf",
    "/usr/share/fonts/TTF/DejaVuSans.ttf",
    "/usr/share/fonts/noto/NotoSans-Regular.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
    "/usr/share/fonts/gnu-free/FreeSans.ttf",
];

/// Cached wgpu pipeline and rasterized overlay texture.
pub(crate) struct TextOverlay {
    pipeline: wgpu::RenderPipeline,
    format: wgpu::TextureFormat,
    bgl: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    font: Option<FontVec>,
    last: Option<OverlaySnapshot>,
    tex_size: (u32, u32),
    texture: Option<wgpu::Texture>,
    bind_group: Option<wgpu::BindGroup>,
}

impl std::fmt::Debug for TextOverlay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextOverlay").finish_non_exhaustive()
    }
}

impl TextOverlay {
    pub(crate) fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("charon-text-overlay"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("charon-text-overlay-bgl"),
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
            label: Some("charon-text-overlay-layout"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("charon-text-overlay-pipeline"),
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
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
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
            label: Some("charon-text-overlay-sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let font = load_font();
        Self {
            pipeline,
            format,
            bgl,
            sampler,
            font,
            last: None,
            tex_size: (0, 0),
            texture: None,
            bind_group: None,
        }
    }

    pub(crate) fn format(&self) -> wgpu::TextureFormat {
        self.format
    }

    /// Composite `snap` onto `target` at its canvas rectangle.
    pub(crate) fn draw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        enc: &mut wgpu::CommandEncoder,
        target: &wgpu::Texture,
        snap: &OverlaySnapshot,
    ) {
        let tw = target.width();
        let th = target.height();
        let x = snap.rect[0].max(0.0);
        let y = snap.rect[1].max(0.0);
        let w = snap.rect[2].min(tw as f32 - x).floor();
        let h = snap.rect[3].min(th as f32 - y).floor();
        if w < 2.0 || h < 2.0 {
            return;
        }
        let (rw, rh) = (w as u32, h as u32);
        if self.last.as_ref() != Some(snap) || self.tex_size != (rw, rh) {
            let pixels = rasterize(self.font.as_ref(), snap, rw, rh);
            if self.tex_size != (rw, rh) || self.texture.is_none() {
                let texture = device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("charon-text-overlay-tex"),
                    size: wgpu::Extent3d {
                        width: rw,
                        height: rh,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                    texture_binding_view_dimension: None,
                });
                let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
                let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("charon-text-overlay-bg"),
                    layout: &self.bgl,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(&view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::Sampler(&self.sampler),
                        },
                    ],
                });
                self.texture = Some(texture);
                self.bind_group = Some(bg);
                self.tex_size = (rw, rh);
            }
            if let Some(tex) = &self.texture {
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: tex,
                        mip_level: 0,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    &pixels,
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(rw * 4),
                        rows_per_image: Some(rh),
                    },
                    wgpu::Extent3d {
                        width: rw,
                        height: rh,
                        depth_or_array_layers: 1,
                    },
                );
            }
            self.last = Some(snap.clone());
        }
        let Some(bg) = &self.bind_group else {
            return;
        };
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("charon-text-overlay-pass"),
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
        pass.set_viewport(x, y, w, h, 0.0, 1.0);
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, bg, &[]);
        pass.draw(0..4, 0..1);
    }
}

fn load_font() -> Option<FontVec> {
    for path in FONT_CANDIDATES {
        if let Ok(bytes) = std::fs::read(path)
            && let Ok(font) = FontVec::try_from_vec(bytes)
        {
            tracing::debug!("[TextOverlay] loaded font {path}");
            return Some(font);
        }
    }
    tracing::warn!("[TextOverlay] no system sans-serif font found; focused text will not render");
    None
}

fn rasterize(font: Option<&FontVec>, snap: &OverlaySnapshot, width: u32, height: u32) -> Vec<u8> {
    let mut buf = vec![0u8; (width as usize) * (height as usize) * 4];
    let Some(font) = font else {
        return buf;
    };
    let font_size = snap.font_size.clamp(8.0, 96.0);
    let scale = PxScale::from(font_size);
    let sf = font.as_scaled(scale);
    let ascent = sf.ascent();
    let descent = sf.descent();
    let line_h = (ascent - descent).max(font_size);

    // Measure character x positions (byte offset → x).
    let mut positions: Vec<(usize, f32)> = Vec::with_capacity(snap.value.len() + 1);
    let mut pen_x = 0.0f32;
    let mut prev = None;
    for (idx, ch) in snap.value.char_indices() {
        let gid = sf.glyph_id(ch);
        if let Some(p) = prev {
            pen_x += sf.kern(p, gid);
        }
        positions.push((idx, pen_x));
        pen_x += sf.h_advance(gid);
        prev = Some(gid);
    }
    positions.push((snap.value.len(), pen_x));
    let total_w = pen_x;

    let pad_x = 2.0f32;
    let base_x = match snap.h_align.as_str() {
        "center" => ((width as f32 - total_w) * 0.5).max(pad_x),
        "right" => (width as f32 - total_w - pad_x).max(pad_x),
        _ => {
            // Scroll left if text is wider than the box so the caret stays visible.
            let caret_x = x_for_byte(&positions, snap.sel_end);
            if caret_x + pad_x > width as f32 - 4.0 {
                (width as f32 - 4.0) - caret_x
            } else {
                pad_x
            }
        }
    };
    let top_y = match snap.v_align.as_str() {
        "flex-start" | "top" => 1.0,
        "flex-end" | "bottom" => (height as f32 - line_h - 1.0).max(0.0),
        _ => ((height as f32 - line_h) * 0.5).max(0.0),
    };
    let baseline = top_y + ascent;

    let red = (snap.color[0].clamp(0.0, 1.0) * 255.0) as u8;
    let green = (snap.color[1].clamp(0.0, 1.0) * 255.0) as u8;
    let blue = (snap.color[2].clamp(0.0, 1.0) * 255.0) as u8;
    let a_mul = snap.color[3].clamp(0.0, 1.0);

    // Selection highlight.
    if snap.sel_start < snap.sel_end {
        let sx0 = (base_x + x_for_byte(&positions, snap.sel_start)).floor() as i32;
        let sx1 = (base_x + x_for_byte(&positions, snap.sel_end)).ceil() as i32;
        let sy0 = top_y.floor() as i32;
        let sy1 = (top_y + line_h).ceil() as i32;
        fill_rect(
            &mut buf,
            width,
            height,
            sx0,
            sy0,
            sx1,
            sy1,
            [66, 133, 244, 140],
        );
    }

    // Glyphs.
    for ((_idx, gx), ch) in positions.iter().copied().zip(snap.value.chars()) {
        let glyph = sf
            .glyph_id(ch)
            .with_scale_and_position(scale, ab_glyph::point(base_x + gx, baseline));
        if let Some(outlined) = font.outline_glyph(glyph) {
            let bb = outlined.px_bounds();
            outlined.draw(|px, py, cov| {
                let dx = bb.min.x as i32 + px as i32;
                let dy = bb.min.y as i32 + py as i32;
                if dx >= 0 && dy >= 0 && (dx as u32) < width && (dy as u32) < height {
                    let alpha = (cov * a_mul * 255.0).round().clamp(0.0, 255.0) as u8;
                    blend_pixel(
                        &mut buf,
                        width,
                        dx as u32,
                        dy as u32,
                        [red, green, blue, alpha],
                    );
                }
            });
        }
    }

    // 1 px caret at `sel_end`.
    let cx = (base_x + x_for_byte(&positions, snap.sel_end)).round() as i32;
    let cy0 = top_y.floor() as i32;
    let cy1 = (top_y + line_h).ceil() as i32;
    fill_rect(
        &mut buf,
        width,
        height,
        cx,
        cy0,
        cx + 1,
        cy1,
        [red, green, blue, (a_mul * 255.0) as u8],
    );

    buf
}

fn x_for_byte(positions: &[(usize, f32)], byte: usize) -> f32 {
    for &(off, x) in positions {
        if off >= byte {
            return x;
        }
    }
    positions.last().map_or(0.0, |&(_, x)| x)
}

fn fill_rect(buf: &mut [u8], w: u32, h: u32, x0: i32, y0: i32, x1: i32, y1: i32, rgba: [u8; 4]) {
    let x0 = x0.max(0) as u32;
    let y0 = y0.max(0) as u32;
    let x1 = x1.clamp(0, w as i32) as u32;
    let y1 = y1.clamp(0, h as i32) as u32;
    for y in y0..y1 {
        for x in x0..x1 {
            blend_pixel(buf, w, x, y, rgba);
        }
    }
}

fn blend_pixel(buf: &mut [u8], stride: u32, px: u32, py: u32, src: [u8; 4]) {
    if src[3] == 0 {
        return;
    }
    let off = ((py as usize) * (stride as usize) + (px as usize)) * 4;
    let sa = f32::from(src[3]) / 255.0;
    let da = f32::from(buf[off + 3]) / 255.0;
    let out_a = sa + da * (1.0 - sa);
    if out_a <= 0.0 {
        return;
    }
    for ch in 0..3 {
        let val = (f32::from(src[ch]) * sa + f32::from(buf[off + ch]) * da * (1.0 - sa)) / out_a;
        buf[off + ch] = val.round().clamp(0.0, 255.0) as u8;
    }
    buf[off + 3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
}
