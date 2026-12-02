//! toast 队列与计时行为：入队、自动消失、可见上限、优先级与暂停。
//!
//! 行为面向 `status`/`alert` 实时区域的短时通知。每条 toast 有稳定标识、
//! 目标句柄、优先级、礼貌级别与可选去重键；队列按入队顺序呈现。可见数达到
//! 上限时，更高优先级的新 toast 驱逐最弱且最旧的可见项，否则等待晋升。
//!
//! 计时只经注入时钟：过渡不读时钟，适配器在事件里携带 `now`（通常取自
//! `BehaviorHost::now()`），行为用内核的一次性计时器安排到期事件。悬停与
//! 焦点是两个独立的暂停来源，最后一个来源离开后按剩余时间恢复。窗口隐藏/
//! 关闭与 owner cleanup 都会取消计时器；之后的到期事件是 stale。
//!
//! 命令沿用弹层语义：[`Command::Open`](crate::kernel::Command::Open) 表示一条
//! toast 变为可见，[`Command::Close`](crate::kernel::Command::Close) 表示它
//! 离开可见。关闭原因与弹层共享
//! [`DismissReason`](crate::popup::DismissReason) 词表，单次关闭路径保证一条
//! toast 只发一次 `Close`。
//!
//! 行为不写辅助功能树：适配器按 [`ToastPoliteness::role`] 把 toast 内容投射
//! 为 `status` 或 `alert`，实时区域公告由渲染器的既有契约产生。

mod behavior;
mod config;
mod event;

pub use behavior::{ToastBehavior, ToastPhase, ToastState};
pub use config::{
    ToastConfig, ToastDedupe, ToastId, ToastPoliteness, ToastPriority, ToastQueueConfig,
};
pub use event::{ToastClose, ToastEvent};
