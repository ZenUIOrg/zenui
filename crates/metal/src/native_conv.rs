//! `zenui-gpu` 与 Apple `objc2_metal` 枚举映射（`#[cfg(target_os = "macos")]`）。

use objc2_metal::{
    MTLBlendFactor, MTLBlendOperation, MTLColorWriteMask, MTLCompareFunction, MTLIndexType,
    MTLLoadAction, MTLPixelFormat, MTLPrimitiveType, MTLSamplerAddressMode, MTLSamplerMinMagFilter,
    MTLSamplerMipFilter, MTLStoreAction, MTLTextureUsage, MTLVertexFormat, MTLVertexStepFunction,
};
use zenui_gpu::{
    AddressMode, BlendFactor, BlendOperation, ColorWrites, CompareFunction, FilterMode,
    IndexFormat, LoadOp, PrimitiveTopology, StoreOp, TextureFormat, TextureUsages, VertexFormat,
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
    if usage.contains(TextureUsages::RENDER_ATTACHMENT) {
        out |= MTLTextureUsage::RenderTarget;
    }
    if usage.contains(TextureUsages::TEXTURE_BINDING) {
        out |= MTLTextureUsage::ShaderRead;
    }
    if usage.contains(TextureUsages::STORAGE_BINDING) {
        out |= MTLTextureUsage::ShaderRead | MTLTextureUsage::ShaderWrite;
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
