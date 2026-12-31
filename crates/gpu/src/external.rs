//! 平台隔离的外部纹理描述与代际安全 `SurfaceLease` 契约。

use crate::adapter::{DeviceEpoch, GpuError};
use crate::format::{ColorSpace, RectU32, TextureFormat};
use crate::handle::ExternalTextureHandle;

/// 外部纹理的 Alpha 预乘约定。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ExternalAlphaMode {
    /// 不透明表面，忽略 Alpha 通道并视为 `1.0`。
    Opaque,
    /// 预乘 Alpha（与 ZenUI 内部管线一致）。
    #[default]
    Premultiplied,
    /// 非预乘直通 Alpha，采样前须按 Alpha 预乘。
    Straight,
}

/// 外部纹理的物理方向与翻转约定。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ExternalOrientation {
    /// 标准左上角原点。
    #[default]
    TopLeft,
    /// 左下角原点（如部分 OpenGL / 3D 离屏纹理）。
    BottomLeft,
    /// 顺时针旋转 90°。
    Rotate90,
    /// 旋转 180°。
    Rotate180,
    /// 顺时针旋转 270°。
    Rotate270,
}

/// 外部纹理生产者与 UI 渲染队列之间的跨队列同步语义。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ExternalSyncKind {
    /// 与 UI 渲染器共享同一队列，提交顺序已保证可见性。
    #[default]
    SameQueue,
    /// 跨队列共享围栏：消费者等待围栏达到 `value` 后方可采样。
    SharedFence {
        /// 生产者已提交的围栏值。
        value: u64,
    },
    /// 由宿主侧显式屏障同步。
    HostBarrier,
}

/// 外部纹理的内容属性描述。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ExternalTextureDesc {
    /// 像素宽度。
    pub width: u32,
    /// 像素高度。
    pub height: u32,
    /// 纹理像素格式。
    pub format: TextureFormat,
    /// 内容色彩空间。
    pub color_space: ColorSpace,
    /// Alpha 预乘约定。
    pub alpha_mode: ExternalAlphaMode,
    /// 可选源裁剪子矩形（`None` 表示整张纹理）。
    pub source_crop: Option<RectU32>,
    /// 朝向与翻转约定。
    pub orientation: ExternalOrientation,
    /// 跨队列同步语义。
    pub sync: ExternalSyncKind,
}

/// 绑定外部表面（图像、`<canvas>`、3D、视频）至当前设备纪元与挂载代际的租约。
///
/// 外部租约永远不参与瞬态 Placed-Heap 物理内存别名；设备丢失、卸载或适配器变更后自动失效。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SurfaceLease {
    handle: ExternalTextureHandle,
    owner_generation: u64,
    committed_serial: u64,
    adapter_luid: Option<u64>,
    desc: ExternalTextureDesc,
    valid: bool,
}

impl SurfaceLease {
    /// 为已注册的外部纹理句柄创建有效租约。
    #[must_use]
    pub const fn new(
        handle: ExternalTextureHandle,
        owner_generation: u64,
        committed_serial: u64,
        adapter_luid: Option<u64>,
        desc: ExternalTextureDesc,
    ) -> Self {
        Self {
            handle,
            owner_generation,
            committed_serial,
            adapter_luid,
            desc,
            valid: true,
        }
    }

    /// 底层代际安全外部纹理句柄。
    #[must_use]
    pub const fn handle(&self) -> ExternalTextureHandle {
        self.handle
    }

    /// 挂载所属者的代际号。
    #[must_use]
    pub const fn owner_generation(&self) -> u64 {
        self.owner_generation
    }

    /// 生产者已提交的帧序号。
    #[must_use]
    pub const fn committed_serial(&self) -> u64 {
        self.committed_serial
    }

    /// 租约关联的适配器 LUID（跨卡安全校验用）。
    #[must_use]
    pub const fn adapter_luid(&self) -> Option<u64> {
        self.adapter_luid
    }

    /// 外部纹理属性描述。
    #[must_use]
    pub const fn desc(&self) -> ExternalTextureDesc {
        self.desc
    }

    /// 租约当前是否仍有效。
    #[must_use]
    pub const fn is_valid(&self) -> bool {
        self.valid
    }

    /// 外部租约严禁进入瞬态别名堆。
    #[must_use]
    pub const fn is_transient_aliasable(&self) -> bool {
        false
    }

    /// 显式作废该租约（卸载、窗口关闭或设备丢失时调用）。
    pub fn invalidate(&mut self) {
        self.valid = false;
    }

    /// 在消费采样前校验租约有效性、设备纪元一致性与同适配器约束。
    pub fn validate_for_consume(
        &self,
        current_epoch: DeviceEpoch,
        current_adapter_luid: Option<u64>,
    ) -> Result<(), GpuError> {
        if !self.valid {
            return Err(GpuError::ExternalSurfaceInvalid {
                message: String::from("surface lease has been invalidated"),
            });
        }
        if self.handle.epoch() != current_epoch {
            return Err(GpuError::ExternalSurfaceInvalid {
                message: format!(
                    "surface lease device epoch {} does not match current epoch {}",
                    self.handle.epoch().get(),
                    current_epoch.get()
                ),
            });
        }
        if let Some(actual) = current_adapter_luid {
            match self.adapter_luid {
                Some(expected) if expected == actual => {}
                Some(expected) => {
                    return Err(GpuError::ExternalSurfaceInvalid {
                        message: format!(
                            "surface lease adapter LUID {expected:#x} does not match current {actual:#x}"
                        ),
                    });
                }
                None => {
                    return Err(GpuError::ExternalSurfaceInvalid {
                        message: format!(
                            "surface lease missing adapter LUID for device {actual:#x}"
                        ),
                    });
                }
            }
        }
        if self.desc.width == 0 || self.desc.height == 0 {
            return Err(GpuError::ExternalSurfaceInvalid {
                message: String::from("external texture dimensions must be non-zero"),
            });
        }
        if let Some(crop) = self.desc.source_crop
            && (crop
                .x
                .checked_add(crop.width)
                .is_none_or(|end| end > self.desc.width)
                || crop
                    .y
                    .checked_add(crop.height)
                    .is_none_or(|end| end > self.desc.height)
                || crop.is_empty())
        {
            return Err(GpuError::ExternalSurfaceInvalid {
                message: String::from("external texture source_crop exceeds texture bounds"),
            });
        }
        Ok(())
    }
}
