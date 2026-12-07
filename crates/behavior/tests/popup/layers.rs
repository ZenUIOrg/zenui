//! 跨层 dismissal 所有权、拒绝语义、阻塞层、持久层与 `bind_layer` 测试。

use zenui_behavior::kernel::ChangeReason;
use zenui_behavior::popup::{
    DismissPolicy, DismissRefusal, LayerOptions, LayerOrder, PopupChange, PopupError, PopupEvent,
    PopupPhase,
};

use crate::support::{
    assert_phase, close_command, closed, panel, register, request_close, request_open, stack,
};

fn attempted(id: zenui_behavior::popup::PopupId, reason: ChangeReason) -> PopupChange {
    PopupChange::DismissAttempted { id, reason }
}

#[test]
fn dismissible_false_reports_intentional_attempts_and_silences_focus_and_blur() {
    let mut stack = stack();
    let id = register(
        &mut stack,
        panel("dialog")
            .with_modal(true)
            .with_dismissible(false)
            .with_focus_loss_dismiss(true)
            .with_window_blur_dismiss(true),
    );
    request_open(&mut stack, id);

    // 有意的关闭尝试全部上报 `DismissAttempted`，不关闭。
    let esc = stack.apply(PopupEvent::Escape);
    assert!(esc.commands().is_empty());
    assert_eq!(esc.changes(), &[attempted(id, ChangeReason::EscapeKey)]);
    assert_phase(&stack, id, PopupPhase::Open);

    let outside = stack.apply(PopupEvent::OutsidePress { hit: None });
    assert!(outside.commands().is_empty());
    assert_eq!(
        outside.changes(),
        &[attempted(id, ChangeReason::OutsidePress)]
    );
    assert_phase(&stack, id, PopupPhase::Open);

    let back = stack.apply(PopupEvent::Back);
    assert!(back.commands().is_empty());
    assert_eq!(back.changes(), &[attempted(id, ChangeReason::Back)]);
    assert_phase(&stack, id, PopupPhase::Open);

    let swipe = stack.apply(PopupEvent::Swipe { id });
    assert!(swipe.commands().is_empty());
    assert_eq!(swipe.changes(), &[attempted(id, ChangeReason::Swipe)]);
    assert_phase(&stack, id, PopupPhase::Open);

    // 焦点离开与窗口失焦不是有意的关闭尝试，被拒绝时静默。
    let focus_out = stack.apply(PopupEvent::FocusChanged { to: None });
    assert!(focus_out.is_empty(), "focus-out refusal must stay silent");
    assert_phase(&stack, id, PopupPhase::Open);

    let blur = stack.apply(PopupEvent::WindowBlur);
    assert!(blur.is_empty(), "window-blur refusal must stay silent");
    assert_phase(&stack, id, PopupPhase::Open);

    // 经 `RequestDismiss` 送入的焦点/窗口失焦也保持静默，有意原因则上报尝试。
    let direct_blur = stack.apply(PopupEvent::RequestDismiss {
        id,
        reason: ChangeReason::WindowBlur,
    });
    assert!(direct_blur.is_empty());
    let direct_swipe = stack.apply(PopupEvent::RequestDismiss {
        id,
        reason: ChangeReason::Swipe,
    });
    assert_eq!(
        direct_swipe.changes(),
        &[attempted(id, ChangeReason::Swipe)]
    );

    // Close 部件与程序化关闭不受 `dismissible` 阻止。
    let explicit = stack.apply(PopupEvent::RequestClose {
        id,
        reason: ChangeReason::ClosePress,
    });
    assert_eq!(
        explicit.commands(),
        &[close_command("dialog", ChangeReason::ClosePress)]
    );
    assert_eq!(explicit.changes(), &[closed(id, ChangeReason::ClosePress)]);
    assert_phase(&stack, id, PopupPhase::Closed);
}

#[test]
fn set_dismissible_and_per_reason_refusal_distinguish_attempt_and_silent() {
    let mut stack = stack();
    let id = register(
        &mut stack,
        panel("sheet")
            .with_escape_policy(DismissPolicy::Refuse(DismissRefusal::Silent))
            .with_outside_press_policy(DismissPolicy::Refuse(DismissRefusal::Attempt))
            .with_back_policy(DismissPolicy::Refuse(DismissRefusal::Silent))
            .with_swipe_policy(DismissPolicy::Refuse(DismissRefusal::Attempt)),
    );
    request_open(&mut stack, id);

    // 静默拒绝不发出 `DismissAttempted`。
    assert!(stack.apply(PopupEvent::Escape).is_empty());
    assert!(stack.apply(PopupEvent::Back).is_empty());

    // 尝试拒绝发出 `DismissAttempted`。
    let outside = stack.apply(PopupEvent::OutsidePress { hit: None });
    assert_eq!(
        outside.changes(),
        &[attempted(id, ChangeReason::OutsidePress)]
    );
    let swipe = stack.apply(PopupEvent::Swipe { id });
    assert_eq!(swipe.changes(), &[attempted(id, ChangeReason::Swipe)]);

    // 动态打开/关闭 `dismissible` 总门。
    let normal = register(&mut stack, panel("popover"));
    request_open(&mut stack, normal);
    stack.apply(PopupEvent::SetDismissible {
        id: normal,
        dismissible: false,
    });
    let refused = stack.apply(PopupEvent::Escape);
    assert_eq!(
        refused.changes(),
        &[attempted(normal, ChangeReason::EscapeKey)]
    );
    assert_phase(&stack, normal, PopupPhase::Open);

    stack.apply(PopupEvent::SetDismissible {
        id: normal,
        dismissible: true,
    });
    let allowed = stack.apply(PopupEvent::Escape);
    assert_eq!(
        allowed.changes(),
        &[closed(normal, ChangeReason::EscapeKey)]
    );
    assert_phase(&stack, normal, PopupPhase::Closed);
}

#[test]
fn child_press_keeps_parent_and_modal_barrier_blocks_penetration_on_attempt_refusal() {
    let mut stack = stack();
    let below = register(&mut stack, panel("below"));
    let dialog = register(
        &mut stack,
        panel("dialog").with_modal(true).with_dismissible(false),
    );
    let menu = register(&mut stack, panel("menu").with_parent(dialog));
    let unrelated = register(&mut stack, panel("unrelated"));

    request_open(&mut stack, below);
    request_open(&mut stack, dialog);
    request_open(&mut stack, menu);
    request_open(&mut stack, unrelated);

    // 按在子层 `menu` 内：只关它上面不相关的 `unrelated`，`menu` 与父层 `dialog` 均不关。
    let hit_child = stack.apply(PopupEvent::OutsidePress { hit: Some(menu) });
    assert_eq!(
        hit_child.commands(),
        &[close_command("unrelated", ChangeReason::OutsidePress)]
    );
    assert_eq!(
        hit_child.changes(),
        &[closed(unrelated, ChangeReason::OutsidePress)]
    );
    assert_phase(&stack, menu, PopupPhase::Open);
    assert_phase(&stack, dialog, PopupPhase::Open);
    assert_phase(&stack, below, PopupPhase::Open);

    // 按在外部页面：`menu` 关闭，`dialog` 拒绝并上报 `DismissAttempted`，模态屏障阻止穿透到 `below`。
    let hit_page = stack.apply(PopupEvent::OutsidePress { hit: None });
    assert_eq!(
        hit_page.commands(),
        &[close_command("menu", ChangeReason::OutsidePress)]
    );
    assert_eq!(
        hit_page.changes(),
        &[
            closed(menu, ChangeReason::OutsidePress),
            attempted(dialog, ChangeReason::OutsidePress),
        ]
    );
    assert_phase(&stack, menu, PopupPhase::Closed);
    assert_phase(&stack, dialog, PopupPhase::Open);
    assert_phase(&stack, below, PopupPhase::Open);
}

#[test]
fn blocking_layers_pause_lower_orders_and_allow_self_higher_and_persistent() {
    let mut stack = stack();
    let toast = stack
        .bind_persistent_layer("toast")
        .expect("bind persistent");
    let lower = register(&mut stack, panel("lower"));
    let dialog = register(&mut stack, panel("dialog").with_modal(true));
    let popover = register(&mut stack, panel("popover").with_parent(dialog));

    request_open(&mut stack, lower);
    assert!(stack.is_layer_allowed(LayerOrder::Page));
    let lower_order = stack.layer_order(lower).expect("lower order");
    assert!(stack.is_layer_allowed(lower_order));

    // 打开模态层（默认 `blocking = true`）：页面与下层被暂停，自身、上层与持久层仍运行。
    request_open(&mut stack, dialog);
    request_open(&mut stack, popover);
    let dialog_order = stack.layer_order(dialog).expect("dialog order");
    let popover_order = stack.layer_order(popover).expect("popover order");
    assert_eq!(stack.topmost_blocking(), Some(dialog));
    assert_eq!(stack.topmost_blocking_order(), Some(dialog_order));
    assert!(!stack.is_layer_allowed(LayerOrder::Page));
    assert!(!stack.is_layer_allowed(lower_order));
    assert!(stack.is_layer_allowed(dialog_order));
    assert!(stack.is_layer_allowed(popover_order));
    assert!(stack.is_layer_allowed(toast.order()));
    assert!(stack.opened_since(dialog_order));
    assert!(stack.topmost_takes_escape_above(dialog_order));
    assert!(!stack.topmost_takes_escape_above(popover_order));

    // 显式关闭模态层的阻塞后，下层恢复可运行。
    stack.apply(PopupEvent::SetBlocking {
        id: dialog,
        blocking: Some(false),
    });
    assert_eq!(stack.topmost_blocking(), None);
    assert!(stack.is_layer_allowed(LayerOrder::Page));
    assert!(stack.is_layer_allowed(lower_order));

    // 非模态层也可显式开启阻塞。
    stack.apply(PopupEvent::SetBlocking {
        id: popover,
        blocking: Some(true),
    });
    assert_eq!(stack.topmost_blocking(), Some(popover));
    assert!(!stack.is_layer_allowed(dialog_order));
    assert!(stack.is_layer_allowed(popover_order));
    assert!(stack.is_layer_allowed(LayerOrder::Persistent));
}

#[test]
fn persistent_layer_presses_dismiss_nothing_and_stay_above_modals() {
    let mut stack = stack();
    let toast = stack
        .bind_persistent_layer("toast")
        .expect("bind persistent");
    let toast_action = register(&mut stack, panel("toast-action").with_parent(toast.id()));
    request_open(&mut stack, toast_action);

    let dialog = register(
        &mut stack,
        panel("dialog").with_modal(true).with_dismissible(false),
    );
    let popover = register(&mut stack, panel("popover").with_parent(dialog));
    request_open(&mut stack, dialog);
    request_open(&mut stack, popover);

    assert!(stack.is_persistent(toast.id()));
    assert!(stack.is_in_persistent_layer(toast_action));
    assert_eq!(stack.layer_order(toast.id()), Some(LayerOrder::Persistent));
    assert_eq!(stack.topmost(), Some(popover));
    assert_eq!(stack.topmost_modal(), Some(dialog));

    // 在持久层或其子层内按压：不关闭任何层，也不产生 `DismissAttempted`。
    assert!(
        stack
            .apply(PopupEvent::OutsidePress {
                hit: Some(toast.id())
            })
            .is_empty()
    );
    assert!(
        stack
            .apply(PopupEvent::OutsidePress {
                hit: Some(toast_action)
            })
            .is_empty()
    );
    assert_phase(&stack, popover, PopupPhase::Open);
    assert_phase(&stack, dialog, PopupPhase::Open);

    // 解除绑定幂等，之后旧标识变 stale（被当作页面按压）。
    assert!(stack.unbind_persistent_layer(toast));
    assert!(!stack.unbind_persistent_layer(toast));
    assert!(!stack.is_persistent(toast.id()));
    let after_unbind = stack.apply(PopupEvent::OutsidePress {
        hit: Some(toast.id()),
    });
    assert_eq!(
        after_unbind.changes(),
        &[
            closed(popover, ChangeReason::OutsidePress),
            attempted(dialog, ChangeReason::OutsidePress),
        ]
    );
}

#[test]
fn bind_layer_joins_shared_stack_for_escape_outside_press_and_window_blur() {
    let mut stack = stack();
    let closed_parent = register(&mut stack, panel("closed-parent"));
    assert_eq!(
        stack.bind_layer(LayerOptions::new("child").with_parent(closed_parent)),
        Err(PopupError::ParentClosed(closed_parent))
    );

    let ring = stack
        .bind_layer(
            LayerOptions::new("ring")
                .with_modal(true)
                .with_close_on_blur(true),
        )
        .expect("bind ring");
    let submenu = stack
        .bind_layer(LayerOptions::new("submenu").with_parent(ring.id()))
        .expect("bind submenu");

    assert_eq!(stack.topmost(), Some(submenu.id()));
    assert_eq!(stack.topmost_blocking(), Some(ring.id()));
    assert!(submenu.order() > ring.order());

    // Escape 先关子层，再关 `ring`。
    let esc1 = stack.apply(PopupEvent::Escape);
    assert_eq!(
        esc1.commands(),
        &[close_command("submenu", ChangeReason::EscapeKey)]
    );
    assert_eq!(
        esc1.changes(),
        &[closed(submenu.id(), ChangeReason::EscapeKey)]
    );

    // 窗口失焦只关声明了 `close_on_blur` 的层。
    let non_blur = stack
        .bind_layer(LayerOptions::new("sticky"))
        .expect("bind sticky");
    let blur = stack.apply(PopupEvent::WindowBlur);
    assert_eq!(
        blur.commands(),
        &[close_command("ring", ChangeReason::WindowBlur)]
    );
    assert_eq!(
        blur.changes(),
        &[closed(ring.id(), ChangeReason::WindowBlur)]
    );
    assert_phase(&stack, non_blur.id(), PopupPhase::Open);

    // 解除绑定幂等且不发 `Close` 命令。
    assert!(stack.unbind_layer(non_blur));
    assert!(!stack.unbind_layer(non_blur));
    assert_eq!(stack.topmost(), None);

    // 清理未绑定残余。
    let _ = request_close(&mut stack, closed_parent);
}

#[test]
fn request_dismiss_honors_per_reason_policies_and_silent_escape_does_not_claim_escape() {
    let mut stack = stack();
    let silent_esc = register(
        &mut stack,
        panel("silent-esc")
            .with_escape_policy(DismissPolicy::Refuse(DismissRefusal::Silent))
            .with_focus_loss_dismiss(false)
            .with_window_blur_dismiss(false),
    );
    request_open(&mut stack, silent_esc);

    // `RequestDismiss` 携带关闭原因时必须走完整策略判定，不绕过单原因静默拒绝或 focus_loss_dismiss(false)。
    assert!(
        stack
            .apply(PopupEvent::RequestDismiss {
                id: silent_esc,
                reason: ChangeReason::EscapeKey,
            })
            .is_empty()
    );
    assert!(
        stack
            .apply(PopupEvent::RequestDismiss {
                id: silent_esc,
                reason: ChangeReason::FocusOut,
            })
            .is_empty()
    );
    assert!(
        stack
            .apply(PopupEvent::RequestDismiss {
                id: silent_esc,
                reason: ChangeReason::WindowBlur,
            })
            .is_empty()
    );
    assert_phase(&stack, silent_esc, PopupPhase::Open);

    // 顶层对 Escape 为 Silent 拒绝时，不应抢占低层的 Escape 快捷键。
    assert!(!stack.topmost_takes_escape_above(LayerOrder::Page));

    // 对 Escape 为 Attempt 拒绝（如 `dismissible = false`）时，仍消费 Escape 以报告尝试。
    let attempt_esc = register(&mut stack, panel("attempt-esc").with_dismissible(false));
    request_open(&mut stack, attempt_esc);
    assert!(stack.topmost_takes_escape_above(LayerOrder::Page));
}

#[test]
fn persistent_layer_closes_on_window_hidden_and_window_closed() {
    let mut stack = stack();
    let toast = stack
        .bind_persistent_layer("toast")
        .expect("bind persistent");
    assert!(stack.is_persistent(toast.id()));

    // 窗口隐藏时持久层同样遵守默认 `close_on_window_hide`，并退出持久层集合。
    let hidden = stack.apply(PopupEvent::WindowHidden);
    assert_eq!(
        hidden.commands(),
        &[close_command("toast", ChangeReason::WindowHidden)]
    );
    assert_eq!(
        hidden.changes(),
        &[closed(toast.id(), ChangeReason::WindowHidden)]
    );
    assert_phase(&stack, toast.id(), PopupPhase::Closed);
    assert!(!stack.is_persistent(toast.id()));

    // 窗口关闭时无论配置如何都强制关闭打开的持久层。
    let sticky = stack
        .bind_persistent_layer("sticky")
        .expect("bind sticky persistent");
    assert!(stack.is_persistent(sticky.id()));
    let closed_ev = stack.apply(PopupEvent::WindowClosed);
    assert_eq!(
        closed_ev.commands(),
        &[close_command("sticky", ChangeReason::WindowClosed)]
    );
    assert_eq!(
        closed_ev.changes(),
        &[closed(sticky.id(), ChangeReason::WindowClosed)]
    );
    assert_phase(&stack, sticky.id(), PopupPhase::Closed);
    assert!(!stack.is_persistent(sticky.id()));
}
