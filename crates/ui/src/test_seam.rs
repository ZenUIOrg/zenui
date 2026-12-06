//! 测试专用的弹层原因记录：适配器提交了什么，以及弹层栈最终发出了什么。
//!
//! 只在 `cfg(test)` 下编译，生产构建不包含任何记录代码。它存在的理由是
//! A10-1 的一部分原因今天只在栈内部可见——`PopoverController`、组合框、命令
//! 面板、菜单与日期控件的公开回调都不携带 `ChangeReason`。
//!
//! 本模块有两条互相独立的缝，观察的是两个不同的点：
//!
//! - **提交侧**：[`record_dispatch`] / [`saw_dispatch`] 记录控制器交给弹层栈的
//!   `PopupEvent` 里携带的原因。它证明适配器**自己提交了什么**。
//! - **输出侧**：[`record`] / [`saw_open`] / [`saw_closed`] 记录弹层栈结算之后
//!   实际发出的 `Command` 与 `PopupChange`。它证明消费者**最终看到什么**。
//!
//! 两条缝必须分开断言：栈可能改写或丢弃提交进来的原因，所以「适配器提交了
//! `TriggerHover`」与「栈报告 `Closed { reason: TriggerHover }`」是两个命题。
//! [`record_activation`] / [`saw_activation`] 是第三条缝，记录可按下适配器落地
//! 的 `Command::Activate` 携带的原因。
//!
//! 公开回调携带原因是后续批次的工作；本模块不改变任何公开签名。

use std::cell::RefCell;

use zenui_behavior::kernel::{ChangeReason, Command};
use zenui_behavior::popup::{PopupChange, PopupEvent, PopupUpdate};

/// 弹层栈一次结算里带原因的结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Emitted {
    /// `Command::Open` 携带的原因。
    Open(ChangeReason),
    /// `Command::Close` 携带的原因。
    Close(ChangeReason),
    /// `PopupChange::Closed` 携带的原因。
    Closed(ChangeReason),
    /// `PopupChange::DismissRequested` 携带的原因。
    DismissRequested(ChangeReason),
}

thread_local! {
    static EMITTED: RefCell<Vec<Emitted>> = const { RefCell::new(Vec::new()) };
    static ACTIVATIONS: RefCell<Vec<ChangeReason>> = const { RefCell::new(Vec::new()) };
    static DISPATCHED: RefCell<Vec<ChangeReason>> = const { RefCell::new(Vec::new()) };
}

/// 记录控制器交给弹层栈的 `PopupEvent` 携带的原因。
///
/// 这条缝在**适配器与弹层栈的边界**上：它观察适配器自己提交了什么，
/// 与栈之后如何收敛无关。栈可能改写或丢弃这个原因，所以两条缝要分开
/// 断言。
pub(crate) fn record_dispatch(event: PopupEvent) {
    let reason = match event {
        PopupEvent::RequestOpen { reason, .. }
        | PopupEvent::RequestClose { reason, .. }
        | PopupEvent::RequestDismiss { reason, .. }
        | PopupEvent::SetOpen { reason, .. }
        | PopupEvent::SyncOpen { reason, .. } => Some(reason),
        _ => None,
    };
    if let Some(reason) = reason {
        DISPATCHED.with(|recorded| recorded.borrow_mut().push(reason));
    }
}

/// 清空并返回自上次清空以来适配器提交给弹层栈的原因。
pub(crate) fn take_dispatched() -> Vec<ChangeReason> {
    DISPATCHED.with(|recorded| std::mem::take(&mut *recorded.borrow_mut()))
}

/// 适配器是否向弹层栈提交过带该原因的事件。
pub(crate) fn saw_dispatch(reason: ChangeReason) -> bool {
    take_dispatched().contains(&reason)
}

/// 记录可按下适配器落地的一条激活命令携带的原因。
///
/// 这条缝观察的是**适配器实际配置给可按下行为的原因**：控制点自己声明的
/// `activation_reason` 会经 `Command::Activate` 落回这里。只记录命令层，
/// 不涉及任何公开回调。
pub(crate) fn record_activation(reason: ChangeReason) {
    ACTIVATIONS.with(|recorded| recorded.borrow_mut().push(reason));
}

/// 清空并返回自上次清空以来落地的激活原因。
pub(crate) fn take_activations() -> Vec<ChangeReason> {
    ACTIVATIONS.with(|recorded| std::mem::take(&mut *recorded.borrow_mut()))
}

/// 记录一次弹层结算的全部带原因输出。
pub(crate) fn record<T>(update: &PopupUpdate<T>) {
    let mut emitted = Vec::new();
    for command in update.commands() {
        match command {
            Command::Open { reason, .. } => emitted.push(Emitted::Open(*reason)),
            Command::Close { reason, .. } => emitted.push(Emitted::Close(*reason)),
            _ => {}
        }
    }
    for change in update.changes() {
        match change {
            PopupChange::Closed { reason, .. } => emitted.push(Emitted::Closed(*reason)),
            PopupChange::DismissRequested { reason, .. } => {
                emitted.push(Emitted::DismissRequested(*reason));
            }
            _ => {}
        }
    }
    EMITTED.with(|recorded| recorded.borrow_mut().extend(emitted));
}

/// 清空记录并返回自上次清空以来弹层栈发出的结果。
pub(crate) fn take() -> Vec<Emitted> {
    EMITTED.with(|recorded| std::mem::take(&mut *recorded.borrow_mut()))
}

/// 弹层栈是否发出过带该原因的打开命令。
pub(crate) fn saw_open(reason: ChangeReason) -> bool {
    take().contains(&Emitted::Open(reason))
}

/// 弹层栈是否发出过带该原因的已提交关闭变化。
pub(crate) fn saw_closed(reason: ChangeReason) -> bool {
    take().contains(&Emitted::Closed(reason))
}

/// 适配器是否落地过带该原因的激活命令。
pub(crate) fn saw_activation(reason: ChangeReason) -> bool {
    take_activations().contains(&reason)
}
