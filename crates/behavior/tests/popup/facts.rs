//! 生命周期事实与受控 open 投影：失效记忆、被动同步与锚点前置条件。

use zenui_behavior::kernel::ChangeReason;
use zenui_behavior::popup::{
    DismissReason, PopupConfig, PopupEvent, PopupId, PopupOwnership, PopupPhase, PopupStack,
};

use crate::support::{
    TestTarget, assert_phase, close_command, closed, open_command, open_requested, opened, panel,
    register, request_open, set_open, stack,
};

fn controlled(target: &'static str) -> PopupConfig<&'static str> {
    panel(target).with_ownership(PopupOwnership::Controlled)
}

fn sync_open(
    stack: &mut PopupStack<TestTarget>,
    id: PopupId,
    open: bool,
) -> crate::support::TestUpdate {
    stack.apply(PopupEvent::SyncOpen {
        id,
        open,
        reason: ChangeReason::Imperative,
    })
}

#[test]
fn a_passive_true_after_a_lifecycle_close_does_not_revive_the_old_expectation() {
    let mut stack = stack();
    let id = register(&mut stack, controlled("panel"));
    set_open(&mut stack, id, true);

    let forced = stack.apply(PopupEvent::WindowHidden);
    assert_eq!(
        forced.commands(),
        &[close_command("panel", ChangeReason::WindowHidden)]
    );
    assert_eq!(forced.changes(), &[closed(id, DismissReason::WindowHidden)]);
    assert_phase(&stack, id, PopupPhase::Closed);

    let stale_true = sync_open(&mut stack, id, true);
    assert!(
        stale_true.is_empty(),
        "the parent still holding true is not a new expectation"
    );
    assert_phase(&stack, id, PopupPhase::Closed);

    let observed_false = sync_open(&mut stack, id, false);
    assert!(observed_false.is_empty(), "already closed");
    let fresh_true = sync_open(&mut stack, id, true);
    assert_eq!(
        fresh_true.commands(),
        &[open_command("panel", ChangeReason::Imperative)],
        "a delivered false followed by true reopens exactly once"
    );
    assert_eq!(fresh_true.changes(), &[opened(id)]);
    assert_phase(&stack, id, PopupPhase::Open);
}

#[test]
fn an_equal_passive_true_without_invalidation_is_a_noop() {
    let mut stack = stack();
    let id = register(&mut stack, controlled("panel"));
    set_open(&mut stack, id, true);

    let equal = sync_open(&mut stack, id, true);
    assert!(equal.is_empty(), "the observed value already is open");
    assert_phase(&stack, id, PopupPhase::Open);
}

#[test]
fn an_explicit_intent_after_a_lifecycle_close_requests_once_then_commits_once() {
    let mut stack = stack();
    let id = register(&mut stack, controlled("panel"));
    set_open(&mut stack, id, true);
    stack.apply(PopupEvent::WindowHidden);
    assert_phase(&stack, id, PopupPhase::Closed);

    let first = request_open(&mut stack, id);
    assert_eq!(
        first.changes(),
        &[open_requested(id)],
        "a user intent is a new proposal even while the parent value is stale"
    );
    assert!(first.commands().is_empty());
    let repeated = request_open(&mut stack, id);
    assert!(
        repeated.is_empty(),
        "the pending proposal is not re-sent until the parent answers"
    );
    assert_phase(&stack, id, PopupPhase::Closed);

    let committed = sync_open(&mut stack, id, true);
    assert_eq!(
        committed.commands(),
        &[open_command("panel", ChangeReason::TriggerPress)]
    );
    assert_eq!(committed.changes(), &[opened(id)]);

    let equal = request_open(&mut stack, id);
    assert_eq!(
        equal.changes(),
        &[open_requested(id)],
        "an explicit intent on an already open controlled entry still proposes once"
    );
    assert!(
        set_open(&mut stack, id, true).is_empty(),
        "the committed value already is open"
    );
}

#[test]
fn an_invisible_anchor_refuses_passive_and_explicit_open_until_a_visible_fact() {
    let mut stack = stack();
    let id = register(&mut stack, controlled("panel"));
    stack.apply(PopupEvent::AnchorVisibility { id, visible: false });

    assert!(
        request_open(&mut stack, id).is_empty(),
        "the explicit intent is refused while the latest anchor fact is false"
    );
    assert!(
        sync_open(&mut stack, id, true).is_empty(),
        "a passive true cannot open against the latest false fact"
    );
    assert!(
        set_open(&mut stack, id, true).is_empty(),
        "explicit authority also observes the anchor precondition"
    );
    assert_phase(&stack, id, PopupPhase::Closed);

    stack.apply(PopupEvent::AnchorVisibility { id, visible: true });
    let request = request_open(&mut stack, id);
    assert_eq!(request.changes(), &[open_requested(id)]);
    let committed = sync_open(&mut stack, id, true);
    assert_eq!(
        committed.commands(),
        &[open_command("panel", ChangeReason::TriggerPress)]
    );
    assert_phase(&stack, id, PopupPhase::Open);
}

#[test]
fn an_anchor_lost_relation_blocks_reopen_until_a_new_visible_fact() {
    let mut stack = stack();
    let id = register(&mut stack, controlled("panel"));
    stack.apply(PopupEvent::AnchorVisibility { id, visible: false });
    stack.apply(PopupEvent::AnchorVisibility { id, visible: true });
    stack.apply(PopupEvent::AnchorLost { id });

    assert!(
        request_open(&mut stack, id).is_empty(),
        "a lost relation is not evidence of visibility"
    );
    stack.apply(PopupEvent::AnchorVisibility { id, visible: true });
    let request = request_open(&mut stack, id);
    assert_eq!(request.changes(), &[open_requested(id)]);
    let committed = sync_open(&mut stack, id, true);
    assert_eq!(
        committed.commands(),
        &[open_command("panel", ChangeReason::TriggerPress)]
    );
}

#[test]
fn a_window_hidden_finalizes_an_exit_animation_to_closed() {
    let mut stack = stack();
    let id = register(
        &mut stack,
        controlled("panel")
            .with_exit_motion(true)
            .with_window_hide_close(true),
    );
    set_open(&mut stack, id, true);
    let dismissed = set_open(&mut stack, id, false);
    assert_eq!(dismissed.changes(), &[closed(id, DismissReason::Explicit)]);
    assert_phase(&stack, id, PopupPhase::Closing);

    let hidden = stack.apply(PopupEvent::WindowHidden);
    assert!(
        hidden.is_empty(),
        "the entry already closed logically; its phase is finalized"
    );
    assert_eq!(
        stack.state(id),
        Some(PopupPhase::Closed),
        "a hidden window schedules no frames, so Closing cannot wait for ExitFinished"
    );
}
