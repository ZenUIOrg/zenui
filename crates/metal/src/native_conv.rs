//! `zenui-gpu` 与 Apple `objc2-metal` 类型/枚举确定性映射（`#[cfg(target_os = "macos")]`）。

use objc2_metal::{
    MTLBlendFactor, MTLBlendOperation, MTLColorWriteMask, MTLCompareFunction, MTLIndexType,
    MTLLoadAction, MTLPixelFormat, MTLPrimitiveType, MTLSamplerAddressMode, MTLSamplerMinMagFilter,
    MTLSamplerMipFilter, MTLStoreAction, MTLTextureUsage, MTLVertexFormat, MTLVertexStepFunction,
};
use zenui_gpu::{
    AddressMode, BlendFactor, BlendOperation, ColorWrites, CompareFunction, Extent3d, FilterMode,
    GpuError, IndexFormat, LoadOp, PrimitiveTopology, StoreOp, TextureCopyOrigin,
    TextureDataLayout, TextureDimension, TextureFormat, TextureUsages, VertexFormat,
    VertexStepMode,
};

pub(crate) fn to_mtl_pixel_format(format: TextureFormat) -> MTLPixelFormat {
    match format {
        TextureFormat::R8Unorm => MTLPixelFormat::R8Unorm,
        TextureFormat::Rgba8Unorm => MTLPixelFormat::RGBA8Unorm,
        TextureFormat::Bgra8Unorm => MTLPixelFormat::BGRA8Unorm,
        TextureFormat::Bgra8UnormSrgb => MTLPixelFormat::BGRA8Unorm_sRGB,
        TextureFormat::R16Float => MTLPixelFormat::R16Float,
        TextureFormat::Rgba16Float => MTLPixelFormat::RGBA16Float,
        TextureFormat::Rgb10a2Unorm => MTLPixelFormat::RGB10A2Unorm,
        TextureFormat::Rg16Uint => MTLPixelFormat::RG16Uint,
        TextureFormat::R32Uint => MTLPixelFormat::R32Uint,
        TextureFormat::Depth16Unorm => MTLPixelFormat::Depth16Unorm,
        TextureFormat::Depth24Plus => MTLPixelFormat::Depth32Float,
        TextureFormat::Depth32Float => MTLPixelFormat::Depth32Float,
    }
}

pub(crate) fn to_mtl_texture_usage(usage: TextureUsages) -> MTLTextureUsage {
    let mut out = MTLTextureUsage::empty();
    if usage.contains(TextureUsages::TEXTURE_BINDING) {
        out |= MTLTextureUsage::ShaderRead;
    }
    if usage.contains(TextureUsages::RENDER_ATTACHMENT) {
        out |= MTLTextureUsage::RenderTarget;
    }
    if out.is_empty() {
        out = MTLTextureUsage::ShaderRead;
    }
    out
}

pub(crate) fn to_mtl_address_mode(mode: AddressMode) -> MTLSamplerAddressMode {
    match mode {
        AddressMode::ClampToEdge => MTLSamplerAddressMode::ClampToEdge,
        AddressMode::Repeat => MTLSamplerAddressMode::Repeat,
        AddressMode::MirrorRepeat => MTLSamplerAddressMode::MirrorRepeat,
    }
}

pub(crate) fn to_mtl_filter(mode: FilterMode) -> MTLSamplerMinMagFilter {
    match mode {
        FilterMode::Nearest => MTLSamplerMinMagFilter::Nearest,
        FilterMode::Linear => MTLSamplerMinMagFilter::Linear,
    }
}

pub(crate) fn to_mtl_mip_filter(mode: FilterMode) -> MTLSamplerMipFilter {
    match mode {
        FilterMode::Nearest => MTLSamplerMipFilter::Nearest,
        FilterMode::Linear => MTLSamplerMipFilter::Linear,
    }
}

pub(crate) fn to_mtl_color_write(mask: ColorWrites) -> MTLColorWriteMask {
    let mut out = MTLColorWriteMask::empty();
    if mask.contains(ColorWrites::RED) {
        out |= MTLColorWriteMask::Red;
    }
    if mask.contains(ColorWrites::GREEN) {
        out |= MTLColorWriteMask::Green;
    }
    if mask.contains(ColorWrites::BLUE) {
        out |= MTLColorWriteMask::Blue;
    }
    if mask.contains(ColorWrites::ALPHA) {
        out |= MTLColorWriteMask::Alpha;
    }
    out
}

pub(crate) fn to_mtl_blend_factor(factor: BlendFactor) -> MTLBlendFactor {
    match factor {
        BlendFactor::Zero => MTLBlendFactor::Zero,
        BlendFactor::One => MTLBlendFactor::One,
        BlendFactor::Src => MTLBlendFactor::SourceColor,
        BlendFactor::OneMinusSrc => MTLBlendFactor::OneMinusSourceColor,
        BlendFactor::SrcAlpha => MTLBlendFactor::SourceAlpha,
        BlendFactor::OneMinusSrcAlpha => MTLBlendFactor::OneMinusSourceAlpha,
        BlendFactor::Dst => MTLBlendFactor::DestinationColor,
        BlendFactor::OneMinusDst => MTLBlendFactor::OneMinusDestinationColor,
        BlendFactor::DstAlpha => MTLBlendFactor::DestinationAlpha,
        BlendFactor::OneMinusDstAlpha => MTLBlendFactor::OneMinusDestinationAlpha,
        BlendFactor::Src1 => MTLBlendFactor::Source1Color,
        BlendFactor::OneMinusSrc1 => MTLBlendFactor::OneMinusSource1Color,
    }
}

pub(crate) fn to_mtl_blend_op(op: BlendOperation) -> MTLBlendOperation {
    match op {
        BlendOperation::Add => MTLBlendOperation::Add,
        BlendOperation::Subtract => MTLBlendOperation::Subtract,
        BlendOperation::ReverseSubtract => MTLBlendOperation::ReverseSubtract,
        BlendOperation::Min => MTLBlendOperation::Min,
        BlendOperation::Max => MTLBlendOperation::Max,
    }
}

pub(crate) fn to_mtl_compare(func: CompareFunction) -> MTLCompareFunction {
    match func {
        CompareFunction::Never => MTLCompareFunction::Never,
        CompareFunction::Less => MTLCompareFunction::Less,
        CompareFunction::Equal => MTLCompareFunction::Equal,
        CompareFunction::LessEqual => MTLCompareFunction::LessEqual,
        CompareFunction::Greater => MTLCompareFunction::Greater,
        CompareFunction::NotEqual => MTLCompareFunction::NotEqual,
        CompareFunction::GreaterEqual => MTLCompareFunction::GreaterEqual,
        CompareFunction::Always => MTLCompareFunction::Always,
    }
}

pub(crate) fn to_mtl_load_action<T>(op: LoadOp<T>) -> MTLLoadAction {
    match op {
        LoadOp::Load => MTLLoadAction::Load,
        LoadOp::Clear(_) => MTLLoadAction::Clear,
        LoadOp::DontCare => MTLLoadAction::DontCare,
    }
}

pub(crate) fn to_mtl_store_action(op: StoreOp) -> MTLStoreAction {
    match op {
        StoreOp::Store => MTLStoreAction::Store,
        StoreOp::Discard => MTLStoreAction::DontCare,
    }
}

pub(crate) fn to_mtl_primitive(topology: PrimitiveTopology) -> MTLPrimitiveType {
    match topology {
        PrimitiveTopology::TriangleList => MTLPrimitiveType::Triangle,
        PrimitiveTopology::TriangleStrip => MTLPrimitiveType::TriangleStrip,
    }
}

pub(crate) fn to_mtl_index_type(format: IndexFormat) -> MTLIndexType {
    match format {
        IndexFormat::Uint16 => MTLIndexType::UInt16,
        IndexFormat::Uint32 => MTLIndexType::UInt32,
    }
}

pub(crate) fn to_mtl_step_function(mode: VertexStepMode) -> MTLVertexStepFunction {
    match mode {
        VertexStepMode::Vertex => MTLVertexStepFunction::PerVertex,
        VertexStepMode::Instance => MTLVertexStepFunction::PerInstance,
    }
}

pub(crate) fn to_mtl_vertex_format(format: VertexFormat) -> MTLVertexFormat {
    match format {
        VertexFormat::Float32x2 => MTLVertexFormat::Float2,
        VertexFormat::Float32x3 => MTLVertexFormat::Float3,
        VertexFormat::Float32x4 => MTLVertexFormat::Float4,
        VertexFormat::Uint32 => MTLVertexFormat::UInt,
        VertexFormat::Uint32x2 => MTLVertexFormat::UInt2,
        VertexFormat::Uint32x4 => MTLVertexFormat::UInt4,
        VertexFormat::Unorm8x4 => MTLVertexFormat::UChar4Normalized,
    }
}

/// 校验纹理写入区域的用途、mip、原点+范围、行步长与源切片总字节数，返回 `(bytes_per_row, bytes_per_image, start_offset)`。
#[allow(clippy::too_many_arguments)]
pub(crate) fn validate_metal_texture_write(
    tex_size: Extent3d,
    tex_format: TextureFormat,
    tex_dim: TextureDimension,
    tex_usage: TextureUsages,
    mip_level_count: u32,
    dst: TextureCopyOrigin,
    data_len: usize,
    layout: TextureDataLayout,
    extent: Extent3d,
) -> Result<(usize, usize, usize), GpuError> {
    if !tex_usage.contains(TextureUsages::COPY_DST) {
        return Err(GpuError::InvalidDescriptor {
            message: String::from("write_texture_region target lacks COPY_DST usage"),
        });
    }
    if tex_format.is_depth() {
        return Err(GpuError::InvalidDescriptor {
            message: String::from("write_texture_region does not support depth textures"),
        });
    }
    if dst.mip_level >= mip_level_count {
        return Err(GpuError::InvalidDescriptor {
            message: format!(
                "write_texture_region mip_level {} >= mip_level_count {mip_level_count}",
                dst.mip_level
            ),
        });
    }
    if extent.width == 0 || extent.height == 0 || extent.depth_or_array_layers == 0 {
        return Err(GpuError::InvalidDescriptor {
            message: String::from("write_texture_region extent dimensions must be > 0"),
        });
    }
    let mip_w = (tex_size.width >> dst.mip_level).max(1);
    let mip_h = (tex_size.height >> dst.mip_level).max(1);
    let mip_d = if tex_dim == TextureDimension::D3 {
        (tex_size.depth_or_array_layers >> dst.mip_level).max(1)
    } else {
        tex_size.depth_or_array_layers.max(1)
    };
    let end_x =
        dst.origin
            .x
            .checked_add(extent.width)
            .ok_or_else(|| GpuError::InvalidDescriptor {
                message: String::from("write_texture_region origin.x + width overflow"),
            })?;
    let end_y =
        dst.origin
            .y
            .checked_add(extent.height)
            .ok_or_else(|| GpuError::InvalidDescriptor {
                message: String::from("write_texture_region origin.y + height overflow"),
            })?;
    let end_z = dst
        .origin
        .z
        .checked_add(extent.depth_or_array_layers)
        .ok_or_else(|| GpuError::InvalidDescriptor {
            message: String::from("write_texture_region origin.z + depth overflow"),
        })?;
    if end_x > mip_w || end_y > mip_h || end_z > mip_d {
        return Err(GpuError::InvalidDescriptor {
            message: format!(
                "write_texture_region ({end_x}x{end_y}x{end_z}) exceeds mip ({mip_w}x{mip_h}x{mip_d})"
            ),
        });
    }
    let bpp = u64::from(tex_format.bytes_per_pixel());
    let row_bytes =
        u64::from(extent.width)
            .checked_mul(bpp)
            .ok_or_else(|| GpuError::InvalidDescriptor {
                message: String::from("write_texture_region row_bytes overflow"),
            })?;
    let bpr = u64::from(layout.bytes_per_row);
    if bpr < row_bytes {
        return Err(GpuError::InvalidDescriptor {
            message: format!("write_texture_region bytes_per_row {bpr} < row_bytes {row_bytes}"),
        });
    }
    let rows_per_img = u64::from(layout.rows_per_image.unwrap_or(extent.height));
    if rows_per_img < u64::from(extent.height) {
        return Err(GpuError::InvalidDescriptor {
            message: format!(
                "write_texture_region rows_per_image {rows_per_img} < height {}",
                extent.height
            ),
        });
    }
    let bpi = bpr
        .checked_mul(rows_per_img)
        .ok_or_else(|| GpuError::InvalidDescriptor {
            message: String::from("write_texture_region bytes_per_image overflow"),
        })?;
    let depth_span = u64::from(extent.depth_or_array_layers - 1)
        .checked_mul(bpi)
        .ok_or_else(|| GpuError::InvalidDescriptor {
            message: String::from("write_texture_region depth span overflow"),
        })?;
    let row_span = u64::from(extent.height - 1)
        .checked_mul(bpr)
        .ok_or_else(|| GpuError::InvalidDescriptor {
            message: String::from("write_texture_region row span overflow"),
        })?;
    let min_bytes = depth_span
        .checked_add(row_span)
        .and_then(|v| v.checked_add(row_bytes))
        .ok_or_else(|| GpuError::InvalidDescriptor {
            message: String::from("write_texture_region total bytes overflow"),
        })?;
    let required_end =
        layout
            .offset
            .checked_add(min_bytes)
            .ok_or_else(|| GpuError::InvalidDescriptor {
                message: String::from("write_texture_region offset + required overflow"),
            })?;
    if required_end > data_len as u64 {
        return Err(GpuError::InvalidDescriptor {
            message: format!(
                "write_texture_region requires {required_end} bytes but slice len is {data_len}"
            ),
        });
    }
    let bpr_usize = usize::try_from(bpr).map_err(|_| GpuError::InvalidDescriptor {
        message: String::from("write_texture_region bytes_per_row exceeds usize"),
    })?;
    let bpi_usize = usize::try_from(bpi).map_err(|_| GpuError::InvalidDescriptor {
        message: String::from("write_texture_region bytes_per_image exceeds usize"),
    })?;
    let start_usize = usize::try_from(layout.offset).map_err(|_| GpuError::InvalidDescriptor {
        message: String::from("write_texture_region offset exceeds usize"),
    })?;
    Ok((bpr_usize, bpi_usize, start_usize))
}

/// 校验纹理同步读回参数的用途、格式匹配、范围与无溢出步长，返回 `(bytes_per_row, total_bytes)`。
pub(crate) fn validate_metal_texture_readback(
    tex_size: Extent3d,
    tex_format: TextureFormat,
    tex_dim: TextureDimension,
    tex_usage: TextureUsages,
    extent: Extent3d,
    format: TextureFormat,
) -> Result<(u32, usize), GpuError> {
    if !tex_usage.contains(TextureUsages::COPY_SRC) {
        return Err(GpuError::InvalidDescriptor {
            message: String::from("readback_texture target lacks COPY_SRC usage"),
        });
    }
    if tex_format.is_depth() || format.is_depth() {
        return Err(GpuError::InvalidDescriptor {
            message: String::from("readback_texture does not support depth formats"),
        });
    }
    if tex_format != format {
        return Err(GpuError::InvalidDescriptor {
            message: format!("readback_texture format {format:?} != texture format {tex_format:?}"),
        });
    }
    if tex_dim != TextureDimension::D2
        || extent.width == 0
        || extent.height == 0
        || extent.depth_or_array_layers != 1
        || extent.width > tex_size.width
        || extent.height > tex_size.height
    {
        return Err(GpuError::InvalidDescriptor {
            message: String::from("readback_texture extent out of bounds or non-2D"),
        });
    }
    let unaligned = extent
        .width
        .checked_mul(format.bytes_per_pixel())
        .ok_or_else(|| GpuError::InvalidDescriptor {
            message: String::from("readback_texture row bytes overflow"),
        })?;
    let bytes_per_row =
        unaligned
            .checked_next_multiple_of(256)
            .ok_or_else(|| GpuError::InvalidDescriptor {
                message: String::from("readback_texture bytes_per_row alignment overflow"),
            })?;
    let total = usize::try_from(bytes_per_row)
        .ok()
        .and_then(|r| {
            usize::try_from(extent.height)
                .ok()
                .and_then(|h| r.checked_mul(h))
        })
        .ok_or_else(|| GpuError::InvalidDescriptor {
            message: String::from("readback_texture total byte size overflow"),
        })?;
    Ok((bytes_per_row, total))
}
