//! 单选组行为：roving 导航与单选选择的组合状态机。
//!
//! [`RadioBehavior`] 把两套既有模型组合成一个控件，而不是复制它们：
//!
//! - 导航与 tab stop 委托给 [`RovingBehavior`](crate::roving::RovingBehavior)：
//!   方向/Home/End、RTL 交换、循环、禁用跳过与组内唯一 tab stop。
//! - 选择委托给 [`SelectionModel`](crate::selection::SelectionModel) 的单选
//!   模式：每次用户选择都替换而不是清空，因此单选组不会因为再次激活当前项
//!   或选中项被禁用而变成空选择。
//!
//! 单选组遵循“焦点移动即选择”的自动激活语义：方向键移动焦点后立即选择新
//! 项；Space/Enter、指针与辅助技术激活都走同一个
//! [`RadioEvent::Select`]。受控模式下选择只产生提案命令，父级经
//! [`RadioEvent::SetSelected`] 回写；同一个未确认提案不会重复产生命令。
//!
//! 禁用组、只读组与禁用项都拒绝选择意图；只读组仍允许移动焦点，因为焦点
//! 不是值。行为不渲染、不读时钟，也不依赖 renderer、host 或平台类型。

mod behavior;
mod config;
mod event;
mod state;

pub use behavior::RadioBehavior;
pub use config::RadioConfig;
pub use event::RadioEvent;
pub use state::RadioState;

pub use crate::roving::RovingItem as RadioItem;

#[cfg(test)]
mod tests;
