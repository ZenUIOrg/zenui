//! toast 组件：C09 队列与计时的组件适配、固定 lane 堆叠与实时区域。
//!
//! `ToastQueue` 拥有队列、计时器、暂停来源与关闭记录；`ToastHost` 只渲染
//! lane 快照并把手势/关闭动作送回控制器。可见 toast 固定占用 lane，存活
//! 期间节点身份不变；关闭后的空 lane 由下一条晋升 toast 接管，因此同一段
//! 文本不会因为堆叠位置变化被重复播报。
//!
//! 计时只经注入时钟：应用在事件/交付处理器中把读数交给
//! [`ToastQueue::advance`]。悬停与焦点分别暂停计时，最后一个来源离开后按
//! 剩余时间恢复；超时、名额驱逐与显式关闭共用 C09 的单次 `Close` 路径。

mod controller;
mod mount;
mod options;

#[cfg(test)]
mod tests;

#[allow(unused_imports)]
pub(crate) use controller::{SharedToastCore, ToastHostSignals};
pub use controller::{ToastClosed, ToastQueue, ToastSlot};
pub use mount::ToastHost;
pub use options::{ToastAction, ToastOptions, ToastPlacement, ToastRequest, ToastVariant};
