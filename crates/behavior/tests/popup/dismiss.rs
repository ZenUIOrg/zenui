//! dismiss 原因矩阵：外点、Escape、焦点离开、锚点、trigger 与窗口生命周期。

use zenui_behavior::kernel::ChangeReason;
use zenui_behavior::popup::{FocusRestore, PopupConfig, PopupEvent, PopupOwnership, PopupPhase};

use crate::support::{
    assert_phase, close_command, closed, dismiss_requested, panel, register, request_close,
    request_open, set_open, stack,
};

#[test]
fn escape_targets_only_the_topmost_and_never_falls_through() {
    let mut stack = stack();
    let lower = register(&mut stack, panel("lower"));
    let upper = register(&mut stack, panel("upper").with_escape_dismiss(false));
    request_open(&mut stack, lower);
    request_open(&mut stack, upper);

    let consumed = stack.apply(PopupEvent::Escape);
    assert!(consumed.is_empty(), "the topmost entry consumes Escape");
    assert_phase(&stack, lower, PopupPhase::Open);
    assert_phase(&stack, upper, PopupPhase::Open);

    request_close(&mut stack, upper);
    let update = stack.apply(PopupEvent::Escape);
    assert_eq!(
        update.commands(),
        &[close_command("lower", ChangeReason::EscapeKey)]
    );
    assert_eq!(update.changes(), &[closed(lower, ChangeReason::EscapeKey)]);
}

#[test]
fn escape_closes_nested_children_before_their_parent() {
    let mut stack = stack();
    let parent = register(&mut stack, panel("parent"));
    let child = register(&mut stack, panel("child").with_parent(parent));
    request_open(&mut stack, parent);
    request_open(&mut stack, child);

    let update = stack.apply(PopupEvent::Escape);
    assert_eq!(
        update.commands(),
        &[close_command("child", ChangeReason::EscapeKey)]
    );
    assert_eq!(update.changes(), &[closed(child, ChangeReason::EscapeKey)]);
    assert_phase(&stack, child, PopupPhase::Closed);
    assert_phase(&stack, parent, PopupPhase::Open);

    let update = stack.apply(PopupEvent::Escape);
    assert_eq!(
        update.commands(),
        &[close_command("parent", ChangeReason::EscapeKey)]
    );
    assert_eq!(update.changes(), &[closed(parent, ChangeReason::EscapeKey)]);
}

#[test]
fn an_outside_press_on_the_page_closes_every_dismissible_entry_top_down() {
    let mut stack = stack();
    let lower = register(&mut stack, panel("lower"));
    let upper = register(&mut stack, panel("upper"));
    request_open(&mut stack, lower);
    request_open(&mut stack, upper);

    let update = stack.apply(PopupEvent::OutsidePress { hit: None });
    assert_eq!(
        update.commands(),
        &[
            close_command("upper", ChangeReason::OutsidePress),
            close_command("lower", ChangeReason::OutsidePress)
        ]
    );
    assert_eq!(
        update.changes(),
        &[
            closed(upper, ChangeReason::OutsidePress),
            closed(lower, ChangeReason::OutsidePress),
        ]
    );
}

#[test]
fn an_outside_press_inside_the_parent_closes_only_its_children() {
    let mut stack = stack();
    let parent = register(&mut stack, panel("parent"));
    let child = register(&mut stack, panel("child").with_parent(parent));
    request_open(&mut stack, parent);
    request_open(&mut stack, child);

    let inside_child = stack.apply(PopupEvent::OutsidePress { hit: Some(child) });
    assert!(inside_child.is_empty());
    assert_phase(&stack, parent, PopupPhase::Open);
    assert_phase(&stack, child, PopupPhase::Open);

    let update = stack.apply(PopupEvent::OutsidePress { hit: Some(parent) });
    assert_eq!(
        update.commands(),
        &[close_command("child", ChangeReason::OutsidePress)]
    );
    assert_eq!(
        update.changes(),
        &[closed(child, ChangeReason::OutsidePress)]
    );
    assert_phase(&stack, child, PopupPhase::Closed);
    assert_phase(&stack, parent, PopupPhase::Open);

    let inside_parent_again = stack.apply(PopupEvent::OutsidePress { hit: Some(parent) });
    assert!(inside_parent_again.is_empty());
}

#[test]
fn a_modal_entry_is_an_outside_press_barrier() {
    let mut stack = stack();
    let below = register(&mut stack, panel("below"));
    let dialog = register(&mut stack, panel("dialog").with_modal(true));
    let popover = register(&mut stack, panel("popover").with_parent(dialog));
    request_open(&mut stack, below);
    request_open(&mut stack, dialog);
    request_open(&mut stack, popover);

    let update = stack.apply(PopupEvent::OutsidePress { hit: None });
    assert_eq!(
        update.commands(),
        &[
            close_command("popover", ChangeReason::OutsidePress),
            close_command("dialog", ChangeReason::OutsidePress)
        ]
    );
    assert_phase(&stack, popover, PopupPhase::Closed);
    assert_phase(&stack, dialog, PopupPhase::Closed);
    assert_phase(&stack, below, PopupPhase::Open);
}

#[test]
fn nested_modals_dismiss_one_barrier_at_a_time() {
    let mut stack = stack();
    let outer = register(&mut stack, panel("outer").with_modal(true));
    let inner = register(
        &mut stack,
        panel("inner").with_modal(true).with_parent(outer),
    );
    request_open(&mut stack, outer);
    request_open(&mut stack, inner);

    let update = stack.apply(PopupEvent::OutsidePress { hit: None });
    assert_eq!(
        update.commands(),
        &[close_command("inner", ChangeReason::OutsidePress)]
    );
    assert_eq!(
        update.changes(),
        &[closed(inner, ChangeReason::OutsidePress)]
    );
    assert_phase(&stack, outer, PopupPhase::Open);
    assert_eq!(stack.topmost_modal(), Some(outer));

    let update = stack.apply(PopupEvent::OutsidePress { hit: None });
    assert_eq!(
        update.commands(),
        &[close_command("outer", ChangeReason::OutsidePress)]
    );
    assert_phase(&stack, outer, PopupPhase::Closed);
    assert!(!stack.has_modal());
}

#[test]
fn a_modal_without_backdrop_close_still_blocks_lower_entries() {
    let mut stack = stack();
    let below = register(&mut stack, panel("below"));
    let dialog = register(
        &mut stack,
        panel("dialog")
            .with_modal(true)
            .with_outside_press_dismiss(false),
    );
    let popover = register(&mut stack, panel("popover").with_parent(dialog));
    request_open(&mut stack, below);
    request_open(&mut stack, dialog);
    request_open(&mut stack, popover);

    let update = stack.apply(PopupEvent::OutsidePress { hit: None });
    assert_eq!(
        update.commands(),
        &[close_command("popover", ChangeReason::OutsidePress)]
    );
    assert_phase(&stack, dialog, PopupPhase::Open);
    assert_phase(&stack, below, PopupPhase::Open);
}

#[test]
fn outside_press_policies_are_per_entry_and_stale_hits_are_page_presses() {
    let mut stack = stack();
    let sticky = register(
        &mut stack,
        panel("sticky").with_outside_press_dismiss(false),
    );
    let regular = register(&mut stack, panel("regular"));
    request_open(&mut stack, sticky);
    request_open(&mut stack, regular);

    let stale = register(&mut stack, panel("stale"));
    stack.unregister(stale);
    let update = stack.apply(PopupEvent::OutsidePress { hit: Some(stale) });
    assert_eq!(
        update.commands(),
        &[close_command("regular", ChangeReason::OutsidePress)]
    );
    assert_phase(&stack, sticky, PopupPhase::Open);
    assert_phase(&stack, regular, PopupPhase::Closed);
}

#[test]
fn focus_loss_keeps_an_entry_whose_subtree_received_focus() {
    let mut stack = stack();
    let parent = register(&mut stack, panel("parent"));
    let child = register(&mut stack, panel("child").with_parent(parent));
    request_open(&mut stack, parent);
    request_open(&mut stack, child);

    let inside_child = stack.apply(PopupEvent::FocusChanged { to: Some(child) });
    assert!(inside_child.is_empty());
    let inside_parent = stack.apply(PopupEvent::FocusChanged { to: Some(parent) });
    assert_eq!(
        inside_parent.commands(),
        &[close_command("child", ChangeReason::FocusOut)]
    );
    assert_eq!(
        inside_parent.changes(),
        &[closed(child, ChangeReason::FocusOut)]
    );
    assert_phase(&stack, parent, PopupPhase::Open);

    let outside = stack.apply(PopupEvent::FocusChanged { to: None });
    assert_eq!(
        outside.commands(),
        &[close_command("parent", ChangeReason::FocusOut)]
    );
    assert_eq!(outside.changes(), &[closed(parent, ChangeReason::FocusOut)]);
}

#[test]
fn focus_loss_is_skipped_for_entries_that_opted_out() {
    let mut stack = stack();
    let sticky = register(&mut stack, panel("sticky").with_focus_loss_dismiss(false));
    let regular = register(&mut stack, panel("regular"));
    request_open(&mut stack, sticky);
    request_open(&mut stack, regular);

    let update = stack.apply(PopupEvent::FocusChanged { to: None });
    assert_eq!(
        update.commands(),
        &[close_command("regular", ChangeReason::FocusOut)]
    );
    assert_phase(&stack, sticky, PopupPhase::Open);
    assert_phase(&stack, regular, PopupPhase::Closed);
}

#[test]
fn anchor_visibility_and_anchor_loss_close_with_distinct_reasons() {
    let mut stack = stack();
    let anchored = register(&mut stack, panel("anchored"));
    request_open(&mut stack, anchored);

    let visible = stack.apply(PopupEvent::AnchorVisibility {
        id: anchored,
        visible: true,
    });
    assert!(visible.is_empty());
    assert_phase(&stack, anchored, PopupPhase::Open);

    let hidden = stack.apply(PopupEvent::AnchorVisibility {
        id: anchored,
        visible: false,
    });
    assert_eq!(
        hidden.commands(),
        &[close_command("anchored", ChangeReason::AnchorHidden)]
    );
    assert_eq!(
        hidden.changes(),
        &[closed(anchored, ChangeReason::AnchorHidden)]
    );

    // 重新打开要求最新事实可见；`true` 本身不重开，但解除不可见前置条件。
    stack.apply(PopupEvent::AnchorVisibility {
        id: anchored,
        visible: true,
    });
    request_open(&mut stack, anchored);
    let lost = stack.apply(PopupEvent::AnchorLost { id: anchored });
    assert_eq!(
        lost.commands(),
        &[close_command("anchored", ChangeReason::AnchorLost)]
    );
    assert_eq!(
        lost.changes(),
        &[closed(anchored, ChangeReason::AnchorLost)]
    );
}

#[test]
fn anchor_hidden_policy_does_not_disable_anchor_loss() {
    let mut stack = stack();
    let anchored = register(
        &mut stack,
        panel("anchored").with_anchor_hidden_dismiss(false),
    );
    request_open(&mut stack, anchored);
    let hidden = stack.apply(PopupEvent::AnchorVisibility {
        id: anchored,
        visible: false,
    });
    assert!(hidden.is_empty());
    assert_phase(&stack, anchored, PopupPhase::Open);

    let lost = stack.apply(PopupEvent::AnchorLost { id: anchored });
    assert_eq!(
        lost.changes(),
        &[closed(anchored, ChangeReason::AnchorLost)]
    );
}

#[test]
fn trigger_unmount_closes_and_clears_the_restore_target() {
    let mut stack = stack();
    let id = register(
        &mut stack,
        panel("panel")
            .with_trigger("trigger")
            .with_focus_restore(FocusRestore::Trigger),
    );
    request_open(&mut stack, id);
    assert_eq!(stack.trigger(id), Some(&"trigger"));

    let update = stack.apply(PopupEvent::TriggerUnmounted { id });
    assert_eq!(
        update.commands(),
        &[close_command("panel", ChangeReason::TriggerUnmounted)]
    );
    assert_eq!(
        update.changes(),
        &[closed(id, ChangeReason::TriggerUnmounted)]
    );
    assert_eq!(stack.trigger(id), None);
    assert_eq!(
        stack.config(id).expect("config").trigger(),
        Some(&"trigger")
    );
}

#[test]
fn trigger_unmount_can_keep_the_entry_open_without_a_target() {
    let mut stack = stack();
    let id = register(
        &mut stack,
        panel("panel")
            .with_trigger("trigger")
            .with_trigger_unmount_close(false),
    );
    request_open(&mut stack, id);
    let update = stack.apply(PopupEvent::TriggerUnmounted { id });
    assert!(update.is_empty());
    assert_phase(&stack, id, PopupPhase::Open);
    assert_eq!(stack.trigger(id), None);
}

#[test]
fn window_hidden_respects_the_policy_and_window_closed_closes_everything() {
    let mut stack = stack();
    let regular = register(&mut stack, panel("regular"));
    let persistent = register(
        &mut stack,
        panel("persistent").with_window_hide_close(false),
    );
    request_open(&mut stack, regular);
    request_open(&mut stack, persistent);

    let hidden = stack.apply(PopupEvent::WindowHidden);
    assert_eq!(
        hidden.commands(),
        &[close_command("regular", ChangeReason::WindowHidden)]
    );
    assert_eq!(
        hidden.changes(),
        &[closed(regular, ChangeReason::WindowHidden)]
    );
    assert_phase(&stack, persistent, PopupPhase::Open);

    let closed_window = stack.apply(PopupEvent::WindowClosed);
    assert_eq!(
        closed_window.commands(),
        &[close_command("persistent", ChangeReason::WindowClosed)]
    );
    assert_eq!(
        closed_window.changes(),
        &[closed(persistent, ChangeReason::WindowClosed)]
    );
    assert_eq!(stack.open_ids().count(), 0);
}

#[test]
fn window_hidden_finishes_exiting_entries() {
    let mut stack = stack();
    let id = register(&mut stack, panel("panel").with_exit_motion(true));
    request_open(&mut stack, id);
    request_close(&mut stack, id);
    assert_phase(&stack, id, PopupPhase::Closing);

    let update = stack.apply(PopupEvent::WindowHidden);
    assert!(update.is_empty(), "the logical close was already committed");
    assert_phase(&stack, id, PopupPhase::Closed);
}

#[test]
fn window_closed_finishes_exiting_entries_without_a_second_close() {
    let mut stack = stack();
    let id = register(&mut stack, panel("panel").with_exit_motion(true));
    request_open(&mut stack, id);
    request_close(&mut stack, id);
    assert_phase(&stack, id, PopupPhase::Closing);

    let update = stack.apply(PopupEvent::WindowClosed);
    assert!(update.is_empty(), "the close command was already emitted");
    assert_phase(&stack, id, PopupPhase::Closed);
}

#[test]
fn a_dismiss_reason_is_exclusive_and_stable_while_closing() {
    let mut stack = stack();
    let id = register(&mut stack, panel("panel").with_exit_motion(true));
    request_open(&mut stack, id);

    let escaped = stack.apply(PopupEvent::Escape);
    assert_eq!(escaped.changes(), &[closed(id, ChangeReason::EscapeKey)]);
    assert_phase(&stack, id, PopupPhase::Closing);

    let outside = stack.apply(PopupEvent::OutsidePress { hit: None });
    assert!(
        outside.is_empty(),
        "closing entries ignore new dismiss causes"
    );
    let explicit = request_close(&mut stack, id);
    assert!(explicit.is_empty());
    stack.apply(PopupEvent::ExitFinished { id });
    assert_phase(&stack, id, PopupPhase::Closed);
}

#[test]
fn controlled_proposals_keep_the_strongest_reason() {
    let mut stack = stack();
    let id = register(
        &mut stack,
        panel("panel").with_ownership(PopupOwnership::Controlled),
    );
    set_open(&mut stack, id, true);

    let outside = stack.apply(PopupEvent::OutsidePress { hit: None });
    assert_eq!(
        outside.changes(),
        &[dismiss_requested(id, ChangeReason::OutsidePress)]
    );
    // 焦点离开是外点的副产物：优先级更低，不升级提案。
    let focus = stack.apply(PopupEvent::FocusChanged { to: None });
    assert!(
        focus.is_empty(),
        "a weaker cause must not replace the proposal"
    );

    let escape = stack.apply(PopupEvent::Escape);
    assert_eq!(
        escape.changes(),
        &[dismiss_requested(id, ChangeReason::EscapeKey)]
    );

    let closed_update = set_open(&mut stack, id, false);
    assert_eq!(
        closed_update.commands(),
        &[close_command("panel", ChangeReason::EscapeKey)]
    );
    assert_eq!(
        closed_update.changes(),
        &[closed(id, ChangeReason::EscapeKey)]
    );
}

#[test]
fn request_dismiss_commits_the_behavior_supplied_reason() {
    let mut stack = stack();
    let id = register(&mut stack, panel("tip"));
    request_open(&mut stack, id);

    let update = stack.apply(PopupEvent::RequestDismiss {
        id,
        reason: ChangeReason::TriggerHover,
    });
    assert_eq!(
        update.commands(),
        &[close_command("tip", ChangeReason::TriggerHover)]
    );
    assert_eq!(update.changes(), &[closed(id, ChangeReason::TriggerHover)]);
    assert_phase(&stack, id, PopupPhase::Closed);
}

#[test]
fn request_dismiss_is_a_controlled_proposal_like_other_user_causes() {
    let mut stack = stack();
    let id = register(
        &mut stack,
        panel("tip").with_ownership(PopupOwnership::Controlled),
    );
    set_open(&mut stack, id, true);

    let proposed = stack.apply(PopupEvent::RequestDismiss {
        id,
        reason: ChangeReason::TriggerHover,
    });
    assert_eq!(
        proposed.changes(),
        &[dismiss_requested(id, ChangeReason::TriggerHover)]
    );
    assert_phase(&stack, id, PopupPhase::Open);

    let escaped = stack.apply(PopupEvent::Escape);
    assert_eq!(
        escaped.changes(),
        &[dismiss_requested(id, ChangeReason::EscapeKey)],
        "escape outranks pointer leave"
    );
    let weaker = stack.apply(PopupEvent::RequestDismiss {
        id,
        reason: ChangeReason::TriggerHover,
    });
    assert!(weaker.is_empty(), "a weaker cause never downgrades");

    let closed_update = set_open(&mut stack, id, false);
    assert_eq!(
        closed_update.commands(),
        &[close_command("tip", ChangeReason::EscapeKey)]
    );
    assert_eq!(
        closed_update.changes(),
        &[closed(id, ChangeReason::EscapeKey)]
    );
}

#[test]
fn request_dismiss_on_an_unopened_entry_is_stale() {
    let mut stack = stack();
    let id = register(&mut stack, panel("tip"));
    let update = stack.apply(PopupEvent::RequestDismiss {
        id,
        reason: ChangeReason::TriggerHover,
    });
    assert!(update.is_empty());
    assert_phase(&stack, id, PopupPhase::Closed);
}

#[test]
fn a_weaker_proposal_never_downgrades_a_stronger_one() {
    // 断言的是行为而不是常量：先强后弱不再提案，先弱后强会被更强的替换。
    // `ParentClose` 与 `WindowClosed` 同级，不在这条严格序列里。
    let ordered = [
        ChangeReason::FocusOut,
        ChangeReason::TriggerHover,
        ChangeReason::OutsidePress,
        ChangeReason::EscapeKey,
        ChangeReason::AnchorHidden,
        ChangeReason::AnchorLost,
        ChangeReason::WindowHidden,
        ChangeReason::WindowClosed,
        ChangeReason::TriggerUnmounted,
        ChangeReason::ClosePress,
    ];
    for pair in ordered.windows(2) {
        let (weaker, stronger) = (pair[0], pair[1]);
        for (first, second, replaces) in [(weaker, stronger, true), (stronger, weaker, false)] {
            let mut stack = stack();
            let id = register(
                &mut stack,
                panel("panel").with_ownership(PopupOwnership::Controlled),
            );
            set_open(&mut stack, id, true);

            let proposed = stack.apply(PopupEvent::RequestDismiss { id, reason: first });
            assert_eq!(proposed.changes(), &[dismiss_requested(id, first)]);
            let again = stack.apply(PopupEvent::RequestDismiss { id, reason: second });
            if replaces {
                assert_eq!(
                    again.changes(),
                    &[dismiss_requested(id, second)],
                    "{stronger:?} must outrank {weaker:?}"
                );
            } else {
                assert!(
                    again.is_empty(),
                    "{weaker:?} must not downgrade {stronger:?}"
                );
            }
        }
    }
}

/// 窗口失焦是焦点副作用：它不能压过 Escape 或外点，关闭时也不把焦点还给
/// trigger。
fn blur_panel() -> PopupConfig<&'static str> {
    panel("panel")
        .with_trigger("trigger")
        .with_focus_restore(FocusRestore::Trigger)
        .with_window_blur_dismiss(true)
}

#[test]
fn a_window_blur_proposal_never_outranks_a_stronger_one() {
    for stronger in [ChangeReason::OutsidePress, ChangeReason::EscapeKey] {
        // 先弱后强：更强的提案替换窗口失焦。
        let mut upgrade_stack = stack();
        let upgrade_id = register(
            &mut upgrade_stack,
            blur_panel().with_ownership(PopupOwnership::Controlled),
        );
        set_open(&mut upgrade_stack, upgrade_id, true);
        let blurred = upgrade_stack.apply(PopupEvent::RequestDismiss {
            id: upgrade_id,
            reason: ChangeReason::WindowBlur,
        });
        assert_eq!(
            blurred.changes(),
            &[dismiss_requested(upgrade_id, ChangeReason::WindowBlur)]
        );
        let upgrade = upgrade_stack.apply(PopupEvent::RequestDismiss {
            id: upgrade_id,
            reason: stronger,
        });
        assert_eq!(
            upgrade.changes(),
            &[dismiss_requested(upgrade_id, stronger)],
            "{stronger:?} must outrank a window blur"
        );

        // 先强后弱：窗口失焦不能再降级它。
        let mut downgrade_stack = stack();
        let downgrade_id = register(
            &mut downgrade_stack,
            blur_panel().with_ownership(PopupOwnership::Controlled),
        );
        set_open(&mut downgrade_stack, downgrade_id, true);
        downgrade_stack.apply(PopupEvent::RequestDismiss {
            id: downgrade_id,
            reason: stronger,
        });
        let downgrade = downgrade_stack.apply(PopupEvent::RequestDismiss {
            id: downgrade_id,
            reason: ChangeReason::WindowBlur,
        });
        assert!(
            downgrade.is_empty(),
            "a window blur must not downgrade {stronger:?}"
        );
    }
}

#[test]
fn a_window_blur_close_does_not_restore_focus_to_the_trigger() {
    let mut stack = stack();
    let id = register(&mut stack, blur_panel());
    request_open(&mut stack, id);
    let closed_update = stack.apply(PopupEvent::RequestDismiss {
        id,
        reason: ChangeReason::WindowBlur,
    });
    assert_eq!(
        closed_update.commands(),
        &[close_command("panel", ChangeReason::WindowBlur)],
        "a window blur must not restore focus to the trigger"
    );
}

#[test]
fn trigger_release_closes_without_focus_restore_and_shares_outside_press_tier() {
    let mut uncontrolled = stack();
    let id = register(
        &mut uncontrolled,
        panel("panel")
            .with_trigger("trigger")
            .with_focus_restore(FocusRestore::Trigger),
    );
    request_open(&mut uncontrolled, id);
    let closed_update = uncontrolled.apply(PopupEvent::RequestDismiss {
        id,
        reason: ChangeReason::TriggerRelease,
    });
    assert_eq!(
        closed_update.commands(),
        &[close_command("panel", ChangeReason::TriggerRelease)],
        "releasing a press-and-hold menu outside the popup must not steal focus back"
    );

    // 受控收敛：强于 TriggerHover，与 OutsidePress 同级互不覆盖，弱于 EscapeKey。
    let mut controlled = stack();
    let controlled_id = register(
        &mut controlled,
        panel("panel").with_ownership(PopupOwnership::Controlled),
    );
    set_open(&mut controlled, controlled_id, true);
    let hover = controlled.apply(PopupEvent::RequestDismiss {
        id: controlled_id,
        reason: ChangeReason::TriggerHover,
    });
    assert_eq!(
        hover.changes(),
        &[dismiss_requested(controlled_id, ChangeReason::TriggerHover)]
    );
    let release = controlled.apply(PopupEvent::RequestDismiss {
        id: controlled_id,
        reason: ChangeReason::TriggerRelease,
    });
    assert_eq!(
        release.changes(),
        &[dismiss_requested(
            controlled_id,
            ChangeReason::TriggerRelease
        )]
    );
    let outside = controlled.apply(PopupEvent::RequestDismiss {
        id: controlled_id,
        reason: ChangeReason::OutsidePress,
    });
    assert!(
        outside.is_empty(),
        "OutsidePress shares priority tier with TriggerRelease"
    );
    let escape = controlled.apply(PopupEvent::RequestDismiss {
        id: controlled_id,
        reason: ChangeReason::EscapeKey,
    });
    assert_eq!(
        escape.changes(),
        &[dismiss_requested(controlled_id, ChangeReason::EscapeKey)]
    );

    // 反向同级顺序（先 OutsidePress 后 TriggerRelease）同样互不覆盖，且最终 SetOpen(false) 收敛到最强提案。
    let mut reverse = stack();
    let reverse_id = register(
        &mut reverse,
        panel("panel").with_ownership(PopupOwnership::Controlled),
    );
    set_open(&mut reverse, reverse_id, true);
    let outside_first = reverse.apply(PopupEvent::OutsidePress { hit: None });
    assert_eq!(
        outside_first.changes(),
        &[dismiss_requested(reverse_id, ChangeReason::OutsidePress)]
    );
    let release_after = reverse.apply(PopupEvent::RequestDismiss {
        id: reverse_id,
        reason: ChangeReason::TriggerRelease,
    });
    assert!(
        release_after.is_empty(),
        "TriggerRelease must not overwrite an existing OutsidePress proposal"
    );
    let reverse_closed = set_open(&mut reverse, reverse_id, false);
    assert_eq!(
        reverse_closed.changes(),
        &[closed(reverse_id, ChangeReason::OutsidePress)],
        "final controlled close must retain the earlier OutsidePress proposal"
    );

    // 仅 TriggerRelease 提案经 SetOpen(false) 结算时报告 TriggerRelease，且非生命周期关闭允许被动重开。
    let mut settle_stack = stack();
    let settle_id = register(
        &mut settle_stack,
        panel("panel")
            .with_trigger("trigger")
            .with_focus_restore(FocusRestore::Trigger)
            .with_ownership(PopupOwnership::Controlled),
    );
    set_open(&mut settle_stack, settle_id, true);
    let proposed = settle_stack.apply(PopupEvent::RequestDismiss {
        id: settle_id,
        reason: ChangeReason::TriggerRelease,
    });
    assert_eq!(
        proposed.changes(),
        &[dismiss_requested(settle_id, ChangeReason::TriggerRelease)]
    );
    let closed_update = set_open(&mut settle_stack, settle_id, false);
    assert_eq!(
        closed_update.commands(),
        &[close_command("panel", ChangeReason::TriggerRelease)]
    );
    assert_eq!(
        closed_update.changes(),
        &[closed(settle_id, ChangeReason::TriggerRelease)]
    );
    let reopened = settle_stack.apply(PopupEvent::SyncOpen {
        id: settle_id,
        open: true,
        reason: ChangeReason::Imperative,
    });
    assert!(
        !reopened.is_empty(),
        "TriggerRelease is not a lifecycle close and must not block passive reopen"
    );

    // TriggerRelease 不属于 dismissal，不受 dismissible(false) 与外点禁用策略拦截，也不发 DismissAttempted。
    let mut non_dismissible = stack();
    let non_dismissible_id = register(
        &mut non_dismissible,
        panel("panel")
            .with_trigger("trigger")
            .with_focus_restore(FocusRestore::Trigger)
            .with_dismissible(false)
            .with_outside_press_dismiss(false),
    );
    request_open(&mut non_dismissible, non_dismissible_id);
    let direct_close = non_dismissible.apply(PopupEvent::RequestDismiss {
        id: non_dismissible_id,
        reason: ChangeReason::TriggerRelease,
    });
    assert_eq!(
        direct_close.commands(),
        &[close_command("panel", ChangeReason::TriggerRelease)]
    );
    assert_eq!(
        direct_close.changes(),
        &[closed(non_dismissible_id, ChangeReason::TriggerRelease)]
    );
}
