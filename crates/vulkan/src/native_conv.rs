//! `zenui-gpu` 与 Linux `ash::vk` 枚举及标志位确定性映射（`#[cfg(target_os = "linux")]`）。

use ash::vk;
use zenui_gpu::{
    AddressMode, BindingSlotKind, BlendFactor, BlendOperation, BufferUsages, ColorWrites,
    CompareFunction, Extent3d, FilterMode, GpuError, IndexFormat, LoadOp, PrimitiveTopology,
    ShaderStageFlags, StoreOp, TextureCopyOrigin, TextureDataLayout, TextureDimension,
    TextureFormat, TextureUsages, VertexFormat, VertexStepMode,
};

use crate::dynamic_rendering::{VulkanAccessMask, VulkanImageLayout, VulkanStageMask};

/// 纹理静态元数据，用于跨传输与绑定路径统一校验边界与用途。
#[derive(Clone, Copy)]
pub(crate) struct VkTexMeta {
    pub(crate) size: Extent3d,
    pub(crate) format: TextureFormat,
    pub(crate) dimension: TextureDimension,
    pub(crate) usage: TextureUsages,
    pub(crate) mip_levels: u32,
}

pub(crate) fn to_vk_format(format: TextureFormat) -> vk::Format {
    match format {
        TextureFormat::R8Unorm => vk::Format::R8_UNORM,
        TextureFormat::Rgba8Unorm => vk::Format::R8G8B8A8_UNORM,
        TextureFormat::Bgra8Unorm => vk::Format::B8G8R8A8_UNORM,
        TextureFormat::Bgra8UnormSrgb => vk::Format::B8G8R8A8_SRGB,
        TextureFormat::R16Float => vk::Format::R16_SFLOAT,
        TextureFormat::Rgba16Float => vk::Format::R16G16B16A16_SFLOAT,
        TextureFormat::Rgb10a2Unorm => vk::Format::A2B10G10R10_UNORM_PACK32,
        TextureFormat::Rg16Uint => vk::Format::R16G16_UINT,
        TextureFormat::R32Uint => vk::Format::R32_UINT,
        TextureFormat::Depth16Unorm => vk::Format::D16_UNORM,
        TextureFormat::Depth24Plus => vk::Format::D32_SFLOAT,
        TextureFormat::Depth32Float => vk::Format::D32_SFLOAT,
    }
}

pub(crate) fn to_vk_image_aspect(format: TextureFormat) -> vk::ImageAspectFlags {
    if format.is_depth() {
        vk::ImageAspectFlags::DEPTH
    } else {
        vk::ImageAspectFlags::COLOR
    }
}

pub(crate) fn to_vk_buffer_usage(usage: BufferUsages) -> vk::BufferUsageFlags {
    let mut out = vk::BufferUsageFlags::empty();
    if usage.contains(BufferUsages::VERTEX) {
        out |= vk::BufferUsageFlags::VERTEX_BUFFER;
    }
    if usage.contains(BufferUsages::INDEX) {
        out |= vk::BufferUsageFlags::INDEX_BUFFER;
    }
    if usage.contains(BufferUsages::UNIFORM) {
        out |= vk::BufferUsageFlags::UNIFORM_BUFFER;
    }
    if usage.contains(BufferUsages::STORAGE) {
        out |= vk::BufferUsageFlags::STORAGE_BUFFER;
    }
    if usage.contains(BufferUsages::COPY_SRC) {
        out |= vk::BufferUsageFlags::TRANSFER_SRC;
    }
    if usage.contains(BufferUsages::COPY_DST) {
        out |= vk::BufferUsageFlags::TRANSFER_DST;
    }
    if out.is_empty() {
        out = vk::BufferUsageFlags::TRANSFER_SRC | vk::BufferUsageFlags::TRANSFER_DST;
    }
    out
}

pub(crate) fn to_vk_image_usage(
    usage: TextureUsages,
    format: TextureFormat,
) -> vk::ImageUsageFlags {
    let mut out = vk::ImageUsageFlags::empty();
    if usage.contains(TextureUsages::TEXTURE_BINDING) {
        out |= vk::ImageUsageFlags::SAMPLED;
    }
    if usage.contains(TextureUsages::STORAGE_BINDING) {
        out |= vk::ImageUsageFlags::STORAGE;
    }
    if usage.contains(TextureUsages::RENDER_ATTACHMENT) {
        if format.is_depth() {
            out |= vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT;
        } else {
            out |= vk::ImageUsageFlags::COLOR_ATTACHMENT;
        }
    }
    if usage.contains(TextureUsages::COPY_SRC) {
        out |= vk::ImageUsageFlags::TRANSFER_SRC;
    }
    if usage.contains(TextureUsages::COPY_DST) {
        out |= vk::ImageUsageFlags::TRANSFER_DST;
    }
    if out.is_empty() {
        out = vk::ImageUsageFlags::SAMPLED;
    }
    out
}

pub(crate) fn to_vk_descriptor_type(kind: BindingSlotKind) -> vk::DescriptorType {
    match kind {
        BindingSlotKind::UniformBuffer {
            dynamic_offset: true,
            ..
        } => vk::DescriptorType::UNIFORM_BUFFER_DYNAMIC,
        BindingSlotKind::UniformBuffer {
            dynamic_offset: false,
            ..
        } => vk::DescriptorType::UNIFORM_BUFFER,
        BindingSlotKind::ReadOnlyStorageBuffer { .. } | BindingSlotKind::StorageBuffer { .. } => {
            vk::DescriptorType::STORAGE_BUFFER
        }
        BindingSlotKind::Texture2d { .. } | BindingSlotKind::Texture3d { .. } => {
            vk::DescriptorType::SAMPLED_IMAGE
        }
        BindingSlotKind::Sampler => vk::DescriptorType::SAMPLER,
    }
}

pub(crate) fn to_vk_shader_stages(flags: ShaderStageFlags) -> vk::ShaderStageFlags {
    let mut out = vk::ShaderStageFlags::empty();
    if flags.contains(ShaderStageFlags::VERTEX) {
        out |= vk::ShaderStageFlags::VERTEX;
    }
    if flags.contains(ShaderStageFlags::FRAGMENT) {
        out |= vk::ShaderStageFlags::FRAGMENT;
    }
    if flags.contains(ShaderStageFlags::COMPUTE) {
        out |= vk::ShaderStageFlags::COMPUTE;
    }
    if out.is_empty() {
        out = vk::ShaderStageFlags::ALL;
    }
    out
}

pub(crate) fn to_vk_address_mode(mode: AddressMode) -> vk::SamplerAddressMode {
    match mode {
        AddressMode::ClampToEdge => vk::SamplerAddressMode::CLAMP_TO_EDGE,
        AddressMode::Repeat => vk::SamplerAddressMode::REPEAT,
        AddressMode::MirrorRepeat => vk::SamplerAddressMode::MIRRORED_REPEAT,
    }
}

pub(crate) fn to_vk_filter(mode: FilterMode) -> vk::Filter {
    match mode {
        FilterMode::Nearest => vk::Filter::NEAREST,
        FilterMode::Linear => vk::Filter::LINEAR,
    }
}

pub(crate) fn to_vk_mipmap_mode(mode: FilterMode) -> vk::SamplerMipmapMode {
    match mode {
        FilterMode::Nearest => vk::SamplerMipmapMode::NEAREST,
        FilterMode::Linear => vk::SamplerMipmapMode::LINEAR,
    }
}

pub(crate) fn to_vk_color_write(mask: ColorWrites) -> vk::ColorComponentFlags {
    let mut out = vk::ColorComponentFlags::empty();
    if mask.contains(ColorWrites::RED) {
        out |= vk::ColorComponentFlags::R;
    }
    if mask.contains(ColorWrites::GREEN) {
        out |= vk::ColorComponentFlags::G;
    }
    if mask.contains(ColorWrites::BLUE) {
        out |= vk::ColorComponentFlags::B;
    }
    if mask.contains(ColorWrites::ALPHA) {
        out |= vk::ColorComponentFlags::A;
    }
    out
}

pub(crate) fn to_vk_blend_factor(factor: BlendFactor) -> vk::BlendFactor {
    match factor {
        BlendFactor::Zero => vk::BlendFactor::ZERO,
        BlendFactor::One => vk::BlendFactor::ONE,
        BlendFactor::Src => vk::BlendFactor::SRC_COLOR,
        BlendFactor::OneMinusSrc => vk::BlendFactor::ONE_MINUS_SRC_COLOR,
        BlendFactor::SrcAlpha => vk::BlendFactor::SRC_ALPHA,
        BlendFactor::OneMinusSrcAlpha => vk::BlendFactor::ONE_MINUS_SRC_ALPHA,
        BlendFactor::Dst => vk::BlendFactor::DST_COLOR,
        BlendFactor::OneMinusDst => vk::BlendFactor::ONE_MINUS_DST_COLOR,
        BlendFactor::DstAlpha => vk::BlendFactor::DST_ALPHA,
        BlendFactor::OneMinusDstAlpha => vk::BlendFactor::ONE_MINUS_DST_ALPHA,
        BlendFactor::Src1 => vk::BlendFactor::SRC1_COLOR,
        BlendFactor::OneMinusSrc1 => vk::BlendFactor::ONE_MINUS_SRC1_COLOR,
    }
}

pub(crate) fn to_vk_blend_op(op: BlendOperation) -> vk::BlendOp {
    match op {
        BlendOperation::Add => vk::BlendOp::ADD,
        BlendOperation::Subtract => vk::BlendOp::SUBTRACT,
        BlendOperation::ReverseSubtract => vk::BlendOp::REVERSE_SUBTRACT,
        BlendOperation::Min => vk::BlendOp::MIN,
        BlendOperation::Max => vk::BlendOp::MAX,
    }
}

pub(crate) fn to_vk_compare(func: CompareFunction) -> vk::CompareOp {
    match func {
        CompareFunction::Never => vk::CompareOp::NEVER,
        CompareFunction::Less => vk::CompareOp::LESS,
        CompareFunction::Equal => vk::CompareOp::EQUAL,
        CompareFunction::LessEqual => vk::CompareOp::LESS_OR_EQUAL,
        CompareFunction::Greater => vk::CompareOp::GREATER,
        CompareFunction::NotEqual => vk::CompareOp::NOT_EQUAL,
        CompareFunction::GreaterEqual => vk::CompareOp::GREATER_OR_EQUAL,
        CompareFunction::Always => vk::CompareOp::ALWAYS,
    }
}

pub(crate) fn to_vk_load_op<T>(op: LoadOp<T>) -> vk::AttachmentLoadOp {
    match op {
        LoadOp::Load => vk::AttachmentLoadOp::LOAD,
        LoadOp::Clear(_) => vk::AttachmentLoadOp::CLEAR,
        LoadOp::DontCare => vk::AttachmentLoadOp::DONT_CARE,
    }
}

pub(crate) fn to_vk_store_op(op: StoreOp) -> vk::AttachmentStoreOp {
    match op {
        StoreOp::Store => vk::AttachmentStoreOp::STORE,
        StoreOp::Discard => vk::AttachmentStoreOp::DONT_CARE,
    }
}

pub(crate) fn to_vk_topology(topology: PrimitiveTopology) -> vk::PrimitiveTopology {
    match topology {
        PrimitiveTopology::TriangleList => vk::PrimitiveTopology::TRIANGLE_LIST,
        PrimitiveTopology::TriangleStrip => vk::PrimitiveTopology::TRIANGLE_STRIP,
    }
}

pub(crate) fn to_vk_index_type(format: IndexFormat) -> vk::IndexType {
    match format {
        IndexFormat::Uint16 => vk::IndexType::UINT16,
        IndexFormat::Uint32 => vk::IndexType::UINT32,
    }
}

pub(crate) fn to_vk_vertex_input_rate(mode: VertexStepMode) -> vk::VertexInputRate {
    match mode {
        VertexStepMode::Vertex => vk::VertexInputRate::VERTEX,
        VertexStepMode::Instance => vk::VertexInputRate::INSTANCE,
    }
}

pub(crate) fn to_vk_vertex_format(format: VertexFormat) -> vk::Format {
    match format {
        VertexFormat::Float32x2 => vk::Format::R32G32_SFLOAT,
        VertexFormat::Float32x3 => vk::Format::R32G32B32_SFLOAT,
        VertexFormat::Float32x4 => vk::Format::R32G32B32A32_SFLOAT,
        VertexFormat::Uint32 => vk::Format::R32_UINT,
        VertexFormat::Uint32x2 => vk::Format::R32G32_UINT,
        VertexFormat::Uint32x4 => vk::Format::R32G32B32A32_UINT,
        VertexFormat::Unorm8x4 => vk::Format::R8G8B8A8_UNORM,
    }
}

pub(crate) fn to_vk_image_layout(layout: VulkanImageLayout) -> vk::ImageLayout {
    match layout {
        VulkanImageLayout::Undefined => vk::ImageLayout::UNDEFINED,
        VulkanImageLayout::General => vk::ImageLayout::GENERAL,
        VulkanImageLayout::ColorAttachmentOptimal => vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
        VulkanImageLayout::DepthAttachmentOptimal => {
            vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL
        }
        VulkanImageLayout::ShaderReadOnlyOptimal => vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        VulkanImageLayout::TransferSrcOptimal => vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
        VulkanImageLayout::TransferDstOptimal => vk::ImageLayout::TRANSFER_DST_OPTIMAL,
        VulkanImageLayout::PresentSrc => vk::ImageLayout::PRESENT_SRC_KHR,
    }
}

pub(crate) fn to_vk_stage_mask2(mask: VulkanStageMask) -> vk::PipelineStageFlags2 {
    let mut out = vk::PipelineStageFlags2::empty();
    if (mask.0 & VulkanStageMask::TOP_OF_PIPE.0) != 0 {
        out |= vk::PipelineStageFlags2::TOP_OF_PIPE;
    }
    if (mask.0 & VulkanStageMask::VERTEX_INPUT.0) != 0 {
        out |= vk::PipelineStageFlags2::VERTEX_INPUT;
    }
    if (mask.0 & VulkanStageMask::DEPTH_TESTS.0) != 0 {
        out |= vk::PipelineStageFlags2::EARLY_FRAGMENT_TESTS
            | vk::PipelineStageFlags2::LATE_FRAGMENT_TESTS;
    }
    if (mask.0 & VulkanStageMask::COLOR_ATTACHMENT_OUTPUT.0) != 0 {
        out |= vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT;
    }
    if (mask.0 & VulkanStageMask::COMPUTE_SHADER.0) != 0 {
        out |= vk::PipelineStageFlags2::COMPUTE_SHADER;
    }
    if (mask.0 & VulkanStageMask::TRANSFER.0) != 0 {
        out |= vk::PipelineStageFlags2::ALL_TRANSFER;
    }
    if (mask.0 & VulkanStageMask::BOTTOM_OF_PIPE.0) != 0 {
        out |= vk::PipelineStageFlags2::BOTTOM_OF_PIPE;
    }
    if (mask.0 & VulkanStageMask::ALL_GRAPHICS.0) != 0 {
        out |= vk::PipelineStageFlags2::ALL_GRAPHICS;
    }
    if (mask.0 & VulkanStageMask::ALL_COMMANDS.0) != 0 || out.is_empty() {
        out |= vk::PipelineStageFlags2::ALL_COMMANDS;
    }
    out
}

pub(crate) fn to_vk_access_mask2(mask: VulkanAccessMask) -> vk::AccessFlags2 {
    if mask.0 == 0 {
        return vk::AccessFlags2::NONE;
    }
    let mut out = vk::AccessFlags2::empty();
    if (mask.0 & (1 << 1)) != 0 {
        out |= vk::AccessFlags2::VERTEX_ATTRIBUTE_READ;
    }
    if (mask.0 & (1 << 2)) != 0 {
        out |= vk::AccessFlags2::INDEX_READ;
    }
    if (mask.0 & (1 << 3)) != 0 {
        out |= vk::AccessFlags2::UNIFORM_READ;
    }
    if (mask.0 & (1 << 5)) != 0 {
        out |= vk::AccessFlags2::SHADER_READ;
    }
    if (mask.0 & (1 << 6)) != 0 {
        out |= vk::AccessFlags2::SHADER_WRITE;
    }
    if (mask.0 & (1 << 7)) != 0 {
        out |= vk::AccessFlags2::COLOR_ATTACHMENT_READ;
    }
    if (mask.0 & (1 << 8)) != 0 {
        out |= vk::AccessFlags2::COLOR_ATTACHMENT_WRITE;
    }
    if (mask.0 & (1 << 9)) != 0 {
        out |= vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_READ;
    }
    if (mask.0 & (1 << 10)) != 0 {
        out |= vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_WRITE;
    }
    if (mask.0 & (1 << 11)) != 0 {
        out |= vk::AccessFlags2::TRANSFER_READ;
    }
    if (mask.0 & (1 << 12)) != 0 {
        out |= vk::AccessFlags2::TRANSFER_WRITE;
    }
    if out.is_empty() {
        vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE
    } else {
        out
    }
}

/// 校验纹理写入区域的用途、格式、mip、原点+范围、行步长整除与源字节切片界限。
///
/// 返回 `Ok(None)` 表示已校验通过的零范围空写入，返回 `Ok(Some((start, end, row_texels, rows_per_img)))`
/// 表示可安全切片拷贝并下发 `VkBufferImageCopy` 的规范化参数。
pub(crate) fn validate_vulkan_texture_write(
    meta: &VkTexMeta,
    dst: TextureCopyOrigin,
    data_len: usize,
    layout: TextureDataLayout,
    extent: Extent3d,
) -> Result<Option<(usize, usize, u32, u32)>, GpuError> {
    if !meta.usage.contains(TextureUsages::COPY_DST) {
        return Err(GpuError::InvalidDescriptor {
            message: String::from("write_texture_region target lacks COPY_DST usage"),
        });
    }
    if meta.format.is_depth() {
        return Err(GpuError::InvalidDescriptor {
            message: String::from("write_texture_region does not support depth textures"),
        });
    }
    if dst.mip_level >= meta.mip_levels {
        return Err(GpuError::InvalidDescriptor {
            message: format!(
                "write_texture_region mip_level {} >= mip_level_count {}",
                dst.mip_level, meta.mip_levels
            ),
        });
    }
    if extent.width == 0 || extent.height == 0 || extent.depth_or_array_layers == 0 {
        return Ok(None);
    }
    let mip_w = (meta.size.width >> dst.mip_level).max(1);
    let mip_h = (meta.size.height >> dst.mip_level).max(1);
    let mip_d = if meta.dimension == TextureDimension::D3 {
        (meta.size.depth_or_array_layers >> dst.mip_level).max(1)
    } else {
        meta.size.depth_or_array_layers.max(1)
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
    let bpp = meta.format.bytes_per_pixel();
    if bpp == 0 {
        return Err(GpuError::InvalidDescriptor {
            message: String::from("write_texture_region unsupported zero-bpp format"),
        });
    }
    let row_bytes = u64::from(extent.width)
        .checked_mul(u64::from(bpp))
        .ok_or_else(|| GpuError::InvalidDescriptor {
            message: String::from("write_texture_region row_bytes overflow"),
        })?;
    let bpr = u64::from(layout.bytes_per_row);
    if bpr < row_bytes || !bpr.is_multiple_of(u64::from(bpp)) {
        return Err(GpuError::InvalidDescriptor {
            message: format!(
                "write_texture_region bytes_per_row {bpr} must be >= {row_bytes} and multiple of bpp {bpp}"
            ),
        });
    }
    let rows_per_img = layout.rows_per_image.unwrap_or(extent.height);
    if rows_per_img < extent.height {
        return Err(GpuError::InvalidDescriptor {
            message: format!(
                "write_texture_region rows_per_image {rows_per_img} < height {}",
                extent.height
            ),
        });
    }
    let bpi =
        bpr.checked_mul(u64::from(rows_per_img))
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
    let start = usize::try_from(layout.offset).map_err(|_| GpuError::InvalidDescriptor {
        message: String::from("write_texture_region offset exceeds usize"),
    })?;
    let end = usize::try_from(required_end).map_err(|_| GpuError::InvalidDescriptor {
        message: String::from("write_texture_region required_end exceeds usize"),
    })?;
    Ok(Some((start, end, layout.bytes_per_row / bpp, rows_per_img)))
}

/// 校验纹理同步读回参数的用途、格式匹配、2D 范围与无溢出步长，返回 `(bytes_per_row, total_bytes)`。
pub(crate) fn validate_vulkan_texture_readback(
    meta: &VkTexMeta,
    extent: Extent3d,
    format: TextureFormat,
) -> Result<(u32, u64), GpuError> {
    if !meta.usage.contains(TextureUsages::COPY_SRC) {
        return Err(GpuError::InvalidDescriptor {
            message: String::from("readback_texture target lacks COPY_SRC usage"),
        });
    }
    if meta.format.is_depth() || format.is_depth() {
        return Err(GpuError::InvalidDescriptor {
            message: String::from("readback_texture does not support depth formats"),
        });
    }
    if meta.format != format {
        return Err(GpuError::InvalidDescriptor {
            message: format!(
                "readback_texture format {format:?} != texture format {:?}",
                meta.format
            ),
        });
    }
    if meta.dimension != TextureDimension::D2
        || extent.width == 0
        || extent.height == 0
        || extent.depth_or_array_layers != 1
        || extent.width > meta.size.width
        || extent.height > meta.size.height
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
    let total = u64::from(bytes_per_row)
        .checked_mul(u64::from(extent.height))
        .ok_or_else(|| GpuError::InvalidDescriptor {
            message: String::from("readback_texture total byte size overflow"),
        })?;
    let _ = usize::try_from(total).map_err(|_| GpuError::InvalidDescriptor {
        message: String::from("readback_texture total byte size exceeds usize"),
    })?;
    Ok((bytes_per_row, total))
}
