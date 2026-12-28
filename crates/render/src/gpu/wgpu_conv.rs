//! `zenui-gpu` 与 `wgpu` 值类型之间的单源纯转换函数（`#![forbid(unsafe_code)]`）。

use std::num::NonZeroU64;

use zenui_gpu::{
    AcquireStatus, AddressMode, BindingSlotKind, BlendComponent, BlendFactor, BlendOperation,
    BlendState, BufferUsages, ColorWrites, CompareFunction, DepthStencilState, FilterMode,
    Origin3d, ShaderStageFlags, TextureDimension, TextureFormat, TextureUsages, VertexFormat,
};

/// 将 `wgpu::CurrentSurfaceTexture` 归一化为后端无关的 [`AcquireStatus`]。
#[must_use]
pub fn acquire_status_from_wgpu(status: &wgpu::CurrentSurfaceTexture) -> AcquireStatus {
    match status {
        wgpu::CurrentSurfaceTexture::Success(_) => AcquireStatus::Ok,
        wgpu::CurrentSurfaceTexture::Suboptimal(_) => AcquireStatus::Suboptimal,
        wgpu::CurrentSurfaceTexture::Timeout => AcquireStatus::Timeout,
        wgpu::CurrentSurfaceTexture::Occluded => AcquireStatus::Occluded,
        wgpu::CurrentSurfaceTexture::Outdated => AcquireStatus::Outdated,
        wgpu::CurrentSurfaceTexture::Lost => AcquireStatus::DeviceLost,
        wgpu::CurrentSurfaceTexture::Validation => AcquireStatus::Validation,
    }
}

pub(crate) fn to_wgpu_format(format: TextureFormat) -> wgpu::TextureFormat {
    match format {
        TextureFormat::R8Unorm => wgpu::TextureFormat::R8Unorm,
        TextureFormat::Rgba8Unorm => wgpu::TextureFormat::Rgba8Unorm,
        TextureFormat::Bgra8Unorm => wgpu::TextureFormat::Bgra8Unorm,
        TextureFormat::Bgra8UnormSrgb => wgpu::TextureFormat::Bgra8UnormSrgb,
        TextureFormat::R16Float => wgpu::TextureFormat::R16Float,
        TextureFormat::Rgba16Float => wgpu::TextureFormat::Rgba16Float,
        TextureFormat::Rgb10a2Unorm => wgpu::TextureFormat::Rgb10a2Unorm,
        TextureFormat::Rg16Uint => wgpu::TextureFormat::Rg16Uint,
        TextureFormat::R32Uint => wgpu::TextureFormat::R32Uint,
        TextureFormat::Depth16Unorm => wgpu::TextureFormat::Depth16Unorm,
        TextureFormat::Depth24Plus => wgpu::TextureFormat::Depth24Plus,
        TextureFormat::Depth32Float => wgpu::TextureFormat::Depth32Float,
    }
}

pub(crate) fn from_wgpu_format(format: wgpu::TextureFormat) -> Option<TextureFormat> {
    match format {
        wgpu::TextureFormat::R8Unorm => Some(TextureFormat::R8Unorm),
        wgpu::TextureFormat::Rgba8Unorm => Some(TextureFormat::Rgba8Unorm),
        wgpu::TextureFormat::Bgra8Unorm => Some(TextureFormat::Bgra8Unorm),
        wgpu::TextureFormat::Bgra8UnormSrgb => Some(TextureFormat::Bgra8UnormSrgb),
        wgpu::TextureFormat::R16Float => Some(TextureFormat::R16Float),
        wgpu::TextureFormat::Rgba16Float => Some(TextureFormat::Rgba16Float),
        wgpu::TextureFormat::Rgb10a2Unorm => Some(TextureFormat::Rgb10a2Unorm),
        wgpu::TextureFormat::Rg16Uint => Some(TextureFormat::Rg16Uint),
        wgpu::TextureFormat::R32Uint => Some(TextureFormat::R32Uint),
        wgpu::TextureFormat::Depth16Unorm => Some(TextureFormat::Depth16Unorm),
        wgpu::TextureFormat::Depth24Plus => Some(TextureFormat::Depth24Plus),
        wgpu::TextureFormat::Depth32Float => Some(TextureFormat::Depth32Float),
        _ => None,
    }
}

pub(super) fn to_wgpu_dimension(dim: TextureDimension) -> wgpu::TextureDimension {
    match dim {
        TextureDimension::D2 => wgpu::TextureDimension::D2,
        TextureDimension::D3 => wgpu::TextureDimension::D3,
    }
}

pub(super) fn to_wgpu_view_dimension(dim: TextureDimension) -> wgpu::TextureViewDimension {
    match dim {
        TextureDimension::D2 => wgpu::TextureViewDimension::D2,
        TextureDimension::D3 => wgpu::TextureViewDimension::D3,
    }
}

pub(super) fn to_wgpu_origin(o: Origin3d) -> wgpu::Origin3d {
    wgpu::Origin3d {
        x: o.x,
        y: o.y,
        z: o.z,
    }
}

pub(super) fn to_wgpu_texture_usages(u: TextureUsages) -> wgpu::TextureUsages {
    let mut out = wgpu::TextureUsages::empty();
    if u.contains(TextureUsages::RENDER_ATTACHMENT) {
        out |= wgpu::TextureUsages::RENDER_ATTACHMENT;
    }
    if u.contains(TextureUsages::TEXTURE_BINDING) {
        out |= wgpu::TextureUsages::TEXTURE_BINDING;
    }
    if u.contains(TextureUsages::STORAGE_BINDING) {
        out |= wgpu::TextureUsages::STORAGE_BINDING;
    }
    if u.contains(TextureUsages::COPY_SRC) {
        out |= wgpu::TextureUsages::COPY_SRC;
    }
    if u.contains(TextureUsages::COPY_DST) {
        out |= wgpu::TextureUsages::COPY_DST;
    }
    out
}

pub(super) fn to_wgpu_buffer_usages(u: BufferUsages) -> wgpu::BufferUsages {
    let mut out = wgpu::BufferUsages::empty();
    if u.contains(BufferUsages::VERTEX) {
        out |= wgpu::BufferUsages::VERTEX;
    }
    if u.contains(BufferUsages::INDEX) {
        out |= wgpu::BufferUsages::INDEX;
    }
    if u.contains(BufferUsages::UNIFORM) {
        out |= wgpu::BufferUsages::UNIFORM;
    }
    if u.contains(BufferUsages::STORAGE) {
        out |= wgpu::BufferUsages::STORAGE;
    }
    if u.contains(BufferUsages::COPY_SRC) {
        out |= wgpu::BufferUsages::COPY_SRC;
    }
    if u.contains(BufferUsages::COPY_DST) {
        out |= wgpu::BufferUsages::COPY_DST;
    }
    if u.contains(BufferUsages::MAP_READ) {
        out |= wgpu::BufferUsages::MAP_READ;
    }
    if u.contains(BufferUsages::MAP_WRITE) {
        out |= wgpu::BufferUsages::MAP_WRITE;
    }
    out
}

pub(super) fn to_wgpu_stages(s: ShaderStageFlags) -> wgpu::ShaderStages {
    let mut out = wgpu::ShaderStages::empty();
    if s.contains(ShaderStageFlags::VERTEX) {
        out |= wgpu::ShaderStages::VERTEX;
    }
    if s.contains(ShaderStageFlags::FRAGMENT) {
        out |= wgpu::ShaderStages::FRAGMENT;
    }
    if s.contains(ShaderStageFlags::COMPUTE) {
        out |= wgpu::ShaderStages::COMPUTE;
    }
    out
}

pub(super) fn to_wgpu_binding_type(kind: BindingSlotKind) -> wgpu::BindingType {
    match kind {
        BindingSlotKind::UniformBuffer {
            dynamic_offset,
            min_size,
        } => wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: dynamic_offset,
            min_binding_size: NonZeroU64::new(min_size),
        },
        BindingSlotKind::ReadOnlyStorageBuffer { min_size } => wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: true },
            has_dynamic_offset: false,
            min_binding_size: NonZeroU64::new(min_size),
        },
        BindingSlotKind::Texture2d { filterable } => wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        BindingSlotKind::Texture3d { filterable } => wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable },
            view_dimension: wgpu::TextureViewDimension::D3,
            multisampled: false,
        },
        BindingSlotKind::Sampler => wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
    }
}

pub(super) fn to_wgpu_address(mode: AddressMode) -> wgpu::AddressMode {
    match mode {
        AddressMode::ClampToEdge => wgpu::AddressMode::ClampToEdge,
        AddressMode::Repeat => wgpu::AddressMode::Repeat,
        AddressMode::MirrorRepeat => wgpu::AddressMode::MirrorRepeat,
    }
}

pub(super) fn to_wgpu_filter(mode: FilterMode) -> wgpu::FilterMode {
    match mode {
        FilterMode::Nearest => wgpu::FilterMode::Nearest,
        FilterMode::Linear => wgpu::FilterMode::Linear,
    }
}

pub(super) fn to_wgpu_mipmap_filter(mode: FilterMode) -> wgpu::MipmapFilterMode {
    match mode {
        FilterMode::Nearest => wgpu::MipmapFilterMode::Nearest,
        FilterMode::Linear => wgpu::MipmapFilterMode::Linear,
    }
}

pub(super) fn to_wgpu_vertex_format(fmt: VertexFormat) -> wgpu::VertexFormat {
    match fmt {
        VertexFormat::Float32x2 => wgpu::VertexFormat::Float32x2,
        VertexFormat::Float32x3 => wgpu::VertexFormat::Float32x3,
        VertexFormat::Float32x4 => wgpu::VertexFormat::Float32x4,
        VertexFormat::Uint32 => wgpu::VertexFormat::Uint32,
        VertexFormat::Uint32x2 => wgpu::VertexFormat::Uint32x2,
        VertexFormat::Uint32x4 => wgpu::VertexFormat::Uint32x4,
        VertexFormat::Unorm8x4 => wgpu::VertexFormat::Unorm8x4,
    }
}

fn to_wgpu_blend_factor(f: BlendFactor) -> wgpu::BlendFactor {
    match f {
        BlendFactor::Zero => wgpu::BlendFactor::Zero,
        BlendFactor::One => wgpu::BlendFactor::One,
        BlendFactor::Src => wgpu::BlendFactor::Src,
        BlendFactor::OneMinusSrc => wgpu::BlendFactor::OneMinusSrc,
        BlendFactor::SrcAlpha => wgpu::BlendFactor::SrcAlpha,
        BlendFactor::OneMinusSrcAlpha => wgpu::BlendFactor::OneMinusSrcAlpha,
        BlendFactor::Dst => wgpu::BlendFactor::Dst,
        BlendFactor::OneMinusDst => wgpu::BlendFactor::OneMinusDst,
        BlendFactor::DstAlpha => wgpu::BlendFactor::DstAlpha,
        BlendFactor::OneMinusDstAlpha => wgpu::BlendFactor::OneMinusDstAlpha,
        BlendFactor::Src1 => wgpu::BlendFactor::Src1,
        BlendFactor::OneMinusSrc1 => wgpu::BlendFactor::OneMinusSrc1,
    }
}

fn to_wgpu_blend_op(op: BlendOperation) -> wgpu::BlendOperation {
    match op {
        BlendOperation::Add => wgpu::BlendOperation::Add,
        BlendOperation::Subtract => wgpu::BlendOperation::Subtract,
        BlendOperation::ReverseSubtract => wgpu::BlendOperation::ReverseSubtract,
        BlendOperation::Min => wgpu::BlendOperation::Min,
        BlendOperation::Max => wgpu::BlendOperation::Max,
    }
}

fn to_wgpu_blend_component(c: BlendComponent) -> wgpu::BlendComponent {
    wgpu::BlendComponent {
        src_factor: to_wgpu_blend_factor(c.src_factor),
        dst_factor: to_wgpu_blend_factor(c.dst_factor),
        operation: to_wgpu_blend_op(c.operation),
    }
}

pub(super) fn to_wgpu_blend_state(s: BlendState) -> wgpu::BlendState {
    wgpu::BlendState {
        color: to_wgpu_blend_component(s.color),
        alpha: to_wgpu_blend_component(s.alpha),
    }
}

pub(super) fn to_wgpu_color_writes(w: ColorWrites) -> wgpu::ColorWrites {
    let mut out = wgpu::ColorWrites::empty();
    if w.contains(ColorWrites::RED) {
        out |= wgpu::ColorWrites::RED;
    }
    if w.contains(ColorWrites::GREEN) {
        out |= wgpu::ColorWrites::GREEN;
    }
    if w.contains(ColorWrites::BLUE) {
        out |= wgpu::ColorWrites::BLUE;
    }
    if w.contains(ColorWrites::ALPHA) {
        out |= wgpu::ColorWrites::ALPHA;
    }
    out
}

pub(super) fn to_wgpu_depth_stencil(ds: DepthStencilState) -> wgpu::DepthStencilState {
    wgpu::DepthStencilState {
        format: to_wgpu_format(ds.format),
        depth_write_enabled: Some(ds.depth_write_enabled),
        depth_compare: Some(match ds.depth_compare {
            CompareFunction::Never => wgpu::CompareFunction::Never,
            CompareFunction::Less => wgpu::CompareFunction::Less,
            CompareFunction::Equal => wgpu::CompareFunction::Equal,
            CompareFunction::LessEqual => wgpu::CompareFunction::LessEqual,
            CompareFunction::Greater => wgpu::CompareFunction::Greater,
            CompareFunction::NotEqual => wgpu::CompareFunction::NotEqual,
            CompareFunction::GreaterEqual => wgpu::CompareFunction::GreaterEqual,
            CompareFunction::Always => wgpu::CompareFunction::Always,
        }),
        stencil: wgpu::StencilState::default(),
        bias: wgpu::DepthBiasState::default(),
    }
}
