//! 呈现节点身份：内部 `NodeRef`、公开 `PresentationKey` 与带 runtime 的
//! `NodeId`。
//!
//! 三个类型是同一份编码的不同投影；字段保持私有，构造与读取只经过这里的
//! 窄接口。generation 从 1 开始，槽位复用会推进它，旧引用解析失败。

use std::fmt;
use std::num::NonZeroU64;

/// 内部节点身份：32-bit slot + 32-bit generation，0 保留给 `Option`。
///
/// runtime 的 arena 与快照契约共用这一编码：`NodeId` 携带 runtime 与
/// `NodeRef`，`PresentationKey` 是它的 opaque 投影。generation 从 1 开始；
/// 槽位复用会推进 generation，旧引用解析失败。字段保持私有，构造与读取
/// 只经过本 crate 提供的窄接口。
#[doc(hidden)]
#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NodeRef(NonZeroU64);

#[doc(hidden)]
impl NodeRef {
    /// 由槽位与 generation 构造；generation 为 0 时返回 `None`。
    pub fn new(slot: u32, generation: u32) -> Option<Self> {
        if generation == 0 {
            return None;
        }
        NonZeroU64::new((u64::from(slot) << 32) | u64::from(generation)).map(Self)
    }

    /// arena 槽位。
    pub const fn slot(self) -> u32 {
        (self.0.get() >> 32) as u32
    }

    /// 槽位当前的 generation。
    pub const fn generation(self) -> u32 {
        self.0.get() as u32
    }

    /// 编码后的 64 位值；`PresentationKey` 直接使用它。
    pub const fn raw(self) -> u64 {
        self.0.get()
    }

    /// 从编码恢复；只用于编码往返测试。
    #[cfg(test)]
    pub const fn from_raw(raw: u64) -> Option<Self> {
        match NonZeroU64::new(raw) {
            Some(value) if value.get() as u32 != 0 => Some(Self(value)),
            _ => None,
        }
    }
}

impl fmt::Debug for NodeRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "NodeRef({}:{})", self.slot(), self.generation())
    }
}

/// 公开、opaque 的呈现节点身份；所有快照节点（包括文本）都携带它。
///
/// 由 `NodeRef` 编码；槽位复用会换 generation，因此 renderer 的缓存键
/// 不会命中旧节点。
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PresentationKey(u64);

impl PresentationKey {
    /// runtime 专用：从内部节点身份投影编码。
    #[doc(hidden)]
    pub const fn from_node(node: NodeRef) -> Self {
        Self(node.raw())
    }

    /// 用于诊断的稳定数值；不承诺对应内部槽位布局。
    pub const fn raw(self) -> u64 {
        self.0
    }
}

impl fmt::Debug for PresentationKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("PresentationKey").field(&self.0).finish()
    }
}

const _: () = assert!(std::mem::size_of::<Option<NodeRef>>() == 8);
const _: () = assert!(std::mem::size_of::<PresentationKey>() == 8);

/// Presentation snapshot 中一个已提交元素的稳定身份。
///
/// Runtime 身份 + arena 槽位 + generation 共同构成身份；槽位复用会推进
/// generation，因此重新挂载得到的不会是旧身份。
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NodeId {
    runtime: u32,
    node: NodeRef,
}

const _: () = assert!(std::mem::size_of::<NodeId>() == 16);

impl NodeId {
    /// runtime 专用：由 runtime 标识与内部节点身份构造。
    #[doc(hidden)]
    pub const fn mint(runtime: u32, node: NodeRef) -> Self {
        Self { runtime, node }
    }

    /// runtime 专用：取回构成身份的内部节点编码。
    #[doc(hidden)]
    pub const fn node(self) -> NodeRef {
        self.node
    }

    /// 呈现层使用的公开 key；文本等非元素节点只有 key，没有 `NodeId`。
    pub const fn presentation_key(self) -> PresentationKey {
        PresentationKey::from_node(self.node)
    }

    /// 该 ID 所属的 runtime 标识。
    pub const fn runtime_id(self) -> u32 {
        self.runtime
    }

    /// runtime 专用：arena 槽位，用于诊断与行带换算。
    #[doc(hidden)]
    pub const fn slot(self) -> u32 {
        self.node.slot()
    }

    /// runtime 专用：编辑器按挂载代际区分新旧输入目标。
    #[doc(hidden)]
    pub const fn generation(self) -> u64 {
        self.node.generation() as u64
    }
}

impl fmt::Debug for NodeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "NodeId({})", self.slot())
    }
}
