//! 不透明、代际安全的后端无关 GPU 资源句柄。

use std::num::NonZeroU64;

use crate::adapter::DeviceEpoch;

macro_rules! define_handle {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(NonZeroU64);

        impl $name {
            /// 从非零原始编号构造句柄（由具体后端实现调用）；零值返回 `None`。
            #[must_use]
            pub const fn from_raw(raw: u64) -> Option<Self> {
                match NonZeroU64::new(raw) {
                    Some(v) => Some(Self(v)),
                    None => None,
                }
            }

            /// 导出后端内部编号。
            #[must_use]
            pub const fn raw(self) -> u64 {
                self.0.get()
            }
        }
    };
}

define_handle!(
    /// GPU 缓冲区句柄。
    BufferId
);
define_handle!(
    /// GPU 纹理对象句柄。
    TextureId
);
define_handle!(
    /// GPU 纹理视图句柄。
    TextureViewId
);
define_handle!(
    /// 非比较采样器句柄。
    SamplerId
);
define_handle!(
    /// 静态槽位绑定组布局句柄。
    BindSlotLayoutId
);
define_handle!(
    /// 已创建的静态槽位绑定组句柄。
    BindGroupId
);
define_handle!(
    /// 图形渲染管线（PSO）句柄。
    RenderPipelineId
);
define_handle!(
    /// 计算管线（PSO）句柄。
    ComputePipelineId
);

/// 平台隔离的外部纹理不透明代际安全句柄。
///
/// 同时携带单调编号、代际号与所属 `DeviceEpoch`，确保设备重建或租约释放后旧句柄不会误命中新资源。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ExternalTextureHandle {
    id: NonZeroU64,
    generation: u64,
    epoch: DeviceEpoch,
}

impl ExternalTextureHandle {
    /// 构造带代际与设备纪元的外部纹理句柄；`id == 0` 返回 `None`。
    #[must_use]
    pub const fn new(id: u64, generation: u64, epoch: DeviceEpoch) -> Option<Self> {
        match NonZeroU64::new(id) {
            Some(nz) => Some(Self {
                id: nz,
                generation,
                epoch,
            }),
            None => None,
        }
    }

    /// 句柄唯一编号。
    #[must_use]
    pub const fn id(self) -> u64 {
        self.id.get()
    }

    /// 句柄代际号。
    #[must_use]
    pub const fn generation(self) -> u64 {
        self.generation
    }

    /// 注册该句柄时的设备纪元。
    #[must_use]
    pub const fn epoch(self) -> DeviceEpoch {
        self.epoch
    }
}
