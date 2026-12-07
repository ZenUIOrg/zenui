//! 打开/关闭阶段、进出场完成事件、幂等与初始/恢复焦点。

use zenui_behavior::kernel::ChangeReason;
use zenui_behavior::popup::{FocusRestore, PopupEvent, PopupOwnership, PopupPhase};

use crate::support::{
    assert_phase, close_command, closed, focus_command, open_command, opened, panel, register,
    request_close, request_open, set_open, stack,
};

#[test]
fn an_uncontrolled_open_and_close_emit_exactly_one_command_each() {
    let mut stack = stack();
    let id = register(
        &mut stack,
        panel("panel")
            .with_trigger("trigger")
            .with_focus_restore(FocusRestore::Trigger),
    );
    assert_phase(&stack, id, PopupPhase::Closed);
    assert_eq!(stack.open_ids().count(), 0);

    let update = request_open(&mut stack, id);
    assert_eq!(
        update.commands(),
        &[open_command("panel", ChangeReason::TriggerPress)]
    );
    assert_eq!(update.changes(), &[opened(id)]);
    assert_phase(&stack, id, PopupPhase::Open);
    assert_eq!(stack.topmost(), Some(id));

    let repeated = request_open(&mut stack, id);
    assert!(
        repeated.is_empty(),
        "a second open must not duplicate the command"
    );
    assert_phase(&stack, id, PopupPhase::Open);

    let update = request_close(&mut stack, id);
    assert_eq!(
        update.commands(),
        &[
            close_command("panel", ChangeReason::Imperative),
            focus_command("trigger")
        ]
    );
    assert_eq!(update.changes(), &[closed(id, ChangeReason::Imperative)]);
    assert_phase(&stack, id, PopupPhase::Closed);
    assert_eq!(stack.open_ids().count(), 0);

    let repeated = request_close(&mut stack, id);
    assert!(
        repeated.is_empty(),
        "a second close must not duplicate the command"
    );
}

#[test]
fn animated_entries_walk_through_opening_and_closing() {
    let mut stack = stack();
    let id = register(
        &mut stack,
        panel("panel")
            .with_enter_motion(true)
            .with_exit_motion(true),
    );

    let update = request_open(&mut stack, id);
    assert_eq!(
        update.commands(),
        &[open_command("panel", ChangeReason::TriggerPress)]
    );
    assert_phase(&stack, id, PopupPhase::Opening);
    assert!(stack.is_open(id), "opening is logically open");
    assert!(stack.state(id).expect("state").is_animating());

    let repeated = request_open(&mut stack, id);
    assert!(repeated.is_empty());

    let entered = stack.apply(PopupEvent::EnterFinished { id });
    assert!(
        entered.is_empty(),
        "entering finishes without commands or changes"
    );
    assert_phase(&stack, id, PopupPhase::Open);

    let stale_enter = stack.apply(PopupEvent::EnterFinished { id });
    assert!(stale_enter.is_empty());

    let update = request_close(&mut stack, id);
    assert_eq!(
        update.commands(),
        &[close_command("panel", ChangeReason::Imperative)]
    );
    assert_eq!(update.changes(), &[closed(id, ChangeReason::Imperative)]);
    assert_phase(&stack, id, PopupPhase::Closing);
    assert!(!stack.is_open(id), "closing is logically closed");

    let repeated = request_close(&mut stack, id);
    assert!(repeated.is_empty());

    let finished = stack.apply(PopupEvent::ExitFinished { id });
    assert!(
        finished.is_empty(),
        "exiting finishes without a second change"
    );
    assert_phase(&stack, id, PopupPhase::Closed);

    let stale_exit = stack.apply(PopupEvent::ExitFinished { id });
    assert!(stale_exit.is_empty());
}

#[test]
fn reopening_during_exit_emits_one_open_after_the_close() {
    let mut stack = stack();
    let id = register(
        &mut stack,
        panel("panel")
            .with_enter_motion(true)
            .with_exit_motion(true),
    );
    request_open(&mut stack, id);
    stack.apply(PopupEvent::EnterFinished { id });
    let closing = request_close(&mut stack, id);
    assert_eq!(
        closing.commands(),
        &[close_command("panel", ChangeReason::Imperative)]
    );

    let reopening = request_open(&mut stack, id);
    assert_eq!(
        reopening.commands(),
        &[open_command("panel", ChangeReason::TriggerPress)]
    );
    assert_eq!(reopening.changes(), &[opened(id)]);
    assert_phase(&stack, id, PopupPhase::Opening);

    let stale_exit = stack.apply(PopupEvent::ExitFinished { id });
    assert!(
        stale_exit.is_empty(),
        "a stale exit cannot close a reopening entry"
    );
    stack.apply(PopupEvent::EnterFinished { id });
    assert_phase(&stack, id, PopupPhase::Open);
}

#[test]
fn set_open_is_idempotent_and_authoritative() {
    let mut stack = stack();
    let id = register(&mut stack, panel("panel"));

    let update = set_open(&mut stack, id, true);
    assert_eq!(
        update.commands(),
        &[open_command("panel", ChangeReason::Imperative)]
    );
    let repeated = set_open(&mut stack, id, true);
    assert!(repeated.is_empty());

    let update = set_open(&mut stack, id, false);
    assert_eq!(
        update.commands(),
        &[close_command("panel", ChangeReason::Imperative)]
    );
    assert_eq!(update.changes(), &[closed(id, ChangeReason::Imperative)]);
    let repeated = set_open(&mut stack, id, false);
    assert!(repeated.is_empty());
}

#[test]
fn disabled_requests_are_ignored_but_set_open_is_honored() {
    let mut stack = stack();
    let id = register(&mut stack, panel("panel").with_disabled(true));

    let ignored = request_open(&mut stack, id);
    assert!(ignored.is_empty());
    assert_phase(&stack, id, PopupPhase::Closed);

    let opened_update = set_open(&mut stack, id, true);
    assert_eq!(
        opened_update.commands(),
        &[open_command("panel", ChangeReason::Imperative)]
    );
    assert_phase(&stack, id, PopupPhase::Open);

    // 禁用状态只拦之后的打开意图，不关闭已经打开的项。
    stack.apply(PopupEvent::SetDisabled { id, disabled: true });
    assert_phase(&stack, id, PopupPhase::Open);

    stack.apply(PopupEvent::SetDisabled {
        id,
        disabled: false,
    });
    request_close(&mut stack, id);
    let opened_update = request_open(&mut stack, id);
    assert_eq!(
        opened_update.commands(),
        &[open_command("panel", ChangeReason::TriggerPress)]
    );
}

#[test]
fn finish_events_are_ignored_outside_their_phase() {
    let mut stack = stack();
    let id = register(&mut stack, panel("panel"));
    assert!(stack.apply(PopupEvent::EnterFinished { id }).is_empty());
    assert_phase(&stack, id, PopupPhase::Closed);

    let control = register(&mut stack, panel("control"));
    set_open(&mut stack, control, true);
    assert!(
        stack
            .apply(PopupEvent::ExitFinished { id: control })
            .is_empty()
    );
    assert_phase(&stack, control, PopupPhase::Open);
}

#[test]
fn initial_focus_is_emitted_after_open() {
    let mut stack = stack();
    let id = register(
        &mut stack,
        panel("panel")
            .with_trigger("trigger")
            .with_initial_focus("first-item"),
    );
    let update = request_open(&mut stack, id);
    assert_eq!(
        update.commands(),
        &[
            open_command("panel", ChangeReason::TriggerPress),
            focus_command("first-item")
        ]
    );
}

#[test]
fn runtime_and_none_restore_emit_no_focus_command() {
    for restore in [FocusRestore::None, FocusRestore::Runtime] {
        let mut stack = stack();
        let id = register(
            &mut stack,
            panel("panel")
                .with_trigger("trigger")
                .with_focus_restore(restore),
        );
        request_open(&mut stack, id);
        let update = stack.apply(PopupEvent::Escape);
        assert_eq!(
            update.commands(),
            &[close_command("panel", ChangeReason::EscapeKey)]
        );
        assert_eq!(update.changes(), &[closed(id, ChangeReason::EscapeKey)]);
    }
}

#[test]
fn controlled_open_requests_do_not_commit_without_the_parent() {
    let mut stack = stack();
    let id = register(
        &mut stack,
        panel("panel").with_ownership(PopupOwnership::Controlled),
    );

    let update = request_open(&mut stack, id);
    assert!(update.commands().is_empty());
    assert_eq!(update.changes(), &[crate::support::open_requested(id)]);
    assert_phase(&stack, id, PopupPhase::Closed);

    let repeated = request_open(&mut stack, id);
    assert!(repeated.is_empty(), "the request is already pending");

    let committed = set_open(&mut stack, id, true);
    assert_eq!(
        committed.commands(),
        &[open_command("panel", ChangeReason::TriggerPress)]
    );
    assert_eq!(committed.changes(), &[opened(id)]);
    assert_phase(&stack, id, PopupPhase::Open);
}

#[test]
fn passive_reopen_after_lifecycle_close_clears_invalidated_for_future_dismiss_proposals() {
    let mut stack = stack();
    let id = register(
        &mut stack,
        panel("panel").with_ownership(PopupOwnership::Controlled),
    );
    let _ = set_open(&mut stack, id, true);
    assert_phase(&stack, id, PopupPhase::Open);

    // 生命周期强制关闭后记录失效记忆；随后经 SyncOpen(false) -> SyncOpen(true) 被动重开。
    let _ = stack.apply(PopupEvent::WindowHidden);
    assert_phase(&stack, id, PopupPhase::Closed);
    let _ = stack.apply(PopupEvent::SyncOpen {
        id,
        open: false,
        reason: ChangeReason::Imperative,
    });
    let reopened = stack.apply(PopupEvent::SyncOpen {
        id,
        open: true,
        reason: ChangeReason::Imperative,
    });
    assert_eq!(reopened.changes(), &[opened(id)]);
    assert_phase(&stack, id, PopupPhase::Open);

    // 重开后按 Escape 产生关闭提案；父级通过 SyncOpen(true) 拒绝关闭时必须清除 pending_close_reason，
    // 使下一次 Escape 能再次发出关闭提案。
    let esc1 = stack.apply(PopupEvent::Escape);
    assert_eq!(
        esc1.changes(),
        &[crate::support::dismiss_requested(
            id,
            ChangeReason::EscapeKey
        )]
    );
    let _ = stack.apply(PopupEvent::SyncOpen {
        id,
        open: true,
        reason: ChangeReason::Imperative,
    });
    let esc2 = stack.apply(PopupEvent::Escape);
    assert_eq!(
        esc2.changes(),
        &[crate::support::dismiss_requested(
            id,
            ChangeReason::EscapeKey
        )]
    );
}

#[test]
fn window_closed_clears_stale_pending_open_reason() {
    let mut stack = stack();
    let id = register(
        &mut stack,
        panel("panel").with_ownership(PopupOwnership::Controlled),
    );

    // 先对关闭态受控弹层发起 TriggerPress 打开请求（写入 pending_open_reason），随后窗口关闭。
    let _ = stack.apply(PopupEvent::RequestOpen {
        id,
        reason: ChangeReason::TriggerPress,
    });
    let _ = stack.apply(PopupEvent::WindowClosed);

    // 之后以 Imperative 打开：不得消费窗口关闭前残留的 TriggerPress。
    let opened_update = stack.apply(PopupEvent::SetOpen {
        id,
        open: true,
        reason: ChangeReason::Imperative,
    });
    assert_eq!(
        opened_update.commands(),
        &[open_command("panel", ChangeReason::Imperative)]
    );
    assert_eq!(opened_update.changes(), &[opened(id)]);
}

#[test]
fn window_hidden_clears_stale_pending_open_and_reason() {
    let mut stack = stack();
    let id = register(
        &mut stack,
        panel("panel").with_ownership(PopupOwnership::Controlled),
    );

    // 关闭态受控弹层先收到 TriggerPress 打开提案，随后窗口隐藏：
    // 隐藏边界必须清除未落地的 pending_open 与 pending_open_reason。
    let first = stack.apply(PopupEvent::RequestOpen {
        id,
        reason: ChangeReason::TriggerPress,
    });
    assert_eq!(
        first.changes(),
        &[zenui_behavior::popup::PopupChange::OpenRequested { id }]
    );
    let _ = stack.apply(PopupEvent::WindowHidden);

    // 窗口重新显示后，再次 TriggerPress 不得被隐藏前提案去重，必须发出新的 OpenRequested。
    let second = stack.apply(PopupEvent::RequestOpen {
        id,
        reason: ChangeReason::TriggerPress,
    });
    assert_eq!(
        second.changes(),
        &[zenui_behavior::popup::PopupChange::OpenRequested { id }]
    );

    // 再次隐藏后直接 SetOpen(true, Imperative)：不得消费过期 TriggerPress。
    let _ = stack.apply(PopupEvent::WindowHidden);
    let opened_update = stack.apply(PopupEvent::SetOpen {
        id,
        open: true,
        reason: ChangeReason::Imperative,
    });
    assert_eq!(
        opened_update.commands(),
        &[open_command("panel", ChangeReason::Imperative)]
    );
    assert_eq!(opened_update.changes(), &[opened(id)]);
}

#[test]
fn anchor_lost_and_trigger_unmounted_clear_closed_pending_open_and_reopen_intent() {
    // 1. `AnchorLost` 在关闭态必须清除 `pending_open`、`pending_open_reason` 与 `reopen_intent`。
    let mut stack = stack();
    let id = register(
        &mut stack,
        panel("panel").with_ownership(PopupOwnership::Controlled),
    );
    let _ = stack.apply(PopupEvent::SetOpen {
        id,
        open: true,
        reason: ChangeReason::Imperative,
    });
    // 先由生命周期失效关闭，使 `invalidated = true`。
    let _ = stack.apply(PopupEvent::WindowHidden);
    // 再发起关闭态受控悬停打开提案（置 `reopen_intent = true`, `pending_open = true`, `pending_open_reason = TriggerHover`）。
    let req = stack.apply(PopupEvent::RequestOpen {
        id,
        reason: ChangeReason::TriggerHover,
    });
    assert_eq!(
        req.changes(),
        &[zenui_behavior::popup::PopupChange::OpenRequested { id }]
    );
    // 锚点关系失效后重新可见。
    let _ = stack.apply(PopupEvent::AnchorLost { id });
    let _ = stack.apply(PopupEvent::AnchorVisibility { id, visible: true });

    // 被动 `SyncOpen(true)` 不得因残留 `reopen_intent` 复活已失效弹层。
    let stale_sync = stack.apply(PopupEvent::SyncOpen {
        id,
        open: true,
        reason: ChangeReason::Imperative,
    });
    assert!(!stack.is_open(id));
    assert!(stale_sync.is_empty());

    // 新的 `RequestOpen` 不得被 `pending_open` 静默吞掉。
    let req2 = stack.apply(PopupEvent::RequestOpen {
        id,
        reason: ChangeReason::TriggerPress,
    });
    assert_eq!(
        req2.changes(),
        &[zenui_behavior::popup::PopupChange::OpenRequested { id }]
    );

    // 再次 `AnchorLost` 后显式 `SetOpen(true, Imperative)` 不得消费过期 `TriggerPress`。
    let _ = stack.apply(PopupEvent::AnchorLost { id });
    let _ = stack.apply(PopupEvent::AnchorVisibility { id, visible: true });
    let opened_imp = stack.apply(PopupEvent::SetOpen {
        id,
        open: true,
        reason: ChangeReason::Imperative,
    });
    assert_eq!(
        opened_imp.commands(),
        &[open_command("panel", ChangeReason::Imperative)]
    );

    // 2. `TriggerUnmounted`（默认 `close_on_trigger_unmount == true`）在关闭态同样清除三项字段。
    let _ = stack.apply(PopupEvent::WindowHidden);
    let _ = stack.apply(PopupEvent::RequestOpen {
        id,
        reason: ChangeReason::TriggerHover,
    });
    let _ = stack.apply(PopupEvent::TriggerUnmounted { id });
    let stale_after_unmount = stack.apply(PopupEvent::SyncOpen {
        id,
        open: true,
        reason: ChangeReason::Imperative,
    });
    assert!(!stack.is_open(id));
    assert!(stale_after_unmount.is_empty());
    let opened_after_unmount = stack.apply(PopupEvent::SetOpen {
        id,
        open: true,
        reason: ChangeReason::Imperative,
    });
    assert_eq!(
        opened_after_unmount.commands(),
        &[open_command("panel", ChangeReason::Imperative)]
    );
}

#[test]
fn window_hidden_preserves_pending_close_for_sticky_open_and_clears_reopen_intent_for_closed() {
    // 1. `close_on_window_hide(false)` 且已打开的受控弹层：隐藏期间保持打开，
    //    在途 `OutsidePress` 的 `pending_close_reason` 不得被 `WindowHidden` 抹掉。
    let mut stack = stack();
    let sticky = register(
        &mut stack,
        panel("sticky")
            .with_ownership(PopupOwnership::Controlled)
            .with_trigger("trigger")
            .with_focus_restore(zenui_behavior::popup::FocusRestore::Trigger)
            .with_window_hide_close(false),
    );
    let _ = stack.apply(PopupEvent::SetOpen {
        id: sticky,
        open: true,
        reason: ChangeReason::Imperative,
    });
    let _ = stack.apply(PopupEvent::OutsidePress { hit: None });
    let _ = stack.apply(PopupEvent::WindowHidden);
    assert!(stack.is_open(sticky));

    let closed = stack.apply(PopupEvent::SyncOpen {
        id: sticky,
        open: false,
        reason: ChangeReason::Imperative,
    });
    assert_eq!(
        closed.commands(),
        &[close_command("sticky", ChangeReason::OutsidePress)],
        "WindowHidden must preserve pending OutsidePress close reason (and skip trigger focus restore) on sticky open popups"
    );

    // 2. 已被 `WindowHidden` 失效的关闭态受控弹层：先 `RequestOpen` 置 `reopen_intent`，
    //    随后再次 `WindowHidden` 或 `WindowClosed` 必须清掉 `reopen_intent`，阻止旧 `SyncOpen(true)` 复活。
    let ephemeral = register(
        &mut stack,
        panel("ephemeral").with_ownership(PopupOwnership::Controlled),
    );
    let _ = stack.apply(PopupEvent::SetOpen {
        id: ephemeral,
        open: true,
        reason: ChangeReason::Imperative,
    });
    let _ = stack.apply(PopupEvent::WindowHidden);
    let _ = stack.apply(PopupEvent::RequestOpen {
        id: ephemeral,
        reason: ChangeReason::TriggerPress,
    });
    let _ = stack.apply(PopupEvent::WindowHidden);
    let resurrected_hide = stack.apply(PopupEvent::SyncOpen {
        id: ephemeral,
        open: true,
        reason: ChangeReason::Imperative,
    });
    assert!(!stack.is_open(ephemeral));
    assert!(resurrected_hide.is_empty());

    let _ = stack.apply(PopupEvent::RequestOpen {
        id: ephemeral,
        reason: ChangeReason::TriggerPress,
    });
    let _ = stack.apply(PopupEvent::WindowClosed);
    let resurrected_close = stack.apply(PopupEvent::SyncOpen {
        id: ephemeral,
        open: true,
        reason: ChangeReason::Imperative,
    });
    assert!(!stack.is_open(ephemeral));
    assert!(resurrected_close.is_empty());
}

#[test]
fn parent_close_clears_closed_descendant_pending_open_and_sync_preserves_invalidation_when_parent_closed()
 {
    // 1. 父项关闭时，未打开的受控子项残留的 `pending_open`、`pending_open_reason` 与 `reopen_intent`
    //    必须被同步清除；父项重新打开后不得复活已失效子项、吞掉新请求或消费过期打开原因。
    let mut stack = stack();
    let parent = register(&mut stack, panel("parent"));
    let child = register(
        &mut stack,
        panel("child")
            .with_parent(parent)
            .with_ownership(PopupOwnership::Controlled),
    );
    let _ = stack.apply(PopupEvent::SetOpen {
        id: parent,
        open: true,
        reason: ChangeReason::Imperative,
    });
    let _ = stack.apply(PopupEvent::SetOpen {
        id: child,
        open: true,
        reason: ChangeReason::Imperative,
    });
    let _ = stack.apply(PopupEvent::WindowHidden);
    let _ = stack.apply(PopupEvent::SetOpen {
        id: parent,
        open: true,
        reason: ChangeReason::Imperative,
    });
    // 子项在关闭态发起受控悬停打开提案（置 `pending_open`/`pending_open_reason`/`reopen_intent`）。
    let req = stack.apply(PopupEvent::RequestOpen {
        id: child,
        reason: ChangeReason::TriggerHover,
    });
    assert_eq!(
        req.changes(),
        &[zenui_behavior::popup::PopupChange::OpenRequested { id: child }]
    );
    // 父项关闭（子项此时仍是 Closed），随后父项重新打开。
    let _ = stack.apply(PopupEvent::SetOpen {
        id: parent,
        open: false,
        reason: ChangeReason::Imperative,
    });
    let _ = stack.apply(PopupEvent::SetOpen {
        id: parent,
        open: true,
        reason: ChangeReason::Imperative,
    });

    // 被动 `SyncOpen(true)` 不得因残留 `reopen_intent` 复活已失效子项。
    let stale_sync = stack.apply(PopupEvent::SyncOpen {
        id: child,
        open: true,
        reason: ChangeReason::Imperative,
    });
    assert!(!stack.is_open(child));
    assert!(stale_sync.is_empty());

    // 新的 `RequestOpen` 不得被残留 `pending_open` 去重吞掉。
    let req2 = stack.apply(PopupEvent::RequestOpen {
        id: child,
        reason: ChangeReason::TriggerPress,
    });
    assert_eq!(
        req2.changes(),
        &[zenui_behavior::popup::PopupChange::OpenRequested { id: child }]
    );

    // 再次关闭并重开父项后，显式 `SetOpen(child, true, Imperative)` 不得消费过期 `TriggerPress`。
    let _ = stack.apply(PopupEvent::SetOpen {
        id: parent,
        open: false,
        reason: ChangeReason::Imperative,
    });
    let _ = stack.apply(PopupEvent::SetOpen {
        id: parent,
        open: true,
        reason: ChangeReason::Imperative,
    });
    let opened_imp = stack.apply(PopupEvent::SetOpen {
        id: child,
        open: true,
        reason: ChangeReason::Imperative,
    });
    assert_eq!(
        opened_imp.commands(),
        &[open_command("child", ChangeReason::Imperative)]
    );

    // 2. 父项关闭时对已失效子项调用 `SetOpen(child, true)` 会因 `!parent_open` 拒绝，
    //    但不得提前清掉 `invalidated`；父项随后重新打开时被动 `SyncOpen(child, true)` 仍不得复活它。
    let _ = stack.apply(PopupEvent::WindowHidden);
    assert!(!stack.is_open(parent));
    assert!(!stack.is_open(child));
    let rejected_while_parent_closed = stack.apply(PopupEvent::SetOpen {
        id: child,
        open: true,
        reason: ChangeReason::Imperative,
    });
    assert!(rejected_while_parent_closed.is_empty());
    let _ = stack.apply(PopupEvent::SetOpen {
        id: parent,
        open: true,
        reason: ChangeReason::Imperative,
    });
    let passive_after_parent_reopen = stack.apply(PopupEvent::SyncOpen {
        id: child,
        open: true,
        reason: ChangeReason::Imperative,
    });
    assert!(!stack.is_open(child));
    assert!(passive_after_parent_reopen.is_empty());
}

#[test]
fn anchor_hidden_while_closed_clears_pending_open_reopen_intent_and_closed_descendants() {
    let mut stack = stack();
    let id = register(
        &mut stack,
        panel("panel").with_ownership(PopupOwnership::Controlled),
    );
    let _ = stack.apply(PopupEvent::SetOpen {
        id,
        open: true,
        reason: ChangeReason::Imperative,
    });
    let _ = stack.apply(PopupEvent::WindowHidden);
    let req = stack.apply(PopupEvent::RequestOpen {
        id,
        reason: ChangeReason::TriggerHover,
    });
    assert_eq!(
        req.changes(),
        &[zenui_behavior::popup::PopupChange::OpenRequested { id }]
    );

    // 关闭态收到锚点不可见后再恢复可见：不得因残留 `reopen_intent` 复活，
    // 不得因残留 `pending_open` 吞掉新请求，也不得把过期 `TriggerHover` 泄漏给 `SetOpen`。
    let _ = stack.apply(PopupEvent::AnchorVisibility { id, visible: false });
    let _ = stack.apply(PopupEvent::AnchorVisibility { id, visible: true });

    let stale_sync = stack.apply(PopupEvent::SyncOpen {
        id,
        open: true,
        reason: ChangeReason::Imperative,
    });
    assert!(!stack.is_open(id));
    assert!(stale_sync.is_empty());

    let req2 = stack.apply(PopupEvent::RequestOpen {
        id,
        reason: ChangeReason::TriggerPress,
    });
    assert_eq!(
        req2.changes(),
        &[zenui_behavior::popup::PopupChange::OpenRequested { id }]
    );

    let _ = stack.apply(PopupEvent::AnchorVisibility { id, visible: false });
    let _ = stack.apply(PopupEvent::AnchorVisibility { id, visible: true });
    let opened_imp = stack.apply(PopupEvent::SetOpen {
        id,
        open: true,
        reason: ChangeReason::Imperative,
    });
    assert_eq!(
        opened_imp.commands(),
        &[open_command("panel", ChangeReason::Imperative)]
    );

    // 打开态且 `with_anchor_hidden_dismiss(false)`：收到 `AnchorVisibility(false)` 时保持打开，
    // 必须保留在途的 `pending_close_reason`。
    let sticky = register(
        &mut stack,
        panel("sticky")
            .with_ownership(PopupOwnership::Controlled)
            .with_trigger("trigger")
            .with_focus_restore(zenui_behavior::popup::FocusRestore::Trigger)
            .with_anchor_hidden_dismiss(false),
    );
    let _ = stack.apply(PopupEvent::SetOpen {
        id: sticky,
        open: true,
        reason: ChangeReason::Imperative,
    });
    let _ = stack.apply(PopupEvent::OutsidePress { hit: None });
    let _ = stack.apply(PopupEvent::AnchorVisibility {
        id: sticky,
        visible: false,
    });
    assert!(stack.is_open(sticky));
    let closed = stack.apply(PopupEvent::SyncOpen {
        id: sticky,
        open: false,
        reason: ChangeReason::Imperative,
    });
    assert_eq!(
        closed.commands(),
        &[close_command("sticky", ChangeReason::OutsidePress)],
        "AnchorVisibility(false) on open anchor_hidden_dismiss(false) entry must preserve pending OutsidePress close reason"
    );
}
