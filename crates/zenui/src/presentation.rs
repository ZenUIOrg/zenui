//! 呈现输出契约的公开入口；类型定义位于 `zenui-presentation`。
//!
//! 这些类型由 runtime 发布、renderer 消费。本模块只转发数据契约的公开
//! 类型，保持既有 `zenui::presentation::*` 路径；runtime 内部使用的构造
//! 接口是 `zenui-presentation` 的 doc-hidden 项，不在这里重新导出。

pub use zenui_presentation::{
    Appearance, NodeId, NodeStatus, PresentationDelta, PresentationKey, PresentationSnapshot,
    PresentationUpdate, SnapshotAction, SnapshotActions, SnapshotAttr, SnapshotElement,
    SnapshotLive, SnapshotModalMode, SnapshotMountedRow, SnapshotNode, SnapshotOrientation,
    SnapshotRelations, SnapshotRowBand, SnapshotSemantics, SnapshotSortDirection, SnapshotState,
    SnapshotText, SnapshotValue, SnapshotValueRange, TextEditState,
};
