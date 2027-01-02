//! 跨后端单一真源 GPU 参数校验与布局指纹计算（`#![forbid(unsafe_code)]`）。
//!
//! 统一封装缓冲/纹理创建、传输布局、静态槽位绑定、动态偏移、视口/剪裁与绘制边界校验，
//! 供原生 Metal/Vulkan 后端直接复用，消除各后端手工重复校验造成的契约漂移。

use std::collections::HashSet;
use std::ops::Range;

use crate::adapter::GpuError;
use crate::backend::{BufferDescriptor, TextureDescriptor, TextureViewDescriptor};
use crate::command::{IndexFormat, TextureCopyOrigin, TextureDataLayout};
use crate::format::{
    BlendFactor, BlendMode, BufferUsages, Extent3d, Origin3d, RectU32, TextureDimension,
    TextureFormat, TextureUsages, ViewportRect,
};
use crate::handle::BufferId;
use crate::pipeline::{
    BindingSlotKind, ComputePipelineDescriptor, RenderPipelineDescriptor, ShaderStageFlags,
    StaticBindSlotEntry,
};
use crate::shader_bundle::compute_sha256;

/// 单份纹理的静态校验元数据（跨传输、视图与通道校验复用）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ValidatedTexMeta {
    /// 纹理基级三维尺寸。
    pub size: Extent3d,
    /// 纹理像素格式。
    pub format: TextureFormat,
    /// 纹理维度（2D 或 3D）。
    pub dimension: TextureDimension,
    /// 纹理用途位掩码。
    pub usage: TextureUsages,
    /// 纹理 mip 层级总数。
    pub mip_levels: u32,
}

/// 经全量边界与对齐校验后的纹理传输切片参数。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ValidatedTextureTransfer {
    /// 线性缓冲或源字节切片中的起始偏移。
    pub start: usize,
    /// 线性缓冲或源字节切片中的结束偏移（`start + min_bytes`）。
    pub end: usize,
    /// 单行字节跨度。
    pub bytes_per_row: usize,
    /// 单层（2D 切片）字节跨度。
    pub bytes_per_image: usize,
    /// 单行等效纹素数（`bytes_per_row / bpp`）。
    pub row_texels: u32,
    /// 每层行数（`rows_per_image.unwrap_or(extent.height)`）。
    pub rows_per_image: u32,
}

/// 缓冲间拷贝校验参数。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BufferCopyValidation {
    /// 源缓冲句柄。
    pub src: BufferId,
    /// 源缓冲总字节数。
    pub src_size: u64,
    /// 源缓冲用途标志。
    pub src_usage: BufferUsages,
    /// 源起始字节偏移。
    pub src_offset: u64,
    /// 目标缓冲句柄。
    pub dst: BufferId,
    /// 目标缓冲总字节数。
    pub dst_size: u64,
    /// 目标缓冲用途标志。
    pub dst_usage: BufferUsages,
    /// 目标起始字节偏移。
    pub dst_offset: u64,
    /// 拷贝字节数。
    pub size: u64,
}

/// 缓冲区绑定校验约束。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BufferBindingLimits {
    /// 偏移对齐要求（字节，`>= 1`）。
    pub offset_align: u64,
    /// 槽位声明的最小可见窗口字节数。
    pub min_size: u64,
    /// 可选单次绑定最大字节上限（如 Vulkan `maxUniformBufferRange`）。
    pub max_range: Option<u64>,
}

/// 动态偏移 Uniform 缓冲条目的静态绑定边界（按 `binding` 升序排列）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DynamicUboSpec {
    /// 组内绑定编号（`@binding(n)`）。
    pub binding: u32,
    /// 静态基准字节偏移。
    pub base_offset: u64,
    /// 单次可见窗口大小（字节）。
    pub window_size: u64,
    /// 底层缓冲总字节数。
    pub buffer_size: u64,
}

/// 渲染管线硬件上限约束。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RenderPipelineLimits {
    /// 允许的最大绑定组数（通常为 8）。
    pub max_bind_groups: usize,
    /// 允许的最大根常量字节数（通常为 128）。
    pub max_root_constants_bytes: u32,
    /// 允许的最大颜色目标数（通常为 8）。
    pub max_color_targets: usize,
    /// 允许的最大顶点缓冲槽位数（Metal 为 10，Vulkan 为 `min(16, maxVertexInputBindings)`）。
    pub max_vertex_buffers: usize,
    /// 允许的最大顶点步幅（字节）。
    pub max_vertex_stride: u64,
    /// 允许的最大顶点属性 `@location` 上界（不含）。
    pub max_vertex_location: u32,
    /// 允许的最大属性偏移上界（字节）。
    pub max_vertex_attr_offset: u64,
    /// 硬件是否支持双源混合（LCD 亚像素文本）。
    pub dual_source_blending: bool,
}

/// 计算指定 mip 层级的规范化三维尺寸（最小为 `1`；`mip_level >= 32` 时安全夹紧为 `1` 而不溢出）。
#[must_use]
pub const fn mip_extent(meta: &ValidatedTexMeta, mip_level: u32) -> Extent3d {
    let w = match meta.size.width.checked_shr(mip_level) {
        Some(v) => v,
        None => 0,
    };
    let h = match meta.size.height.checked_shr(mip_level) {
        Some(v) => v,
        None => 0,
    };
    let d = match meta.dimension {
        TextureDimension::D3 => match meta.size.depth_or_array_layers.checked_shr(mip_level) {
            Some(v) => v,
            None => 0,
        },
        TextureDimension::D2 => meta.size.depth_or_array_layers,
    };
    Extent3d {
        width: if w == 0 { 1 } else { w },
        height: if h == 0 { 1 } else { h },
        depth_or_array_layers: if d == 0 { 1 } else { d },
    }
}

/// 校验 [`BufferDescriptor`] 尺寸、用途组合与上限。
pub fn validate_buffer_descriptor(
    desc: &BufferDescriptor<'_>,
    max_buffer_size: u64,
) -> Result<(), GpuError> {
    if desc.size == 0 {
        return Err(GpuError::InvalidDescriptor {
            message: String::from("buffer size must be > 0"),
        });
    }
    if desc.usage == BufferUsages::EMPTY {
        return Err(GpuError::InvalidDescriptor {
            message: String::from("buffer usage must not be empty"),
        });
    }
    if desc.size > max_buffer_size {
        return Err(GpuError::InvalidDescriptor {
            message: format!(
                "buffer size {} exceeds backend limit {max_buffer_size}",
                desc.size
            ),
        });
    }
    if desc.usage.contains(BufferUsages::MAP_READ) && desc.usage.contains(BufferUsages::MAP_WRITE) {
        return Err(GpuError::InvalidDescriptor {
            message: String::from("buffer cannot combine MAP_READ and MAP_WRITE"),
        });
    }
    if desc.usage.contains(BufferUsages::UNIFORM)
        && desc.size.checked_next_multiple_of(256).is_none()
    {
        return Err(GpuError::InvalidDescriptor {
            message: String::from("uniform buffer size overflows 256-byte alignment"),
        });
    }
    Ok(())
}

/// 校验公开 `write_buffer` 的用途（仅 `COPY_DST`）、4 字节对齐与边界；返回 `Ok(true)` 表示空写无操作。
pub fn validate_write_buffer(
    buf_size: u64,
    buf_usage: BufferUsages,
    offset: u64,
    data_len: usize,
) -> Result<bool, GpuError> {
    if !buf_usage.contains(BufferUsages::COPY_DST) {
        return Err(GpuError::InvalidDescriptor {
            message: String::from("write_buffer target lacks COPY_DST usage"),
        });
    }
    if !offset.is_multiple_of(4) || !data_len.is_multiple_of(4) {
        return Err(GpuError::InvalidDescriptor {
            message: format!(
                "write_buffer offset {offset} and length {data_len} must be 4-byte aligned"
            ),
        });
    }
    let end = offset
        .checked_add(data_len as u64)
        .ok_or_else(|| GpuError::InvalidDescriptor {
            message: String::from("write_buffer offset + length overflow"),
        })?;
    if end > buf_size {
        return Err(GpuError::InvalidDescriptor {
            message: format!("write_buffer range {offset}..{end} exceeds buffer size {buf_size}"),
        });
    }
    Ok(data_len == 0)
}

/// 校验公开 `readback_buffer` 的用途、4 字节对齐与边界，返回读回字节数。
pub fn validate_readback_buffer(
    buf_size: u64,
    buf_usage: BufferUsages,
    offset: u64,
    size: u64,
) -> Result<usize, GpuError> {
    if !buf_usage.contains(BufferUsages::COPY_SRC) {
        return Err(GpuError::InvalidDescriptor {
            message: String::from("readback_buffer source lacks COPY_SRC usage"),
        });
    }
    if !offset.is_multiple_of(4) || !size.is_multiple_of(4) {
        return Err(GpuError::InvalidDescriptor {
            message: format!(
                "readback_buffer offset {offset} and size {size} must be 4-byte aligned"
            ),
        });
    }
    if offset.checked_add(size).is_none_or(|end| end > buf_size) {
        return Err(GpuError::InvalidDescriptor {
            message: format!("readback_buffer slice {offset}..+{size} exceeds {buf_size}"),
        });
    }
    usize::try_from(size).map_err(|_| GpuError::InvalidDescriptor {
        message: format!("readback_buffer size {size} exceeds usize"),
    })
}

/// 校验 `stage_upload_slice` 的对齐与尺寸，返回 4 字节对齐且满足 `alignment` 的实际分配容量。
pub fn validate_stage_upload_slice(
    alignment: u64,
    data_len: usize,
    max_buffer_size: u64,
) -> Result<u64, GpuError> {
    if alignment == 0 {
        return Err(GpuError::InvalidDescriptor {
            message: String::from("stage_upload_slice alignment must be > 0"),
        });
    }
    let g = gcd_u64(alignment, 4);
    let step_align = (alignment / g)
        .checked_mul(4)
        .ok_or_else(|| GpuError::InvalidDescriptor {
            message: String::from("stage_upload_slice alignment overflow"),
        })?;
    let padded = (data_len as u64)
        .checked_next_multiple_of(4)
        .ok_or_else(|| GpuError::InvalidDescriptor {
            message: String::from("stage_upload_slice data_len alignment overflow"),
        })?;
    let alloc = padded.max(step_align);
    if alloc > max_buffer_size {
        return Err(GpuError::InvalidDescriptor {
            message: format!(
                "stage_upload_slice size {alloc} exceeds backend limit {max_buffer_size}"
            ),
        });
    }
    Ok(alloc)
}

/// 校验 [`TextureDescriptor`] 维度、采样数、用途、格式组合与 mip 级数上限。
pub fn validate_texture_descriptor(
    desc: &TextureDescriptor<'_>,
    max_dim_2d: u32,
    max_dim_3d: u32,
) -> Result<(), GpuError> {
    if desc.size.width == 0
        || desc.size.height == 0
        || desc.size.depth_or_array_layers == 0
        || desc.mip_level_count == 0
    {
        return Err(GpuError::InvalidDescriptor {
            message: String::from("texture dimensions and mip_level_count must be > 0"),
        });
    }
    if desc.sample_count != 1 {
        return Err(GpuError::InvalidDescriptor {
            message: format!("unsupported texture sample_count {}", desc.sample_count),
        });
    }
    if desc.usage == TextureUsages::EMPTY {
        return Err(GpuError::InvalidDescriptor {
            message: String::from("texture usage must not be empty"),
        });
    }
    match desc.dimension {
        TextureDimension::D2 => {
            if desc.size.depth_or_array_layers != 1
                || desc.size.width > max_dim_2d
                || desc.size.height > max_dim_2d
            {
                return Err(GpuError::InvalidDescriptor {
                    message: format!(
                        "2D texture {:?} invalid for max dimension {max_dim_2d}",
                        desc.size
                    ),
                });
            }
        }
        TextureDimension::D3 => {
            if desc.format.is_depth() {
                return Err(GpuError::InvalidDescriptor {
                    message: format!("3D texture does not support depth format {:?}", desc.format),
                });
            }
            if desc.usage.contains(TextureUsages::RENDER_ATTACHMENT) {
                return Err(GpuError::InvalidDescriptor {
                    message: String::from("3D texture does not support RENDER_ATTACHMENT usage"),
                });
            }
            if desc.size.width > max_dim_3d
                || desc.size.height > max_dim_3d
                || desc.size.depth_or_array_layers > max_dim_3d
            {
                return Err(GpuError::InvalidDescriptor {
                    message: format!(
                        "3D texture {:?} exceeds max dimension {max_dim_3d}",
                        desc.size
                    ),
                });
            }
        }
    }
    if (desc.format.is_depth() || desc.format.is_srgb())
        && desc.usage.contains(TextureUsages::STORAGE_BINDING)
    {
        return Err(GpuError::InvalidDescriptor {
            message: format!(
                "texture format {:?} does not support STORAGE_BINDING",
                desc.format
            ),
        });
    }
    let max_dim = match desc.dimension {
        TextureDimension::D2 => desc.size.width.max(desc.size.height),
        TextureDimension::D3 => desc
            .size
            .width
            .max(desc.size.height)
            .max(desc.size.depth_or_array_layers),
    };
    let max_mips = 32 - max_dim.leading_zeros();
    if desc.mip_level_count > max_mips {
        return Err(GpuError::InvalidDescriptor {
            message: format!(
                "texture mip_level_count {} exceeds max {max_mips} for dim {max_dim}",
                desc.mip_level_count
            ),
        });
    }
    Ok(())
}

/// 校验 [`TextureViewDescriptor`] 与底层纹理的格式、维度及 mip 切片边界一致性，
/// 返回规范化后的 `(format, dimension, base_mip_level, mip_level_count)`。
pub fn validate_texture_view_descriptor(
    meta: &ValidatedTexMeta,
    desc: &TextureViewDescriptor<'_>,
) -> Result<(TextureFormat, TextureDimension, u32, u32), GpuError> {
    let format = desc.format.unwrap_or(meta.format);
    if format != meta.format {
        return Err(GpuError::InvalidDescriptor {
            message: format!(
                "texture view format {format:?} mismatches texture format {:?}",
                meta.format
            ),
        });
    }
    let dim = desc.dimension.unwrap_or(meta.dimension);
    if dim != meta.dimension {
        return Err(GpuError::InvalidDescriptor {
            message: format!(
                "texture view dimension {dim:?} mismatches texture dimension {:?}",
                meta.dimension
            ),
        });
    }
    if desc.base_mip_level >= meta.mip_levels {
        return Err(GpuError::InvalidDescriptor {
            message: format!(
                "texture view base_mip_level {} out of range for mip_levels {}",
                desc.base_mip_level, meta.mip_levels
            ),
        });
    }
    let mip_count = desc
        .mip_level_count
        .unwrap_or(meta.mip_levels - desc.base_mip_level);
    if mip_count == 0
        || desc
            .base_mip_level
            .checked_add(mip_count)
            .is_none_or(|end| end > meta.mip_levels)
    {
        return Err(GpuError::InvalidDescriptor {
            message: format!(
                "texture view mip range {}..+{} invalid for mip_levels {}",
                desc.base_mip_level, mip_count, meta.mip_levels
            ),
        });
    }
    Ok((format, dim, desc.base_mip_level, mip_count))
}

/// 校验 `write_texture_region`：在零范围空操作之前完成全部用途、mip、区域、行步幅与源偏移校验。
///
/// 返回 `Ok(None)` 表示已校验通过的零范围空写入。
pub fn validate_write_texture_region(
    meta: &ValidatedTexMeta,
    dst: TextureCopyOrigin,
    data_len: usize,
    layout: TextureDataLayout,
    extent: Extent3d,
) -> Result<Option<ValidatedTextureTransfer>, GpuError> {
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
    validate_texture_linear_transfer(
        meta,
        dst.mip_level,
        dst.origin,
        data_len as u64,
        layout,
        extent,
        false,
        "write_texture_region",
    )
}

/// 校验 `copy_texture_to_buffer`：强制 256 字节行对齐、`offset % bpp == 0`、3D 必填 `rows_per_image`，
/// 并在全部校验通过后支持零范围空拷贝（返回 `Ok(None)`）。
pub fn validate_copy_texture_to_buffer(
    meta: &ValidatedTexMeta,
    dst_usage: BufferUsages,
    dst_size: u64,
    src: TextureCopyOrigin,
    layout: TextureDataLayout,
    extent: Extent3d,
) -> Result<Option<ValidatedTextureTransfer>, GpuError> {
    if !meta.usage.contains(TextureUsages::COPY_SRC) || !dst_usage.contains(BufferUsages::COPY_DST)
    {
        return Err(GpuError::InvalidDescriptor {
            message: String::from("copy_texture_to_buffer missing COPY_SRC or COPY_DST usage"),
        });
    }
    if meta.format.is_depth() {
        return Err(GpuError::InvalidDescriptor {
            message: String::from("copy_texture_to_buffer does not support depth textures"),
        });
    }
    validate_texture_linear_transfer(
        meta,
        src.mip_level,
        src.origin,
        dst_size,
        layout,
        extent,
        true,
        "copy_texture_to_buffer",
    )
}

/// 校验同步 `readback_texture` 参数，返回 `(bytes_per_row, total_bytes)`。
pub fn validate_readback_texture(
    meta: &ValidatedTexMeta,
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

/// 校验 `copy_buffer_to_buffer`：禁止同缓冲拷贝、校验用途、4 字节对齐与双侧范围；返回 `Ok(true)` 表示 `size == 0` 空操作。
pub fn validate_copy_buffer_to_buffer(p: &BufferCopyValidation) -> Result<bool, GpuError> {
    if p.src == p.dst {
        return Err(GpuError::InvalidDescriptor {
            message: String::from("copy_buffer_to_buffer forbids copying within the same buffer"),
        });
    }
    if !p.src_usage.contains(BufferUsages::COPY_SRC)
        || !p.dst_usage.contains(BufferUsages::COPY_DST)
    {
        return Err(GpuError::InvalidDescriptor {
            message: String::from("copy_buffer_to_buffer missing COPY_SRC or COPY_DST usage"),
        });
    }
    if !p.src_offset.is_multiple_of(4)
        || !p.dst_offset.is_multiple_of(4)
        || !p.size.is_multiple_of(4)
    {
        return Err(GpuError::InvalidDescriptor {
            message: String::from("copy_buffer_to_buffer offsets and size must be 4-byte aligned"),
        });
    }
    if p.src_offset
        .checked_add(p.size)
        .is_none_or(|e| e > p.src_size)
        || p.dst_offset
            .checked_add(p.size)
            .is_none_or(|e| e > p.dst_size)
    {
        return Err(GpuError::InvalidDescriptor {
            message: String::from("copy_buffer_to_buffer range exceeds buffer size"),
        });
    }
    Ok(p.size == 0)
}

/// 校验 `copy_texture_region`：校验用途、格式与维度一致、非深度、mip 与区域边界、同纹理同 mip 重叠；
/// 返回 `Ok(true)` 表示已校验通过的零范围空操作。
pub fn validate_copy_texture_region(
    src_meta: &ValidatedTexMeta,
    dst_meta: &ValidatedTexMeta,
    src: TextureCopyOrigin,
    dst: TextureCopyOrigin,
    extent: Extent3d,
) -> Result<bool, GpuError> {
    if !src_meta.usage.contains(TextureUsages::COPY_SRC)
        || !dst_meta.usage.contains(TextureUsages::COPY_DST)
    {
        return Err(GpuError::InvalidDescriptor {
            message: String::from("copy_texture_region missing COPY_SRC or COPY_DST usage"),
        });
    }
    if src_meta.format != dst_meta.format || src_meta.dimension != dst_meta.dimension {
        return Err(GpuError::InvalidDescriptor {
            message: String::from("copy_texture_region format or dimension mismatch"),
        });
    }
    if src_meta.format.is_depth() {
        return Err(GpuError::InvalidDescriptor {
            message: String::from("copy_texture_region does not support depth textures"),
        });
    }
    check_mip_region(
        src_meta,
        src.mip_level,
        src.origin,
        extent,
        "copy_texture_region src",
    )?;
    check_mip_region(
        dst_meta,
        dst.mip_level,
        dst.origin,
        extent,
        "copy_texture_region dst",
    )?;
    if src.texture == dst.texture && src.mip_level == dst.mip_level {
        match src_meta.dimension {
            TextureDimension::D2 => {
                return Err(GpuError::InvalidDescriptor {
                    message: String::from(
                        "copy_texture_region forbids copying within the same 2D texture mip",
                    ),
                });
            }
            TextureDimension::D3 => {
                let sz0 = u64::from(src.origin.z);
                let sz1 = sz0 + u64::from(extent.depth_or_array_layers);
                let dz0 = u64::from(dst.origin.z);
                let dz1 = dz0 + u64::from(extent.depth_or_array_layers);
                if extent.depth_or_array_layers > 0 && sz0 < dz1 && dz0 < sz1 {
                    return Err(GpuError::InvalidDescriptor {
                        message: String::from(
                            "copy_texture_region forbids overlapping 3D slices within the same texture mip",
                        ),
                    });
                }
            }
        }
    }
    Ok(extent.width == 0 || extent.height == 0 || extent.depth_or_array_layers == 0)
}

/// 校验并规范化绑定槽位布局（去重、按 `binding` 升序排列）并计算确定性 SHA-256 指纹。
pub fn canonicalize_bind_slot_layout(
    entries: &[StaticBindSlotEntry],
) -> Result<(Vec<StaticBindSlotEntry>, [u8; 32]), GpuError> {
    let mut seen = HashSet::with_capacity(entries.len());
    for e in entries {
        if !seen.insert(e.binding) {
            return Err(GpuError::InvalidDescriptor {
                message: format!("duplicate bind slot layout binding {}", e.binding),
            });
        }
    }
    let mut sorted = entries.to_vec();
    sorted.sort_by_key(|e| e.binding);
    let mut buf = Vec::with_capacity(sorted.len() * 16 + 4);
    buf.extend_from_slice(&(sorted.len() as u32).to_le_bytes());
    for entry in &sorted {
        buf.extend_from_slice(&entry.binding.to_le_bytes());
        let vis_bits = u8::from(entry.visibility.contains(ShaderStageFlags::VERTEX))
            | (u8::from(entry.visibility.contains(ShaderStageFlags::FRAGMENT)) << 1)
            | (u8::from(entry.visibility.contains(ShaderStageFlags::COMPUTE)) << 2);
        buf.push(vis_bits);
        match entry.kind {
            BindingSlotKind::UniformBuffer {
                dynamic_offset,
                min_size,
            } => {
                buf.push(1);
                buf.push(u8::from(dynamic_offset));
                buf.extend_from_slice(&min_size.to_le_bytes());
            }
            BindingSlotKind::ReadOnlyStorageBuffer { min_size } => {
                buf.push(2);
                buf.extend_from_slice(&min_size.to_le_bytes());
            }
            BindingSlotKind::StorageBuffer { min_size } => {
                buf.push(6);
                buf.extend_from_slice(&min_size.to_le_bytes());
            }
            BindingSlotKind::Texture2d { filterable } => {
                buf.push(3);
                buf.push(u8::from(filterable));
            }
            BindingSlotKind::Texture3d { filterable } => {
                buf.push(4);
                buf.push(u8::from(filterable));
            }
            BindingSlotKind::Sampler => {
                buf.push(5);
            }
        }
    }
    Ok((sorted, compute_sha256(&buf)))
}

/// 校验单个 Uniform / Storage 缓冲槽位绑定，返回生效窗口字节数 `range`。
pub fn validate_buffer_binding(
    buf_size: u64,
    buf_usage: BufferUsages,
    required_usage: BufferUsages,
    limits: BufferBindingLimits,
    offset: u64,
    size: Option<u64>,
) -> Result<u64, GpuError> {
    if !buf_usage.contains(required_usage) {
        return Err(GpuError::InvalidDescriptor {
            message: format!("bound buffer lacks required usage {required_usage:?}"),
        });
    }
    let align = limits.offset_align.max(1);
    if !offset.is_multiple_of(align) {
        return Err(GpuError::InvalidDescriptor {
            message: format!("buffer binding offset {offset} is not aligned to {align}"),
        });
    }
    if offset >= buf_size {
        return Err(GpuError::InvalidDescriptor {
            message: format!("buffer binding offset {offset} >= buffer size {buf_size}"),
        });
    }
    let range = match size {
        Some(0) => {
            return Err(GpuError::InvalidDescriptor {
                message: String::from("buffer binding size must be > 0"),
            });
        }
        Some(s) => s,
        None => buf_size - offset,
    };
    if offset.checked_add(range).is_none_or(|end| end > buf_size) {
        return Err(GpuError::InvalidDescriptor {
            message: format!("buffer binding range {offset}..+{range} exceeds size {buf_size}"),
        });
    }
    if range < limits.min_size {
        return Err(GpuError::InvalidDescriptor {
            message: format!(
                "buffer binding range {range} < layout min_size {}",
                limits.min_size
            ),
        });
    }
    if let Some(max_range) = limits.max_range
        && range > max_range
    {
        return Err(GpuError::InvalidDescriptor {
            message: format!("buffer binding range {range} exceeds limit {max_range}"),
        });
    }
    Ok(range)
}

/// 校验 `set_bind_slots` 动态偏移数量、对齐与 `base_offset + dyn_offset + window_size <= buffer_size`。
pub fn validate_dynamic_offsets(
    specs: &[DynamicUboSpec],
    dynamic_offsets: &[u32],
    offset_align: u64,
) -> Result<(), GpuError> {
    if dynamic_offsets.len() != specs.len() {
        return Err(GpuError::InvalidDescriptor {
            message: format!(
                "dynamic offset count {} != expected {}",
                dynamic_offsets.len(),
                specs.len()
            ),
        });
    }
    let align = offset_align.max(1);
    for (spec, &dyn_off) in specs.iter().zip(dynamic_offsets.iter()) {
        let dyn_u64 = u64::from(dyn_off);
        if !dyn_u64.is_multiple_of(align) {
            return Err(GpuError::InvalidDescriptor {
                message: format!(
                    "dynamic uniform offset {dyn_off} at binding {} not aligned to {align}",
                    spec.binding
                ),
            });
        }
        let end = spec
            .base_offset
            .checked_add(dyn_u64)
            .and_then(|o| o.checked_add(spec.window_size));
        if end.is_none_or(|e| e > spec.buffer_size) {
            return Err(GpuError::InvalidDescriptor {
                message: format!(
                    "dynamic uniform offset {dyn_off} at binding {} exceeds buffer size {}",
                    spec.binding, spec.buffer_size
                ),
            });
        }
    }
    Ok(())
}

/// 校验图形渲染管线的通用描述契约，返回是否启用了 `DualSourceLcd` 混合。
pub fn validate_render_pipeline_common(
    desc: &RenderPipelineDescriptor<'_>,
    limits: &RenderPipelineLimits,
) -> Result<bool, GpuError> {
    if desc.bind_slot_layouts.len() > limits.max_bind_groups {
        return Err(GpuError::InvalidDescriptor {
            message: format!(
                "render pipeline bind_slot_layouts {} exceeds max {}",
                desc.bind_slot_layouts.len(),
                limits.max_bind_groups
            ),
        });
    }
    if !desc.root_constants_bytes.is_multiple_of(4)
        || desc.root_constants_bytes > limits.max_root_constants_bytes
    {
        return Err(GpuError::InvalidDescriptor {
            message: format!(
                "render pipeline root_constants_bytes {} invalid or exceeds {}",
                desc.root_constants_bytes, limits.max_root_constants_bytes
            ),
        });
    }
    if desc.color_targets.len() > limits.max_color_targets {
        return Err(GpuError::InvalidDescriptor {
            message: format!(
                "render pipeline color_targets {} exceeds max {}",
                desc.color_targets.len(),
                limits.max_color_targets
            ),
        });
    }
    if desc.color_targets.is_empty() && desc.depth_stencil.is_none() {
        return Err(GpuError::InvalidDescriptor {
            message: String::from(
                "render pipeline requires at least one color target or depth_stencil",
            ),
        });
    }
    let mut uses_dual_source = false;
    for ct in desc.color_targets {
        if ct.format.is_depth() {
            return Err(GpuError::InvalidDescriptor {
                message: format!(
                    "render pipeline color target cannot use depth {:?}",
                    ct.format
                ),
            });
        }
        if matches!(ct.format, TextureFormat::Rg16Uint | TextureFormat::R32Uint)
            && ct.blend.to_blend_state().is_some()
        {
            return Err(GpuError::InvalidDescriptor {
                message: format!(
                    "render pipeline integer color format {:?} does not support blending",
                    ct.format
                ),
            });
        }
        let is_dual = ct.blend == BlendMode::DualSourceLcd
            || ct.blend.to_blend_state().is_some_and(|bs| {
                matches!(
                    bs.color.src_factor,
                    BlendFactor::Src1 | BlendFactor::OneMinusSrc1
                ) || matches!(
                    bs.color.dst_factor,
                    BlendFactor::Src1 | BlendFactor::OneMinusSrc1
                ) || matches!(
                    bs.alpha.src_factor,
                    BlendFactor::Src1 | BlendFactor::OneMinusSrc1
                ) || matches!(
                    bs.alpha.dst_factor,
                    BlendFactor::Src1 | BlendFactor::OneMinusSrc1
                )
            });
        if is_dual {
            uses_dual_source = true;
        }
    }
    if uses_dual_source {
        if !limits.dual_source_blending {
            return Err(GpuError::InvalidDescriptor {
                message: String::from("backend does not support DualSourceLcd blending"),
            });
        }
        if desc.color_targets.len() != 1 {
            return Err(GpuError::InvalidDescriptor {
                message: String::from("DualSourceLcd blending requires exactly one color target"),
            });
        }
    }
    if let Some(ds) = desc.depth_stencil
        && !ds.format.is_depth()
    {
        return Err(GpuError::InvalidDescriptor {
            message: format!(
                "render pipeline depth_stencil requires depth format, got {:?}",
                ds.format
            ),
        });
    }
    if desc.vertex_buffers.len() > limits.max_vertex_buffers {
        return Err(GpuError::InvalidDescriptor {
            message: format!(
                "render pipeline vertex_buffers {} exceeds max {}",
                desc.vertex_buffers.len(),
                limits.max_vertex_buffers
            ),
        });
    }
    let mut seen_locs = HashSet::new();
    for vb in desc.vertex_buffers {
        if !vb.array_stride.is_multiple_of(4) || vb.array_stride > limits.max_vertex_stride {
            return Err(GpuError::InvalidDescriptor {
                message: format!(
                    "vertex buffer stride {} must be 4-byte aligned and <= {}",
                    vb.array_stride, limits.max_vertex_stride
                ),
            });
        }
        for attr in vb.attributes {
            if attr.shader_location >= limits.max_vertex_location {
                return Err(GpuError::InvalidDescriptor {
                    message: format!(
                        "vertex attribute location {} >= max {}",
                        attr.shader_location, limits.max_vertex_location
                    ),
                });
            }
            if !seen_locs.insert(attr.shader_location) {
                return Err(GpuError::InvalidDescriptor {
                    message: format!(
                        "duplicate vertex attribute location {}",
                        attr.shader_location
                    ),
                });
            }
            let end = attr.offset.checked_add(attr.format.byte_size());
            if !attr.offset.is_multiple_of(4)
                || attr.offset > limits.max_vertex_attr_offset
                || end.is_none_or(|e| {
                    e > u64::from(u32::MAX) || (vb.array_stride > 0 && e > vb.array_stride)
                })
            {
                return Err(GpuError::InvalidDescriptor {
                    message: format!(
                        "vertex attribute offset {} must be 4-byte aligned and fit within stride/limits",
                        attr.offset
                    ),
                });
            }
        }
    }
    Ok(uses_dual_source)
}

/// 校验计算管线的通用描述契约。
pub fn validate_compute_pipeline_common(
    desc: &ComputePipelineDescriptor<'_>,
    max_bind_groups: usize,
    max_root_constants_bytes: u32,
) -> Result<(), GpuError> {
    if desc.bind_slot_layouts.len() > max_bind_groups {
        return Err(GpuError::InvalidDescriptor {
            message: format!(
                "compute pipeline bind_slot_layouts {} exceeds max {max_bind_groups}",
                desc.bind_slot_layouts.len()
            ),
        });
    }
    if !desc.root_constants_bytes.is_multiple_of(4)
        || desc.root_constants_bytes > max_root_constants_bytes
    {
        return Err(GpuError::InvalidDescriptor {
            message: format!(
                "compute pipeline root_constants_bytes {} invalid or exceeds {max_root_constants_bytes}",
                desc.root_constants_bytes
            ),
        });
    }
    Ok(())
}

/// 校验光栅视口浮点有限性、正尺寸与 `[0.0, 1.0]` 单调深度区间。
pub fn validate_viewport(vp: ViewportRect) -> Result<(), GpuError> {
    if !vp.x.is_finite()
        || !vp.y.is_finite()
        || !vp.width.is_finite()
        || !vp.height.is_finite()
        || !vp.min_depth.is_finite()
        || !vp.max_depth.is_finite()
        || vp.width <= 0.0
        || vp.height <= 0.0
        || vp.min_depth < 0.0
        || vp.max_depth > 1.0
        || vp.min_depth > vp.max_depth
    {
        return Err(GpuError::InvalidDescriptor {
            message: format!("invalid viewport {vp:?}"),
        });
    }
    Ok(())
}

/// 校验硬件裁剪矩形位于当前渲染通道附件尺寸范围内。
pub fn validate_scissor_rect(rect: RectU32, pass_w: u32, pass_h: u32) -> Result<(), GpuError> {
    if rect.x.checked_add(rect.width).is_none_or(|e| e > pass_w)
        || rect.y.checked_add(rect.height).is_none_or(|e| e > pass_h)
    {
        return Err(GpuError::InvalidDescriptor {
            message: format!("scissor rect {rect:?} exceeds pass dimensions {pass_w}x{pass_h}"),
        });
    }
    Ok(())
}

/// 校验顶点缓冲绑定槽位、用途、4 字节对齐与有效范围，返回绑定切片长度。
pub fn validate_vertex_buffer_binding(
    slot: u32,
    max_slots: u32,
    buf_size: u64,
    buf_usage: BufferUsages,
    offset: u64,
    size: Option<u64>,
) -> Result<u64, GpuError> {
    if slot >= max_slots {
        return Err(GpuError::InvalidDescriptor {
            message: format!("vertex buffer slot {slot} >= max {max_slots}"),
        });
    }
    if !buf_usage.contains(BufferUsages::VERTEX) || !offset.is_multiple_of(4) || offset >= buf_size
    {
        return Err(GpuError::InvalidDescriptor {
            message: format!("invalid vertex buffer binding at slot {slot} offset {offset}"),
        });
    }
    let slice_len = match size {
        Some(0) => {
            return Err(GpuError::InvalidDescriptor {
                message: String::from("vertex buffer slice size must be > 0"),
            });
        }
        Some(s) => s,
        None => buf_size - offset,
    };
    if offset.checked_add(slice_len).is_none_or(|e| e > buf_size) {
        return Err(GpuError::InvalidDescriptor {
            message: format!(
                "vertex buffer slice {offset}..+{slice_len} exceeds buffer size {buf_size}"
            ),
        });
    }
    Ok(slice_len)
}

/// 校验索引缓冲绑定用途、元素对齐（`Uint16` 为 2、`Uint32` 为 4）与有效范围，返回绑定窗口字节数。
pub fn validate_index_buffer_binding(
    format: IndexFormat,
    buf_size: u64,
    buf_usage: BufferUsages,
    offset: u64,
    size: Option<u64>,
) -> Result<u64, GpuError> {
    let elem_size = match format {
        IndexFormat::Uint16 => 2u64,
        IndexFormat::Uint32 => 4u64,
    };
    if !buf_usage.contains(BufferUsages::INDEX)
        || !offset.is_multiple_of(elem_size)
        || offset >= buf_size
    {
        return Err(GpuError::InvalidDescriptor {
            message: format!(
                "invalid index buffer binding format {format:?} at offset {offset} (size {buf_size})"
            ),
        });
    }
    let bound_bytes = match size {
        Some(0) => {
            return Err(GpuError::InvalidDescriptor {
                message: String::from("index buffer slice size must be > 0"),
            });
        }
        Some(s) => s,
        None => buf_size - offset,
    };
    if offset.checked_add(bound_bytes).is_none_or(|e| e > buf_size) {
        return Err(GpuError::InvalidDescriptor {
            message: format!(
                "index buffer slice {offset}..+{bound_bytes} exceeds buffer size {buf_size}"
            ),
        });
    }
    Ok(bound_bytes)
}

/// 校验已绑定管线后的 `set_root_constants` 对齐与上限；返回 `Ok(true)` 表示已校验的空写无操作。
pub fn validate_root_constants_write(
    offset_bytes: u32,
    data_len: usize,
    pipeline_limit: u32,
) -> Result<bool, GpuError> {
    let len_u32 = u32::try_from(data_len).map_err(|_| GpuError::InvalidDescriptor {
        message: String::from("root constants length exceeds u32"),
    })?;
    if !offset_bytes.is_multiple_of(4)
        || !len_u32.is_multiple_of(4)
        || offset_bytes
            .checked_add(len_u32)
            .is_none_or(|end| end > pipeline_limit)
    {
        return Err(GpuError::InvalidDescriptor {
            message: format!(
                "root constants {offset_bytes}..+{len_u32} invalid or exceed pipeline limit {pipeline_limit}"
            ),
        });
    }
    Ok(data_len == 0)
}

/// 校验绘制区间不得反转（`start > end` 必须报错），返回 `Ok(true)` 表示合法空绘制。
pub fn validate_draw_ranges(first: &Range<u32>, instances: &Range<u32>) -> Result<bool, GpuError> {
    if first.start > first.end || instances.start > instances.end {
        return Err(GpuError::InvalidDescriptor {
            message: format!(
                "inverted draw range vertices/indices {first:?} instances {instances:?}"
            ),
        });
    }
    Ok(first.start == first.end || instances.start == instances.end)
}

/// 校验索引绘制区间不反转且完全落在已绑定索引缓冲窗口内，返回相对绑定起点的字节偏移与索引数量。
pub fn validate_draw_indexed_bounds(
    indices: &Range<u32>,
    format: IndexFormat,
    bound_bytes: u64,
) -> Result<(u64, u32), GpuError> {
    if indices.start > indices.end {
        return Err(GpuError::InvalidDescriptor {
            message: format!("inverted draw_indexed range {indices:?}"),
        });
    }
    let elem_size = match format {
        IndexFormat::Uint16 => 2u64,
        IndexFormat::Uint32 => 4u64,
    };
    let byte_off = u64::from(indices.start)
        .checked_mul(elem_size)
        .ok_or_else(|| GpuError::InvalidDescriptor {
            message: String::from("draw_indexed start offset overflow"),
        })?;
    let byte_end = u64::from(indices.end)
        .checked_mul(elem_size)
        .ok_or_else(|| GpuError::InvalidDescriptor {
            message: String::from("draw_indexed end offset overflow"),
        })?;
    if byte_end > bound_bytes {
        return Err(GpuError::InvalidDescriptor {
            message: format!(
                "draw_indexed byte end {byte_end} exceeds bound index slice {bound_bytes}"
            ),
        });
    }
    Ok((byte_off, indices.end - indices.start))
}

const fn gcd_u64(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        let r = a % b;
        a = b;
        b = r;
    }
    a
}

fn check_mip_region(
    meta: &ValidatedTexMeta,
    mip_level: u32,
    origin: Origin3d,
    extent: Extent3d,
    op: &str,
) -> Result<(), GpuError> {
    if mip_level >= meta.mip_levels {
        return Err(GpuError::InvalidDescriptor {
            message: format!(
                "{op} mip_level {mip_level} >= mip_level_count {}",
                meta.mip_levels
            ),
        });
    }
    let mip = mip_extent(meta, mip_level);
    let end_x = origin.x.checked_add(extent.width);
    let end_y = origin.y.checked_add(extent.height);
    let end_z = origin.z.checked_add(extent.depth_or_array_layers);
    if end_x.is_none_or(|v| v > mip.width)
        || end_y.is_none_or(|v| v > mip.height)
        || end_z.is_none_or(|v| v > mip.depth_or_array_layers)
    {
        return Err(GpuError::InvalidDescriptor {
            message: format!("{op} region exceeds mip {:?}", mip),
        });
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn validate_texture_linear_transfer(
    meta: &ValidatedTexMeta,
    mip_level: u32,
    origin: Origin3d,
    buf_len: u64,
    layout: TextureDataLayout,
    extent: Extent3d,
    gpu_copy: bool,
    op: &str,
) -> Result<Option<ValidatedTextureTransfer>, GpuError> {
    check_mip_region(meta, mip_level, origin, extent, op)?;
    let bpp = meta.format.bytes_per_pixel();
    if bpp == 0 {
        return Err(GpuError::InvalidDescriptor {
            message: format!("{op} unsupported zero-bpp format"),
        });
    }
    let bpp_u64 = u64::from(bpp);
    let row_bytes = u64::from(extent.width)
        .checked_mul(bpp_u64)
        .ok_or_else(|| GpuError::InvalidDescriptor {
            message: format!("{op} row_bytes overflow"),
        })?;
    let bpr = u64::from(layout.bytes_per_row);
    if gpu_copy {
        if !bpr.is_multiple_of(256) {
            return Err(GpuError::InvalidDescriptor {
                message: format!("{op} bytes_per_row {bpr} must be 256-byte aligned"),
            });
        }
        if !layout.offset.is_multiple_of(bpp_u64) {
            return Err(GpuError::InvalidDescriptor {
                message: format!(
                    "{op} offset {} must be a multiple of bpp {bpp}",
                    layout.offset
                ),
            });
        }
    } else if !bpr.is_multiple_of(bpp_u64) {
        return Err(GpuError::InvalidDescriptor {
            message: format!("{op} bytes_per_row {bpr} must be a multiple of bpp {bpp}"),
        });
    }
    if bpr < row_bytes {
        return Err(GpuError::InvalidDescriptor {
            message: format!("{op} bytes_per_row {bpr} < row_bytes {row_bytes}"),
        });
    }
    if extent.depth_or_array_layers > 1 && layout.rows_per_image.is_none() {
        return Err(GpuError::InvalidDescriptor {
            message: format!("{op} requires rows_per_image when depth_or_array_layers > 1"),
        });
    }
    let rows_per_img = layout.rows_per_image.unwrap_or(extent.height);
    if rows_per_img < extent.height {
        return Err(GpuError::InvalidDescriptor {
            message: format!(
                "{op} rows_per_image {rows_per_img} < height {}",
                extent.height
            ),
        });
    }
    if layout.offset > buf_len {
        return Err(GpuError::InvalidDescriptor {
            message: format!(
                "{op} offset {} exceeds buffer length {buf_len}",
                layout.offset
            ),
        });
    }
    if extent.width == 0 || extent.height == 0 || extent.depth_or_array_layers == 0 {
        return Ok(None);
    }
    let bpi =
        bpr.checked_mul(u64::from(rows_per_img))
            .ok_or_else(|| GpuError::InvalidDescriptor {
                message: format!("{op} bytes_per_image overflow"),
            })?;
    let depth_span = u64::from(extent.depth_or_array_layers - 1)
        .checked_mul(bpi)
        .ok_or_else(|| GpuError::InvalidDescriptor {
            message: format!("{op} depth span overflow"),
        })?;
    let row_span = u64::from(extent.height - 1)
        .checked_mul(bpr)
        .ok_or_else(|| GpuError::InvalidDescriptor {
            message: format!("{op} row span overflow"),
        })?;
    let min_bytes = depth_span
        .checked_add(row_span)
        .and_then(|v| v.checked_add(row_bytes))
        .ok_or_else(|| GpuError::InvalidDescriptor {
            message: format!("{op} total bytes overflow"),
        })?;
    let required_end =
        layout
            .offset
            .checked_add(min_bytes)
            .ok_or_else(|| GpuError::InvalidDescriptor {
                message: format!("{op} offset + required overflow"),
            })?;
    if required_end > buf_len {
        return Err(GpuError::InvalidDescriptor {
            message: format!("{op} requires {required_end} bytes but buffer len is {buf_len}"),
        });
    }
    let start = usize::try_from(layout.offset).map_err(|_| GpuError::InvalidDescriptor {
        message: format!("{op} offset exceeds usize"),
    })?;
    let end = usize::try_from(required_end).map_err(|_| GpuError::InvalidDescriptor {
        message: format!("{op} end offset exceeds usize"),
    })?;
    let bytes_per_row = usize::try_from(bpr).map_err(|_| GpuError::InvalidDescriptor {
        message: format!("{op} bytes_per_row exceeds usize"),
    })?;
    let bytes_per_image = usize::try_from(bpi).map_err(|_| GpuError::InvalidDescriptor {
        message: format!("{op} bytes_per_image exceeds usize"),
    })?;
    Ok(Some(ValidatedTextureTransfer {
        start,
        end,
        bytes_per_row,
        bytes_per_image,
        row_texels: layout.bytes_per_row / bpp,
        rows_per_image: rows_per_img,
    }))
}
