//! popover 组件：锚定面板、触发矩阵、dismiss 矩阵与 Popconfirm 组合。
//!
//! `Popover` 与 `Popconfirm` 是 C05 弹层栈的组件适配器：控制器创建并拥有
//! 弹层项，组件只把点击、悬停、焦点、Escape 与外点按下送入模型，再把
//! `Open`/`Close`/`Focus` 命令落到本地打开信号与元素引用。放置、翻转与
//! clamp 属于 B03 overlay；进出场动画属于 B09 renderer；模态焦点陷阱属于
//! B07 焦点作用域，组件不实现第二套作用域。
//!
//! 已知边界：挂载组件拿不到已提交场景的锚点可见性与焦点新目标，因此
//! `anchor_visible`/`focus_changed` 由宿主经控制器送入；外点关闭由覆盖最近
//! 定位祖先的 dismiss 层产生，第一次外点按下被 dismiss 层消费。

mod confirm;
mod controller;
mod mount;
mod options;

#[cfg(test)]
mod tests;

pub use confirm::{Popconfirm, PopconfirmHandler, PopconfirmOptions};
pub use controller::PopoverController;
pub use mount::Popover;
#[allow(unused_imports)]
pub(crate) use mount::outside_press_layer;
pub use options::{PopoverChangeHandler, PopoverOpen, PopoverOptions, PopoverTrigger};
