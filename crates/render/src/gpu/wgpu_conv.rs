//! `zenui-gpu` 与 `wgpu` 值类型之间的单源纯转换函数（`#![forbid(unsafe_code)]`）。

use std::num::NonZeroU64;

use zenui_gpu::{
    AcquireStatus, AddressMode, BackendCapabilities, BindingSlotKind, BlendComponent, BlendFactor,
    BlendOperation, BlendState, BufferUsages, ColorSpaceSupportFlags, ColorTargetState,
    ColorWrites, CompareFunction, DepthStencilState, FilterMode, GpuAdapterInfo, GpuError,
    Origin3d, PrimitiveTopology, ShaderStageFlags, TextureDimension, TextureFormat, TextureUsages,
    VertexBufferLayout, VertexFormat,
};

/// 从 `wgpu::Device` 派生后端无关的能力矩阵。
pub(super) fn capabilities_from_wgpu(device: &wgpu::Device) -> BackendCapabilities {
    let limits = device.limits();
    let features = device.features();
    BackendCapabilities {
        max_texture_dimension_2d: limits.max_texture_dimension_2d,
        max_texture_dimension_3d: limits.max_texture_dimension_3d,
        min_uniform_buffer_offset_alignment: limits.min_uniform_buffer_offset_alignment,
        min_storage_buffer_offset_alignment: limits.min_storage_buffer_offset_alignment,
        max_root_constants_bytes: if features.contains(wgpu::Features::IMMEDIATES) {
            limits.max_immediate_size
        } else {
            0
        },
        // `R16Float` 在 DX12/Metal/Vulkan/WebGPU 均原生保证线性滤波（`FLOAT32_FILTERABLE` 仅针对 32-bit 浮点纹理）。
        r16_float_linear_filtering: true,
        dual_source_blending: features.contains(wgpu::Features::DUAL_SOURCE_BLENDING),
        compute_shaders: true,
        placed_heap_aliasing: false,
        color_space_support: ColorSpaceSupportFlags::LEGACY_SRGB8,
    }
}

/// 从 `wgpu::Adapter` 构造后端无关的 [`GpuAdapterInfo`]。
#[must_use]
pub fn adapter_info_from_wgpu(adapter: &wgpu::Adapter) -> GpuAdapterInfo {
    let info = adapter.get_info();
    GpuAdapterInfo {
        name: info.name,
        backend: format!("{:?}", info.backend),
        device_type: format!("{:?}", info.device_type),
        driver: info.driver,
        driver_info: info.driver_info,
        fallback: info.device_type == wgpu::DeviceType::Cpu,
    }
}

pub(super) const fn gcd_u64(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        let t = a % b;
        a = b;
        b = t;
    }
    a
}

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
        BindingSlotKind::StorageBuffer { min_size } => wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: false },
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

pub(super) fn to_wgpu_vertex_attributes(
    vertex_buffers: &[VertexBufferLayout<'_>],
) -> Result<Vec<Vec<wgpu::VertexAttribute>>, GpuError> {
    let mut attr_vecs = Vec::with_capacity(vertex_buffers.len());
    for vb in vertex_buffers {
        let mut attrs = Vec::with_capacity(vb.attributes.len());
        for a in vb.attributes {
            let format = to_wgpu_vertex_format(a.format);
            // 守卫 `wgpu-core` 校验中 `attribute.offset + attribute.format.size()` 的无检查 `u64` 加法溢出 panic。
            if a.offset.checked_add(format.size()).is_none() {
                return Err(GpuError::InvalidDescriptor {
                    message: format!(
                        "vertex attribute offset {} + format size {} overflows u64",
                        a.offset,
                        format.size()
                    ),
                });
            }
            attrs.push(wgpu::VertexAttribute {
                format,
                offset: a.offset,
                shader_location: a.shader_location,
            });
        }
        attr_vecs.push(attrs);
    }
    Ok(attr_vecs)
}

pub(super) fn to_wgpu_color_targets(
    color_targets: &[ColorTargetState],
) -> Vec<Option<wgpu::ColorTargetState>> {
    color_targets
        .iter()
        .map(|t| {
            Some(wgpu::ColorTargetState {
                format: to_wgpu_format(t.format),
                blend: t.blend.to_blend_state().map(to_wgpu_blend_state),
                write_mask: to_wgpu_color_writes(t.write_mask),
            })
        })
        .collect()
}

pub(super) fn to_wgpu_topology(topology: PrimitiveTopology) -> wgpu::PrimitiveTopology {
    match topology {
        PrimitiveTopology::TriangleList => wgpu::PrimitiveTopology::TriangleList,
        PrimitiveTopology::TriangleStrip => wgpu::PrimitiveTopology::TriangleStrip,
    }
}

pub(super) fn wgpu_readback_buffer_slice(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    src: &wgpu::Buffer,
    buf_size: u64,
    usage: BufferUsages,
    offset: u64,
    size: u64,
) -> Result<Vec<u8>, GpuError> {
    if !usage.contains(BufferUsages::COPY_SRC)
        || offset.checked_add(size).is_none_or(|e| e > buf_size)
    {
        return Err(GpuError::InvalidDescriptor {
            message: format!("invalid readback_buffer slice {offset}..+{size} for {buf_size}"),
        });
    }
    if size == 0 {
        return Ok(Vec::new());
    }
    let copy_off = offset & !3;
    let head = (offset - copy_off) as usize;
    let copy_len = (offset + size - copy_off)
        .checked_next_multiple_of(4)
        .ok_or_else(|| GpuError::ReadbackFailed {
            message: String::from("readback_buffer alignment overflow"),
        })?;
    if copy_off
        .checked_add(copy_len)
        .is_none_or(|e| e > src.size())
    {
        return Err(GpuError::InvalidDescriptor {
            message: format!(
                "wgpu readback_buffer requires 4-byte aligned copy window within {}",
                src.size()
            ),
        });
    }
    let staging = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("zenui wgpu buffer readback"),
        size: copy_len,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("zenui wgpu buffer readback"),
    });
    enc.copy_buffer_to_buffer(src, copy_off, &staging, 0, copy_len);
    queue.submit([enc.finish()]);
    let (tx, rx) = std::sync::mpsc::channel();
    staging
        .slice(..copy_len)
        .map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .map_err(|e| GpuError::ReadbackFailed {
            message: e.to_string(),
        })?;
    rx.recv()
        .map_err(|e| GpuError::ReadbackFailed {
            message: e.to_string(),
        })?
        .map_err(|e| GpuError::ReadbackFailed {
            message: e.to_string(),
        })?;
    let mapped =
        staging
            .slice(..copy_len)
            .get_mapped_range()
            .map_err(|e| GpuError::ReadbackFailed {
                message: e.to_string(),
            })?;
    let bytes = mapped[head..head + (size as usize)].to_vec();
    drop(mapped);
    staging.unmap();
    Ok(bytes)
}

pub(super) fn extract_wgpu_wgsl_source<'a>(
    source: zenui_gpu::ShaderSourcePayload<'a>,
) -> Result<&'a str, GpuError> {
    match source {
        zenui_gpu::ShaderSourcePayload::Wgsl(src) => Ok(src),
        zenui_gpu::ShaderSourcePayload::Aot(aot) => {
            aot.wgsl.ok_or_else(|| GpuError::UnsupportedFeature {
                feature: format!(
                    "wgpu transitional adapter requires WGSL source in AOT bundle `{}`",
                    aot.name
                ),
            })
        }
        _ => Err(GpuError::UnsupportedFeature {
            feature: String::from("wgpu transitional adapter only compiles WGSL sources"),
        }),
    }
}
