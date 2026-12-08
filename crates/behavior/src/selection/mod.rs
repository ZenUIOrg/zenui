//! selection 与 listbox 模型：以稳定项键为中心的单选/多选状态机。
//!
//! 模型面向 listbox、select、tree 与 table 的共享选择语义：项以稳定键
//! 标识，`active`（高亮/键盘位置）、`anchor`（范围原点）与 `selected`
//! 分开保存。重排或过滤只替换项列表，不按下标改写选择；缺失键作为 stale
//! 可查询，不会静默消失。
//!
//! 两种所有权决定交互过渡是否直接提交：
//!
//! - [`SelectionOwnership::Uncontrolled`]：模型拥有选择值，过渡直接提交。
//! - [`SelectionOwnership::Controlled`]：父级拥有选择值，过渡只生成提案；
//!   父级经 [`SelectionModel::set_selected`] 同步最终值。
//!
//! 模型不依赖 renderer、host 或 runtime：指针与键盘适配器把输入映射成
//! [`SelectionEvent`]，再读取 [`SelectionUpdate`] 与访问器呈现选择、active
//! 与 anchor。项禁用、范围跳过、空列表与 stale 键都在模型内闭合。

mod event;
pub mod list_engine;
mod model;

pub use event::{SelectionEvent, SelectionMove, SelectionOutcome, SelectionUpdate};
pub use list_engine::{ListEngine, ListEngineConfig, ListEngineItem, ListFilterMode};
pub use model::{SelectionItem, SelectionMode, SelectionModel, SelectionOwnership};
