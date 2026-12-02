//! 展开/折叠行为：disclosure 与 accordion 的共享展开状态机。
//!
//! 行为把一组可展开项组织成一个显式状态机：[`DisclosureBehavior`] 按
//! [`DisclosurePolicy`] 维护各项的展开值，用户意图（[`DisclosureEvent::Toggle`]
//! 等）与父级同步（[`DisclosureEvent::SetExpanded`]）是两类不同来源的事件。
//!
//! - 非受控行为直接提交展开值，并在每次状态边沿产生
//!   [`Command::Open`](crate::kernel::Command::Open) /
//!   [`Command::Close`](crate::kernel::Command::Close) 命令；适配器据此切换
//!   面板可见性或同步本地 signal。
//! - 受控行为不提交父级拥有的值：交互只产生 Open/Close 意图与待同步标记，
//!   父级经 `SetExpanded` 回写后才改变公开状态。同一意图不会重复产生命令。
//!
//! 禁用项拒绝用户的展开/折叠意图，但父级的 `SetExpanded` 始终权威；这是
//! “禁用”与“受控冲突”的边界。单个 disclosure 是只有一个成员的组，
//! accordion 是带 [`DisclosurePolicy::Single`] 的组；`Single` 通过“先关闭
//! 其他项、再打开目标项”的命令顺序表达，适配器不需要自行扫描兄弟面板。
//!
//! 行为不渲染、不读时钟，也不依赖 renderer、host 或平台类型。

mod behavior;
mod config;
mod event;
mod item;
mod state;

pub use behavior::DisclosureBehavior;
pub use config::{DisclosureConfig, DisclosureOwnership, DisclosurePolicy};
pub use event::DisclosureEvent;
pub use item::DisclosureItem;
pub use state::DisclosureState;
