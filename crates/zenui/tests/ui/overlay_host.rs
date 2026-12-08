//! overlay host 公共边界验收：注册表、串行 `confirm`、宿主缺失/提前卸载诊断、
//! 多宿主交接、确认与 toast 交错、关闭原因与焦点归属，以及首次使用时懒挂载的 `toast`。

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

#[test]
fn confirm_toast_interleaving_on_settled_reentry_multi_host_and_explicit_unmount_work() {
    let clock = FakeClock::new();
    let registry = OverlayRegistry::new();
    let answers: Rc<RefCell<Vec<ConfirmAnswer>>> = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::with_clock(clock);
    runtime
        .mount({
            let registry = registry.clone();
            let answers = Rc::clone(&answers);
            move || {
                let show_primary = signal(true);
                let show_secondary = signal(true);
                let reg_p = registry.clone();
                let reg_s = registry.clone();
                let reg_btn = registry.clone();
                let ans_btn = Rc::clone(&answers);
                let primary_branch = {
                    let reg = reg_p.clone();
                    move || {
                        let reg = reg.clone();
                        zenui::view::ChildrenFactory::from(move || {
                            let reg = reg.clone();
                            view! { <OverlayHost registry={reg} /> }
                        })
                    }
                };
                let secondary_branch = {
                    let reg = reg_s.clone();
                    move || {
                        let reg = reg.clone();
                        zenui::view::ChildrenFactory::from(move || {
                            let reg = reg.clone();
                            view! { <OverlayHost registry={reg} /> }
                        })
                    }
                };
                view! {
                    <view>
                        <button
                            aria:label="Interleave"
                            on:click={move || {
                                let reg_cb = reg_btn.clone();
                                let ans_cb = Rc::clone(&ans_btn);
                                let q1 = reg_btn.confirm(
                                    ConfirmRequest::new("First Q?", "Step 1")
                                        .confirm_label("Yes 1")
                                        .on_settled(move |_outcome| {
                                            // `on_settled` 同步触发 toast + 新 confirm 不触发重入冲突。
                                            let _ = reg_cb.toast(ToastRequest::new("From settled"));
                                            let q3 = reg_cb.confirm(
                                                ConfirmRequest::new("Third Q?", "Step 3")
                                                    .confirm_label("Yes 3"),
                                            );
                                            ans_cb.borrow_mut().push(q3);
                                        }),
                                );
                                // 在 q1 和 q2 之间插入 toast，消耗一个 registry id：验证 confirm 槽位奇偶不死锁。
                                let _ = reg_btn.toast(ToastRequest::new("Middle toast"));
                                let q2 = reg_btn.confirm(
                                    ConfirmRequest::new("Second Q?", "Step 2")
                                        .confirm_label("Yes 2"),
                                );
                                ans_btn.borrow_mut().push(q1);
                                ans_btn.borrow_mut().push(q2);
                            }}
                        >"Interleave"</button>
                        <button
                            aria:label="Drop Primary"
                            on:click={move || show_primary.set(false)}
                        >"Drop Primary"</button>
                        <button
                            aria:label="Drop Secondary"
                            on:click={move || show_secondary.set(false)}
                        >"Drop Secondary"</button>
                        <Show when={show_primary}>{primary_branch()}</Show>
                        <Show when={show_secondary}>{secondary_branch()}</Show>
                    </view>
                }
            }
        })
        .expect("mount dual hosts");

    // 触发 confirm(q1) -> toast -> confirm(q2)。
    runtime.click_label("Interleave").expect("interleave");
    assert!(runtime.texts().iter().any(|t| t == "First Q?"));
    assert!(runtime.texts().iter().any(|t| t == "Middle toast"));

    // 点击确认 q1：q1 的 on_settled 追加 toast("From settled") 与 q3；q2 必须立刻挂载并可见。
    let yes1 = runtime
        .presentation()
        .expect("snapshot")
        .find_label("Yes 1")
        .expect("Yes 1")
        .id();
    press_pointer(&mut runtime, yes1, PointerType::Mouse);
    assert!(runtime.texts().iter().any(|t| t == "Second Q?"));
    assert!(runtime.texts().iter().any(|t| t == "From settled"));
    assert_eq!(answers.borrow().len(), 3);
    assert_eq!(answers.borrow()[0].confirmed(), Some(true));
    assert!(!answers.borrow()[1].is_settled());
    assert!(!answers.borrow()[2].is_settled());

    // 显式 `registry.unmount(active_confirm)`（经 runtime 任务回调在合法 turn 内执行）
    // 结算 q2 并立即晋升 q3。
    let scope = runtime.task_scope();
    let q2_entry_id = registry
        .entries()
        .into_iter()
        .find(|entry| entry.kind == OverlayEntryKind::Confirm)
        .expect("active confirm entry")
        .id;
    let unmount_q2 = runtime.spawn_task(scope, |_| ()).expect("spawn unmount q2");
    let reg_u1 = registry.clone();
    runtime
        .task_done(unmount_q2, move |_| {
            assert!(reg_u1.unmount(q2_entry_id));
            Ok(())
        })
        .expect("done unmount q2");
    runtime.settle_tasks().expect("settle unmount q2");
    assert_eq!(
        answers.borrow()[1].outcome(),
        Some(ConfirmOutcome {
            confirmed: false,
            reason: ChangeReason::Imperative,
            source: ChangeSource::Programmatic,
        })
    );
    assert!(runtime.texts().iter().any(|t| t == "Third Q?"));
    assert!(!answers.borrow()[2].is_settled());

    // 显式 `registry.unmount(toaster)` 关闭 ToastHost；随后再次 toast 可重新懒挂载。
    let toaster_id = registry
        .entries()
        .into_iter()
        .find(|entry| entry.kind == OverlayEntryKind::Toaster)
        .expect("toaster entry")
        .id;
    let unmount_toast = runtime
        .spawn_task(scope, |_| ())
        .expect("spawn unmount toaster");
    let reg_u2 = registry.clone();
    runtime
        .task_done(unmount_toast, move |_| {
            assert!(reg_u2.unmount(toaster_id));
            Ok(())
        })
        .expect("done unmount toaster");
    runtime.settle_tasks().expect("settle unmount toaster");
    assert!(
        !registry
            .entries()
            .iter()
            .any(|entry| entry.kind == OverlayEntryKind::Toaster)
    );
    let reborn_toast = runtime
        .spawn_task(scope, |_| ())
        .expect("spawn reborn toast");
    let reg_u3 = registry.clone();
    runtime
        .task_done(reborn_toast, move |_| {
            assert!(reg_u3.toast(ToastRequest::new("Reborn toast")).is_some());
            Ok(())
        })
        .expect("done reborn toast");
    runtime.settle_tasks().expect("settle reborn toast");
    assert!(runtime.texts().iter().any(|t| t == "Reborn toast"));

    // 确认 q3 完成以退出模态层，再验证双宿主热交接（主宿主先卸载时次宿主接管）。
    let yes3 = runtime
        .presentation()
        .expect("snapshot")
        .find_label("Yes 3")
        .expect("Yes 3")
        .id();
    press_pointer(&mut runtime, yes3, PointerType::Mouse);
    assert_eq!(answers.borrow()[2].confirmed(), Some(true));

    // 多宿主交接：先卸载主宿主，次宿主仍保持 `has_host() == true` 且卸载回合零 runtime 错误。
    let drop_report = runtime.click_label("Drop Primary").expect("drop primary");
    assert!(
        drop_report.errors().is_empty(),
        "dropping primary overlay host during handoff must not emit runtime signal errors: {:?}",
        drop_report.errors()
    );
    assert!(registry.has_host());
    let handoff_slot: Rc<RefCell<Option<ConfirmAnswer>>> = Rc::new(RefCell::new(None));
    let ask_handoff = runtime
        .spawn_task(scope, |_| ())
        .expect("spawn handoff confirm");
    let reg_u4 = registry.clone();
    let slot_u4 = Rc::clone(&handoff_slot);
    runtime
        .task_done(ask_handoff, move |_| {
            *slot_u4.borrow_mut() =
                Some(reg_u4.confirm(ConfirmRequest::new("Handoff Q?", "Handled by secondary")));
            Ok(())
        })
        .expect("done handoff confirm");
    runtime.settle_tasks().expect("settle handoff confirm");
    let handoff_q = handoff_slot.borrow().clone().expect("handoff answer");
    assert!(!handoff_q.is_settled());
    assert!(runtime.texts().iter().any(|t| t == "Handoff Q?"));
    // 完成 handoff_q 并卸载次宿主后，注册表才进入无宿主状态。
    let cancel_id = runtime
        .presentation()
        .expect("snapshot")
        .find_label("Cancel")
        .expect("Cancel")
        .id();
    press_pointer(&mut runtime, cancel_id, PointerType::Mouse);
    assert_eq!(handoff_q.confirmed(), Some(false));
    runtime
        .click_label("Drop Secondary")
        .expect("drop secondary");
    assert!(!registry.has_host());
}

#[test]
fn overlay_host_mount_attach_reentry_handoff_live_confirm_toast_and_nested_subscription_drop() {
    use std::cell::Cell;
    use zenui::ui::OverlaySubscription;

    // 1. 挂载前注册的 attach 订阅者在 `<OverlayHost>` 挂载通知内同步调用 confirm 与 toast：
    //    toast 必须返回 Some(ToastId)，挂载零错误，且 confirm 与 toast 首帧均可见。
    let attach_reg = OverlayRegistry::new();
    let mounted_toast_id = Rc::new(Cell::new(None));
    let mounted_confirm: Rc<RefCell<Option<ConfirmAnswer>>> = Rc::new(RefCell::new(None));
    let fired = Rc::new(Cell::new(false));
    let _attach_sub = attach_reg.subscribe({
        let reg = attach_reg.clone();
        let toast_slot = Rc::clone(&mounted_toast_id);
        let confirm_slot = Rc::clone(&mounted_confirm);
        let fired = Rc::clone(&fired);
        move || {
            if reg.has_host() && !fired.replace(true) {
                let ans = reg.confirm(ConfirmRequest::new("Mounted Q?", "From attach listener"));
                let tid = reg.toast(ToastRequest::new("Mounted toast"));
                *confirm_slot.borrow_mut() = Some(ans);
                toast_slot.set(tid);
            }
        }
    });

    let mut attach_rt = Runtime::with_clock(FakeClock::new());
    attach_rt
        .mount({
            let reg = attach_reg.clone();
            move || view! { <OverlayHost registry={reg} /> }
        })
        .expect("mount host with reentrant attach listener");
    assert!(
        mounted_toast_id.get().is_some(),
        "toast() inside attach subscriber must return Some(ToastId)"
    );
    assert!(
        mounted_confirm
            .borrow()
            .as_ref()
            .is_some_and(|a| !a.is_settled())
    );
    assert!(attach_rt.texts().iter().any(|t| t == "Mounted Q?"));
    assert!(attach_rt.texts().iter().any(|t| t == "Mounted toast"));
    assert!(attach_reg.take_diagnostics().is_empty());

    // 2. 活动 confirm 打开期间卸载主宿主并交接给次宿主：
    //    卸载回合零错误，dispatch_tick 后活动 confirm 在次宿主上保持存活且可见，随后 toast 亦可见。
    let handoff_reg = OverlayRegistry::new();
    let show_primary_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let mut rt = Runtime::with_clock(FakeClock::new());
    rt.mount({
        let reg = handoff_reg.clone();
        let slot = Rc::clone(&show_primary_slot);
        move || {
            let show_primary = signal(true);
            *slot.borrow_mut() = Some(show_primary);
            let reg_p = reg.clone();
            let reg_s = reg.clone();
            let primary = {
                let reg = reg_p.clone();
                move || {
                    let reg = reg.clone();
                    zenui::view::ChildrenFactory::from(move || {
                        let reg = reg.clone();
                        view! { <OverlayHost registry={reg} /> }
                    })
                }
            };
            view! {
                <view>
                    <Show when={show_primary}>{primary()}</Show>
                    <OverlayHost registry={reg_s} />
                </view>
            }
        }
    })
    .expect("mount dual hosts for live handoff");

    let scope = rt.task_scope();
    let live_answer: Rc<RefCell<Option<ConfirmAnswer>>> = Rc::new(RefCell::new(None));
    let initial_toast_id: Rc<Cell<Option<zenui::ui::behavior::toast::ToastId>>> =
        Rc::new(Cell::new(None));
    let t_open = rt.spawn_task(scope, |_| ()).expect("spawn open");
    rt.task_done(t_open, {
        let reg = handoff_reg.clone();
        let ans = Rc::clone(&live_answer);
        let tid_slot = Rc::clone(&initial_toast_id);
        move |_| {
            *ans.borrow_mut() =
                Some(reg.confirm(ConfirmRequest::new("Survives Handoff?", "Still live")));
            let tid = reg.toast(ToastRequest::new("Initial toast").persistent());
            assert!(tid.is_some());
            tid_slot.set(tid);
            assert!(
                reg.toast(ToastRequest::new("Timed handoff toast").timeout(Duration::from_secs(2)))
                    .is_some()
            );
            Ok(())
        }
    })
    .expect("task open");
    rt.settle_tasks().expect("settle open");
    assert!(rt.texts().iter().any(|t| t == "Survives Handoff?"));
    assert!(rt.texts().iter().any(|t| t == "Initial toast"));
    assert!(rt.texts().iter().any(|t| t == "Timed handoff toast"));
    rt.fake_clock()
        .expect("clock")
        .advance(Duration::from_secs(1));

    // 在 confirm 与 toast 仍存活期间直接卸载主宿主。
    let show_primary = show_primary_slot.borrow().expect("show_primary");
    let t_drop = rt.spawn_task(scope, |_| ()).expect("spawn drop");
    rt.task_done(t_drop, move |_| {
        show_primary.set(false);
        Ok(())
    })
    .expect("task drop");
    let drop_tasks = rt.settle_tasks().expect("settle drop");
    assert_eq!(drop_tasks.delivered, 1);
    assert!(
        drop_tasks.errors().is_empty(),
        "live confirm handoff unmount must not record runtime faults: {:?}",
        drop_tasks.errors()
    );
    assert!(
        !rt.texts().iter().any(|t| t == "Survives Handoff?"),
        "primary host must be unmounted before the secondary host flushes handoff"
    );
    let tick_report = rt.dispatch_tick().expect("flush handoff deadline");
    assert!(
        tick_report.errors().is_empty(),
        "handoff deadline flush must not record runtime faults: {:?}",
        tick_report.errors()
    );
    assert!(handoff_reg.has_host());
    assert!(
        live_answer
            .borrow()
            .as_ref()
            .is_some_and(|a| !a.is_settled()),
        "active confirm must survive primary-to-secondary handoff"
    );
    assert!(
        rt.texts().iter().any(|t| t == "Survives Handoff?"),
        "secondary host must render the handed-off confirm"
    );
    assert!(
        rt.texts().iter().any(|t| t == "Initial toast"),
        "live persistent toast must survive primary-to-secondary handoff"
    );
    assert!(
        rt.texts().iter().any(|t| t == "Timed handoff toast"),
        "live timed toast must survive primary-to-secondary handoff"
    );

    // 交接完成后：用原始 ToastId 仍可关闭存活 toast，且剩余 1s 计时器在次宿主上按时到期。
    let orig_tid = initial_toast_id.get().expect("initial toast id");
    let t_toast = rt
        .spawn_task(scope, |_| ())
        .expect("spawn post-handoff toast");
    rt.task_done(t_toast, {
        let reg = handoff_reg.clone();
        move |_| {
            reg.dismiss_toast(orig_tid);
            assert!(reg.toast(ToastRequest::new("Post handoff toast")).is_some());
            Ok(())
        }
    })
    .expect("task toast");
    rt.settle_tasks().expect("settle toast");
    assert!(!rt.texts().iter().any(|t| t == "Initial toast"));
    assert!(rt.texts().iter().any(|t| t == "Post handoff toast"));
    rt.fake_clock()
        .expect("clock")
        .advance(Duration::from_secs(1));
    rt.dispatch_tick().expect("expire timed handoff toast");
    assert!(
        !rt.texts().iter().any(|t| t == "Timed handoff toast"),
        "handed-off toast timer must continue ticking and auto-dismiss on secondary host"
    );

    // 3. 嵌套退订：一个 OverlaySubscription 的监听闭包捕获的 Drop 守卫在释放时退订另一个订阅，不得借用冲突。
    struct NestedDrop {
        reg: OverlayRegistry,
        other: Rc<RefCell<Option<OverlaySubscription>>>,
        dropped: Rc<Cell<bool>>,
    }
    impl Drop for NestedDrop {
        fn drop(&mut self) {
            let _ = self.reg.has_host();
            if let Some(sub) = self.other.borrow_mut().take() {
                sub.unsubscribe();
            }
            self.dropped.set(true);
        }
    }
    let nested_reg = OverlayRegistry::new();
    let other_slot: Rc<RefCell<Option<OverlaySubscription>>> = Rc::new(RefCell::new(None));
    let other_hits = Rc::new(Cell::new(0usize));
    let dropped = Rc::new(Cell::new(false));
    *other_slot.borrow_mut() = Some(nested_reg.subscribe({
        let hits = Rc::clone(&other_hits);
        move || hits.set(hits.get() + 1)
    }));
    let drop_guard = NestedDrop {
        reg: nested_reg.clone(),
        other: Rc::clone(&other_slot),
        dropped: Rc::clone(&dropped),
    };
    let sub_a = nested_reg.subscribe(move || {
        let _keep = &drop_guard;
    });
    sub_a.unsubscribe();
    assert!(dropped.get());
    let _host = nested_reg.attach_host();
    assert_eq!(other_hits.get(), 0);
}

#[test]
fn overlay_host_attach_dismiss_staged_overflow_and_first_toast_subscriber_order() {
    use std::cell::Cell;
    use zenui::ui::behavior::toast::ToastPriority;
    use zenui::ui::{ToastOptions, ToastPlacement};

    // 1. 附着订阅者内依次入队并淘汰（max_visible = 1，高优先级淘汰普通优先级），再调用 dismiss_toast：
    //    暂存期的淘汰与显式关闭记录均不得丢失，且被淘汰/取消的 toast 挂载后均不得出现。
    let reg = OverlayRegistry::with_toast_options(ToastOptions::new(1, ToastPlacement::default()));
    let fired = Rc::new(Cell::new(false));
    let _sub = reg.subscribe({
        let reg = reg.clone();
        let fired = Rc::clone(&fired);
        move || {
            if reg.has_host() && !fired.replace(true) {
                let _evicted = reg.toast(ToastRequest::new("Staged A").persistent());
                let to_dismiss = reg
                    .toast(
                        ToastRequest::new("Staged B")
                            .priority(ToastPriority::High)
                            .persistent(),
                    )
                    .expect("staged B id");
                reg.dismiss_toast(to_dismiss);
            }
        }
    });
    let mut rt = Runtime::with_clock(FakeClock::new());
    rt.mount({
        let reg = reg.clone();
        move || view! { <OverlayHost registry={reg} /> }
    })
    .expect("mount staged dismiss host");
    assert!(
        !rt.texts()
            .iter()
            .any(|t| t == "Staged A" || t == "Staged B"),
        "evicted and dismissed staged toasts must not appear after mount: {:?}",
        rt.texts()
    );
    let closed_reasons: Vec<ChangeReason> = reg
        .toast_queue()
        .expect("queue ready")
        .take_closed()
        .into_iter()
        .map(|entry| entry.reason())
        .collect();
    assert_eq!(
        closed_reasons,
        vec![ChangeReason::Overflow, ChangeReason::Imperative],
        "staged overflow and dismiss close records must both be preserved"
    );

    // 2. 首次 toast 懒挂载触发订阅者重入调用 `toast(B)` 时：外层 `toast(A)` 必须先于 `B` 入队；
    //    空白标题 toast 返回 `None` 且不挂载 `"Toaster"` 条目。
    let order_reg =
        OverlayRegistry::with_toast_options(ToastOptions::new(1, ToastPlacement::default()));
    let mut order_rt = Runtime::with_clock(FakeClock::new());
    order_rt
        .mount({
            let reg = order_reg.clone();
            move || view! { <OverlayHost registry={reg} /> }
        })
        .expect("mount order host");

    let scope = order_rt.task_scope();
    let t_blank = order_rt.spawn_task(scope, |_| ()).expect("spawn blank");
    order_rt
        .task_done(t_blank, {
            let reg = order_reg.clone();
            move |_| {
                assert!(reg.toast(ToastRequest::new("   ")).is_none());
                Ok(())
            }
        })
        .expect("task blank");
    order_rt.settle_tasks().expect("settle blank");
    assert!(
        order_reg.entries().is_empty(),
        "blank toast must roll back lazy toaster entry"
    );

    let reentered = Rc::new(Cell::new(false));
    let _order_sub = order_reg.subscribe({
        let reg = order_reg.clone();
        let reentered = Rc::clone(&reentered);
        move || {
            if reg
                .entries()
                .iter()
                .any(|e| e.kind == OverlayEntryKind::Toaster)
                && !reentered.replace(true)
            {
                let _ = reg.toast(ToastRequest::new("Subscriber B").persistent());
            }
        }
    });
    let first_id = Rc::new(Cell::new(None));
    let t_first = order_rt.spawn_task(scope, |_| ()).expect("spawn first");
    order_rt
        .task_done(t_first, {
            let reg = order_reg.clone();
            let first_id = Rc::clone(&first_id);
            move |_| {
                first_id.set(reg.toast(ToastRequest::new("Outer A").persistent()));
                Ok(())
            }
        })
        .expect("task first");
    order_rt.settle_tasks().expect("settle first");
    assert!(reentered.get());
    let visible = order_reg.toast_queue().expect("queue").visible();
    assert_eq!(
        visible,
        vec![first_id.get().expect("outer A id")],
        "outer toast(A) must be enqueued before subscriber-triggered toast(B)"
    );
    assert!(order_rt.texts().iter().any(|t| t == "Outer A"));
}

#[test]
fn overlay_host_invalid_confirm_does_not_wedge_queue_and_subscriber_mutations_defer_safely() {
    use std::cell::Cell;

    // 1. 无效的 ConfirmRequest（空标题/空说明/空按钮文案）必须立即结算为 false，绝不卡死 FIFO 队列，
    //    紧随其后的合法确认请求仍能正常挂载与结算。
    let reg = OverlayRegistry::new();
    let mut rt = Runtime::with_clock(FakeClock::new());
    rt.mount({
        let reg = reg.clone();
        move || view! { <OverlayHost registry={reg} /> }
    })
    .expect("mount invalid confirm host");

    let settled_bad = Rc::new(Cell::new(0usize));
    let ans_blank_title: Rc<RefCell<Option<ConfirmAnswer>>> = Rc::new(RefCell::new(None));
    let ans_blank_msg: Rc<RefCell<Option<ConfirmAnswer>>> = Rc::new(RefCell::new(None));
    let ans_blank_btn: Rc<RefCell<Option<ConfirmAnswer>>> = Rc::new(RefCell::new(None));
    let ans_valid: Rc<RefCell<Option<ConfirmAnswer>>> = Rc::new(RefCell::new(None));
    let scope = rt.task_scope();
    let t1 = rt.spawn_task(scope, |_| ()).expect("spawn invalid confirm");
    rt.task_done(t1, {
        let reg = reg.clone();
        let settled_bad = Rc::clone(&settled_bad);
        let ans_blank_title = Rc::clone(&ans_blank_title);
        let ans_blank_msg = Rc::clone(&ans_blank_msg);
        let ans_blank_btn = Rc::clone(&ans_blank_btn);
        let ans_valid = Rc::clone(&ans_valid);
        move |_| {
            let s1 = Rc::clone(&settled_bad);
            *ans_blank_title.borrow_mut() = Some(reg.confirm(
                ConfirmRequest::new("   ", "message").on_settled(move |o| {
                    assert!(!o.confirmed);
                    assert_eq!(o.reason, ChangeReason::Imperative);
                    s1.set(s1.get() + 1);
                }),
            ));
            let s2 = Rc::clone(&settled_bad);
            *ans_blank_msg.borrow_mut() = Some(reg.confirm(
                ConfirmRequest::new("Title", " ").on_settled(move |o| {
                    assert!(!o.confirmed);
                    s2.set(s2.get() + 1);
                }),
            ));
            let s3 = Rc::clone(&settled_bad);
            *ans_blank_btn.borrow_mut() = Some(
                reg.confirm(
                    ConfirmRequest::new("Title", "Body")
                        .confirm_label("  ")
                        .on_settled(move |o| {
                            assert!(!o.confirmed);
                            s3.set(s3.get() + 1);
                        }),
                ),
            );
            *ans_valid.borrow_mut() =
                Some(reg.confirm(ConfirmRequest::new("Valid Question?", "Proceed?")));
            Ok(())
        }
    })
    .expect("task invalid confirm");
    let report = rt.settle_tasks().expect("settle invalid confirm");
    assert!(
        report.errors().is_empty(),
        "invalid confirm must not fail mount: {:?}",
        report.errors()
    );
    assert_eq!(settled_bad.get(), 3);
    assert_eq!(
        ans_blank_title
            .borrow()
            .as_ref()
            .and_then(|a| a.confirmed()),
        Some(false)
    );
    assert_eq!(
        ans_blank_msg.borrow().as_ref().and_then(|a| a.confirmed()),
        Some(false)
    );
    assert_eq!(
        ans_blank_btn.borrow().as_ref().and_then(|a| a.confirmed()),
        Some(false)
    );
    assert!(
        ans_valid.borrow().as_ref().is_some_and(|a| !a.is_settled()),
        "valid confirm after invalid requests must be active"
    );
    assert!(rt.texts().iter().any(|t| t == "Valid Question?"));
    rt.click_label("Confirm").expect("confirm valid");
    assert_eq!(
        ans_valid.borrow().as_ref().and_then(|a| a.confirmed()),
        Some(true)
    );

    // 2. 双宿主场景：主宿主卸载的 `on_cleanup` 订阅者调用 `confirm()` + `toast()` 时，
    //    绝不能触发 runtime 写信号故障，且不会提前清掉 `handoff_pending`；下一 tick 备用宿主
    //    统一落盘渲染两项；次宿主挂载附着订阅者变更主宿主 overlay/toast 同理推迟到合法 turn 落盘。
    let multi_reg = OverlayRegistry::new();
    let show_primary_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let show_secondary_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let mut multi_rt = Runtime::with_clock(FakeClock::new());
    multi_rt
        .mount({
            let reg = multi_reg.clone();
            let p_slot = Rc::clone(&show_primary_slot);
            let s_slot = Rc::clone(&show_secondary_slot);
            move || {
                let show_primary = signal(true);
                let show_secondary = signal(false);
                *p_slot.borrow_mut() = Some(show_primary);
                *s_slot.borrow_mut() = Some(show_secondary);
                let r1 = reg.clone();
                let r2 = reg.clone();
                let primary = {
                    let reg = r1.clone();
                    move || {
                        let reg = reg.clone();
                        zenui::view::ChildrenFactory::from(move || {
                            let reg = reg.clone();
                            view! { <OverlayHost registry={reg} /> }
                        })
                    }
                };
                let secondary = {
                    let reg = r2.clone();
                    move || {
                        let reg = reg.clone();
                        zenui::view::ChildrenFactory::from(move || {
                            let reg = reg.clone();
                            view! { <OverlayHost registry={reg} /> }
                        })
                    }
                };
                view! {
                    <view>
                        <Show when={show_primary}>{primary()}</Show>
                        <Show when={show_secondary}>{secondary()}</Show>
                    </view>
                }
            }
        })
        .expect("mount multi host");

    let mscope = multi_rt.task_scope();
    let initial_tid = Rc::new(Cell::new(None));
    let t_init = multi_rt.spawn_task(mscope, |_| ()).expect("spawn init");
    multi_rt
        .task_done(t_init, {
            let reg = multi_reg.clone();
            let tid = Rc::clone(&initial_tid);
            move |_| {
                tid.set(reg.toast(ToastRequest::new("Primary Toast").persistent()));
                Ok(())
            }
        })
        .expect("task init");
    multi_rt.settle_tasks().expect("settle init");
    assert!(multi_rt.texts().iter().any(|t| t == "Primary Toast"));

    // 2a. 次宿主挂载（Setup/Binding 阶段）的附着订阅者发起 confirm、toast 与 dismiss_toast：
    //     主宿主处于 Ready，期间不得写信号故障，tick 后在主宿主统一生效。
    let attach_fired = Rc::new(Cell::new(false));
    let attach_sub = multi_reg.subscribe({
        let reg = multi_reg.clone();
        let fired = Rc::clone(&attach_fired);
        let initial_tid = Rc::clone(&initial_tid);
        move || {
            if !fired.replace(true) {
                let _ = reg.confirm(ConfirmRequest::new("Attach Confirm?", "From secondary"));
                let _ = reg.toast(ToastRequest::new("Attach Toast").persistent());
                if let Some(id) = initial_tid.get() {
                    reg.dismiss_toast(id);
                }
            }
        }
    });
    let show_secondary = show_secondary_slot.borrow().expect("show_secondary");
    let t_sec = multi_rt.spawn_task(mscope, |_| ()).expect("spawn sec");
    multi_rt
        .task_done(t_sec, move |_| {
            show_secondary.set(true);
            Ok(())
        })
        .expect("task sec");
    let sec_report = multi_rt.settle_tasks().expect("settle sec");
    assert!(
        sec_report.errors().is_empty(),
        "secondary attach subscriber mutating overlays must not cause runtime signal faults: {:?}",
        sec_report.errors()
    );
    assert!(attach_fired.get());
    attach_sub.unsubscribe();

    let tick_attach = multi_rt
        .dispatch_tick()
        .expect("flush secondary attach sync");
    assert!(tick_attach.errors().is_empty());
    assert!(multi_rt.texts().iter().any(|t| t == "Attach Confirm?"));
    assert!(multi_rt.texts().iter().any(|t| t == "Attach Toast"));
    assert!(!multi_rt.texts().iter().any(|t| t == "Primary Toast"));
    multi_rt
        .click_label("Confirm")
        .expect("close attach confirm");

    // 2b. 主宿主卸载（on_cleanup, disposing > 0）的订阅者发起 confirm + toast：
    //     不得产生写信号故障，也不得过早清零 handoff_pending；tick 后次宿主完整渲染两项。
    let detach_fired = Rc::new(Cell::new(false));
    let _detach_sub = multi_reg.subscribe({
        let reg = multi_reg.clone();
        let fired = Rc::clone(&detach_fired);
        move || {
            if !fired.replace(true) {
                let _ = reg.confirm(ConfirmRequest::new("Cleanup Confirm?", "From detach"));
                let _ = reg.toast(ToastRequest::new("Cleanup Toast").persistent());
            }
        }
    });
    let show_primary = show_primary_slot.borrow().expect("show_primary");
    let t_drop = multi_rt.spawn_task(mscope, |_| ()).expect("spawn drop");
    multi_rt
        .task_done(t_drop, move |_| {
            show_primary.set(false);
            Ok(())
        })
        .expect("task drop");
    let drop_report = multi_rt.settle_tasks().expect("settle drop");
    assert!(
        drop_report.errors().is_empty(),
        "primary unmount subscriber mutating overlays must not cause runtime faults: {:?}",
        drop_report.errors()
    );
    assert!(detach_fired.get());

    let tick_handoff = multi_rt.dispatch_tick().expect("flush detach handoff");
    assert!(tick_handoff.errors().is_empty());
    assert!(
        multi_rt.texts().iter().any(|t| t == "Cleanup Confirm?"),
        "secondary host must render confirm requested during primary cleanup"
    );
    assert!(
        multi_rt.texts().iter().any(|t| t == "Cleanup Toast"),
        "secondary host must render toast requested during primary cleanup"
    );
    assert!(
        multi_rt.texts().iter().any(|t| t == "Attach Toast"),
        "existing live toast must also survive handoff alongside cleanup-requested toast"
    );
}

#[test]
fn attach_host_without_overlay_host_reports_no_host_for_toast_and_rolls_back_on_panic() {
    // 1. 仅持有无头 `attach_host()` 守卫而未挂载 `<OverlayHost>` 时，`toast()` 必须记录
    //    `NoHostMounted` 并返回 `None`，不得静默丢弃。
    let reg = OverlayRegistry::new();
    let guard = reg.attach_host();
    assert!(reg.has_host());
    assert!(reg.toast(ToastRequest::new("Headless toast")).is_none());
    assert_eq!(
        reg.take_diagnostics(),
        vec![OverlayDiagnostic {
            kind: OverlayDiagnosticKind::NoHostMounted,
            entry_kind: "toaster",
        }]
    );
    guard.detach();
    assert!(!reg.has_host());

    // 2. 内建 `<OverlayHost>` 与无头 `attach_host()` 并存，卸载最后一个 `<OverlayHost>` 后仅剩无头守卫：
    //    `SharedToastCore` 必须立即停止/解绑、`"Toaster"` 条目被清理，且后续 `toast()` 报告 `NoHostMounted`。
    let transition_reg = OverlayRegistry::new();
    let headless_guard = transition_reg.attach_host();
    let show_host_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let mut rt = Runtime::with_clock(FakeClock::new());
    rt.mount({
        let reg = transition_reg.clone();
        let slot = Rc::clone(&show_host_slot);
        move || {
            let show_host = signal(true);
            *slot.borrow_mut() = Some(show_host);
            let make = {
                let reg = reg.clone();
                move || {
                    let reg = reg.clone();
                    zenui::view::ChildrenFactory::from(move || {
                        let reg = reg.clone();
                        view! { <OverlayHost registry={reg} /> }
                    })
                }
            };
            view! {
                <Show when={show_host}>{make()}</Show>
            }
        }
    })
    .expect("mount overlay host with headless guard");

    let scope = rt.task_scope();
    let t_push = rt.spawn_task(scope, |_| ()).expect("spawn push");
    rt.task_done(t_push, {
        let reg = transition_reg.clone();
        move |_| {
            assert!(
                reg.toast(ToastRequest::new("Before unmount").persistent())
                    .is_some()
            );
            Ok(())
        }
    })
    .expect("task push");
    rt.settle_tasks().expect("settle push");
    let queue_before = transition_reg.toast_queue().expect("queue attached");
    assert!(queue_before.is_attached());

    let show_host = show_host_slot.borrow().expect("show_host");
    let t_unmount = rt.spawn_task(scope, |_| ()).expect("spawn unmount");
    rt.task_done(t_unmount, move |_| {
        show_host.set(false);
        Ok(())
    })
    .expect("task unmount");
    rt.settle_tasks().expect("settle unmount");

    assert!(transition_reg.has_host(), "headless guard still active");
    assert!(
        !queue_before.is_attached(),
        "SharedToastCore must be stopped and detached once the last built-in OverlayHost unmounts"
    );
    assert!(
        !transition_reg
            .entries()
            .iter()
            .any(|e| e.kind == OverlayEntryKind::Toaster),
        "Toaster entry must be cleaned up when the last built-in OverlayHost unmounts"
    );
    assert!(
        transition_reg
            .toast(ToastRequest::new("After unmount"))
            .is_none()
    );
    assert_eq!(
        transition_reg.take_diagnostics(),
        vec![OverlayDiagnostic {
            kind: OverlayDiagnosticKind::NoHostMounted,
            entry_kind: "toaster",
        }]
    );
    headless_guard.detach();

    // 3. `attach_host()` 的订阅回调先发起带 `on_settled` 的 `confirm()` 再 panic：
    //    回滚时必须记录 `HostUnmountedDuringConfirm`、结算答案、执行 `on_settled`，
    //    并向存活监听器补发回滚后的无宿主/空条目状态通知。
    use std::cell::Cell;
    let panic_reg = OverlayRegistry::new();
    let rollback_settled = Rc::new(Cell::new(false));
    let observed_states: Rc<RefCell<Vec<(bool, usize)>>> = Rc::new(RefCell::new(Vec::new()));
    let observer_sub = panic_reg.subscribe({
        let reg = panic_reg.clone();
        let states = Rc::clone(&observed_states);
        move || {
            states
                .borrow_mut()
                .push((reg.has_host(), reg.entries().len()));
        }
    });
    let sub = panic_reg.subscribe({
        let reg = panic_reg.clone();
        let rollback_settled = Rc::clone(&rollback_settled);
        move || {
            if !reg.has_host() {
                return;
            }
            let flag = Rc::clone(&rollback_settled);
            let _ = reg.confirm(
                ConfirmRequest::new("In attach?", "Rollback settles").on_settled(move |o| {
                    assert!(!o.confirmed);
                    assert_eq!(o.reason, ChangeReason::Unmount);
                    flag.set(true);
                }),
            );
            panic!("attach_host listener panic");
        }
    });
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _guard = panic_reg.attach_host();
    }));
    assert!(panicked.is_err());
    sub.unsubscribe();
    observer_sub.unsubscribe();
    assert!(!panic_reg.has_host());
    assert!(rollback_settled.get());
    assert_eq!(
        observed_states.borrow().last().copied(),
        Some((false, 0)),
        "AttachHostRollback must notify surviving listeners after reverting hosts and confirms"
    );
    assert_eq!(
        panic_reg.take_diagnostics(),
        vec![OverlayDiagnostic {
            kind: OverlayDiagnosticKind::HostUnmountedDuringConfirm,
            entry_kind: "confirm",
        }]
    );

    // 4. 两条待确认项在最后一个宿主卸载时，第一条 `on_settled` panic 也不得跳过第二条 `on_settled`。
    let iso_reg = OverlayRegistry::new();
    let iso_guard = iso_reg.attach_host();
    let second_ran = Rc::new(Cell::new(false));
    let _c1 = iso_reg.confirm(
        ConfirmRequest::new("First?", "Panics").on_settled(|_| panic!("first confirm cb panic")),
    );
    let _c2 = iso_reg.confirm(ConfirmRequest::new("Second?", "Must run").on_settled({
        let second_ran = Rc::clone(&second_ran);
        move |o| {
            assert!(!o.confirmed);
            assert_eq!(o.reason, ChangeReason::Unmount);
            second_ran.set(true);
        }
    }));
    let detach_panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        iso_guard.detach();
    }));
    assert!(detach_panic.is_err());
    assert!(
        second_ran.get(),
        "second confirm on_settled callback must still run when first panics"
    );
}

#[test]
fn hosted_confirm_settles_with_window_hidden_when_host_window_hides() {
    let reg = OverlayRegistry::new();
    let mut rt = Runtime::with_clock(FakeClock::new());
    rt.declare_windows({
        let reg = reg.clone();
        move |catalog| {
            let reg = reg.clone();
            catalog.window(WindowSpec::new("main").primary(), move |_| {
                let reg = reg.clone();
                view! { <OverlayHost registry={reg} /> }
            })?;
            Ok(())
        }
    })
    .expect("declare overlay host window");
    let window = rt.show("main").expect("show overlay host window");

    let settled_outcome: Rc<RefCell<Option<ConfirmOutcome>>> = Rc::new(RefCell::new(None));
    let answer_slot: Rc<RefCell<Option<ConfirmAnswer>>> = Rc::new(RefCell::new(None));
    let scope = rt.task_scope();
    let t = rt.spawn_task(scope, |_| ()).expect("spawn confirm");
    rt.task_done(t, {
        let reg = reg.clone();
        let settled_outcome = Rc::clone(&settled_outcome);
        let answer_slot = Rc::clone(&answer_slot);
        move |_| {
            let out = Rc::clone(&settled_outcome);
            let answer = reg.confirm(
                ConfirmRequest::new("Hide Window?", "Pending confirmation").on_settled(
                    move |outcome| {
                        *out.borrow_mut() = Some(outcome);
                    },
                ),
            );
            *answer_slot.borrow_mut() = Some(answer);
            Ok(())
        }
    })
    .expect("task confirm");
    rt.settle_tasks().expect("settle confirm");
    assert!(
        answer_slot
            .borrow()
            .as_ref()
            .is_some_and(|a| !a.is_settled()),
        "confirm must stay active while window is visible"
    );

    rt.hide(window).expect("hide overlay host window");

    let expected = ConfirmOutcome {
        confirmed: false,
        reason: ChangeReason::WindowHidden,
        source: ChangeSource::Programmatic,
    };
    assert_eq!(
        answer_slot.borrow().as_ref().and_then(|a| a.outcome()),
        Some(expected)
    );
    assert_eq!(*settled_outcome.borrow(), Some(expected));
    assert!(
        reg.entries().is_empty(),
        "confirm entry must be removed after WindowHidden settlement"
    );
}

#[test]
fn overlay_host_rejects_concurrent_cross_runtime_mount_and_allows_reuse_after_unmount() {
    let reg = OverlayRegistry::new();
    let clock_a = FakeClock::new();
    let mut rt_a = Runtime::with_clock(clock_a);
    let show_a_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    rt_a.mount({
        let reg = reg.clone();
        let slot = Rc::clone(&show_a_slot);
        move || {
            let show_a = signal(true);
            *slot.borrow_mut() = Some(show_a);
            let make = {
                let reg = reg.clone();
                move || {
                    let reg = reg.clone();
                    zenui::view::ChildrenFactory::from(move || {
                        let reg = reg.clone();
                        view! { <OverlayHost registry={reg} /> }
                    })
                }
            };
            view! {
                <Show when={show_a}>{make()}</Show>
            }
        }
    })
    .expect("mount primary OverlayHost on Runtime A");

    // 1. 跨不同 Runtime 并发挂载同一 OverlayRegistry 必须显式返回挂载错误，防止备用宿主误用旧时钟。
    let clock_b = FakeClock::new();
    let mut rt_b = Runtime::with_clock(clock_b.clone());
    let cross_mount = rt_b.mount({
        let reg = reg.clone();
        move || view! { <OverlayHost registry={reg} /> }
    });
    assert!(
        cross_mount.is_err(),
        "concurrent mount of shared OverlayRegistry across two Runtimes must be rejected"
    );

    // 2. Runtime A 的宿主卸载后，同一注册表可在 Runtime B 上干净挂载并使用 Runtime B 的时钟驱动 toast 到期。
    let show_a = show_a_slot.borrow().expect("show_a");
    let scope_a = rt_a.task_scope();
    let t_unmount = rt_a.spawn_task(scope_a, |_| ()).expect("spawn unmount A");
    rt_a.task_done(t_unmount, move |_| {
        show_a.set(false);
        Ok(())
    })
    .expect("task unmount A");
    rt_a.settle_tasks().expect("settle unmount A");
    assert!(!reg.has_host());

    rt_b.mount({
        let reg = reg.clone();
        move || view! { <OverlayHost registry={reg} /> }
    })
    .expect("mount OverlayHost on Runtime B after Runtime A unmounted");
    let scope_b = rt_b.task_scope();
    let t_toast = rt_b.spawn_task(scope_b, |_| ()).expect("spawn toast B");
    rt_b.task_done(t_toast, {
        let reg = reg.clone();
        move |_| {
            assert!(
                reg.toast(ToastRequest::new("Runtime B Toast").timeout(Duration::from_secs(5)))
                    .is_some()
            );
            Ok(())
        }
    })
    .expect("task toast B");
    rt_b.settle_tasks().expect("settle toast B");
    assert!(rt_b.texts().iter().any(|t| t == "Runtime B Toast"));

    clock_b.advance(Duration::from_secs(5));
    rt_b.dispatch_tick().expect("tick Runtime B");
    assert!(
        !rt_b.texts().iter().any(|t| t == "Runtime B Toast"),
        "toast on Runtime B must expire using Runtime B's own clock"
    );

    // 3. 显式 `unmount(toaster_id)` 必须清空存活与排队 toast，重新推入新 toast 时不得复活旧条目。
    let t_push_old = rt_b.spawn_task(scope_b, |_| ()).expect("spawn old toasts");
    rt_b.task_done(t_push_old, {
        let reg = reg.clone();
        move |_| {
            assert!(
                reg.toast(ToastRequest::new("Stale Toast 1").persistent())
                    .is_some()
            );
            assert!(
                reg.toast(ToastRequest::new("Stale Toast 2").persistent())
                    .is_some()
            );
            let toaster_id = reg
                .entries()
                .into_iter()
                .find(|entry| entry.kind == OverlayEntryKind::Toaster)
                .expect("toaster entry")
                .id;
            assert!(reg.unmount(toaster_id));
            Ok(())
        }
    })
    .expect("task unmount toaster");
    rt_b.settle_tasks().expect("settle unmount toaster");
    assert!(!rt_b.texts().iter().any(|t| t.starts_with("Stale Toast")));

    let t_push_new = rt_b.spawn_task(scope_b, |_| ()).expect("spawn fresh toast");
    rt_b.task_done(t_push_new, {
        let reg = reg.clone();
        move |_| {
            assert!(
                reg.toast(ToastRequest::new("Fresh Toast").persistent())
                    .is_some()
            );
            Ok(())
        }
    })
    .expect("task fresh toast");
    rt_b.settle_tasks().expect("settle fresh toast");
    assert!(rt_b.texts().iter().any(|t| t == "Fresh Toast"));
    assert!(
        !rt_b.texts().iter().any(|t| t.starts_with("Stale Toast")),
        "unmounting toaster entry must clear prior live/queued toasts without resurrecting them"
    );
}

#[test]
fn overlay_registry_headless_host_reads_and_settles_confirm_queue() {
    let reg = OverlayRegistry::new();
    let _host_guard = reg.attach_host();
    assert!(reg.has_host());
    assert!(reg.active_confirm().is_none());

    let q1 = reg.confirm(ConfirmRequest::new("Delete item", "This cannot be undone."));
    let q2 = reg.confirm(ConfirmRequest::new("Archive project", "Move to archive?"));

    let (id1, req1) = reg.active_confirm().expect("first confirm active");
    assert_eq!(req1.title(), "Delete item");
    assert_eq!(req1.message(), "This cannot be undone.");
    assert_eq!(reg.entries().len(), 1);
    assert_eq!(reg.entries()[0].id, id1);

    // 未知/非当前活动条目结算返回 false，不改变队列。
    let other_id = reg.mount(OverlayEntryKind::Custom("custom"), "custom");
    assert!(!reg.settle_confirm(
        other_id,
        ConfirmOutcome {
            confirmed: true,
            reason: ChangeReason::Press,
            source: ChangeSource::Mouse,
        }
    ));
    assert!(q1.outcome().is_none());
    assert!(reg.unmount(other_id));

    // 自定义无头宿主以 `confirmed: true` 结算 q1，并自动推进 FIFO 到 q2。
    let outcome1 = ConfirmOutcome {
        confirmed: true,
        reason: ChangeReason::Press,
        source: ChangeSource::Mouse,
    };
    assert!(reg.settle_confirm(id1, outcome1));
    assert_eq!(q1.outcome(), Some(outcome1));
    // 重复结算陈旧条目幂等返回 false。
    assert!(!reg.settle_confirm(id1, outcome1));

    let (id2, req2) = reg.active_confirm().expect("second confirm promoted");
    assert_ne!(id2, id1);
    assert_eq!(req2.title(), "Archive project");
    assert_eq!(req2.message(), "Move to archive?");

    let outcome2 = ConfirmOutcome {
        confirmed: false,
        reason: ChangeReason::EscapeKey,
        source: ChangeSource::Keyboard,
    };
    assert!(reg.settle_confirm(id2, outcome2));
    assert_eq!(q2.outcome(), Some(outcome2));
    assert!(reg.active_confirm().is_none());
    assert!(reg.entries().is_empty());
}

#[test]
fn confirm_on_settled_panic_still_notifies_registry_listeners_across_settlement_paths() {
    use std::cell::Cell;

    // 1. `settle_confirm` 路径：`on_settled` panic 时仍须通知注册表监听器再恢复 panic。
    let reg_settle = OverlayRegistry::new();
    let _guard_settle = reg_settle.attach_host();
    let settle_hits = Rc::new(Cell::new(0usize));
    let _sub_settle = reg_settle.subscribe({
        let hits = Rc::clone(&settle_hits);
        move || hits.set(hits.get() + 1)
    });
    let _answer_settle = reg_settle.confirm(
        ConfirmRequest::new("Settle panic?", "Body").on_settled(|_| panic!("settle cb panic")),
    );
    let (entry_settle, _) = reg_settle.active_confirm().expect("active settle confirm");
    let hits_before_settle = settle_hits.get();
    let res_settle = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = reg_settle.settle_confirm(
            entry_settle,
            ConfirmOutcome {
                confirmed: true,
                reason: ChangeReason::Press,
                source: ChangeSource::Mouse,
            },
        );
    }));
    assert!(res_settle.is_err());
    assert!(
        settle_hits.get() > hits_before_settle,
        "registry listeners must still be notified when settle_confirm on_settled panics"
    );

    // 2. `unmount` 路径：`on_settled` panic 时仍须通知注册表监听器再恢复 panic。
    let reg_unmount = OverlayRegistry::new();
    let _guard_unmount = reg_unmount.attach_host();
    let unmount_hits = Rc::new(Cell::new(0usize));
    let _sub_unmount = reg_unmount.subscribe({
        let hits = Rc::clone(&unmount_hits);
        move || hits.set(hits.get() + 1)
    });
    let _answer_unmount = reg_unmount.confirm(
        ConfirmRequest::new("Unmount panic?", "Body").on_settled(|_| panic!("unmount cb panic")),
    );
    let (entry_unmount, _) = reg_unmount
        .active_confirm()
        .expect("active unmount confirm");
    let hits_before_unmount = unmount_hits.get();
    let res_unmount = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = reg_unmount.unmount(entry_unmount);
    }));
    assert!(res_unmount.is_err());
    assert!(
        unmount_hits.get() > hits_before_unmount,
        "registry listeners must still be notified when unmount on_settled panics"
    );

    // 3. 最后一个宿主卸载（`detach`）路径：`on_settled` panic 时仍须通知注册表监听器再恢复 panic。
    let reg_detach = OverlayRegistry::new();
    let guard_detach = reg_detach.attach_host();
    let detach_hits = Rc::new(Cell::new(0usize));
    let _sub_detach = reg_detach.subscribe({
        let hits = Rc::clone(&detach_hits);
        move || hits.set(hits.get() + 1)
    });
    let _answer_detach = reg_detach.confirm(
        ConfirmRequest::new("Detach panic?", "Body").on_settled(|_| panic!("detach cb panic")),
    );
    let hits_before_detach = detach_hits.get();
    let res_detach = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        guard_detach.detach();
    }));
    assert!(res_detach.is_err());
    assert!(
        detach_hits.get() > hits_before_detach,
        "registry listeners must still be notified when last-host detach on_settled panics"
    );

    // 4. 监听器隔离：首个监听器在结算通知内 panic 时，后续监听器仍必须收到通知。
    let reg_listener = OverlayRegistry::new();
    let _guard_listener = reg_listener.attach_host();
    let _answer_listener = reg_listener.confirm(ConfirmRequest::new("Listener panic?", "Body"));
    let (entry_listener, _) = reg_listener
        .active_confirm()
        .expect("active listener confirm");
    let second_listener_hits = Rc::new(Cell::new(0usize));
    let _panicking_sub = reg_listener.subscribe(|| panic!("first listener panic"));
    let _second_sub = reg_listener.subscribe({
        let hits = Rc::clone(&second_listener_hits);
        move || hits.set(hits.get() + 1)
    });
    let res_listener = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = reg_listener.settle_confirm(
            entry_listener,
            ConfirmOutcome {
                confirmed: true,
                reason: ChangeReason::Press,
                source: ChangeSource::Mouse,
            },
        );
    }));
    assert!(res_listener.is_err());
    assert_eq!(
        second_listener_hits.get(),
        1,
        "later registry listeners must still run when an earlier listener panics"
    );

    // 5. `mount` 与 `confirm` 路径的监听器同样逐条隔离 panic，不跳过后续监听器。
    let reg_mount_iso = OverlayRegistry::new();
    let _guard_mount_iso = reg_mount_iso.attach_host();
    let mount_second_hits = Rc::new(Cell::new(0usize));
    let _mount_panic_sub = reg_mount_iso.subscribe(|| panic!("mount listener panic"));
    let _mount_second_sub = reg_mount_iso.subscribe({
        let hits = Rc::clone(&mount_second_hits);
        move || hits.set(hits.get() + 1)
    });
    let res_mount = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = reg_mount_iso.mount(OverlayEntryKind::Custom("iso"), "iso");
    }));
    assert!(res_mount.is_err());
    assert_eq!(
        mount_second_hits.get(),
        1,
        "mount() must still notify later listeners when an earlier listener panics"
    );
    let res_confirm = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = reg_mount_iso.confirm(ConfirmRequest::new("Confirm iso?", "Body"));
    }));
    assert!(res_confirm.is_err());
    assert_eq!(
        mount_second_hits.get(),
        2,
        "confirm() must still notify later listeners when an earlier listener panics"
    );
}
