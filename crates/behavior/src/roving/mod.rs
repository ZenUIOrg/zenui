//! roving focus 与 typeahead 行为：组内唯一的 tab stop、方向键移动与字符查找。
//!
//! 行为在 runtime 的确定性 [`RovingFocus`](zenui_runtime::RovingFocus) 与
//! [`Typeahead`](zenui_runtime::Typeahead) 模型之上维护一个显式状态机：
//! [`RovingBehavior`] 把逻辑键、已提交文本与成员变化过渡成
//! [`RovingState`]，并在成员移动时产生 [`Command::Focus`](crate::kernel::Command::Focus)
//! 命令。焦点落地由组件适配器在事件/交付处理器中执行；runtime 的模态作用域
//! 与 inert 判定仍在 `ElementRef::focus` 一侧，行为不复制它。
//!
//! 行为只拥有导航状态：成员以逻辑顺序排列，状态保存活动下标、首选下标、
//! tab stop 记忆策略与 typeahead 累积。它不渲染、不读取时钟；typeahead 的
//! “现在”经 [`RovingEvent::Text`] 的 `now` 载荷从注入时钟进入过渡。

mod behavior;
pub mod collection;
mod config;
mod event;
mod item;
pub mod scope;
mod state;

pub use behavior::RovingBehavior;
pub use collection::{
    CollectionDirection, CollectionStep, FieldCaret, RovingCandidate, field_keeps_key, in_order,
    move_grid, move_index, radio_step, roving_stop, scroll_to_show, step_for,
};
pub use config::{RovingAxis, RovingConfig, RovingDirection};
pub use event::RovingEvent;
pub use item::RovingItem;
pub use scope::{RovingMember, RovingMemberGuard, RovingScope, RovingScopeSubscription};
pub use state::RovingState;
