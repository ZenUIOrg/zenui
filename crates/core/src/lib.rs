//! ZenUI 的词汇层：行模型、响应式图、owner、事务、行集查询与 panic containment。
//!
//! 本 crate 不依赖任何其它 workspace crate，也不链接 renderer 或平台代码；
//! `zenui-presentation`、`zenui-view`、`zenui-runtime` 与 `zenui` facade 在
//! 此之上构造契约与引擎。公开面供实现层使用，直接依赖不承诺路径稳定（Tier 3）。
//!
//! 不变量：槽位代际、owner cleanup 顺序与事务提交边界见 `ADR-0027` 与
//! `ADR-0002`；本 crate 保持 `#![forbid(unsafe_code)]`。

#![forbid(unsafe_code)]

mod arena;

pub mod graph;
pub mod handle;
mod layout;
pub mod metrics;
pub mod model;
pub mod owner;
mod panic;
mod query;
pub mod runtime;
pub mod store;
pub mod txn;
pub mod view;

pub use graph::{DepReader, GraphError, MemoGraph, NodeId, Value};
pub use handle::{
    Generation, Handle, HandleError, InvalidHandle, LayoutNodeId, MemoId, OwnerId, QueryId, RowKey,
    RuntimeId, SignalId, SlotIndex, ViewId,
};
pub use metrics::Counters;
pub use model::RowSet;
pub use owner::{OwnerError, OwnerTree};
pub use panic::{PanicInfo, catch_panic};
pub use query::{Filter, RowSet as LegacyRowSet};
pub use runtime::Runtime;
pub use store::{Row, RowId, Store, StoreError};
pub use txn::{
    Fatal, Nodes, PUBLICATION_HISTORY, Phase, PhaseViolation, Publication, Tx, Txn, ValueError,
    WriteKind,
};
pub use view::{FocusIntent, ViewKind, ViewNode, ViewTree};
