//! 瞬态资源池、D3D12 Heap Tier 1 三类互斥堆分类、显式资源屏障与别名激活契约。

use crate::handle::{BufferId, TextureId};

/// 瞬态 Placed-Heap 互斥资源分类（对齐 `D3D12_RESOURCE_HEAP_TIER_1` 三类严格互斥堆）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TransientHeapClass {
    /// 仅放缓冲区（对应 `D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS`）。
    BuffersOnly,
    /// 仅放非渲染目标/非深度模板纹理（对应 `ALLOW_ONLY_NON_RT_DS_TEXTURES`）。
    NonRtDsTexturesOnly,
    /// 仅放渲染目标与深度模板纹理（对应 `ALLOW_ONLY_RT_DS_TEXTURES`）。
    RtDsTexturesOnly,
}

/// 瞬态池资源的逻辑用途。
///
/// 常驻交换链后备缓冲与 `PersistentTarget` 不在枚举内，编译期即排除在瞬态别名池之外。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TransientResourceRole {
    /// 滤镜离屏暂存（`ScratchA` / `ScratchB` / `ScratchC` / `LevelOutput`）。
    FilterScratch,
    /// 蒙版图层或 `R8Unorm` 蒙版累积纹理。
    MaskScratch,
    /// 隔离图层或纯 SDF 离屏不透明度池。
    IsolationLayer,
    /// `backdrop-filter` 离屏表面与滤波输出页。
    BackdropScratch,
}

impl TransientResourceRole {
    /// 返回该瞬态资源角色对应的 `D3D12_RESOURCE_HEAP_TIER_1` 互斥堆分类。
    ///
    /// 四类滤镜/蒙版/隔离层/背景模糊暂存纹理均作为渲染目标写入，归入 `RtDsTexturesOnly`。
    #[must_use]
    pub const fn heap_class(self) -> TransientHeapClass {
        match self {
            Self::FilterScratch
            | Self::MaskScratch
            | Self::IsolationLayer
            | Self::BackdropScratch => TransientHeapClass::RtDsTexturesOnly,
        }
    }
}

/// 别名激活（`aliasing_barrier`）后的首次使用初始化操作。
///
/// 类型面刻意不提供 `Load` 变体，防止在未清零的别名内存上残留 DCC/HTILE 元数据触发 GPU TDR。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TransientFirstUseOp {
    /// 在首次渲染通道以 `LoadOp::Clear` 清屏覆写。
    Clear,
    /// 先执行硬件 `DiscardResource` 丢弃旧元数据再全覆盖写入。
    Discard,
}

/// GPU 资源的逻辑同步状态（供显式 `resource_barrier` 转换）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ResourceState {
    /// 初始/通用状态。
    Common,
    /// 颜色渲染目标写入态。
    RenderTarget,
    /// 深度缓冲写入态。
    DepthWrite,
    /// 深度缓冲只读态。
    DepthRead,
    /// 着色器只读采样/存储资源态。
    ShaderResource,
    /// 拷贝源态。
    CopySource,
    /// 拷贝目标态。
    CopyDest,
    /// 交换链呈现态。
    Present,
    /// 顶点或常量缓冲只读态。
    VertexOrConstantBuffer,
    /// 索引缓冲只读态。
    IndexBuffer,
    /// 计算/无序访问写入态。
    UnorderedAccess,
}

/// 显式资源屏障的目标对象。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BarrierResource {
    /// 纹理资源。
    Texture(TextureId),
    /// 缓冲区资源。
    Buffer(BufferId),
}

/// 显式资源状态转换屏障。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ResourceBarrier {
    /// 目标资源。
    pub resource: BarrierResource,
    /// 转换前状态。
    pub before: ResourceState,
    /// 转换后状态。
    pub after: ResourceState,
}

/// 瞬态 Placed-Heap 物理内存别名交接屏障。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AliasingBarrier {
    /// 释放该段物理内存的先前纹理（首次激活可为 `None`）。
    pub before: Option<TextureId>,
    /// 接管该段物理内存的新纹理。
    pub after: TextureId,
    /// 所属互斥堆分类（前后资源必须同属该分类）。
    pub heap_class: TransientHeapClass,
    /// 激活后首次写入强制执行的元数据清理操作（禁止 `Load`）。
    pub first_use: TransientFirstUseOp,
}

/// 瞬态资源池的观测统计。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TransientPoolStats {
    /// 当前帧借出活跃中的瞬态纹理数。
    pub active_textures: usize,
    /// 池中当前驻留可复用的瞬态纹理总数。
    pub pooled_textures: usize,
    /// 池中瞬态纹理估算字节数。
    pub estimated_bytes: u64,
    /// 累计发出的别名屏障数。
    pub aliasing_barriers_issued: u64,
}
