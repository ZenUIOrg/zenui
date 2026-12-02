//! 选项卡行为：tablist/tab/tabpanel 的 roving 导航与选择。
//!
//! [`TabsBehavior`] 把两套既有模型组合成一个控件状态机，而不是复制它们：
//!
//! - 导航与 typeahead 委托给 [`RovingBehavior`](crate::roving::RovingBehavior)：
//!   组内唯一 tab stop、方向/Home/End、RTL 交换、循环、禁用跳过与累积超时。
//! - 选择委托给 [`SelectionModel`](crate::selection::SelectionModel) 的单选
//!   模式：受控模式下交互只生成选择提案，父级经 `SetSelected` 同步。
//!
//! 激活模式决定箭头移动是否同时选择：
//!
//! - [`TabActivation::Automatic`]：焦点移动（方向键、typeahead、外部焦点）
//!   即选择新 tab，符合 ARIA 自动激活。
//! - [`TabActivation::Manual`]：移动只改变焦点；Enter/Space 或指针激活
//!   （[`TabsEvent::Select`]）才选择。
//!
//! 行为只产生两类命令：移动产生的
//! [`Command::Focus`](crate::kernel::Command::Focus)，以及选择边沿产生的
//! [`Command::Select`](crate::kernel::Command::Select)。焦点落地、`tab-index`
//! 属性、`aria-selected` 与 tabpanel 呈现都属于适配器；行为不渲染，也不
//! 读取时钟（typeahead 的“现在”经事件载荷注入）。

mod behavior;
mod config;
mod event;
mod state;

pub use behavior::TabsBehavior;
pub use config::{TabActivation, TabsConfig};
pub use event::TabsEvent;
pub use state::TabsState;

pub use crate::roving::RovingItem as TabItem;
