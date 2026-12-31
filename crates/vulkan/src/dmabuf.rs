//! Linux DMA-BUF 零拷贝外部表面描述符与 `SurfaceLease` 跨队列时间线同步契约。
//!
//! 关键不变量：
//! - 严禁 `DRM_FORMAT_MOD_INVALID`、零尺寸、空平面或步幅不足的 DMA-BUF 描述进入外部表面注册表；
//! - 明确映射受支持的 DRM fourcc 到 `zenui-gpu::TextureFormat`，未知 fourcc 闭环拒收；
//! - 强制关联 `ExternalSyncKind::SharedFence`（Vulkan Timeline Semaphore / DRM SyncObj）或显式同队列同步；
//! - 外部 DMA-BUF 表面绝不参与瞬态堆别名。

use zenui_gpu::{
    ColorSpace, ExternalAlphaMode, ExternalOrientation, ExternalSyncKind, ExternalTextureDesc,
    GpuError, TextureFormat,
};

/// DRM fourcc: `XRGB8888`（对应不透明 `Bgra8Unorm`）。
pub const DRM_FORMAT_XRGB8888: u32 = u32::from_le_bytes(*b"XR24");
/// DRM fourcc: `ARGB8888`（对应含 Alpha `Bgra8Unorm`）。
pub const DRM_FORMAT_ARGB8888: u32 = u32::from_le_bytes(*b"AR24");
/// DRM fourcc: `ABGR2101010`（对应 `Rgb10a2Unorm`）。
pub const DRM_FORMAT_ABGR2101010: u32 = u32::from_le_bytes(*b"AB30");
/// DRM fourcc: `ABGR16161616F`（对应 `Rgba16Float`）。
pub const DRM_FORMAT_ABGR16161616F: u32 = u32::from_le_bytes(*b"AB4H");

/// DRM 线性布局修饰符（`0`）。
pub const DRM_FORMAT_MOD_LINEAR: u64 = 0;
/// DRM 非法修饰符哨兵（`0x00ff_ffff_ffff_ffff`），必须显式拒收。
pub const DRM_FORMAT_MOD_INVALID: u64 = 0x00ff_ffff_ffff_ffff;

/// 单个 DMA-BUF 内存平面布局元数据（跨平台纯值，不直接持有裸 fd 句柄）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DmaBufPlane {
    /// 该平面在 DMA-BUF 对象内的字节偏移。
    pub offset: u32,
    /// 该平面每行字节步幅（必须 `>= width * bytes_per_pixel`）。
    pub stride: u32,
    /// 对应文件描述符的逻辑索引（同平面或独立平面）。
    pub fd_index: u8,
}

/// 外部 DMA-BUF 表面描述符。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DmaBufSurfaceDesc {
    /// 像素宽度（`> 0`）。
    pub width: u32,
    /// 像素高度（`> 0`）。
    pub height: u32,
    /// DRM fourcc 像素格式代码。
    pub drm_fourcc: u32,
    /// DRM 格式修饰符（禁止 `DRM_FORMAT_MOD_INVALID`）。
    pub drm_modifier: u64,
    /// 内存平面列表（至少 1 个平面，至多 4 个平面）。
    pub planes: Vec<DmaBufPlane>,
    /// 表面色彩空间。
    pub color_space: ColorSpace,
    /// 表面 Alpha 约定。
    pub alpha_mode: ExternalAlphaMode,
    /// 表面朝向。
    pub orientation: ExternalOrientation,
    /// 跨队列同步原语（推荐 `ExternalSyncKind::SharedFence` 锚定 DRM SyncObj / Timeline Semaphore）。
    pub sync: ExternalSyncKind,
}

/// 将受支持的 DRM fourcc 映射到规范 [`TextureFormat`]。
#[must_use]
pub const fn drm_fourcc_to_texture_format(fourcc: u32) -> Option<TextureFormat> {
    match fourcc {
        DRM_FORMAT_XRGB8888 | DRM_FORMAT_ARGB8888 => Some(TextureFormat::Bgra8Unorm),
        DRM_FORMAT_ABGR2101010 => Some(TextureFormat::Rgb10a2Unorm),
        DRM_FORMAT_ABGR16161616F => Some(TextureFormat::Rgba16Float),
        _ => None,
    }
}

impl DmaBufSurfaceDesc {
    /// 校验 DMA-BUF 描述符完整性并转换为平台无关 [`ExternalTextureDesc`]。
    pub fn to_external_texture_desc(&self) -> Result<ExternalTextureDesc, GpuError> {
        if self.width == 0 || self.height == 0 {
            return Err(GpuError::InvalidDescriptor {
                message: String::from("DMA-BUF dimensions must be > 0"),
            });
        }
        if self.drm_modifier == DRM_FORMAT_MOD_INVALID {
            return Err(GpuError::InvalidDescriptor {
                message: String::from("DMA-BUF DRM_FORMAT_MOD_INVALID is forbidden"),
            });
        }
        let Some(format) = drm_fourcc_to_texture_format(self.drm_fourcc) else {
            return Err(GpuError::InvalidDescriptor {
                message: format!("unsupported DMA-BUF DRM fourcc 0x{:08x}", self.drm_fourcc),
            });
        };
        if self.planes.is_empty() || self.planes.len() > 4 {
            return Err(GpuError::InvalidDescriptor {
                message: format!("DMA-BUF plane count {} must be in 1..=4", self.planes.len()),
            });
        }
        let min_stride = self
            .width
            .checked_mul(format.bytes_per_pixel())
            .ok_or_else(|| GpuError::InvalidDescriptor {
                message: String::from("DMA-BUF stride overflow"),
            })?;
        if self.planes[0].stride < min_stride {
            return Err(GpuError::InvalidDescriptor {
                message: format!(
                    "DMA-BUF primary plane stride {} < minimum row bytes {min_stride}",
                    self.planes[0].stride
                ),
            });
        }
        let desc = ExternalTextureDesc {
            width: self.width,
            height: self.height,
            format,
            color_space: self.color_space,
            alpha_mode: self.alpha_mode,
            orientation: self.orientation,
            source_crop: None,
            sync: self.sync,
        };
        Ok(desc)
    }
}
