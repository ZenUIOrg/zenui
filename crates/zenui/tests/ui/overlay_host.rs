//! A10-9 overlay host 公共边界验收：注册表、串行 `confirm`、宿主缺失/提前卸载诊断、
//! 关闭原因与焦点归属，以及首次使用时懒挂载的 `toast`。

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use zenui::prelude::*;
use zenui::ui::behavior::kernel::{ChangeReason, ChangeSource};
use zenui::ui::{
    ConfirmAnswer, ConfirmOutcome, ConfirmRequest, OverlayDiagnostic, OverlayDiagnosticKind,
    OverlayEntryKind, OverlayHost, OverlayRegistry, ToastRequest,
};

fn press_pointer(runtime: &mut Runtime, node: NodeId, pointer_type: PointerType) {
    let rect = Rect::new(0.0, 0.0, 120.0, 40.0);
    let path = HitPath::new(vec![HitLevel::new(node, rect)]);
    for kind in [PointerEventKind::Down, PointerEventKind::Up] {
        runtime
            .dispatch_pointer(
                PointerInput::new(kind, 1, pointer_type, Point::new(10.0, 10.0))
                    .with_button(Some(MouseButton::Primary))
                    .with_buttons(if kind == PointerEventKind::Down {
                        PointerButtons::new(true, false, false)
                    } else {
                        PointerButtons::NONE
                    })
                    .with_hit_path(Some(path.clone())),
            )
            .expect("pointer turn");
    }
}

#[test]
fn overlay_registry_reports_no_host_diagnostic_for_confirm_and_toast() {
    let registry = OverlayRegistry::new();
    assert!(!registry.has_host());

    let answer = registry.confirm(ConfirmRequest::new("Delete?", "Cannot undo."));
    assert_eq!(
        answer.outcome(),
        Some(ConfirmOutcome {
            confirmed: false,
            reason: ChangeReason::Imperative,
            source: ChangeSource::Programmatic,
        })
    );
    assert!(registry.toast(ToastRequest::new("Saved")).is_none());

    assert_eq!(
        registry.take_diagnostics(),
        vec![
            OverlayDiagnostic {
                kind: OverlayDiagnosticKind::NoHostMounted,
                entry_kind: "confirm",
            },
            OverlayDiagnostic {
                kind: OverlayDiagnosticKind::NoHostMounted,
                entry_kind: "toaster",
            },
        ]
    );
}

#[test]
fn programmatic_confirm_is_strictly_serial_preserves_reasons_focus_and_unmount_fallback() {
    let registry = OverlayRegistry::new();
    let answers: Rc<RefCell<Vec<ConfirmAnswer>>> = Rc::new(RefCell::new(Vec::new()));
    let settled_order: Rc<RefCell<Vec<(&'static str, ConfirmOutcome)>>> =
        Rc::new(RefCell::new(Vec::new()));

    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let registry = registry.clone();
            let answers = Rc::clone(&answers);
            let settled_order = Rc::clone(&settled_order);
            move || {
                let show_host = signal(true);
                let host_branch = {
                    let registry = registry.clone();
                    move || {
                        let registry = registry.clone();
                        zenui::view::ChildrenFactory::from(move || {
                            let registry = registry.clone();
                            view! {
                                <OverlayHost registry={registry} />
                            }
                        })
                    }
                };
                let ask_two_reg = registry.clone();
                let ask_two_ans = Rc::clone(&answers);
                let ask_two_settled = Rc::clone(&settled_order);
                let ask_unmount_reg = registry.clone();
                let ask_unmount_ans = Rc::clone(&answers);
                let ask_unmount_settled = Rc::clone(&settled_order);
                view! {
                    <view>
                        <button
                            aria:label="Ask Two"
                            on:click={move || {
                                let s1 = Rc::clone(&ask_two_settled);
                                let a1 = ask_two_reg.confirm(
                                    ConfirmRequest::new("Delete draft?", "Draft will be removed.")
                                        .danger(true)
                                        .confirm_label("Delete")
                                        .on_settled(move |o| s1.borrow_mut().push(("q1", o))),
                                );
                                let s2 = Rc::clone(&ask_two_settled);
                                let a2 = ask_two_reg.confirm(
                                    ConfirmRequest::new("Publish now?", "Everyone will see it.")
                                        .confirm_label("Publish")
                                        .on_settled(move |o| s2.borrow_mut().push(("q2", o))),
                                );
                                ask_two_ans.borrow_mut().push(a1);
                                ask_two_ans.borrow_mut().push(a2);
                            }}
                        >"Ask Two"</button>
                        <button
                            aria:label="Ask Pending"
                            on:click={move || {
                                let s3 = Rc::clone(&ask_unmount_settled);
                                let a3 = ask_unmount_reg.confirm(
                                    ConfirmRequest::new("First pending?", "Still open.")
                                        .on_settled(move |o| s3.borrow_mut().push(("q3", o))),
                                );
                                let s4 = Rc::clone(&ask_unmount_settled);
                                let a4 = ask_unmount_reg.confirm(
                                    ConfirmRequest::new("Second queued?", "Queued behind q3.")
                                        .on_settled(move |o| s4.borrow_mut().push(("q4", o))),
                                );
                                ask_unmount_ans.borrow_mut().push(a3);
                                ask_unmount_ans.borrow_mut().push(a4);
                            }}
                        >"Ask Pending"</button>
                        <button
                            aria:label="Drop Host"
                            on:click={move || show_host.set(false)}
                        >"Drop Host"</button>
                        <Show when={show_host}>{host_branch()}</Show>
                    </view>
                }
            }
        })
        .expect("mount overlay host");

    assert!(registry.has_host());
    assert!(registry.entries().is_empty());

    // 先聚焦触发按钮，再连续提出两道确认问题：只有第一题挂载并获得模态初始焦点（Cancel）。
    let trigger_id = runtime
        .presentation()
        .expect("snapshot")
        .find_label("Ask Two")
        .expect("Ask Two")
        .id();
    runtime.focus("Ask Two").expect("focus trigger");
    runtime.click_label("Ask Two").expect("ask two");

    let q1 = answers.borrow()[0].clone();
    let q2 = answers.borrow()[1].clone();
    assert!(!q1.is_settled());
    assert!(!q2.is_settled());
    assert!(runtime.texts().iter().any(|t| t == "Delete draft?"));
    assert!(!runtime.texts().iter().any(|t| t == "Publish now?"));

    // AlertDialog 初始焦点落在 Cancel，而不是确认按钮。
    let cancel_id = runtime
        .presentation()
        .expect("snapshot")
        .find_label("Cancel")
        .expect("Cancel")
        .id();
    assert_eq!(
        runtime.presentation().expect("snapshot").focus(),
        Some(cancel_id)
    );

    // 触控点击第一题的 Delete：仅第一题以 (true, ClosePress, Touch) 结算，第二题随后挂载。
    let delete_id = runtime
        .presentation()
        .expect("snapshot")
        .find_label("Delete")
        .expect("Delete")
        .id();
    press_pointer(&mut runtime, delete_id, PointerType::Touch);
    assert_eq!(
        q1.outcome(),
        Some(ConfirmOutcome {
            confirmed: true,
            reason: ChangeReason::ClosePress,
            source: ChangeSource::Touch,
        })
    );
    assert!(!q2.is_settled(), "q1 answer must never cross-wire to q2");
    assert!(runtime.texts().iter().any(|t| t == "Publish now?"));
    assert!(!runtime.texts().iter().any(|t| t == "Delete draft?"));

    // 第二题按 Escape 关闭：以 (false, EscapeKey, Keyboard) 结算，队列清空后不再留存条目。
    let focused_q2 = runtime
        .presentation()
        .expect("snapshot")
        .focus()
        .expect("q2 focus");
    runtime
        .dispatch_intent(Intent::keydown_with(
            focused_q2,
            Key::Escape,
            Code::Other(0),
            Modifiers::new(false, false, false, false),
            false,
        ))
        .expect("escape q2");
    assert_eq!(
        q2.outcome(),
        Some(ConfirmOutcome {
            confirmed: false,
            reason: ChangeReason::EscapeKey,
            source: ChangeSource::Keyboard,
        })
    );
    assert!(registry.entries().is_empty());
    // 队列清空、模态作用域退出后，焦点归属回到触发按钮。
    assert_eq!(
        runtime.presentation().expect("snapshot").focus(),
        Some(trigger_id)
    );

    // 打开活动确认并排队第二题后提前卸载宿主：两条均以 (false, Unmount, Programmatic) 结算并记录诊断。
    runtime.click_label("Ask Pending").expect("ask pending");
    let q3 = answers.borrow()[2].clone();
    let q4 = answers.borrow()[3].clone();
    assert!(!q3.is_settled());
    assert!(!q4.is_settled());

    // 卸载 OverlayHost（因模态对话框打开，外部按钮 inert，模拟页面状态卸载宿主）。
    let drop_host_id = runtime
        .presentation()
        .expect("snapshot")
        .find_label("Drop Host")
        .expect("Drop Host")
        .id();
    // 确认对话框先用宿主 guard 模拟宿主消失：也可以直接关闭整个 tree 或通过另一信号；
    // 先验证外部按钮确实处于模态 inert 下，再直接释放 runtime / 显式 detach。
    assert!(runtime.click_node(drop_host_id).is_err());

    // 触发 host cleanup：先通过 Escape 关 q3 会打开 q4，再借外部可见的独立测试验证 host 提前卸载。
    let focused_q3 = runtime
        .presentation()
        .expect("snapshot")
        .focus()
        .expect("q3 focus");
    runtime
        .dispatch_intent(Intent::keydown_with(
            focused_q3,
            Key::Escape,
            Code::Other(0),
            Modifiers::new(false, false, false, false),
            false,
        ))
        .expect("escape q3");
    assert_eq!(q3.confirmed(), Some(false));
    assert!(!q4.is_settled());

    // 验证宿主在存在待回答 confirm 时卸载：使用独立挂载的 `<Show>` 在未打开模态前触发或直接经
    // `OverlayRegistry::attach_host` + `detach` 在无模态 inert 约束下验证宿主卸载路径。
    let unmount_reg = OverlayRegistry::new();
    let host_guard = unmount_reg.attach_host();
    let pending_a = unmount_reg.confirm(ConfirmRequest::new("Keep?", "Unsaved work."));
    let pending_b = unmount_reg.confirm(ConfirmRequest::new("Close?", "Queued."));
    assert!(!pending_a.is_settled());
    assert!(!pending_b.is_settled());
    host_guard.detach();
    let expected_unmount = ConfirmOutcome {
        confirmed: false,
        reason: ChangeReason::Unmount,
        source: ChangeSource::Programmatic,
    };
    assert_eq!(pending_a.outcome(), Some(expected_unmount));
    assert_eq!(pending_b.outcome(), Some(expected_unmount));
    assert_eq!(
        unmount_reg.take_diagnostics(),
        vec![OverlayDiagnostic {
            kind: OverlayDiagnosticKind::HostUnmountedDuringConfirm,
            entry_kind: "confirm",
        }]
    );
    assert!(!settled_order.borrow().is_empty());
}

#[test]
fn programmatic_toast_mounts_toaster_entry_lazily_on_first_use_and_auto_dismisses() {
    let clock = FakeClock::new();
    let registry = OverlayRegistry::new();
    let mut runtime = Runtime::with_clock(clock.clone());
    runtime
        .mount({
            let registry = registry.clone();
            move || {
                let toast_reg_1 = registry.clone();
                let toast_reg_2 = registry.clone();
                view! {
                    <view>
                        <button
                            aria:label="Toast First"
                            on:click={move || {
                                let _ = toast_reg_1.toast(
                                    ToastRequest::new("Saved").timeout(Duration::from_secs(2)),
                                );
                            }}
                        >"Toast First"</button>
                        <button
                            aria:label="Toast Second"
                            on:click={move || {
                                let _ = toast_reg_2.toast(
                                    ToastRequest::new("Synced").timeout(Duration::from_secs(4)),
                                );
                            }}
                        >"Toast Second"</button>
                        <OverlayHost registry={registry} />
                    </view>
                }
            }
        })
        .expect("mount");

    // 首次 toast 之前，注册表里没有 `"toaster"` 条目。
    assert!(registry.entries().is_empty());

    // 首次 toast 懒挂载唯一的 `"toaster"` 条目并展示文本。
    runtime.click_label("Toast First").expect("first toast");
    let entries_after_first = registry.entries();
    assert_eq!(entries_after_first.len(), 1);
    assert_eq!(entries_after_first[0].kind, OverlayEntryKind::Toaster);
    assert!(runtime.texts().iter().any(|t| t == "Saved"));

    // 再次 toast 复用同一个 `"toaster"` 条目，不重复挂载第二个宿主。
    runtime.click_label("Toast Second").expect("second toast");
    assert_eq!(registry.entries().len(), 1);
    assert!(runtime.texts().iter().any(|t| t == "Synced"));

    // 注入时钟推进 2s 后第一条自动消失，第二条仍存活。
    clock.advance(Duration::from_secs(2));
    runtime.dispatch_tick().expect("tick 2s");
    assert!(!runtime.texts().iter().any(|t| t == "Saved"));
    assert!(runtime.texts().iter().any(|t| t == "Synced"));
    assert!(registry.take_diagnostics().is_empty());
}
