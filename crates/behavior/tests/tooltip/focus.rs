//! 锚点与交互内容的焦点生命周期。

use zenui_behavior::kernel::ChangeReason;
use zenui_behavior::popup::DismissReason;
use zenui_behavior::tooltip::TooltipConfig;

use crate::support::{ANCHOR, CONTENT, Harness, close_command, open};

#[test]
fn focus_opens_after_the_delay_without_stealing_focus() {
    let mut tooltip = Harness::tooltip();
    let focused = tooltip.focus_anchor();
    assert!(focused.commands().is_empty());
    assert!(tooltip.state().focus_on_anchor());
    assert_eq!(tooltip.timer_count(), 1);

    tooltip.advance(500);
    let opened = tooltip.poll();
    assert_eq!(opened.fired(), 1);
    assert_eq!(
        opened.commands(),
        &[open(CONTENT, ChangeReason::TriggerFocus)],
        "opening emits only the popup open command, never Focus"
    );
    assert!(tooltip.state().is_open());
}

#[test]
fn blur_before_the_delay_cancels_the_pending_open() {
    let mut tooltip = Harness::tooltip();
    tooltip.focus_anchor();
    tooltip.advance(100);
    let blurred = tooltip.blur_anchor();
    assert!(blurred.commands().is_empty());
    assert!(!tooltip.state().is_pending_open());
    assert_eq!(tooltip.timer_count(), 0);

    tooltip.advance(10_000);
    assert_eq!(tooltip.poll().fired(), 0);
    assert!(!tooltip.state().is_open());
}

#[test]
fn blur_with_hover_remaining_keeps_the_tooltip_open() {
    let mut tooltip = Harness::tooltip();
    tooltip.open_after_delay();
    tooltip.focus_anchor();
    let blurred = tooltip.blur_anchor();
    assert!(blurred.commands().is_empty());
    assert!(
        tooltip.state().is_open(),
        "the pointer still holds the tooltip open"
    );
    assert_eq!(tooltip.last_close(), None);
}

#[test]
fn focus_loss_without_another_source_closes_with_focus_lost() {
    let mut tooltip = Harness::tooltip();
    tooltip.open_after_delay();
    tooltip.focus_anchor();
    tooltip.leave_anchor();
    assert!(tooltip.state().is_open(), "focus keeps it open");

    let blurred = tooltip.blur_anchor();
    assert_eq!(
        blurred.commands(),
        &[close_command(CONTENT, ChangeReason::FocusOut)]
    );
    assert_eq!(tooltip.last_close(), Some(DismissReason::FocusLost));
    assert_eq!(
        tooltip.state().phase(),
        zenui_behavior::popup::PopupPhase::Closed
    );
    assert!(
        !blurred
            .commands()
            .iter()
            .any(|command| matches!(command, zenui_behavior::kernel::Command::Focus(_))),
        "focus loss restores nothing: the tooltip owns no focus"
    );
}

#[test]
fn suppressing_focus_open_ignores_focus_and_blur() {
    let mut tooltip =
        Harness::with_config(TooltipConfig::new(CONTENT, ANCHOR).with_focus_open(false));
    let focused = tooltip.focus_anchor();
    assert!(!focused.state_changed());
    assert_eq!(tooltip.timer_count(), 0);

    tooltip.open_after_delay();
    let blurred = tooltip.blur_anchor();
    assert!(!blurred.state_changed());
    assert!(tooltip.state().is_open());
}

#[test]
fn content_focus_keeps_a_hover_card_open_and_blur_closes_it() {
    let mut tooltip = Harness::hover_card();
    tooltip.open_after_delay();
    let focused = tooltip.focus_content();
    assert!(focused.state_changed());
    assert!(tooltip.state().focus_in_content());

    let left = tooltip.leave_anchor();
    assert!(left.commands().is_empty());
    assert_eq!(tooltip.state().pending_close_reason(), None);
    tooltip.advance(1_000);
    assert_eq!(tooltip.poll().fired(), 0);
    assert!(tooltip.state().is_open());

    let blurred = tooltip.blur_content();
    assert!(blurred.commands().is_empty());
    assert_eq!(
        tooltip.state().pending_close_reason(),
        Some(DismissReason::FocusLost)
    );
    tooltip.advance(150);
    let closed = tooltip.poll();
    assert_eq!(
        closed.commands(),
        &[close_command(CONTENT, ChangeReason::FocusOut)]
    );
    assert_eq!(tooltip.last_close(), Some(DismissReason::FocusLost));
}

#[test]
fn focus_transfer_into_the_card_cancels_the_focus_loss_grace() {
    let mut tooltip = Harness::hover_card();
    tooltip.open_after_delay();
    tooltip.focus_anchor();
    tooltip.leave_anchor();

    let blurred = tooltip.blur_anchor();
    assert!(blurred.commands().is_empty());
    assert_eq!(
        tooltip.state().pending_close_reason(),
        Some(DismissReason::FocusLost)
    );

    tooltip.advance(100);
    let focused = tooltip.focus_content();
    assert!(focused.state_changed());
    assert_eq!(tooltip.state().pending_close_reason(), None);

    tooltip.advance(1_000);
    assert_eq!(tooltip.poll().fired(), 0);
    assert!(tooltip.state().is_open());
}

#[test]
fn plain_tooltips_ignore_content_focus() {
    let mut tooltip = Harness::tooltip();
    tooltip.open_after_delay();
    let focused = tooltip.focus_content();
    assert!(!focused.state_changed());
    assert!(!tooltip.state().focus_in_content());
}
