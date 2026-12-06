//! toast 事件与最近一次关闭记录。

use std::time::Duration;

use crate::popup::DismissReason;

use super::config::{ToastConfig, ToastId};

/// 队列的一次输入事件。
///
/// 时间不是全局读取的：适配器在构造事件前读取注入时钟，把读数放进 `now`。
/// 计时器到期由行为自己安排 [`ToastEvent::Expire`]，其 `now` 是安排时的逻辑
/// 到期时刻；适配器只需在同一个读数上派发用户事件，暂停与恢复的剩余时间
/// 才会一致。
///
/// 未知或已关闭的标识是 stale：事件被忽略，不产生命令或状态变化。
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum ToastEvent<T> {
    /// 入队一条 toast。
    ///
    /// 同键去重、可见上限与优先级准入都在本次过渡内结算；可能同时产生一条
    /// 驱逐 `Close` 与一条新的 `Open`。
    Enqueue {
        /// 入队配置。
        toast: ToastConfig<T>,
        /// 事件发生时的注入时钟读数，也是新条目计时与暂停计算的起点。
        now: Duration,
    },
    /// 显式关闭。
    ///
    /// 可见条目发一次 `Close` 并记录 [`DismissReason::Explicit`]；排队中的
    /// 条目从未显示过，直接移除且不产生命令。
    Close {
        /// 这次关闭的原因；内置关闭按钮是 `ClosePress`，程序化 dismiss 是
        /// `Imperative`。
        reason: crate::kernel::ChangeReason,
        /// 目标条目。
        id: ToastId,
        /// 事件发生时的注入时钟读数，用于晋升下一条待显示 toast。
        now: Duration,
    },
    /// 指针进入 toast 子树；悬停暂停计时。
    PointerEnter {
        /// 目标条目。
        id: ToastId,
        /// 事件发生时的注入时钟读数。
        now: Duration,
    },
    /// 指针离开 toast 子树；悬停暂停在最后一个来源离开后结束。
    PointerLeave {
        /// 目标条目。
        id: ToastId,
        /// 事件发生时的注入时钟读数。
        now: Duration,
    },
    /// 焦点进入 toast 子树；焦点暂停计时。
    FocusIn {
        /// 目标条目。
        id: ToastId,
        /// 事件发生时的注入时钟读数。
        now: Duration,
    },
    /// 焦点离开 toast 子树；焦点暂停在最后一个来源离开后结束。
    FocusOut {
        /// 目标条目。
        id: ToastId,
        /// 事件发生时的注入时钟读数。
        now: Duration,
    },
    /// 一次性计时器到期；由行为在安排时构造。
    Expire {
        /// 目标条目。
        id: ToastId,
        /// 逻辑到期时刻，用于同时晋升下一条待显示 toast。
        now: Duration,
    },
    /// 窗口隐藏：关闭全部可见 toast，丢弃排队项并取消计时器。
    WindowHidden,
    /// 窗口关闭：与隐藏相同，但关闭原因是 [`DismissReason::WindowClosed`]。
    WindowClosed,
}

/// 一条 toast 最近一次离开可见的记录。
///
/// 记录按对应的 `Close` 命令顺序排列；同一次过渡可能关闭多条（窗口生命周期
/// 事件）。排队项被显式关闭或丢弃时不产生记录，因为它们从未显示过。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ToastClose {
    id: ToastId,
    reason: DismissReason,
}

impl ToastClose {
    pub(crate) const fn new(id: ToastId, reason: DismissReason) -> Self {
        Self { id, reason }
    }

    /// 关闭的条目。
    pub const fn id(self) -> ToastId {
        self.id
    }

    /// 关闭原因。
    pub const fn reason(self) -> DismissReason {
        self.reason
    }
}
