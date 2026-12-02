//! 勾选与开关行为：复选框的三态值与开关的二态值共享一个状态机。
//!
//! [`ToggleBehavior`] 把一个布尔切换控件组织成显式状态机：当前值、受控
//! 待同步值、禁用与只读门都在 [`ToggleState`] 里按实例保存。用户激活
//! （[`ToggleEvent::Activate`]）与辅助技术提出的目标值
//! （[`ToggleEvent::Request`]）是两类意图；父级同步
//! （[`ToggleEvent::SetValue`]）是权威事实。
//!
//! - [非受控](ToggleOwnership::Uncontrolled)：激活直接提交新值。
//! - [受控](ToggleOwnership::Controlled)：激活只记录待同步值并产生一次
//!   [`Command::Activate`](crate::kernel::Command::Activate)；父级回写前重复
//!   激活同一个目标不会重复产生命令，也不会出现第二次状态边沿。
//!
//! 复选框允许 [`ToggleValue::Mixed`]：部分选中是一个可同步的程序化值，
//! 用户激活把 Mixed 直接变成 On（与原生复选框一致），不会从 Mixed 变回
//! Off。开关只接受 Off 与 On；Mixed 在配置或同步时被拒绝，不静默降级。
//!
//! 禁用与只读都拒绝用户意图，但父级的 `SetValue` 始终权威。行为不渲染、
//! 不读时钟，也不依赖 renderer、host 或平台类型。

mod behavior;
mod config;
mod event;
mod state;
mod value;

pub use behavior::ToggleBehavior;
pub use config::{ToggleConfig, ToggleKind, ToggleOwnership};
pub use event::ToggleEvent;
pub use state::ToggleState;
pub use value::ToggleValue;

#[cfg(test)]
mod tests;
