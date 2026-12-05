//! emdawnwebgpu (`webgpu.h`) enum values → wgpu types.
//!
//! Values are the glue's enum tables (`WebGPU.TextureFormat` etc.): 0 is `Undefined`, real values
//! start at 1, except the binding-type enums where 1 is `Undefined` too (0 is `BindingNotUsed`).

use wgpu::{AstcBlock, AstcChannel, TextureFormat as F, VertexFormat as V};

/// `WGPUTextureFormat` → wgpu, in table order starting at 1.
const TEXTURE_FORMATS: &[Option<F>] = &[
    Some(F::R8Unorm),
    Some(F::R8Snorm),
    Some(F::R8Uint),
    Some(F::R8Sint),
    Some(F::R16Unorm),
    Some(F::R16Snorm),
    Some(F::R16Uint),
    Some(F::R16Sint),
    Some(F::R16Float),
    Some(F::Rg8Unorm),
    Some(F::Rg8Snorm),
    Some(F::Rg8Uint),
    Some(F::Rg8Sint),
    Some(F::R32Float),
    Some(F::R32Uint),
    Some(F::R32Sint),
    Some(F::Rg16Unorm),
    Some(F::Rg16Snorm),
    Some(F::Rg16Uint),
    Some(F::Rg16Sint),
    Some(F::Rg16Float),
    Some(F::Rgba8Unorm),
    Some(F::Rgba8UnormSrgb),
    Some(F::Rgba8Snorm),
    Some(F::Rgba8Uint),
    Some(F::Rgba8Sint),
    Some(F::Bgra8Unorm),
    Some(F::Bgra8UnormSrgb),
    Some(F::Rgb10a2Uint),
    Some(F::Rgb10a2Unorm),
    Some(F::Rg11b10Ufloat),
    Some(F::Rgb9e5Ufloat),
    Some(F::Rg32Float),
    Some(F::Rg32Uint),
    Some(F::Rg32Sint),
    Some(F::Rgba16Unorm),
    Some(F::Rgba16Snorm),
    Some(F::Rgba16Uint),
    Some(F::Rgba16Sint),
    Some(F::Rgba16Float),
    Some(F::Rgba32Float),
    Some(F::Rgba32Uint),
    Some(F::Rgba32Sint),
    Some(F::Stencil8),
    Some(F::Depth16Unorm),
    Some(F::Depth24Plus),
    Some(F::Depth24PlusStencil8),
    Some(F::Depth32Float),
    Some(F::Depth32FloatStencil8),
    Some(F::Bc1RgbaUnorm),
    Some(F::Bc1RgbaUnormSrgb),
    Some(F::Bc2RgbaUnorm),
    Some(F::Bc2RgbaUnormSrgb),
    Some(F::Bc3RgbaUnorm),
    Some(F::Bc3RgbaUnormSrgb),
    Some(F::Bc4RUnorm),
    Some(F::Bc4RSnorm),
    Some(F::Bc5RgUnorm),
    Some(F::Bc5RgSnorm),
    Some(F::Bc6hRgbUfloat),
    Some(F::Bc6hRgbFloat),
    Some(F::Bc7RgbaUnorm),
    Some(F::Bc7RgbaUnormSrgb),
    Some(F::Etc2Rgb8Unorm),
    Some(F::Etc2Rgb8UnormSrgb),
    Some(F::Etc2Rgb8A1Unorm),
    Some(F::Etc2Rgb8A1UnormSrgb),
    Some(F::Etc2Rgba8Unorm),
    Some(F::Etc2Rgba8UnormSrgb),
    Some(F::EacR11Unorm),
    Some(F::EacR11Snorm),
    Some(F::EacRg11Unorm),
    Some(F::EacRg11Snorm),
];

const ASTC_BLOCKS: [AstcBlock; 14] = [
    AstcBlock::B4x4,
    AstcBlock::B5x4,
    AstcBlock::B5x5,
    AstcBlock::B6x5,
    AstcBlock::B6x6,
    AstcBlock::B8x5,
    AstcBlock::B8x6,
    AstcBlock::B8x8,
    AstcBlock::B10x5,
    AstcBlock::B10x6,
    AstcBlock::B10x8,
    AstcBlock::B10x10,
    AstcBlock::B12x10,
    AstcBlock::B12x12,
];

/// `WGPUTextureFormat` (0 = undefined).
#[must_use]
pub fn texture_format(v: u32) -> Option<F> {
    let i = (v as usize).checked_sub(1)?;
    if let Some(f) = TEXTURE_FORMATS.get(i) {
        return *f;
    }
    // ASTC follows the table: 14 blocks × (unorm, unorm-srgb).
    let a = i - TEXTURE_FORMATS.len();
    let block = *ASTC_BLOCKS.get(a / 2)?;
    let channel = if a.is_multiple_of(2) {
        AstcChannel::Unorm
    } else {
        AstcChannel::UnormSrgb
    };
    Some(F::Astc { block, channel })
}

/// wgpu → `WGPUTextureFormat` for the few formats a surface can have.
#[must_use]
pub fn texture_format_id(f: F) -> u32 {
    TEXTURE_FORMATS
        .iter()
        .position(|x| *x == Some(f))
        .map_or(0, |i| i as u32 + 1)
}

const VERTEX_FORMATS: &[Option<V>] = &[
    Some(V::Uint8),
    Some(V::Uint8x2),
    Some(V::Uint8x4),
    Some(V::Sint8),
    Some(V::Sint8x2),
    Some(V::Sint8x4),
    Some(V::Unorm8),
    Some(V::Unorm8x2),
    Some(V::Unorm8x4),
    Some(V::Snorm8),
    Some(V::Snorm8x2),
    Some(V::Snorm8x4),
    Some(V::Uint16),
    Some(V::Uint16x2),
    Some(V::Uint16x4),
    Some(V::Sint16),
    Some(V::Sint16x2),
    Some(V::Sint16x4),
    Some(V::Unorm16),
    Some(V::Unorm16x2),
    Some(V::Unorm16x4),
    Some(V::Snorm16),
    Some(V::Snorm16x2),
    Some(V::Snorm16x4),
    Some(V::Float16),
    Some(V::Float16x2),
    Some(V::Float16x4),
    Some(V::Float32),
    Some(V::Float32x2),
    Some(V::Float32x3),
    Some(V::Float32x4),
    Some(V::Uint32),
    Some(V::Uint32x2),
    Some(V::Uint32x3),
    Some(V::Uint32x4),
    Some(V::Sint32),
    Some(V::Sint32x2),
    Some(V::Sint32x3),
    Some(V::Sint32x4),
    Some(V::Unorm10_10_10_2),
    Some(V::Unorm8x4Bgra),
    None, // snorm10-10-10-2: not in wgpu
];

#[must_use]
pub fn vertex_format(v: u32) -> Option<V> {
    VERTEX_FORMATS.get((v as usize).checked_sub(1)?).copied()?
}

macro_rules! table {
    ($(#[$m:meta])* $name:ident -> $ty:ty, default $def:expr, [$($v:expr),* $(,)?]) => {
        $(#[$m])*
        #[must_use]
        pub fn $name(v: u32) -> $ty {
            const T: &[$ty] = &[$($v),*];
            (v as usize).checked_sub(1).and_then(|i| T.get(i).copied()).unwrap_or($def)
        }
    };
}

table!(address_mode -> wgpu::AddressMode, default wgpu::AddressMode::ClampToEdge, [
    wgpu::AddressMode::ClampToEdge, wgpu::AddressMode::Repeat, wgpu::AddressMode::MirrorRepeat,
]);
table!(filter_mode -> wgpu::FilterMode, default wgpu::FilterMode::Nearest, [
    wgpu::FilterMode::Nearest, wgpu::FilterMode::Linear,
]);
table!(mipmap_filter_mode -> wgpu::MipmapFilterMode, default wgpu::MipmapFilterMode::Nearest, [
    wgpu::MipmapFilterMode::Nearest, wgpu::MipmapFilterMode::Linear,
]);
table!(compare_function_or -> Option<wgpu::CompareFunction>, default None, [
    Some(wgpu::CompareFunction::Never), Some(wgpu::CompareFunction::Less),
    Some(wgpu::CompareFunction::Equal), Some(wgpu::CompareFunction::LessEqual),
    Some(wgpu::CompareFunction::Greater), Some(wgpu::CompareFunction::NotEqual),
    Some(wgpu::CompareFunction::GreaterEqual), Some(wgpu::CompareFunction::Always),
]);
table!(blend_factor -> Option<wgpu::BlendFactor>, default None, [
    Some(wgpu::BlendFactor::Zero), Some(wgpu::BlendFactor::One), Some(wgpu::BlendFactor::Src),
    Some(wgpu::BlendFactor::OneMinusSrc), Some(wgpu::BlendFactor::SrcAlpha),
    Some(wgpu::BlendFactor::OneMinusSrcAlpha), Some(wgpu::BlendFactor::Dst),
    Some(wgpu::BlendFactor::OneMinusDst), Some(wgpu::BlendFactor::DstAlpha),
    Some(wgpu::BlendFactor::OneMinusDstAlpha), Some(wgpu::BlendFactor::SrcAlphaSaturated),
    Some(wgpu::BlendFactor::Constant), Some(wgpu::BlendFactor::OneMinusConstant),
    Some(wgpu::BlendFactor::Src1), Some(wgpu::BlendFactor::OneMinusSrc1),
    Some(wgpu::BlendFactor::Src1Alpha), Some(wgpu::BlendFactor::OneMinusSrc1Alpha),
]);
table!(blend_operation -> wgpu::BlendOperation, default wgpu::BlendOperation::Add, [
    wgpu::BlendOperation::Add, wgpu::BlendOperation::Subtract,
    wgpu::BlendOperation::ReverseSubtract, wgpu::BlendOperation::Min, wgpu::BlendOperation::Max,
]);
table!(stencil_operation -> wgpu::StencilOperation, default wgpu::StencilOperation::Keep, [
    wgpu::StencilOperation::Keep, wgpu::StencilOperation::Zero, wgpu::StencilOperation::Replace,
    wgpu::StencilOperation::Invert, wgpu::StencilOperation::IncrementClamp,
    wgpu::StencilOperation::DecrementClamp, wgpu::StencilOperation::IncrementWrap,
    wgpu::StencilOperation::DecrementWrap,
]);
table!(cull_mode -> Option<wgpu::Face>, default None, [
    None, Some(wgpu::Face::Front), Some(wgpu::Face::Back),
]);
table!(front_face -> wgpu::FrontFace, default wgpu::FrontFace::Ccw, [
    wgpu::FrontFace::Ccw, wgpu::FrontFace::Cw,
]);
table!(index_format_or -> Option<wgpu::IndexFormat>, default None, [
    Some(wgpu::IndexFormat::Uint16), Some(wgpu::IndexFormat::Uint32),
]);
table!(primitive_topology -> wgpu::PrimitiveTopology, default wgpu::PrimitiveTopology::TriangleList, [
    wgpu::PrimitiveTopology::PointList, wgpu::PrimitiveTopology::LineList,
    wgpu::PrimitiveTopology::LineStrip, wgpu::PrimitiveTopology::TriangleList,
    wgpu::PrimitiveTopology::TriangleStrip,
]);
table!(vertex_step_mode -> wgpu::VertexStepMode, default wgpu::VertexStepMode::Vertex, [
    wgpu::VertexStepMode::Vertex, wgpu::VertexStepMode::Instance,
]);
table!(texture_dimension -> wgpu::TextureDimension, default wgpu::TextureDimension::D2, [
    wgpu::TextureDimension::D1, wgpu::TextureDimension::D2, wgpu::TextureDimension::D3,
]);
table!(texture_view_dimension_or -> Option<wgpu::TextureViewDimension>, default None, [
    Some(wgpu::TextureViewDimension::D1), Some(wgpu::TextureViewDimension::D2),
    Some(wgpu::TextureViewDimension::D2Array), Some(wgpu::TextureViewDimension::Cube),
    Some(wgpu::TextureViewDimension::CubeArray), Some(wgpu::TextureViewDimension::D3),
]);
table!(texture_aspect -> wgpu::TextureAspect, default wgpu::TextureAspect::All, [
    wgpu::TextureAspect::All, wgpu::TextureAspect::StencilOnly, wgpu::TextureAspect::DepthOnly,
]);
table!(query_type -> wgpu::QueryType, default wgpu::QueryType::Occlusion, [
    wgpu::QueryType::Occlusion, wgpu::QueryType::Timestamp,
]);
table!(composite_alpha_mode -> wgpu::CompositeAlphaMode, default wgpu::CompositeAlphaMode::Auto, [
    wgpu::CompositeAlphaMode::Opaque, wgpu::CompositeAlphaMode::PreMultiplied,
    wgpu::CompositeAlphaMode::PostMultiplied, wgpu::CompositeAlphaMode::Inherit,
]);

/// `WGPULoadOp` with the clear value already applied.
#[must_use]
pub fn load_op<T>(v: u32, clear: T) -> wgpu::LoadOp<T> {
    if v == 2 {
        wgpu::LoadOp::Clear(clear)
    } else {
        wgpu::LoadOp::Load
    }
}

#[must_use]
pub fn store_op(v: u32) -> wgpu::StoreOp {
    if v == 2 {
        wgpu::StoreOp::Discard
    } else {
        wgpu::StoreOp::Store
    }
}

/// `WGPUBufferBindingType` (0 not used, 1 undefined, then uniform/storage/read-only-storage).
#[must_use]
pub fn buffer_binding_type(v: u32) -> Option<wgpu::BufferBindingType> {
    match v {
        2 => Some(wgpu::BufferBindingType::Uniform),
        3 => Some(wgpu::BufferBindingType::Storage { read_only: false }),
        4 => Some(wgpu::BufferBindingType::Storage { read_only: true }),
        _ => None,
    }
}

#[must_use]
pub fn sampler_binding_type(v: u32) -> Option<wgpu::SamplerBindingType> {
    match v {
        2 => Some(wgpu::SamplerBindingType::Filtering),
        3 => Some(wgpu::SamplerBindingType::NonFiltering),
        4 => Some(wgpu::SamplerBindingType::Comparison),
        _ => None,
    }
}

#[must_use]
pub fn texture_sample_type(v: u32) -> Option<wgpu::TextureSampleType> {
    match v {
        2 => Some(wgpu::TextureSampleType::Float { filterable: true }),
        3 => Some(wgpu::TextureSampleType::Float { filterable: false }),
        4 => Some(wgpu::TextureSampleType::Depth),
        5 => Some(wgpu::TextureSampleType::Sint),
        6 => Some(wgpu::TextureSampleType::Uint),
        _ => None,
    }
}

#[must_use]
pub fn storage_texture_access(v: u32) -> Option<wgpu::StorageTextureAccess> {
    match v {
        2 => Some(wgpu::StorageTextureAccess::WriteOnly),
        3 => Some(wgpu::StorageTextureAccess::ReadOnly),
        4 => Some(wgpu::StorageTextureAccess::ReadWrite),
        _ => None,
    }
}

/// `WGPUFeatureName` → wgpu feature (`None` if wgpu has no equivalent).
#[must_use]
pub fn feature(v: u32) -> Option<wgpu::Features> {
    use wgpu::Features as W;
    Some(match v {
        2 => W::DEPTH_CLIP_CONTROL,
        3 => W::DEPTH32FLOAT_STENCIL8,
        4 => W::TEXTURE_COMPRESSION_BC,
        5 => W::TEXTURE_COMPRESSION_BC_SLICED_3D,
        6 => W::TEXTURE_COMPRESSION_ETC2,
        7 => W::TEXTURE_COMPRESSION_ASTC,
        8 => W::TEXTURE_COMPRESSION_ASTC_SLICED_3D,
        9 => W::TIMESTAMP_QUERY,
        10 => W::INDIRECT_FIRST_INSTANCE,
        11 => W::SHADER_F16,
        12 => W::RG11B10UFLOAT_RENDERABLE,
        13 => W::BGRA8UNORM_STORAGE,
        14 => W::FLOAT32_FILTERABLE,
        16 => W::CLIP_DISTANCES,
        17 => W::DUAL_SOURCE_BLENDING,
        18 => W::SUBGROUP,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_line_up_with_the_glue_table() {
        assert_eq!(texture_format(1), Some(F::R8Unorm));
        assert_eq!(texture_format(22), Some(F::Rgba8Unorm));
        assert_eq!(texture_format(27), Some(F::Bgra8Unorm));
        assert_eq!(texture_format(48), Some(F::Depth32Float));
        assert_eq!(texture_format(50), Some(F::Bc1RgbaUnorm));
        assert_eq!(texture_format(73), Some(F::EacRg11Snorm));
        assert_eq!(
            texture_format(74),
            Some(F::Astc {
                block: AstcBlock::B4x4,
                channel: AstcChannel::Unorm
            })
        );
        assert_eq!(
            texture_format(101),
            Some(F::Astc {
                block: AstcBlock::B12x12,
                channel: AstcChannel::UnormSrgb
            })
        );
        assert_eq!(texture_format(102), None);
        assert_eq!(texture_format(0), None);
        assert_eq!(texture_format_id(F::Bgra8Unorm), 27);
        assert_eq!(vertex_format(31), Some(V::Float32x4));
    }
}
