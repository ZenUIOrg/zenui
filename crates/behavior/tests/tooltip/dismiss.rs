//! dismiss 矩阵：指针离开、Escape、锚点、trigger 与窗口生命周期。

use zenui_behavior::kernel::ChangeReason;
use zenui_behavior::kernel::{Command, DispatchReport};
use zenui_behavior::popup::DismissReason;
use zenui_behavior::tooltip::TooltipConfig;

use crate::support::{ANCHOR, CONTENT, Harness, TestCommand, close_command, open};

fn has_focus_command(report: &DispatchReport<TestCommand>) -> bool {
    report
        .commands()
        .iter()
        .any(|command| matches!(command, Command::Focus(_)))
}

#[test]
fn pointer_leave_closes_a_plain_tooltip_with_pointer_leave() {
    let mut tooltip = Harness::tooltip();
    tooltip.open_after_delay();
    let left = tooltip.leave_anchor();
    assert_eq!(
        left.commands(),
        &[close_command(CONTENT, ChangeReason::TriggerHover)]
    );
    assert_eq!(tooltip.last_close(), Some(DismissReason::PointerLeave));
    assert!(!tooltip.state().is_open());
    assert!(!has_focus_command(&left));
}

#[test]
fn escape_closes_with_escape_and_restores_no_focus() {
    let mut tooltip = Harness::tooltip();
    tooltip.open_after_delay();
    let escaped = tooltip.escape();
    assert_eq!(
        escaped.commands(),
        &[close_command(CONTENT, ChangeReason::EscapeKey)]
    );
    assert_eq!(tooltip.last_close(), Some(DismissReason::Escape));
    assert!(!tooltip.state().is_open());
    assert!(
        !has_focus_command(&escaped),
        "tooltips never restore focus because they never take it"
    );
}

#[test]
fn escape_before_the_delay_cancels_the_pending_open() {
    let mut tooltip = Harness::tooltip();
    tooltip.enter_anchor();
    tooltip.advance(100);
    let escaped = tooltip.escape();
    assert!(escaped.commands().is_empty());
    assert!(!tooltip.state().is_pending_open());
    assert_eq!(tooltip.timer_count(), 0);

    tooltip.advance(1_000);
    assert_eq!(tooltip.poll().fired(), 0);
    assert!(!tooltip.state().is_open());
}

#[test]
fn anchor_hidden_closes_and_visibility_does_not_reopen() {
    let mut tooltip = Harness::tooltip();
    tooltip.open_after_delay();
    let hidden = tooltip.anchor_visible(false);
    assert_eq!(
        hidden.commands(),
        &[close_command(CONTENT, ChangeReason::AnchorHidden)]
    );
    assert_eq!(tooltip.last_close(), Some(DismissReason::AnchorHidden));
    assert!(
        !tooltip.state().pointer_on_anchor(),
        "an offscreen anchor clears the stale hover source"
    );

    let shown = tooltip.anchor_visible(true);
    assert!(
        shown.commands().is_empty(),
        "visibility alone never reopens"
    );
    assert!(!tooltip.state().is_open());
    assert_eq!(
        tooltip.state().anchor_visible(),
        Some(true),
        "the visible fact updates the reopen precondition"
    );
}

#[test]
fn visibility_restored_after_an_anchor_hidden_close_allows_the_next_hover() {
    let mut tooltip = Harness::tooltip();
    tooltip.open_after_delay();
    tooltip.anchor_visible(false);
    assert!(!tooltip.state().is_open());

    // 可见事实只更新前提；同一次事实不自动重开。
    tooltip.anchor_visible(true);
    assert!(!tooltip.state().is_open());

    // 新的悬停意图可以重新打开：popup 的最新事实不再是不可见。
    tooltip.enter_anchor();
    tooltip.advance(500);
    let polled = tooltip.poll();
    assert_eq!(
        polled.commands(),
        &[open(CONTENT, ChangeReason::TriggerHover)]
    );
    assert!(tooltip.state().is_open());
}

#[test]
fn anchor_loss_then_a_new_visible_fact_allows_reopen() {
    let mut tooltip = Harness::tooltip();
    tooltip.open_after_delay();
    tooltip.anchor_lost();
    assert!(!tooltip.state().is_open());
    assert_eq!(tooltip.last_close(), Some(DismissReason::AnchorLost));

    // 新关系交付一个与丢失前相同的可见事实；它必须解除 AnchorLost 留下的
    // “不可见”前提，否则之后的悬停永远无法重开。
    tooltip.anchor_visible(true);
    assert!(!tooltip.state().is_open());
    tooltip.enter_anchor();
    tooltip.advance(500);
    let polled = tooltip.poll();
    assert_eq!(
        polled.commands(),
        &[open(CONTENT, ChangeReason::TriggerHover)]
    );
    assert!(tooltip.state().is_open());
}

#[test]
fn a_hidden_anchor_refuses_new_delayed_opens() {
    let mut tooltip = Harness::tooltip();
    tooltip.anchor_visible(false);
    tooltip.enter_anchor();
    assert!(!tooltip.state().is_pending_open());
    assert_eq!(tooltip.timer_count(), 0);
    tooltip.advance(1_000);
    assert_eq!(tooltip.poll().fired(), 0);
    assert!(!tooltip.state().is_open());
}

#[test]
fn anchor_hidden_cancels_a_pending_open() {
    let mut tooltip = Harness::tooltip();
    tooltip.enter_anchor();
    tooltip.advance(200);
    let hidden = tooltip.anchor_visible(false);
    assert!(hidden.commands().is_empty());
    assert!(!tooltip.state().is_pending_open());
    assert_eq!(tooltip.timer_count(), 0);
    tooltip.advance(1_000);
    assert_eq!(tooltip.poll().fired(), 0);
}

#[test]
fn anchor_loss_closes_with_anchor_lost() {
    let mut tooltip = Harness::tooltip();
    tooltip.open_after_delay();
    let lost = tooltip.anchor_lost();
    assert_eq!(
        lost.commands(),
        &[close_command(CONTENT, ChangeReason::AnchorLost)]
    );
    assert_eq!(tooltip.last_close(), Some(DismissReason::AnchorLost));
}

#[test]
fn trigger_unmount_closes_without_a_focus_restore_target() {
    let mut tooltip = Harness::tooltip();
    tooltip.open_after_delay();
    let unmounted = tooltip.trigger_unmounted();
    assert_eq!(
        unmounted.commands(),
        &[close_command(CONTENT, ChangeReason::TriggerUnmounted)]
    );
    assert_eq!(tooltip.last_close(), Some(DismissReason::TriggerUnmounted));
    assert!(!has_focus_command(&unmounted));
}

#[test]
fn window_hidden_and_window_closed_use_their_reasons() {
    let mut tooltip = Harness::tooltip();
    tooltip.open_after_delay();
    let hidden = tooltip.window_hidden();
    assert_eq!(
        hidden.commands(),
        &[close_command(CONTENT, ChangeReason::WindowHidden)]
    );
    assert_eq!(tooltip.last_close(), Some(DismissReason::WindowHidden));

    let mut tooltip = Harness::tooltip();
    tooltip.open_after_delay();
    let closed = tooltip.window_closed();
    assert_eq!(
        closed.commands(),
        &[close_command(CONTENT, ChangeReason::WindowClosed)]
    );
    assert_eq!(tooltip.last_close(), Some(DismissReason::WindowClosed));
}

#[test]
fn disabling_closes_an_open_tooltip_and_blocks_new_hover() {
    let mut tooltip = Harness::with_config(TooltipConfig::new(CONTENT, ANCHOR));
    tooltip.open_after_delay();
    let disabled = tooltip.set_disabled(true);
    assert_eq!(
        disabled.commands(),
        &[close_command(CONTENT, ChangeReason::Imperative)]
    );
    assert_eq!(tooltip.last_close(), Some(DismissReason::Explicit));
    assert!(tooltip.state().is_disabled());
    assert!(!tooltip.state().is_open());

    let entered = tooltip.enter_anchor();
    assert!(entered.commands().is_empty());
    assert_eq!(tooltip.timer_count(), 0);
    tooltip.advance(1_000);
    assert_eq!(tooltip.poll().fired(), 0);
    assert!(!tooltip.state().is_open());
}

#[test]
fn re_enabling_does_not_reopen_an_already_hovered_anchor() {
    let mut tooltip = Harness::with_config(TooltipConfig::new(CONTENT, ANCHOR));
    tooltip.enter_anchor();
    tooltip.set_disabled(true);
    let enabled = tooltip.set_disabled(false);
    assert!(enabled.commands().is_empty());
    assert!(!tooltip.state().is_disabled());

    tooltip.advance(1_000);
    assert_eq!(tooltip.poll().fired(), 0);
    assert!(!tooltip.state().is_open());

    tooltip.leave_anchor();
    tooltip.open_after_delay();
    assert_eq!(
        tooltip.state().phase(),
        zenui_behavior::popup::PopupPhase::Open
    );
    assert_eq!(tooltip.last_close(), None);
}

#[test]
fn repeated_dismiss_events_do_not_emit_a_second_close() {
    let mut tooltip = Harness::tooltip();
    tooltip.open_after_delay();
    assert_eq!(
        tooltip.escape().commands(),
        &[close_command(CONTENT, ChangeReason::EscapeKey)]
    );
    let repeated = tooltip.escape();
    assert!(repeated.commands().is_empty());
    assert!(!repeated.state_changed());
    let left = tooltip.leave_anchor();
    assert!(left.commands().is_empty());
    assert_eq!(tooltip.last_close(), Some(DismissReason::Escape));
}

#[test]
fn a_hover_card_pointer_leave_is_also_recorded_as_pointer_leave() {
    let mut tooltip = Harness::hover_card();
    tooltip.open_after_delay();
    tooltip.leave_anchor();
    tooltip.advance(150);
    let closed = tooltip.poll();
    assert_eq!(
        closed.commands(),
        &[close_command(CONTENT, ChangeReason::TriggerHover)]
    );
    assert_eq!(tooltip.last_close(), Some(DismissReason::PointerLeave));
}

#[test]
fn opening_again_clears_the_previous_close_reason() {
    let mut tooltip = Harness::tooltip();
    tooltip.open_after_delay();
    tooltip.leave_anchor();
    assert_eq!(tooltip.last_close(), Some(DismissReason::PointerLeave));

    tooltip.open_after_delay();
    assert_eq!(tooltip.last_close(), None);
    assert_eq!(
        tooltip.state().phase(),
        zenui_behavior::popup::PopupPhase::Open
    );
}

#[test]
fn a_fresh_tooltip_never_emits_open_before_the_delay() {
    let mut tooltip = Harness::tooltip();
    assert!(tooltip.state().last_close().is_none());
    assert!(!tooltip.state().is_open());
    let polled = tooltip.poll();
    assert_eq!(polled.fired(), 0);
    assert!(polled.commands().is_empty());
    assert_eq!(
        tooltip.state().phase(),
        zenui_behavior::popup::PopupPhase::Closed
    );
}

#[test]
fn the_behavior_only_targets_its_content() {
    // 打开与关闭都只携带内容目标，不把锚点误当作 overlay 目标。
    let mut tooltip = Harness::tooltip();
    let opened = tooltip.open_after_delay();
    assert_eq!(opened, vec![open(CONTENT, ChangeReason::TriggerHover)]);
    assert!(!opened.contains(&open(ANCHOR, ChangeReason::Press)));
    let closed = tooltip.escape();
    assert_eq!(
        closed.commands(),
        &[close_command(CONTENT, ChangeReason::EscapeKey)]
    );
    assert!(
        !closed
            .commands()
            .contains(&close_command(ANCHOR, ChangeReason::Press))
    );
}

#[test]
fn outside_press_on_the_page_closes_with_outside_press() {
    let mut tooltip = Harness::tooltip();
    tooltip.open_after_delay();
    let pressed = tooltip.outside_press(false);
    assert_eq!(
        pressed.commands(),
        &[close_command(CONTENT, ChangeReason::OutsidePress)]
    );
    assert_eq!(tooltip.last_close(), Some(DismissReason::OutsidePress));
    assert!(!tooltip.state().is_open());
}

#[test]
fn pressing_inside_a_plain_tooltip_does_not_close_it() {
    let mut tooltip = Harness::tooltip();
    tooltip.open_after_delay();
    let pressed = tooltip.outside_press(true);
    assert!(pressed.commands().is_empty());
    assert!(tooltip.state().is_open());
}

#[test]
fn pressing_inside_a_hover_card_keeps_it_open_and_cancels_the_grace() {
    let mut tooltip = Harness::hover_card();
    tooltip.open_after_delay();
    tooltip.leave_anchor();
    assert!(tooltip.state().pending_close_reason().is_some());

    let pressed = tooltip.outside_press(true);
    assert!(pressed.commands().is_empty());
    assert!(tooltip.state().is_open());
    assert!(tooltip.state().pointer_in_content());
    assert_eq!(tooltip.state().pending_close_reason(), None);
    assert_eq!(tooltip.timer_count(), 0);

    tooltip.advance(1_000);
    assert_eq!(tooltip.poll().fired(), 0);
    assert!(tooltip.state().is_open());
}
