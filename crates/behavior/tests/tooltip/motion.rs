//! 进入/退出动画窗口与 popup 阶段的组合。

use std::time::Duration;
use zenui_behavior::kernel::ChangeReason;

use zenui_behavior::popup::PopupPhase;
use zenui_behavior::tooltip::TooltipConfig;

use crate::support::{ANCHOR, CONTENT, Harness, close_command, open};

fn moving() -> Harness {
    Harness::with_config(
        TooltipConfig::new(CONTENT, ANCHOR)
            .with_open_delay(Duration::ZERO)
            .with_enter_motion(true)
            .with_exit_motion(true),
    )
}

#[test]
fn enter_motion_opens_into_opening_and_finishes_on_the_scene_report() {
    let mut tooltip = moving();
    tooltip.enter_anchor();
    let opened = tooltip.poll();
    assert_eq!(opened.fired(), 1);
    assert_eq!(
        opened.commands(),
        &[open(CONTENT, ChangeReason::TriggerHover)]
    );
    assert_eq!(tooltip.state().phase(), PopupPhase::Opening);
    assert!(tooltip.state().is_open(), "Opening is logically open");

    let finished = tooltip.enter_finished();
    assert!(finished.commands().is_empty());
    assert_eq!(tooltip.state().phase(), PopupPhase::Open);
}

#[test]
fn exit_motion_closes_through_closing_before_unmount() {
    let mut tooltip = moving();
    tooltip.enter_anchor();
    tooltip.poll();
    tooltip.enter_finished();

    let escaped = tooltip.escape();
    assert_eq!(
        escaped.commands(),
        &[close_command(CONTENT, ChangeReason::EscapeKey)]
    );
    assert_eq!(tooltip.state().phase(), PopupPhase::Closing);
    assert!(!tooltip.state().is_open());
    assert_eq!(
        tooltip.last_close(),
        Some(zenui_behavior::popup::DismissReason::Escape)
    );

    let finished = tooltip.exit_finished();
    assert!(finished.commands().is_empty());
    assert_eq!(tooltip.state().phase(), PopupPhase::Closed);
}

#[test]
fn reopening_during_the_exit_plays_enter_again() {
    let mut tooltip = moving();
    tooltip.enter_anchor();
    tooltip.poll();
    tooltip.enter_finished();
    tooltip.escape();
    assert_eq!(tooltip.state().phase(), PopupPhase::Closing);

    tooltip.leave_anchor();
    tooltip.enter_anchor();
    let reopened = tooltip.poll();
    assert_eq!(reopened.fired(), 1);
    assert_eq!(
        reopened.commands(),
        &[open(CONTENT, ChangeReason::TriggerHover)]
    );
    assert_eq!(tooltip.state().phase(), PopupPhase::Opening);
    assert!(tooltip.enter_finished().state_changed());
    assert_eq!(tooltip.state().phase(), PopupPhase::Open);
}

#[test]
fn finish_events_outside_their_phase_are_stale() {
    let mut tooltip = moving();
    let entered = tooltip.enter_finished();
    assert!(!entered.state_changed());
    assert_eq!(tooltip.state().phase(), PopupPhase::Closed);

    tooltip.enter_anchor();
    tooltip.poll();
    let exited = tooltip.exit_finished();
    assert!(!exited.state_changed());
    assert_eq!(tooltip.state().phase(), PopupPhase::Opening);
}

#[test]
fn hover_leave_closes_through_the_exit_window_with_pointer_leave() {
    let mut tooltip = moving();
    tooltip.enter_anchor();
    tooltip.poll();
    tooltip.enter_finished();

    let left = tooltip.leave_anchor();
    assert_eq!(
        left.commands(),
        &[close_command(CONTENT, ChangeReason::TriggerHover)]
    );
    assert_eq!(tooltip.state().phase(), PopupPhase::Closing);
    assert_eq!(
        tooltip.last_close(),
        Some(zenui_behavior::popup::DismissReason::PointerLeave)
    );
}
