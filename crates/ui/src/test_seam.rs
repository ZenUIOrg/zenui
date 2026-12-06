//! 测试专用的弹层事件记录：控制器交给弹层栈之前的最后一道观察点。
//!
//! 只在 `cfg(test)` 下编译，生产构建不包含任何记录代码。它存在的理由是
//! A10-1 的一部分原因今天只在栈内部可见——`PopoverController`、组合框、命令
//! 面板、菜单与日期控件的公开回调都不携带 `ChangeReason`。测试经这条缝观察
//! 控制器**实际派发**的 `PopupEvent`，而不是从公开回调反推。
//!
//! 公开回调携带原因是 A10-2（#840）的工作；本模块不改变任何公开签名。

use std::cell::RefCell;

use zenui_behavior::popup::PopupEvent;

thread_local! {
    static EVENTS: RefCell<Vec<PopupEvent>> = const { RefCell::new(Vec::new()) };
}

/// 记录一次派发；由各控制器的 `dispatch` 在交给弹层栈之前调用。
pub(crate) fn record(event: PopupEvent) {
    EVENTS.with(|events| events.borrow_mut().push(event));
}

/// 清空记录并返回自上次清空以来派发的事件。
pub(crate) fn take() -> Vec<PopupEvent> {
    EVENTS.with(|events| std::mem::take(&mut *events.borrow_mut()))
}

/// 记录里是否有事件带着给定原因派发。
pub(crate) fn saw_reason(reason: zenui_behavior::kernel::ChangeReason) -> bool {
    take().iter().any(|event| match event {
        PopupEvent::RequestOpen { reason: r, .. }
        | PopupEvent::RequestClose { reason: r, .. }
        | PopupEvent::SetOpen { reason: r, .. }
        | PopupEvent::SyncOpen { reason: r, .. } => *r == reason,
        _ => false,
    })
}
