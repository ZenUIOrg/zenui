//! 受控 open：提案、同步、最强原因与强制生命周期关闭。

use zenui_behavior::kernel::ChangeReason;
use zenui_behavior::popup::{
    FocusRestore, PopupConfig, PopupEvent, PopupId, PopupOwnership, PopupPhase, PopupStack,
    PopupUpdate,
};

use crate::support::{
    TestTarget, assert_phase, close_command, closed, dismiss_requested, focus_command,
    open_command, open_requested, opened, panel, register, request_open, set_open, stack,
};

fn controlled(target: &'static str) -> PopupConfig<&'static str> {
    panel(target).with_ownership(PopupOwnership::Controlled)
}

#[test]
fn a_user_request_only_proposes_until_the_parent_syncs() {
    let mut stack = stack();
    let id = register(&mut stack, controlled("panel"));

    let request = request_open(&mut stack, id);
    assert!(request.commands().is_empty());
    assert_eq!(request.changes(), &[open_requested(id)]);
    assert_phase(&stack, id, PopupPhase::Closed);

    let committed = set_open(&mut stack, id, true);
    assert_eq!(
        committed.commands(),
        &[open_command("panel", ChangeReason::TriggerPress)]
    );
    assert_eq!(committed.changes(), &[opened(id)]);
    assert_phase(&stack, id, PopupPhase::Open);
}

#[test]
fn a_user_dismissal_proposes_and_keeps_the_entry_open() {
    let mut stack = stack();
    let id = register(
        &mut stack,
        controlled("panel")
            .with_trigger("trigger")
            .with_focus_restore(FocusRestore::Trigger),
    );
    set_open(&mut stack, id, true);

    let escape = stack.apply(PopupEvent::Escape);
    assert!(escape.commands().is_empty());
    assert_eq!(
        escape.changes(),
        &[dismiss_requested(id, ChangeReason::EscapeKey)]
    );
    assert_phase(&stack, id, PopupPhase::Open);

    let repeated = stack.apply(PopupEvent::Escape);
    assert!(repeated.is_empty(), "the same proposal is not repeated");

    let committed = set_open(&mut stack, id, false);
    assert_eq!(
        committed.commands(),
        &[
            close_command("panel", ChangeReason::EscapeKey),
            focus_command("trigger")
        ]
    );
    assert_eq!(committed.changes(), &[closed(id, ChangeReason::EscapeKey)]);
    assert_phase(&stack, id, PopupPhase::Closed);
}

#[test]
fn outside_press_proposes_each_entry_and_the_parent_closes_them() {
    let mut stack = stack();
    let lower = register(&mut stack, controlled("lower"));
    let upper = register(&mut stack, controlled("upper"));
    set_open(&mut stack, lower, true);
    set_open(&mut stack, upper, true);

    let proposal = stack.apply(PopupEvent::OutsidePress { hit: None });
    assert!(proposal.commands().is_empty());
    assert_eq!(
        proposal.changes(),
        &[
            dismiss_requested(upper, ChangeReason::OutsidePress),
            dismiss_requested(lower, ChangeReason::OutsidePress),
        ]
    );
    assert_phase(&stack, upper, PopupPhase::Open);

    let upper_closed = set_open(&mut stack, upper, false);
    assert_eq!(
        upper_closed.changes(),
        &[closed(upper, ChangeReason::OutsidePress)]
    );
    let lower_closed = set_open(&mut stack, lower, false);
    assert_eq!(
        lower_closed.changes(),
        &[closed(lower, ChangeReason::OutsidePress)]
    );
    assert_eq!(stack.open_ids().count(), 0);
}

#[test]
fn set_open_false_without_a_proposal_reports_explicit() {
    let mut stack = stack();
    let id = register(&mut stack, controlled("panel"));
    set_open(&mut stack, id, true);
    let update = set_open(&mut stack, id, false);
    assert_eq!(update.changes(), &[closed(id, ChangeReason::Imperative)]);
}

#[test]
fn set_open_true_cancels_a_pending_proposal() {
    let mut stack = stack();
    let id = register(&mut stack, controlled("panel"));
    set_open(&mut stack, id, true);
    stack.apply(PopupEvent::OutsidePress { hit: None });

    let keep_open = set_open(&mut stack, id, true);
    assert!(keep_open.is_empty(), "the committed value already is open");
    let close = set_open(&mut stack, id, false);
    assert_eq!(
        close.changes(),
        &[closed(id, ChangeReason::Imperative)],
        "the cancelled proposal cannot become the close reason"
    );
}

#[test]
fn a_stronger_proposal_upgrades_and_a_weaker_one_is_ignored() {
    let mut stack = stack();
    let id = register(&mut stack, controlled("panel"));
    set_open(&mut stack, id, true);

    let outside = stack.apply(PopupEvent::OutsidePress { hit: None });
    assert_eq!(
        outside.changes(),
        &[dismiss_requested(id, ChangeReason::OutsidePress)]
    );
    let escape = stack.apply(PopupEvent::Escape);
    assert_eq!(
        escape.changes(),
        &[dismiss_requested(id, ChangeReason::EscapeKey)]
    );
    let focus = stack.apply(PopupEvent::FocusChanged { to: None });
    assert!(focus.is_empty());

    let close = set_open(&mut stack, id, false);
    assert_eq!(close.changes(), &[closed(id, ChangeReason::EscapeKey)]);
}

fn assert_forced(
    reason: ChangeReason,
    apply: impl FnOnce(&mut PopupStack<TestTarget>, PopupId) -> PopupUpdate<TestTarget>,
) {
    let mut stack = stack();
    let id = register(&mut stack, controlled("panel"));
    set_open(&mut stack, id, true);
    let update = apply(&mut stack, id);
    assert_eq!(
        update.commands(),
        &[close_command("panel", reason)],
        "{reason:?} must close a controlled entry"
    );
    assert_eq!(update.changes(), &[closed(id, reason)]);
    assert_phase(&stack, id, PopupPhase::Closed);
}

#[test]
fn a_controlled_proposal_reports_the_submitted_reason_not_the_internal_class() {
    let mut stack = stack();
    let id = register(&mut stack, controlled("panel"));
    set_open(&mut stack, id, true);

    // 内部类别是 `Explicit`（没有更强的提案），但公开原因必须是提交进来的
    // `ClosePress`：收敛机制不能改写公开的关闭原因。
    let proposed = stack.apply(PopupEvent::RequestClose {
        id,
        reason: ChangeReason::ClosePress,
    });
    assert!(proposed.commands().is_empty());
    assert_eq!(
        proposed.changes(),
        &[dismiss_requested(id, ChangeReason::ClosePress)]
    );
    assert_phase(&stack, id, PopupPhase::Open);

    // 父级同步最终值时沿用提出它的那次输入的原因。
    let committed = set_open(&mut stack, id, false);
    assert_eq!(
        committed.commands(),
        &[close_command("panel", ChangeReason::ClosePress)]
    );
    assert_eq!(committed.changes(), &[closed(id, ChangeReason::ClosePress)]);
}

#[test]
fn lifecycle_causes_force_a_controlled_close() {
    assert_forced(ChangeReason::AnchorHidden, |stack, id| {
        stack.apply(PopupEvent::AnchorVisibility { id, visible: false })
    });
    assert_forced(ChangeReason::AnchorLost, |stack, id| {
        stack.apply(PopupEvent::AnchorLost { id })
    });
    assert_forced(ChangeReason::TriggerUnmounted, |stack, id| {
        stack.apply(PopupEvent::TriggerUnmounted { id })
    });
    assert_forced(ChangeReason::WindowHidden, |stack, _id| {
        stack.apply(PopupEvent::WindowHidden)
    });
    assert_forced(ChangeReason::WindowClosed, |stack, _id| {
        stack.apply(PopupEvent::WindowClosed)
    });
}

#[test]
fn a_parent_sync_close_without_a_proposal_keeps_the_supplied_reason() {
    let mut stack = stack();
    let id = register(&mut stack, controlled("panel"));
    set_open(&mut stack, id, true);

    // 没有先前的关闭提案：这次关闭来自父级自己的写入，栈必须沿用它带来的
    // 原因，而不是把它换成程序化原因。
    let closed_update = stack.apply(PopupEvent::SyncOpen {
        id,
        open: false,
        reason: ChangeReason::ItemPress,
    });
    assert_eq!(
        closed_update.commands(),
        &[close_command("panel", ChangeReason::ItemPress)]
    );
    assert_eq!(
        closed_update.changes(),
        &[closed(id, ChangeReason::ItemPress)]
    );
}
