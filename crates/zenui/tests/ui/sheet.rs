//! Sheet 与 Drawer 的公共规范路径测试。
//!
//! 组件实现留在内部 crate；本 harness 只经 facade 的 `zenui::ui` 与默认宏根
//! 验证组件可挂载、可打开、可关闭，避免内部路径泄漏到应用侧。

#![allow(unused_braces)]

use std::cell::RefCell;
use std::rc::Rc;

use zenui::prelude::*;
use zenui::presentation::SnapshotAttr;
use zenui::style::Property;
use zenui::ui::behavior::kernel::{ChangeDetails, ChangeReason, ChangeSource};
use zenui::ui::{Drawer, Sheet, SheetController, SheetOpen, SheetOptions, SheetSide};

fn overlay_open(runtime: &Runtime) -> Option<bool> {
    runtime
        .presentation()
        .expect("snapshot")
        .elements()
        .find(|element| element.tag() == "overlay")
        .and_then(|element| element.attr("open"))
        .and_then(SnapshotAttr::as_bool)
}

fn panel_attr(runtime: &Runtime, name: &str) -> Option<String> {
    runtime
        .presentation()
        .expect("snapshot")
        .elements()
        .find(|element| element.attr("slide-from").is_some())
        .and_then(|element| element.attr(name))
        .and_then(SnapshotAttr::as_text)
        .map(str::to_owned)
}

#[test]
fn a_sheet_mounts_and_opens_through_the_public_component_path() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let controller = SheetController::new(
                SheetOptions::default()
                    .side(SheetSide::End)
                    .size(Length::em(20.0)),
            )?;
            let open = controller.clone();
            let close = controller.clone();
            view! {
                <view>
                    <button aria:label="Open" on:click={move || open.open()}>"Open"</button>
                    <Sheet
                        title="Filters"
                        description="The public path mounts the modal edge panel."
                        controller={controller}
                    >
                        <button aria:label="Close" on:click={move || close.close()}>"Close"</button>
                    </Sheet>
                </view>
            }
        })
        .expect("mount sheet");
    assert_eq!(overlay_open(&runtime), Some(false));
    runtime.click_label("Open").expect("open");
    assert_eq!(overlay_open(&runtime), Some(true));
    assert!(
        runtime
            .texts()
            .iter()
            .any(|text| text == "The public path mounts the modal edge panel.")
    );
    assert_eq!(panel_attr(&runtime, "slide-from").as_deref(), Some("end"));
    runtime.click_label("Close").expect("close");
    assert_eq!(overlay_open(&runtime), Some(false));
}

#[test]
fn a_drawer_opens_non_modally_through_the_public_component_path() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let controller = SheetController::new(
                SheetOptions::drawer()
                    .side(SheetSide::Start)
                    .size(Length::px(240.0)),
            )?;
            let open = controller.clone();
            view! {
                <view>
                    <button aria:label="Open" on:click={move || open.open()}>"Open"</button>
                    <Drawer
                        title="Navigation"
                        description=""
                        controller={controller}
                    >
                        <text>"Links"</text>
                    </Drawer>
                </view>
            }
        })
        .expect("mount drawer");
    runtime.click_label("Open").expect("open");
    assert_eq!(overlay_open(&runtime), Some(true));
    let snapshot = runtime.presentation().expect("snapshot");
    let frame = snapshot
        .elements()
        .find(|element| element.tag() == "overlay")
        .expect("the drawer frame");
    assert_eq!(
        frame
            .attr("hit-transparent")
            .and_then(SnapshotAttr::as_bool),
        Some(true)
    );
    let panel = snapshot
        .elements()
        .find(|element| element.attr("slide-from").is_some())
        .expect("the drawer panel");
    assert_eq!(
        panel.attr("slide-from").and_then(SnapshotAttr::as_text),
        Some("start")
    );
}

type SeenOpen = Rc<RefCell<Vec<(bool, ChangeReason, ChangeSource)>>>;

fn backdrop_id(runtime: &Runtime) -> NodeId {
    runtime
        .presentation()
        .expect("snapshot")
        .elements()
        .find(|element| {
            element.styles().iter().any(|declaration| {
                declaration.property() == Property::Background
                    && matches!(
                        declaration.value(),
                        zenui::style::StyleValue::Color(zenui::style::Color::Token(
                            zenui::style::token::ColorToken::Overlay
                        ))
                    )
            })
        })
        .expect("sheet backdrop")
        .id()
}

fn pointer_down(runtime: &mut Runtime, node: NodeId, pointer_type: PointerType) {
    let rect = Rect::new(0.0, 0.0, 200.0, 200.0);
    let path = HitPath::new(vec![HitLevel::new(node, rect)]);
    runtime
        .dispatch_pointer(
            PointerInput::new(
                PointerEventKind::Down,
                1,
                pointer_type,
                Point::new(10.0, 10.0),
            )
            .with_button(Some(MouseButton::Primary))
            .with_buttons(PointerButtons::new(true, false, false))
            .with_hit_path(Some(path)),
        )
        .expect("pointer down");
}

#[test]
fn sheet_and_drawer_open_change_deliver_reason_and_source() {
    for (pointer_type, expected_pointer) in [
        (PointerType::Mouse, ChangeSource::Mouse),
        (PointerType::Touch, ChangeSource::Touch),
        (PointerType::Pen, ChangeSource::Pen),
    ] {
        let seen: SeenOpen = Rc::new(RefCell::new(Vec::new()));
        let record = Rc::clone(&seen);
        let mut runtime = Runtime::with_clock(FakeClock::new());
        runtime
            .mount(move || {
                let controller = SheetController::new(SheetOptions::default().on_open_change(
                    move |open: bool, details: ChangeDetails| {
                        record
                            .borrow_mut()
                            .push((open, details.reason(), details.source()));
                    },
                ))?;
                let open_btn = controller.clone();
                let close_part = controller.clone();
                view! {
                    <view>
                        <button aria:label="Open" on:click={move || open_btn.open()}>"Open"</button>
                        <Sheet title="Filters" description="" controller={controller}>
                            <button aria:label="Dismiss part" on:click={move || close_part.close_pressed()}>"X"</button>
                        </Sheet>
                    </view>
                }
            })
            .expect("mount sheet");

        runtime.click_label("Open").expect("open");
        let backdrop = backdrop_id(&runtime);
        pointer_down(&mut runtime, backdrop, pointer_type);
        assert_eq!(overlay_open(&runtime), Some(false));

        runtime.click_label("Open").expect("reopen");
        let focused = runtime
            .presentation()
            .expect("snapshot")
            .focus()
            .expect("panel focus");
        runtime
            .dispatch_intent(Intent::keydown_with(
                focused,
                Key::Escape,
                Code::Other(0),
                Modifiers::new(false, false, false, false),
                false,
            ))
            .expect("escape");

        runtime.click_label("Open").expect("reopen");
        runtime.click_label("Dismiss part").expect("close part");

        assert_eq!(
            *seen.borrow(),
            vec![
                (true, ChangeReason::Imperative, ChangeSource::Programmatic),
                (false, ChangeReason::OutsidePress, expected_pointer),
                (true, ChangeReason::Imperative, ChangeSource::Programmatic),
                (false, ChangeReason::EscapeKey, ChangeSource::Keyboard),
                (true, ChangeReason::Imperative, ChangeSource::Programmatic),
                (false, ChangeReason::ClosePress, ChangeSource::Programmatic),
            ]
        );
    }

    // Drawer（非模态）同样在打开/关闭回调上报告详情与取消语义。
    let drawer_seen: SeenOpen = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&drawer_seen);
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let controller = SheetController::new(SheetOptions::drawer().on_open_change(
                move |open: bool, details: ChangeDetails| {
                    record
                        .borrow_mut()
                        .push((open, details.reason(), details.source()));
                    if !open {
                        details.cancel();
                    }
                },
            ))?;
            let open_btn = controller.clone();
            let close_btn = controller.clone();
            view! {
                <view>
                    <button aria:label="Open" on:click={move || open_btn.open()}>"Open"</button>
                    <Drawer title="Nav" description="" controller={controller}>
                        <button aria:label="Close" on:click={move || close_btn.close()}>"Close"</button>
                    </Drawer>
                </view>
            }
        })
        .expect("mount drawer");

    runtime.click_label("Open").expect("open drawer");
    assert_eq!(overlay_open(&runtime), Some(true));
    runtime.click_label("Close").expect("canceled close");
    assert_eq!(
        overlay_open(&runtime),
        Some(true),
        "cancel keeps the uncontrolled drawer open"
    );
    assert_eq!(
        *drawer_seen.borrow(),
        vec![
            (true, ChangeReason::Imperative, ChangeSource::Programmatic),
            (false, ChangeReason::Imperative, ChangeSource::Programmatic),
        ]
    );
}

#[test]
fn sheet_cancel_withdraws_only_that_controlled_proposal() {
    let seen: SeenOpen = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&seen);
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let open = signal(false);
            let controller = SheetController::new(
                SheetOptions::default()
                    .open(SheetOpen::Controlled(open))
                    .on_open_change(move |value: bool, details: ChangeDetails| {
                        record
                            .borrow_mut()
                            .push((value, details.reason(), details.source()));
                        details.cancel();
                    }),
            )?;
            let request = controller.clone();
            view! {
                <view>
                    <button aria:label="Request" on:click={move || request.open()}>"Request"</button>
                    <button aria:label="Force" on:click={move || open.set(true)}>"Force"</button>
                    <Sheet title="Controlled" description="" controller={controller}>
                        <text>"Body"</text>
                    </Sheet>
                </view>
            }
        })
        .expect("mount controlled sheet");

    runtime.click_label("Request").expect("first");
    runtime.click_label("Request").expect("second");
    assert_eq!(overlay_open(&runtime), Some(false));
    assert_eq!(seen.borrow().len(), 2);

    runtime.click_label("Force").expect("parent write");
    runtime.settle_observations().expect("settle observations");
    assert_eq!(overlay_open(&runtime), Some(true));
    assert_eq!(seen.borrow().len(), 2);
}

#[test]
fn controlled_sheet_presyncs_before_close_and_aborts_on_subscriber_preemption() {
    use std::cell::Cell;

    let ctrl_slot: Rc<RefCell<Option<SheetController>>> = Rc::new(RefCell::new(None));
    let sig_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let seen: Rc<RefCell<Vec<(bool, ChangeReason)>>> = Rc::new(RefCell::new(Vec::new()));
    let veto_open = Rc::new(Cell::new(false));
    let mut rt = Runtime::with_clock(FakeClock::new());
    rt.mount({
        let ctrl_slot = Rc::clone(&ctrl_slot);
        let sig_slot = Rc::clone(&sig_slot);
        let seen = Rc::clone(&seen);
        let veto_open = Rc::clone(&veto_open);
        move || {
            let open_sig = signal(false);
            *sig_slot.borrow_mut() = Some(open_sig);
            let holder = Rc::clone(&ctrl_slot);
            let seen_cb = Rc::clone(&seen);
            let veto_cb = Rc::clone(&veto_open);
            let ctrl = SheetController::new(
                SheetOptions::default()
                    .open(SheetOpen::Controlled(open_sig))
                    .on_open_change(move |open: bool, details: ChangeDetails| {
                        seen_cb.borrow_mut().push((open, details.reason()));
                        open_sig.set(open);
                        if open
                            && veto_cb.get()
                            && let Some(c) = holder.borrow().as_ref()
                        {
                            c.close();
                        }
                    }),
            )?;
            *ctrl_slot.borrow_mut() = Some(ctrl.clone());
            view! {
                <Sheet title="SyncSheet" description="" controller={ctrl}>
                    <text>"Body"</text>
                </Sheet>
            }
        }
    })
    .expect("mount controlled sheet");

    let ctrl = ctrl_slot.borrow().clone().expect("sheet controller");
    let open_sig = sig_slot.borrow().expect("open_sig");
    let scope = rt.task_scope();

    let t1 = rt.spawn_task(scope, |_| ()).expect("spawn 1a");
    rt.task_done(t1, {
        let c = ctrl.clone();
        move |_| {
            open_sig.set(true);
            c.close();
            assert!(!open_sig.get());
            Ok(())
        }
    })
    .expect("task 1a");
    rt.settle_tasks().expect("settle 1a");
    rt.settle_observations().expect("obs 1a");
    assert!(!ctrl.is_open());
    assert_eq!(*seen.borrow(), vec![(false, ChangeReason::Imperative)]);

    seen.borrow_mut().clear();
    veto_open.set(true);
    let t2 = rt.spawn_task(scope, |_| ()).expect("spawn 1b");
    rt.task_done(t2, {
        let c = ctrl.clone();
        move |_| {
            c.open();
            assert!(!open_sig.get());
            Ok(())
        }
    })
    .expect("task 1b");
    rt.settle_tasks().expect("settle 1b");
    rt.settle_observations().expect("obs 1b");
    assert!(!ctrl.is_open());
    assert_eq!(
        *seen.borrow(),
        vec![
            (true, ChangeReason::Imperative),
            (false, ChangeReason::Imperative),
        ]
    );

    // 订阅者于 `outside_press()` 预同步通知内执行 `close() -> open()` 抢占外层事件。
    veto_open.set(false);
    seen.borrow_mut().clear();
    let sub_fired = Rc::new(Cell::new(false));
    let _sub = ctrl.subscribe({
        let c = ctrl.clone();
        let fired = Rc::clone(&sub_fired);
        move || {
            if c.is_open() && !fired.replace(true) {
                c.close();
                c.open();
            }
        }
    });
    let t3 = rt.spawn_task(scope, |_| ()).expect("spawn 2");
    rt.task_done(t3, {
        let c = ctrl.clone();
        move |_| {
            open_sig.set(true);
            c.outside_press();
            assert!(open_sig.get());
            Ok(())
        }
    })
    .expect("task 2");
    rt.settle_tasks().expect("settle 2");
    rt.settle_observations().expect("obs 2");
    assert!(sub_fired.get());
    assert!(ctrl.is_open());
    assert_eq!(
        *seen.borrow(),
        vec![
            (false, ChangeReason::Imperative),
            (true, ChangeReason::Imperative),
        ]
    );
}

#[test]
fn controlled_sheet_async_close_preserves_dismiss_reason_and_retries_on_refusal() {
    let ctrl_slot: Rc<RefCell<Option<SheetController>>> = Rc::new(RefCell::new(None));
    let sig_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let proposals: Rc<RefCell<Vec<(bool, ChangeReason)>>> = Rc::new(RefCell::new(Vec::new()));
    let closed_reasons: Rc<RefCell<Vec<ChangeReason>>> = Rc::new(RefCell::new(Vec::new()));
    let mut rt = Runtime::with_clock(FakeClock::new());
    rt.mount({
        let ctrl_slot = Rc::clone(&ctrl_slot);
        let sig_slot = Rc::clone(&sig_slot);
        let proposals = Rc::clone(&proposals);
        let closed_reasons = Rc::clone(&closed_reasons);
        move || {
            let open_sig = signal(true);
            *sig_slot.borrow_mut() = Some(open_sig);
            let prop = Rc::clone(&proposals);
            let closed = Rc::clone(&closed_reasons);
            let ctrl = SheetController::new(
                SheetOptions::default()
                    .open(zenui::ui::SheetOpen::Controlled(open_sig))
                    .enter_motion(true)
                    .on_open_change(move |open: bool, details: ChangeDetails| {
                        prop.borrow_mut().push((open, details.reason()));
                    })
                    .on_close(move |reason: ChangeReason| {
                        closed.borrow_mut().push(reason);
                    }),
            )?;
            *ctrl_slot.borrow_mut() = Some(ctrl.clone());
            view! {
                <Sheet title="AsyncSheet" description="" controller={ctrl}>
                    <text>"Body"</text>
                </Sheet>
            }
        }
    })
    .expect("mount async controlled sheet");

    let ctrl = ctrl_slot.borrow().clone().expect("ctrl");
    let open_sig = sig_slot.borrow().expect("open_sig");
    let scope = rt.task_scope();

    let run = |rt: &mut Runtime, f: Box<dyn FnOnce()>| {
        let t = rt.spawn_task(scope, |_| ()).expect("spawn");
        rt.task_done(t, move |_| {
            f();
            Ok(())
        })
        .expect("task_done");
        rt.settle_tasks().expect("settle_tasks");
    };

    // 1. Escape + 中途观察结算与 enter_finished -> 异步写回 `false` 保留 `EscapeKey`。
    run(&mut rt, {
        let c = ctrl.clone();
        Box::new(move || {
            assert!(c.escape());
        })
    });
    rt.settle_observations().expect("obs pending escape");
    run(&mut rt, {
        let c = ctrl.clone();
        Box::new(move || c.enter_finished())
    });
    assert!(ctrl.is_open());
    run(&mut rt, Box::new(move || open_sig.set(false)));
    rt.settle_observations().expect("obs close escape");
    assert!(!ctrl.is_open());
    assert_eq!(*closed_reasons.borrow(), vec![ChangeReason::EscapeKey]);

    // 2. 重开后 close_pressed 异步写回保留 `ClosePress`。
    run(&mut rt, Box::new(move || open_sig.set(true)));
    rt.settle_observations().expect("obs reopen");
    run(&mut rt, {
        let c = ctrl.clone();
        Box::new(move || c.close_pressed())
    });
    rt.settle_observations().expect("obs pending close_pressed");
    run(&mut rt, Box::new(move || open_sig.set(false)));
    rt.settle_observations().expect("obs close close_pressed");
    assert_eq!(
        *closed_reasons.borrow(),
        vec![ChangeReason::EscapeKey, ChangeReason::ClosePress]
    );

    // 3. 拒绝关闭后再次 Escape 必须重新提议，显式 `sync()` 清除待消费原因。
    proposals.borrow_mut().clear();
    run(&mut rt, Box::new(move || open_sig.set(true)));
    rt.settle_observations().expect("obs reopen 2");
    run(&mut rt, {
        let c = ctrl.clone();
        Box::new(move || {
            assert!(c.escape());
        })
    });
    rt.settle_observations().expect("obs refused 1");
    run(&mut rt, {
        let c = ctrl.clone();
        Box::new(move || {
            assert!(c.escape());
        })
    });
    assert_eq!(
        *proposals.borrow(),
        vec![
            (false, ChangeReason::EscapeKey),
            (false, ChangeReason::EscapeKey),
        ]
    );
    run(&mut rt, {
        let c = ctrl.clone();
        Box::new(move || c.sync())
    });
    rt.settle_observations().expect("obs explicit sync");
    run(&mut rt, Box::new(move || open_sig.set(false)));
    rt.settle_observations().expect("obs direct close");
    assert_eq!(
        closed_reasons.borrow().last().copied(),
        Some(ChangeReason::Imperative),
        "explicit sync() must clear pending async close reason on Sheet"
    );

    // 4. `escape_dismiss(false)` 的受控 Sheet：在途异步 `OutsidePress` 关闭期间按 Escape，
    //    Escape 消费按键但不清除 `pending_async_close`，写回 `false` 后仍以 `OutsidePress` 关闭。
    let esc_ctrl_slot: Rc<RefCell<Option<SheetController>>> = Rc::new(RefCell::new(None));
    let esc_sig_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let esc_closed: Rc<RefCell<Vec<ChangeReason>>> = Rc::new(RefCell::new(Vec::new()));
    let mut rt2 = Runtime::with_clock(FakeClock::new());
    rt2.mount({
        let ctrl_slot = Rc::clone(&esc_ctrl_slot);
        let sig_slot = Rc::clone(&esc_sig_slot);
        let closed = Rc::clone(&esc_closed);
        move || {
            let open_sig = signal(true);
            *sig_slot.borrow_mut() = Some(open_sig);
            let closed_cb = Rc::clone(&closed);
            let ctrl = SheetController::new(
                SheetOptions::default()
                    .open(SheetOpen::Controlled(open_sig))
                    .escape_dismiss(false)
                    .on_open_change(|_open: bool, _details: ChangeDetails| {})
                    .on_close(move |reason: ChangeReason| closed_cb.borrow_mut().push(reason)),
            )?;
            *ctrl_slot.borrow_mut() = Some(ctrl.clone());
            view! {
                <Sheet title="NoEscSheet" description="Desc" controller={ctrl}>
                    <text>"Body"</text>
                </Sheet>
            }
        }
    })
    .expect("mount escape_dismiss(false) sheet");

    let ctrl2 = esc_ctrl_slot.borrow().clone().expect("ctrl2");
    let sig2 = esc_sig_slot.borrow().expect("sig2");
    let scope2 = rt2.task_scope();
    let t2_a = rt2.spawn_task(scope2, |_| ()).expect("spawn t2a");
    rt2.task_done(t2_a, {
        let c = ctrl2.clone();
        move |_| {
            c.outside_press();
            assert!(
                c.escape(),
                "open Sheet still consumes Escape when escape_dismiss(false)"
            );
            Ok(())
        }
    })
    .expect("task t2a");
    rt2.settle_tasks().expect("settle t2a");
    let t2_b = rt2.spawn_task(scope2, |_| ()).expect("spawn t2b");
    rt2.task_done(t2_b, move |_| {
        sig2.set(false);
        Ok(())
    })
    .expect("task t2b");
    rt2.settle_tasks().expect("settle t2b");
    rt2.settle_observations().expect("obs t2b");
    assert!(!ctrl2.is_open());
    assert_eq!(
        *esc_closed.borrow(),
        vec![ChangeReason::OutsidePress],
        "escape_dismiss(false) Escape must not overwrite pending async OutsidePress close reason"
    );
}
