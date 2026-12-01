//! ZenUI 的词汇层：行模型、响应式图、owner、事务、行集查询与 panic containment。
//!
//! 本 crate 不依赖任何其它 workspace crate，也不链接 renderer 或平台代码；
//! `zenui-presentation`、`zenui-view`、`zenui-runtime` 与 `zenui` facade 在
//! 此之上构造契约与引擎。公开面供实现层使用，直接依赖不承诺路径稳定（Tier 3）。
//!
//! 不变量：槽位代际、owner cleanup 顺序与事务提交边界见 `ADR-0027` 与
//! `ADR-0002`；本 crate 保持 `#![forbid(unsafe_code)]`。

#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod arena;

/// 响应式依赖图：source/memo 节点、依赖边、脏传播与环检测。
pub mod graph;
/// runtime 内身份句柄：runtime / 槽位 / 代际三元组与解析错误。
pub mod handle;
mod layout;
/// 运行时性能计数器的快照与差值。
pub mod metrics;
pub mod model;
/// owner 树：子 owner 分配、cleanup 登记与后序释放。
pub mod owner;
mod panic;
mod query;
/// Headless 运行时：组合已提交行存储、视图树与帧事务的单一入口。
pub mod runtime;
/// Todo 行存储：业务键 arena、过滤行集与代际句柄。
pub mod store;
/// 帧事务：阶段门、暂存模型/视图写入、提交校验与发布历史。
pub mod txn;
/// 视图树：行控件身份、显示顺序、焦点与 caret 的已提交状态。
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
