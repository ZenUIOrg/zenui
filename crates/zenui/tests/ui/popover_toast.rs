//! Popover、Popconfirm 与 Toast 的公共规范路径测试。
//!
//! 组件实现留在内部 crate；本 harness 只经 facade 的 `zenui::ui` 与默认宏根
//! 验证组件可挂载、可交互，避免内部路径泄漏到应用侧。

#![allow(unused_braces)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use zenui::prelude::*;
use zenui::presentation::SnapshotAttr;
use zenui::ui::behavior::kernel::{ChangeDetails, ChangeReason, ChangeSource};
use zenui::ui::{
    Button, Popconfirm, PopconfirmOptions, Popover, PopoverController, PopoverOpen, PopoverOptions,
    PopoverTrigger, ToastHost, ToastOptions, ToastQueue, ToastRequest,
};

fn trigger(text: &'static str) -> impl Fn() -> MountResult<MountPlan> + 'static {
    move || {
        view! {
            <text>{text}</text>
        }
    }
}

#[test]
fn a_popover_mounts_and_opens_through_the_public_component_path() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let controller = PopoverController::new(PopoverOptions::default())?;
            view! {
                <view>
                    <Popover
                        label="Settings"
                        trigger_label="Open settings"
                        controller={controller}
                        trigger={trigger("Open")}
                    >
                        <text>"Body"</text>
                    </Popover>
                </view>
            }
        })
        .expect("mount popover");
    runtime.click_label("Open settings").expect("open");
    let snapshot = runtime.presentation().expect("snapshot");
    let open = snapshot
        .elements()
        .find(|element| element.tag() == "overlay")
        .and_then(|element| element.attr("open"))
        .and_then(SnapshotAttr::as_bool);
    assert_eq!(open, Some(true));
    assert!(runtime.texts().contains(&String::from("Body")));
}

#[test]
fn toasts_mount_and_push_through_the_public_component_path() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let queue = ToastQueue::new(ToastOptions::default())?;
            let push = queue.clone();
            let host = queue.clone();
            view! {
                <view>
                    <button aria:label="Push" on:click={move |_| {
                        push.push(ToastRequest::new("Saved"));
                    }}>"Push"</button>
                    <ToastHost controller={host} />
                </view>
            }
        })
        .expect("mount toast host");
    runtime.click_label("Push").expect("push");
    assert!(runtime.texts().contains(&String::from("Saved")));
}

#[test]
fn a_toast_pushed_by_keyboard_activation_expires_on_the_injected_clock() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let queue = ToastQueue::new(ToastOptions::default())?;
            let push = queue.clone();
            let host = queue.clone();
            view! {
                <view>
                    <Button
                        aria:label="Push"
                        on:click={move || {
                            push.push(ToastRequest::new("Keyed"));
                        }}
                    >
                        "Push"
                    </Button>
                    <ToastHost controller={host} />
                </view>
            }
        })
        .expect("mount toast host");
    let button = runtime
        .presentation()
        .expect("snapshot")
        .elements()
        .find(|element| element.tag() == "button" && element.label() == Some("Push"))
        .expect("the push button")
        .id();
    runtime.focus_node(button).expect("focus the button");
    runtime
        .dispatch_intent(Intent::keydown(button, Key::Enter, Modifiers::default()))
        .expect("activate the button");
    assert!(runtime.texts().contains(&String::from("Keyed")));

    let clock = runtime.fake_clock().expect("headless fake clock");
    clock.set(std::time::Duration::from_secs(5));
    runtime.dispatch_tick().expect("tick at the deadline");
    assert!(
        !runtime.texts().contains(&String::from("Keyed")),
        "a keyboard-pushed toast uses the same injected clock"
    );
}

#[test]
fn a_toast_pushed_by_a_delayed_task_starts_its_timer_at_delivery() {
    let slot: Rc<RefCell<Option<ToastQueue>>> = Rc::new(RefCell::new(None));
    let capture = Rc::clone(&slot);
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let queue = ToastQueue::new(ToastOptions::default())?;
            *capture.borrow_mut() = Some(queue.clone());
            let host = queue;
            view! {
                <view>
                    <ToastHost controller={host} />
                </view>
            }
        })
        .expect("mount toast host");
    let queue = slot.borrow().clone().expect("the queue was created");
    let clock = runtime.fake_clock().expect("headless fake clock");

    let scope = runtime.task_scope();
    let task = runtime
        .spawn_task_after(scope, std::time::Duration::from_secs(1), |_| ())
        .expect("spawn the delayed push");
    runtime
        .task_done(task, move |_| {
            queue.push(ToastRequest::new("Later"));
            Ok(())
        })
        .expect("register the continuation");

    clock.set(std::time::Duration::from_secs(1));
    runtime.dispatch_tick().expect("start the delayed task");
    runtime.settle_tasks().expect("deliver the push");
    assert!(runtime.texts().contains(&String::from("Later")));

    // 交付发生在 1s 读数；默认 5s 到期在 6s，而不是从登记时的 5s。
    clock.set(std::time::Duration::from_secs(5));
    runtime
        .dispatch_tick()
        .expect("tick before the toast deadline");
    assert!(runtime.texts().contains(&String::from("Later")));
    clock.set(std::time::Duration::from_secs(6));
    runtime.dispatch_tick().expect("tick at the toast deadline");
    assert!(
        !runtime.texts().contains(&String::from("Later")),
        "the toast timer starts at delivery, using the delivery turn's reading"
    );
}

#[test]
fn a_controller_can_be_created_and_cloned_before_mount() {
    let slot = Rc::new(RefCell::new(None));
    let capture = Rc::clone(&slot);
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let controller = PopoverController::new(PopoverOptions::default())?;
            *capture.borrow_mut() = Some(controller.clone());
            let trigger_controller = controller.clone();
            view! {
                <view>
                    <button
                        aria:label="Programmatic"
                        on:click={move |_| trigger_controller.open()}
                    >
                        "Programmatic"
                    </button>
                    <Popover
                        label="Panel"
                        trigger_label="Trigger"
                        controller={controller}
                        trigger={trigger("Trigger")}
                    >
                        <text>"Panel"</text>
                    </Popover>
                </view>
            }
        })
        .expect("mount");
    let controller = slot.borrow().clone().expect("controller");
    runtime.click_label("Programmatic").expect("open");
    assert!(controller.is_open());
}

type SeenOpen = Rc<RefCell<Vec<(bool, ChangeReason, ChangeSource)>>>;

fn label_id(runtime: &Runtime, label: &str) -> NodeId {
    runtime
        .presentation()
        .expect("snapshot")
        .find_label(label)
        .unwrap_or_else(|| panic!("labelled element `{label}`"))
        .id()
}

fn send_pointer(
    runtime: &mut Runtime,
    kind: PointerEventKind,
    pointer_type: PointerType,
    target: Option<NodeId>,
) {
    let rect = Rect::new(0.0, 0.0, 120.0, 40.0);
    let path = target.map(|node| HitPath::new(vec![HitLevel::new(node, rect)]));
    let mut input =
        PointerInput::new(kind, 1, pointer_type, Point::new(10.0, 10.0)).with_hit_path(path);
    if matches!(kind, PointerEventKind::Down | PointerEventKind::Up) {
        input = input.with_button(Some(MouseButton::Primary)).with_buttons(
            if kind == PointerEventKind::Down {
                PointerButtons::new(true, false, false)
            } else {
                PointerButtons::NONE
            },
        );
    }
    runtime.dispatch_pointer(input).expect("pointer turn");
}

#[test]
fn popover_focus_open_and_hover_leave_close_are_observable_on_public_callback() {
    // 1. 焦点打开（TriggerFocus）在公开回调上直接断言。
    let focus_log: SeenOpen = Rc::new(RefCell::new(Vec::new()));
    let mut focus_rt = Runtime::with_clock(FakeClock::new());
    focus_rt
        .mount({
            let log = Rc::clone(&focus_log);
            move || {
                let controller = PopoverController::new(
                    PopoverOptions::default()
                        .triggers(PopoverTrigger::FOCUS)
                        .on_open_change(move |open: bool, details: ChangeDetails| {
                            log.borrow_mut()
                                .push((open, details.reason(), details.source()));
                        }),
                )?;
                view! {
                    <Popover
                        label="Focus panel"
                        trigger_label="Focus trigger"
                        controller={controller}
                        trigger={trigger("Focus trigger")}
                    >
                        <text>"Focused body"</text>
                    </Popover>
                }
            }
        })
        .expect("mount focus popover");
    let trigger_id = label_id(&focus_rt, "Focus trigger");
    focus_rt.focus_node(trigger_id).expect("focus trigger");
    assert_eq!(
        *focus_log.borrow(),
        vec![(true, ChangeReason::TriggerFocus, ChangeSource::Programmatic)]
    );

    // 2. 悬停进入打开与悬停离开关闭（TriggerHover + 真实指针来源）在公开回调上直接断言。
    let hover_log: SeenOpen = Rc::new(RefCell::new(Vec::new()));
    let mut hover_rt = Runtime::with_clock(FakeClock::new());
    hover_rt
        .mount({
            let log = Rc::clone(&hover_log);
            move || {
                let controller = PopoverController::new(
                    PopoverOptions::default()
                        .triggers(PopoverTrigger::HOVER)
                        .on_open_change(move |open: bool, details: ChangeDetails| {
                            log.borrow_mut()
                                .push((open, details.reason(), details.source()));
                        }),
                )?;
                view! {
                    <Popover
                        label="Hover panel"
                        trigger_label="Hover trigger"
                        controller={controller}
                        trigger={trigger("Hover trigger")}
                    >
                        <text>"Hover body"</text>
                    </Popover>
                }
            }
        })
        .expect("mount hover popover");
    let trigger_id = label_id(&hover_rt, "Hover trigger");
    send_pointer(
        &mut hover_rt,
        PointerEventKind::Move,
        PointerType::Mouse,
        Some(trigger_id),
    );
    send_pointer(
        &mut hover_rt,
        PointerEventKind::Move,
        PointerType::Mouse,
        None,
    );
    assert_eq!(
        *hover_log.borrow(),
        vec![
            (true, ChangeReason::TriggerHover, ChangeSource::Mouse),
            (false, ChangeReason::TriggerHover, ChangeSource::Mouse),
        ]
    );
}

#[test]
fn popover_change_details_sources_cascade_and_cancel_semantics() {
    // 非受控：点击、Escape、外点、Popconfirm 确认与 cancel() 阻止提交。
    let seen: SeenOpen = Rc::new(RefCell::new(Vec::new()));
    let cancel_next = Rc::new(Cell::new(false));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let seen = Rc::clone(&seen);
            let cancel_next = Rc::clone(&cancel_next);
            move || {
                let controller = PopoverController::new(PopoverOptions::default().on_open_change(
                    move |open: bool, details: ChangeDetails| {
                        seen.borrow_mut()
                            .push((open, details.reason(), details.source()));
                        if cancel_next.get() {
                            details.cancel();
                        }
                    },
                ))?;
                view! {
                    <Popconfirm
                        label="Delete item"
                        trigger_label="Delete"
                        message="Delete permanently?"
                        on_confirm={zenui::ui::PopconfirmHandler::new(|| {})}
                        controller={controller}
                        trigger={trigger("Delete")}
                        options={PopconfirmOptions::default()}
                    />
                }
            }
        })
        .expect("mount popconfirm");

    // 触控点击打开。
    let trigger_id = label_id(&runtime, "Delete");
    send_pointer(
        &mut runtime,
        PointerEventKind::Down,
        PointerType::Touch,
        Some(trigger_id),
    );
    send_pointer(
        &mut runtime,
        PointerEventKind::Up,
        PointerType::Touch,
        Some(trigger_id),
    );
    // 取消 Escape 关闭 -> 浮层保持打开。
    cancel_next.set(true);
    let panel = label_id(&runtime, "Delete item");
    let confirm = label_id(&runtime, "Confirm");
    runtime.keydown_node(panel, Key::Escape).expect("escape");
    let open = runtime
        .presentation()
        .expect("snapshot")
        .elements()
        .find(|el| el.tag() == "overlay")
        .and_then(|el| el.attr("open"))
        .and_then(SnapshotAttr::as_bool);
    assert_eq!(open, Some(true), "canceled Escape keeps popover open");

    // 放开后点击 Confirm -> ClosePress + Mouse。
    cancel_next.set(false);
    send_pointer(
        &mut runtime,
        PointerEventKind::Down,
        PointerType::Mouse,
        Some(confirm),
    );
    send_pointer(
        &mut runtime,
        PointerEventKind::Up,
        PointerType::Mouse,
        Some(confirm),
    );
    assert_eq!(
        *seen.borrow(),
        vec![
            (true, ChangeReason::TriggerPress, ChangeSource::Touch),
            (false, ChangeReason::EscapeKey, ChangeSource::Keyboard),
            (false, ChangeReason::ClosePress, ChangeSource::Mouse),
        ]
    );

    // 嵌套受控子级：父级键盘 Escape 关闭时，子级以 ParentClose 继承 Keyboard 来源；
    // 受控 cancel() 仅撤回提案，父级直接写入 signal 仍可收敛。
    let child_log: SeenOpen = Rc::new(RefCell::new(Vec::new()));
    let mut nested = Runtime::with_clock(FakeClock::new());
    nested
        .mount({
            let child_log = Rc::clone(&child_log);
            move || {
                let parent = PopoverController::new(
                    PopoverOptions::default().open(PopoverOpen::Uncontrolled(true)),
                )?;
                let child_open = signal(false);
                let write = child_open;
                let child = PopoverController::child_of(
                    &parent,
                    PopoverOptions::default()
                        .open(PopoverOpen::Controlled(child_open))
                        .on_open_change(move |open: bool, details: ChangeDetails| {
                            child_log
                                .borrow_mut()
                                .push((open, details.reason(), details.source()));
                            if open {
                                details.cancel();
                            }
                        }),
                )?;
                view! {
                    <view>
                        <button aria:label="Force child" on:click={move || write.set(true)}>"Force"</button>
                        <Popover
                            label="Outer"
                            trigger_label="Outer trigger"
                            controller={parent}
                            trigger={trigger("Outer")}
                        >
                            <Popover
                                label="Inner"
                                trigger_label="Inner trigger"
                                controller={child}
                                trigger={trigger("Inner")}
                            >
                                <text>"Inner body"</text>
                            </Popover>
                        </Popover>
                    </view>
                }
            }
        })
        .expect("mount nested");

    // 取消受控提案不打开子浮层。
    let inner_trigger = label_id(&nested, "Inner trigger");
    send_pointer(
        &mut nested,
        PointerEventKind::Down,
        PointerType::Pen,
        Some(inner_trigger),
    );
    send_pointer(
        &mut nested,
        PointerEventKind::Up,
        PointerType::Pen,
        Some(inner_trigger),
    );
    // 父级直接写入 signal 并结算观察 -> 打开子浮层。
    nested.click_label("Force child").expect("force open child");
    nested.settle_observations().expect("settle child open");
    // 在父面板按 Escape -> 父关闭并级联子关闭（ParentClose + Keyboard）。
    let outer_trigger = label_id(&nested, "Outer trigger");
    nested
        .keydown_node(outer_trigger, Key::Escape)
        .expect("escape outer");
    assert_eq!(
        *child_log.borrow(),
        vec![
            (true, ChangeReason::TriggerPress, ChangeSource::Pen),
            (false, ChangeReason::ParentClose, ChangeSource::Keyboard),
        ]
    );
}

#[test]
fn popover_focus_origin_distinguishes_keyboard_pointer_accessibility_and_programmatic() {
    let focus_log: SeenOpen = Rc::new(RefCell::new(Vec::new()));
    let mut rt = Runtime::with_clock(FakeClock::new());
    rt.mount({
        let log = Rc::clone(&focus_log);
        move || {
            let controller = PopoverController::new(
                PopoverOptions::default()
                    .triggers(PopoverTrigger::FOCUS)
                    .on_open_change(move |open: bool, details: ChangeDetails| {
                        log.borrow_mut()
                            .push((open, details.reason(), details.source()));
                    }),
            )?;
            let close = controller.clone();
            view! {
                <view>
                    <button aria:label="Before">"Before"</button>
                    <Popover
                        label="Focus panel"
                        trigger_label="Focus trigger"
                        controller={controller}
                        trigger={trigger("Focus trigger")}
                    >
                        <text>"Focused body"</text>
                    </Popover>
                    <button aria:label="Close popover" on:click={move || close.close()}>"Close"</button>
                </view>
            }
        }
    })
    .expect("mount focus popover");

    let before = label_id(&rt, "Before");
    let trigger_id = label_id(&rt, "Focus trigger");

    // 1. 键盘 Tab 聚焦 -> TriggerFocus + Keyboard。
    rt.focus_node(before).expect("focus before");
    rt.focus_next().expect("tab to trigger");
    rt.click_label("Close popover").expect("close");

    // 2. 鼠标按下聚焦（宿主 Press Intent）-> TriggerFocus + Mouse。
    rt.focus_node(before).expect("focus before");
    rt.dispatch_intent(Intent::press_with_pointer(
        trigger_id,
        TextPressHint::default(),
        Modifiers::default(),
        Some(PointerType::Mouse),
    ))
    .expect("mouse press focus trigger");
    rt.click_label("Close popover").expect("close");

    // 3. 触控按下聚焦（宿主 Press Intent）-> TriggerFocus + Touch。
    rt.focus_node(before).expect("focus before");
    rt.dispatch_intent(Intent::press_with_pointer(
        trigger_id,
        TextPressHint::default(),
        Modifiers::default(),
        Some(PointerType::Touch),
    ))
    .expect("touch press focus trigger");
    rt.click_label("Close popover").expect("close");

    // 4. 辅助技术聚焦 -> TriggerFocus + Virtual。
    rt.focus_node(before).expect("focus before");
    rt.focus_node_with_origin(trigger_id, FocusOrigin::Accessibility)
        .expect("a11y focus trigger");
    rt.click_label("Close popover").expect("close");

    // 5. 程序化聚焦 -> TriggerFocus + Programmatic。
    rt.focus_node(before).expect("focus before");
    rt.focus_node(trigger_id).expect("programmatic focus");

    let opens: Vec<(ChangeReason, ChangeSource)> = focus_log
        .borrow()
        .iter()
        .filter(|(open, _, _)| *open)
        .map(|(_, reason, source)| (*reason, *source))
        .collect();
    assert_eq!(
        opens,
        vec![
            (ChangeReason::TriggerFocus, ChangeSource::Keyboard),
            (ChangeReason::TriggerFocus, ChangeSource::Mouse),
            (ChangeReason::TriggerFocus, ChangeSource::Touch),
            (ChangeReason::TriggerFocus, ChangeSource::Virtual),
            (ChangeReason::TriggerFocus, ChangeSource::Programmatic),
        ]
    );
}

#[test]
fn toast_queue_subscribe_and_closed_source_preserve_real_trigger_source() {
    use zenui::ui::behavior::kernel::ChangeOptions;

    let queue_slot: Rc<RefCell<Option<ToastQueue>>> = Rc::new(RefCell::new(None));
    let mut rt = Runtime::with_clock(FakeClock::new());
    rt.mount({
        let slot = Rc::clone(&queue_slot);
        move || {
            let queue = ToastQueue::new(ToastOptions::default())?;
            *slot.borrow_mut() = Some(queue.clone());
            let q1 = queue.clone();
            let q2 = queue.clone();
            let q3 = queue.clone();
            view! {
                <view>
                    <button
                        aria:label="Push Mouse"
                        on:click={move || {
                            let _ = q1.push(ToastRequest::new("Mouse dismiss"));
                        }}
                    >"Push Mouse"</button>
                    <button
                        aria:label="Push And Agent Dismiss"
                        on:click={move || {
                            let id = q2.push(ToastRequest::new("Agent dismiss")).expect("push 2");
                            q2.dismiss_with_options(
                                id,
                                ChangeOptions::new().with_source(ChangeSource::Agent),
                            );
                        }}
                    >"Push Agent"</button>
                    <button
                        aria:label="Push Timeout"
                        on:click={move || {
                            let _ = q3.push(
                                ToastRequest::new("Timeout dismiss")
                                    .timeout(std::time::Duration::from_secs(2)),
                            );
                        }}
                    >"Push Timeout"</button>
                    <ToastHost controller={queue} />
                </view>
            }
        }
    })
    .expect("mount toast host");

    let queue = queue_slot.borrow().clone().expect("toast queue");
    let hits = Rc::new(Cell::new(0usize));
    let _sub = queue.subscribe({
        let hits = Rc::clone(&hits);
        move || hits.set(hits.get() + 1)
    });

    // 1. 鼠标点击内置关闭按钮 -> ClosePress + Mouse。
    rt.click_label("Push Mouse").expect("push 1");
    let dismiss_btn = label_id(&rt, "Dismiss notification");
    send_pointer(
        &mut rt,
        PointerEventKind::Down,
        PointerType::Mouse,
        Some(dismiss_btn),
    );
    send_pointer(
        &mut rt,
        PointerEventKind::Up,
        PointerType::Mouse,
        Some(dismiss_btn),
    );

    // 2. 代理显式关闭 -> Imperative + Agent。
    rt.click_label("Push And Agent Dismiss")
        .expect("push and agent dismiss");

    // 3. 计时器到期 -> Timeout + Programmatic。
    rt.click_label("Push Timeout").expect("push 3");
    rt.fake_clock()
        .expect("clock")
        .advance(std::time::Duration::from_secs(2));
    rt.dispatch_tick().expect("tick expire");

    let closed: Vec<(ChangeReason, ChangeSource)> = queue
        .take_closed()
        .into_iter()
        .map(|entry| (entry.reason(), entry.source()))
        .collect();
    assert_eq!(
        closed,
        vec![
            (ChangeReason::ClosePress, ChangeSource::Mouse),
            (ChangeReason::Imperative, ChangeSource::Agent),
            (ChangeReason::Timeout, ChangeSource::Programmatic),
        ]
    );
    assert!(
        hits.get() >= 6,
        "ToastQueue::subscribe must notify on push, dismiss, and timeout expiry"
    );
}

#[test]
fn modal_focus_popover_escape_stays_closed_and_subsequent_user_focus_reopens() {
    let log: SeenOpen = Rc::new(RefCell::new(Vec::new()));
    let ctrl_slot: Rc<RefCell<Option<PopoverController>>> = Rc::new(RefCell::new(None));
    let mut rt = Runtime::with_clock(FakeClock::new());
    rt.mount({
        let log = Rc::clone(&log);
        let ctrl_slot = Rc::clone(&ctrl_slot);
        move || {
            let controller = PopoverController::new(
                PopoverOptions::default()
                    .modal(true)
                    .triggers(PopoverTrigger::FOCUS)
                    .on_open_change(move |open: bool, details: ChangeDetails| {
                        log.borrow_mut()
                            .push((open, details.reason(), details.source()));
                    }),
            )?;
            *ctrl_slot.borrow_mut() = Some(controller.clone());
            view! {
                <view>
                    <button aria:label="Before">"Before"</button>
                    <Popover
                        label="Modal focus panel"
                        trigger_label="Modal focus trigger"
                        controller={controller}
                        trigger={trigger("Modal focus trigger")}
                    >
                        <button aria:label="Inside panel">"Inside"</button>
                    </Popover>
                </view>
            }
        }
    })
    .expect("mount modal focus popover");

    let ctrl = ctrl_slot.borrow().clone().expect("controller");
    let before = label_id(&rt, "Before");
    let trigger_id = label_id(&rt, "Modal focus trigger");

    // 1. Tab 落焦到触发器 -> 打开模态浮层，焦点进入面板内。
    rt.focus_node(before).expect("focus before");
    rt.focus_next().expect("tab to trigger");
    assert!(ctrl.is_open());

    // 2. 在模态面板内按 Escape 关闭：runtime 把焦点程序化恢复回触发器时，不得立即把浮层再次顶开！
    let focused = rt
        .presentation()
        .expect("snapshot")
        .focus()
        .expect("focused inside modal");
    rt.keydown_node(focused, Key::Escape)
        .expect("escape closes modal popover");
    assert!(
        !ctrl.is_open(),
        "modal focus-triggered popover must stay closed when runtime restores focus to trigger"
    );
    assert_eq!(
        rt.presentation().expect("snapshot").focus(),
        Some(trigger_id)
    );

    // 3. 移开焦点后再经键盘 Tab 聚焦触发器：能够正常重新打开。
    rt.focus_node(before).expect("focus before again");
    rt.focus_next().expect("tab to trigger again");
    assert!(ctrl.is_open());

    assert_eq!(
        *log.borrow(),
        vec![
            (true, ChangeReason::TriggerFocus, ChangeSource::Keyboard),
            (false, ChangeReason::EscapeKey, ChangeSource::Keyboard),
            (true, ChangeReason::TriggerFocus, ChangeSource::Keyboard),
        ]
    );

    // 4. 先关闭步骤 3 打开的模态浮层，再把焦点移到无关控件并程序化打开/关闭：
    //    焦点恢复到 "Before" 而非触发器，随后程序化 `focus_node(trigger_id)` 不应被过期的抑制标记吞掉。
    let focused_step3 = rt
        .presentation()
        .expect("snapshot")
        .focus()
        .expect("focused inside step 3 modal");
    rt.keydown_node(focused_step3, Key::Escape)
        .expect("escape closes step 3 modal");
    assert!(!ctrl.is_open());
    rt.focus_node(before).expect("focus before");
    let scope = rt.task_scope();
    let t_open = rt.spawn_task(scope, |_| ()).expect("spawn open");
    let c_open = ctrl.clone();
    rt.task_done(t_open, move |_| {
        c_open.open();
        Ok(())
    })
    .expect("task open programmatically");
    rt.settle_tasks().expect("settle open");
    assert!(ctrl.is_open());
    let focused_prog = rt
        .presentation()
        .expect("snapshot")
        .focus()
        .expect("modal focus");
    rt.keydown_node(focused_prog, Key::Escape)
        .expect("escape closes programmatically opened modal popover");
    assert!(!ctrl.is_open());
    rt.focus_node(trigger_id)
        .expect("subsequent programmatic focus on trigger must open");
    assert!(
        ctrl.is_open(),
        "programmatic open/close away from trigger must not leave stale focus suppression"
    );
}

#[test]
fn controlled_popover_sync_notifies_and_cascades_children_and_reentrant_close_supersedes_open() {
    // 1. 受控父子 Popover 同时打开：同回合写入 parent_open = false 后立即调用 parent.close()，
    //    `subscribe()` 必须收到通知且子 Popover 必须收到 `ParentClose` 级联关闭。
    let parent_slot: Rc<RefCell<Option<PopoverController>>> = Rc::new(RefCell::new(None));
    let child_slot: Rc<RefCell<Option<PopoverController>>> = Rc::new(RefCell::new(None));
    let parent_sig_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let child_reasons: Rc<RefCell<Vec<(bool, ChangeReason)>>> = Rc::new(RefCell::new(Vec::new()));
    let mut rt = Runtime::with_clock(FakeClock::new());
    rt.mount({
        let parent_slot = Rc::clone(&parent_slot);
        let child_slot = Rc::clone(&child_slot);
        let parent_sig_slot = Rc::clone(&parent_sig_slot);
        let child_reasons = Rc::clone(&child_reasons);
        move || {
            let parent_open = signal(true);
            *parent_sig_slot.borrow_mut() = Some(parent_open);
            let parent = PopoverController::new(
                PopoverOptions::default().open(PopoverOpen::Controlled(parent_open)),
            )?;
            let child = PopoverController::child_of(
                &parent,
                PopoverOptions::default()
                    .open(PopoverOpen::Uncontrolled(true))
                    .on_open_change(move |open: bool, details: ChangeDetails| {
                        child_reasons.borrow_mut().push((open, details.reason()));
                    }),
            )?;
            *parent_slot.borrow_mut() = Some(parent.clone());
            *child_slot.borrow_mut() = Some(child.clone());
            view! {
                <Popover
                    label="Outer"
                    trigger_label="Outer trigger"
                    controller={parent}
                    trigger={trigger("Outer")}
                >
                    <Popover
                        label="Inner"
                        trigger_label="Inner trigger"
                        controller={child}
                        trigger={trigger("Inner")}
                    >
                        <text>"Inner body"</text>
                    </Popover>
                </Popover>
            }
        }
    })
    .expect("mount controlled parent and child popover");

    let parent = parent_slot.borrow().clone().expect("parent");
    let child = child_slot.borrow().clone().expect("child");
    let parent_sig = parent_sig_slot.borrow().expect("parent signal");
    assert!(parent.is_open());
    assert!(child.is_open());

    let parent_sub_hits = Rc::new(Cell::new(0usize));
    let _sub = parent.subscribe({
        let hits = Rc::clone(&parent_sub_hits);
        move || hits.set(hits.get() + 1)
    });

    let scope = rt.task_scope();
    let t = rt.spawn_task(scope, |_| ()).expect("spawn");
    let p = parent.clone();
    rt.task_done(t, move |_| {
        parent_sig.set(false);
        p.close();
        Ok(())
    })
    .expect("task");
    rt.settle_tasks().expect("settle");

    assert!(!parent.is_open());
    assert!(
        parent_sub_hits.get() >= 1,
        "controlled Popover sync close must notify subscribers"
    );
    assert!(
        !child.is_open(),
        "controlled Popover sync close must cascade ParentClose to nested children"
    );
    assert_eq!(
        *child_reasons.borrow(),
        vec![(false, ChangeReason::ParentClose)]
    );

    // 2. 非受控 Popover 的 `on_open_change(true)` 回调内重入调用 `close()`：
    //    内层请求必须取代外层 `open()`，最终保持关闭。
    let re_slot: Rc<RefCell<Option<PopoverController>>> = Rc::new(RefCell::new(None));
    let mut rt2 = Runtime::with_clock(FakeClock::new());
    rt2.mount({
        let re_slot = Rc::clone(&re_slot);
        move || {
            let holder = Rc::clone(&re_slot);
            let ctrl = PopoverController::new(PopoverOptions::default().on_open_change(
                move |open, _details| {
                    if open && let Some(c) = holder.borrow().as_ref() {
                        c.close();
                    }
                },
            ))?;
            *re_slot.borrow_mut() = Some(ctrl.clone());
            view! {
                <Popover
                    label="Reentrant"
                    trigger_label="Reentrant trigger"
                    controller={ctrl}
                    trigger={trigger("Reentrant")}
                >
                    <text>"Body"</text>
                </Popover>
            }
        }
    })
    .expect("mount reentrant popover");

    let re_ctrl = re_slot.borrow().clone().expect("reentrant controller");
    let scope2 = rt2.task_scope();
    let t2 = rt2.spawn_task(scope2, |_| ()).expect("spawn 2");
    let c2 = re_ctrl.clone();
    rt2.task_done(t2, move |_| {
        c2.open();
        Ok(())
    })
    .expect("task 2");
    rt2.settle_tasks().expect("settle 2");
    assert!(
        !re_ctrl.is_open(),
        "re-entrant close() inside on_open_change(true) must supersede outer open()"
    );
}

#[test]
fn controlled_popover_toggle_syncs_source_before_branching() {
    let ctrl_slot: Rc<RefCell<Option<PopoverController>>> = Rc::new(RefCell::new(None));
    let sig_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let seen: Rc<RefCell<Vec<(bool, ChangeReason)>>> = Rc::new(RefCell::new(Vec::new()));
    let mut rt = Runtime::with_clock(FakeClock::new());
    rt.mount({
        let ctrl_slot = Rc::clone(&ctrl_slot);
        let sig_slot = Rc::clone(&sig_slot);
        let seen = Rc::clone(&seen);
        move || {
            let open_sig = signal(false);
            *sig_slot.borrow_mut() = Some(open_sig);
            let ctrl = PopoverController::new(
                PopoverOptions::default()
                    .open(PopoverOpen::Controlled(open_sig))
                    .on_open_change(move |open: bool, details: ChangeDetails| {
                        seen.borrow_mut().push((open, details.reason()));
                    }),
            )?;
            *ctrl_slot.borrow_mut() = Some(ctrl.clone());
            view! {
                <Popover
                    label="SyncToggle"
                    trigger_label="SyncToggle trigger"
                    controller={ctrl}
                    trigger={trigger("SyncToggle")}
                >
                    <text>"Body"</text>
                </Popover>
            }
        }
    })
    .expect("mount controlled toggle popover");

    let ctrl = ctrl_slot.borrow().clone().expect("controller");
    let open_sig = sig_slot.borrow().expect("signal");
    assert!(!ctrl.is_open());

    let scope = rt.task_scope();
    let t = rt.spawn_task(scope, |_| ()).expect("spawn toggle");
    rt.task_done(t, move |_| {
        open_sig.set(true);
        ctrl.toggle();
        Ok(())
    })
    .expect("task toggle");
    rt.settle_tasks().expect("settle toggle");
    assert_eq!(
        *seen.borrow(),
        vec![(false, ChangeReason::Imperative)],
        "toggle() must sync controlled source=true first and propose close(false)"
    );
}

#[test]
fn controlled_hover_popover_sync_open_does_not_steal_focus() {
    let ctrl_slot: Rc<RefCell<Option<PopoverController>>> = Rc::new(RefCell::new(None));
    let mut rt = Runtime::with_clock(FakeClock::new());
    rt.mount({
        let ctrl_slot = Rc::clone(&ctrl_slot);
        move || {
            let open_sig = signal(false);
            let ctrl = PopoverController::new(
                PopoverOptions::default()
                    .triggers(PopoverTrigger::HOVER)
                    .open(PopoverOpen::Controlled(open_sig))
                    .on_open_change(move |open: bool, _details: ChangeDetails| {
                        open_sig.set(open);
                    }),
            )?;
            *ctrl_slot.borrow_mut() = Some(ctrl.clone());
            view! {
                <view>
                    <button aria:label="Outside button">"Outside"</button>
                    <Popover
                        label="Hover panel"
                        trigger_label="Hover trigger"
                        controller={ctrl}
                        trigger={trigger("Hover me")}
                    >
                        <button aria:label="Inside hover panel">"Inside"</button>
                    </Popover>
                </view>
            }
        }
    })
    .expect("mount controlled hover popover");

    let ctrl = ctrl_slot.borrow().clone().expect("controller");
    let outside = label_id(&rt, "Outside button");
    let hover_trigger = label_id(&rt, "Hover trigger");
    rt.focus_node(outside).expect("focus outside");

    // 悬停触发打开（受控回调同步写回 open_sig = true）：面板打开但不得夺取焦点。
    send_pointer(
        &mut rt,
        PointerEventKind::Move,
        PointerType::Mouse,
        Some(hover_trigger),
    );
    assert!(ctrl.is_open());
    assert_eq!(
        rt.presentation().expect("snapshot").focus(),
        Some(outside),
        "controlled hover-open Popover must not steal focus into the panel"
    );
}

#[test]
fn controlled_hover_popover_retains_hover_close_when_parent_ignores_close_proposal() {
    let ctrl_slot: Rc<RefCell<Option<PopoverController>>> = Rc::new(RefCell::new(None));
    let log: Rc<RefCell<Vec<(bool, ChangeReason)>>> = Rc::new(RefCell::new(Vec::new()));
    let mut rt = Runtime::with_clock(FakeClock::new());
    rt.mount({
        let ctrl_slot = Rc::clone(&ctrl_slot);
        let log = Rc::clone(&log);
        move || {
            let open_sig = signal(false);
            let ctrl = PopoverController::new(
                PopoverOptions::default()
                    .triggers(PopoverTrigger::HOVER)
                    .open(PopoverOpen::Controlled(open_sig))
                    .on_open_change(move |open: bool, details: ChangeDetails| {
                        log.borrow_mut().push((open, details.reason()));
                        // 只接受打开，故意忽略关闭提案（保持 open_sig = true）。
                        if open {
                            open_sig.set(true);
                        }
                    }),
            )?;
            *ctrl_slot.borrow_mut() = Some(ctrl.clone());
            view! {
                <view>
                    <button aria:label="Away">"Away"</button>
                    <Popover
                        label="Hover controlled panel"
                        trigger_label="Hover controlled trigger"
                        controller={ctrl}
                        trigger={trigger("Hover controlled")}
                    >
                        <text>"Hover body"</text>
                    </Popover>
                </view>
            }
        }
    })
    .expect("mount controlled hover popover");

    let ctrl = ctrl_slot.borrow().clone().expect("controller");
    let trigger_id = label_id(&rt, "Hover controlled trigger");
    let away = label_id(&rt, "Away");

    // 悬停进入打开，移出提出关闭但父级忽略；再次悬停并移出必须仍能发出 TriggerHover 关闭提案。
    send_pointer(
        &mut rt,
        PointerEventKind::Move,
        PointerType::Mouse,
        Some(trigger_id),
    );
    assert!(ctrl.is_open());
    send_pointer(
        &mut rt,
        PointerEventKind::Move,
        PointerType::Mouse,
        Some(away),
    );
    assert!(ctrl.is_open());

    send_pointer(
        &mut rt,
        PointerEventKind::Move,
        PointerType::Mouse,
        Some(trigger_id),
    );
    send_pointer(
        &mut rt,
        PointerEventKind::Move,
        PointerType::Mouse,
        Some(away),
    );
    assert!(ctrl.is_open());

    assert_eq!(
        *log.borrow(),
        vec![
            (true, ChangeReason::TriggerHover),
            (false, ChangeReason::TriggerHover),
            (false, ChangeReason::TriggerHover),
        ],
        "ignored close proposal must not clear hover_open before close commits"
    );
}

#[test]
fn controlled_popover_ignored_hover_open_does_not_poison_programmatic_open_and_toast_pause_notifies()
 {
    // 1. 受控 Popover（HOVER | CLICK）：父级忽略 hover 打开提案后，`hover_open` 不得残留 `true`；
    //    随后父级程序化打开（`open_sig.set(true)`），移出指针不得关闭，点击触发器必须提出关闭而非被误当作 hover pin。
    let ctrl_slot: Rc<RefCell<Option<PopoverController>>> = Rc::new(RefCell::new(None));
    let sig_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let log: Rc<RefCell<Vec<(bool, ChangeReason)>>> = Rc::new(RefCell::new(Vec::new()));
    let mut rt = Runtime::with_clock(FakeClock::new());
    rt.mount({
        let ctrl_slot = Rc::clone(&ctrl_slot);
        let sig_slot = Rc::clone(&sig_slot);
        let log = Rc::clone(&log);
        move || {
            let open_sig = signal(false);
            *sig_slot.borrow_mut() = Some(open_sig);
            let ctrl = PopoverController::new(
                PopoverOptions::default()
                    .triggers(PopoverTrigger::HOVER | PopoverTrigger::CLICK)
                    .open(PopoverOpen::Controlled(open_sig))
                    .on_open_change(move |open: bool, details: ChangeDetails| {
                        log.borrow_mut().push((open, details.reason()));
                        // 忽略 hover 打开，仅响应后续点击关闭。
                        if !open {
                            open_sig.set(false);
                        }
                    }),
            )?;
            *ctrl_slot.borrow_mut() = Some(ctrl.clone());
            view! {
                <view>
                    <button aria:label="Outside hover">"Outside"</button>
                    <Popover
                        label="Hybrid panel"
                        trigger_label="Hybrid trigger"
                        controller={ctrl}
                        trigger={trigger("Hybrid")}
                    >
                        <text>"Hybrid body"</text>
                    </Popover>
                </view>
            }
        }
    })
    .expect("mount hybrid controlled popover");

    let ctrl = ctrl_slot.borrow().clone().expect("controller");
    let open_sig = sig_slot.borrow().expect("open_sig");
    let trigger_id = label_id(&rt, "Hybrid trigger");
    let outside = label_id(&rt, "Outside hover");

    // 悬停进入触发器 -> 父级忽略 hover 打开；随后移出触发器。
    send_pointer(
        &mut rt,
        PointerEventKind::Move,
        PointerType::Mouse,
        Some(trigger_id),
    );
    assert!(!ctrl.is_open());
    send_pointer(
        &mut rt,
        PointerEventKind::Move,
        PointerType::Mouse,
        Some(outside),
    );
    assert!(!ctrl.is_open());

    // 父级程序化打开。
    let scope = rt.task_scope();
    let t = rt.spawn_task(scope, |_| ()).expect("spawn open");
    rt.task_done(t, move |_| {
        open_sig.set(true);
        Ok(())
    })
    .expect("task open");
    rt.settle_tasks().expect("settle open");
    rt.settle_observations().expect("settle obs");
    assert!(ctrl.is_open());

    // 指针移入再移出触发器：程序化打开的面板不应因残留 `hover_open` 被移出关闭。
    send_pointer(
        &mut rt,
        PointerEventKind::Move,
        PointerType::Mouse,
        Some(trigger_id),
    );
    send_pointer(
        &mut rt,
        PointerEventKind::Move,
        PointerType::Mouse,
        Some(outside),
    );
    assert!(
        ctrl.is_open(),
        "programmatically opened popover must not dismiss on hover leave after an earlier rejected hover open"
    );

    // 点击触发器必须正常关闭（不能被残留 `hover_open` 当成 pin 分支吞掉）。
    rt.click_node(trigger_id).expect("click hybrid trigger");
    assert!(
        !ctrl.is_open(),
        "clicking trigger on programmatically opened popover must close it"
    );
    assert_eq!(
        *log.borrow(),
        vec![
            (true, ChangeReason::TriggerHover),
            (false, ChangeReason::TriggerPress),
        ]
    );

    // 2. `ToastQueue::hover()` 与 `ToastQueue::focus()` 改变暂停状态时必须通知订阅者。
    let queue_slot: Rc<RefCell<Option<ToastQueue>>> = Rc::new(RefCell::new(None));
    let mut toast_rt = Runtime::with_clock(FakeClock::new());
    toast_rt
        .mount({
            let queue_slot = Rc::clone(&queue_slot);
            move || {
                let queue = ToastQueue::new(ToastOptions::default())?;
                *queue_slot.borrow_mut() = Some(queue.clone());
                view! { <ToastHost controller={queue} /> }
            }
        })
        .expect("mount toast host");
    let queue = queue_slot.borrow().clone().expect("toast queue");
    let notifications = Rc::new(Cell::new(0usize));
    let _sub = queue.subscribe({
        let n = Rc::clone(&notifications);
        move || n.set(n.get() + 1)
    });
    let tscope = toast_rt.task_scope();
    let tid = Rc::new(Cell::new(None));
    let tp = toast_rt.spawn_task(tscope, |_| ()).expect("spawn toast");
    toast_rt
        .task_done(tp, {
            let queue = queue.clone();
            let tid = Rc::clone(&tid);
            move |_| {
                tid.set(queue.push(ToastRequest::new("Pause notify")));
                Ok(())
            }
        })
        .expect("task toast");
    toast_rt.settle_tasks().expect("settle toast");
    let id = tid.get().expect("toast id");
    notifications.set(0);

    let th = toast_rt.spawn_task(tscope, |_| ()).expect("spawn hover");
    toast_rt
        .task_done(th, {
            let queue = queue.clone();
            move |_| {
                queue.hover(id, true);
                assert_eq!(queue.is_paused(id), Some(true));
                queue.hover(id, false);
                assert_eq!(queue.is_paused(id), Some(false));
                queue.focus(id, true);
                assert_eq!(queue.is_paused(id), Some(true));
                queue.focus(id, false);
                assert_eq!(queue.is_paused(id), Some(false));
                Ok(())
            }
        })
        .expect("task hover");
    toast_rt.settle_tasks().expect("settle hover");
    assert_eq!(
        notifications.get(),
        4,
        "hover and focus pause/resume transitions must notify ToastQueue subscribers"
    );
}

#[test]
fn controlled_popover_presyncs_before_close_and_callback_writeback_reentry() {
    let ctrl_slot: Rc<RefCell<Option<PopoverController>>> = Rc::new(RefCell::new(None));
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
            let ctrl = PopoverController::new(
                PopoverOptions::default()
                    .open(PopoverOpen::Controlled(open_sig))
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
                <Popover
                    label="SyncPopover"
                    trigger_label="SyncPopover trigger"
                    controller={ctrl}
                    trigger={trigger("SyncPopover")}
                >
                    <text>"Body"</text>
                </Popover>
            }
        }
    })
    .expect("mount sync controlled popover");

    let ctrl = ctrl_slot.borrow().clone().expect("popover controller");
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
}

#[test]
fn controlled_popover_open_preemption_hover_presync_and_async_outside_press() {
    // 1. 受控 `Popover::open()`：订阅者在预同步通知内调用 `close()`，外层陈旧 `open()` 必须被抢占放弃。
    let ctrl_slot: Rc<RefCell<Option<PopoverController>>> = Rc::new(RefCell::new(None));
    let sig_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let seen: Rc<RefCell<Vec<(bool, ChangeReason)>>> = Rc::new(RefCell::new(Vec::new()));
    let mut rt = Runtime::with_clock(FakeClock::new());
    rt.mount({
        let ctrl_slot = Rc::clone(&ctrl_slot);
        let sig_slot = Rc::clone(&sig_slot);
        let seen = Rc::clone(&seen);
        move || {
            let open_sig = signal(false);
            *sig_slot.borrow_mut() = Some(open_sig);
            let seen_cb = Rc::clone(&seen);
            let ctrl = PopoverController::new(
                PopoverOptions::default()
                    .open(PopoverOpen::Controlled(open_sig))
                    .on_open_change(move |open: bool, details: ChangeDetails| {
                        seen_cb.borrow_mut().push((open, details.reason()));
                        open_sig.set(open);
                    }),
            )?;
            *ctrl_slot.borrow_mut() = Some(ctrl.clone());
            view! {
                <Popover
                    label="OpenPreempt"
                    trigger_label="OpenPreempt trigger"
                    controller={ctrl}
                    trigger={trigger("OpenPreempt")}
                >
                    <text>"Body"</text>
                </Popover>
            }
        }
    })
    .expect("mount open-preempt popover");

    let ctrl = ctrl_slot.borrow().clone().expect("controller");
    let open_sig = sig_slot.borrow().expect("open_sig");
    let preempted = Rc::new(Cell::new(false));
    let _sub = ctrl.subscribe({
        let c = ctrl.clone();
        let preempted = Rc::clone(&preempted);
        move || {
            if c.is_open() && !preempted.replace(true) {
                c.close();
            }
        }
    });
    let scope = rt.task_scope();
    let t1 = rt.spawn_task(scope, |_| ()).expect("spawn open preempt");
    rt.task_done(t1, {
        let c = ctrl.clone();
        move |_| {
            open_sig.set(true);
            c.open();
            assert!(!open_sig.get());
            Ok(())
        }
    })
    .expect("task open preempt");
    rt.settle_tasks().expect("settle open preempt");
    rt.settle_observations().expect("obs open preempt");
    assert!(preempted.get());
    assert!(
        !ctrl.is_open(),
        "stale outer Popover::open() must not override subscriber close()"
    );
    assert_eq!(
        *seen.borrow(),
        vec![(false, ChangeReason::Imperative)],
        "preempted outer Popover::open() must not fire on_open_change(true)"
    );

    // 2. 受控 hover `Popover`：外部先将 `open_sig` 置 false 且尚未 `settle_observations()` 时，
    //    指针进入 trigger 必须先同步外部关闭态再提议 `on_open_change(true, TriggerHover)`。
    let hover_ctrl_slot: Rc<RefCell<Option<PopoverController>>> = Rc::new(RefCell::new(None));
    let hover_sig_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let hover_seen: Rc<RefCell<Vec<(bool, ChangeReason)>>> = Rc::new(RefCell::new(Vec::new()));
    let mut rt2 = Runtime::with_clock(FakeClock::new());
    rt2.mount({
        let hover_ctrl_slot = Rc::clone(&hover_ctrl_slot);
        let hover_sig_slot = Rc::clone(&hover_sig_slot);
        let hover_seen = Rc::clone(&hover_seen);
        move || {
            let open_sig = signal(true);
            *hover_sig_slot.borrow_mut() = Some(open_sig);
            let seen_cb = Rc::clone(&hover_seen);
            let ctrl = PopoverController::new(
                PopoverOptions::default()
                    .open(PopoverOpen::Controlled(open_sig))
                    .triggers(PopoverTrigger::HOVER)
                    .on_open_change(move |open: bool, details: ChangeDetails| {
                        seen_cb.borrow_mut().push((open, details.reason()));
                        open_sig.set(open);
                    }),
            )?;
            *hover_ctrl_slot.borrow_mut() = Some(ctrl.clone());
            view! {
                <Popover
                    label="HoverPresync"
                    trigger_label="HoverPresync trigger"
                    controller={ctrl}
                    trigger={trigger("HoverPresync")}
                >
                    <text>"Body"</text>
                </Popover>
            }
        }
    })
    .expect("mount hover presync popover");

    let hover_ctrl = hover_ctrl_slot.borrow().clone().expect("hover controller");
    let hover_sig = hover_sig_slot.borrow().expect("hover open_sig");
    let hover_trigger = label_id(&rt2, "HoverPresync trigger");
    let scope2 = rt2.task_scope();
    let t_close = rt2.spawn_task(scope2, |_| ()).expect("spawn close signal");
    rt2.task_done(t_close, move |_| {
        hover_sig.set(false);
        Ok(())
    })
    .expect("task close signal");
    rt2.settle_tasks().expect("settle close signal");
    // 不调用 settle_observations：直接派发指针进入 trigger。
    send_pointer(
        &mut rt2,
        PointerEventKind::Move,
        PointerType::Mouse,
        Some(hover_trigger),
    );
    assert!(hover_ctrl.is_open());
    assert_eq!(
        *hover_seen.borrow(),
        vec![(true, ChangeReason::TriggerHover)],
        "hover trigger enter must pre-sync controlled open=false before checking !is_open()"
    );

    // 3. 受控 `Popover` 延迟写回 `OutsidePress`：跨异步回合仍保留 `OutsidePress` 原因，不把焦点错误还给 trigger。
    let async_ctrl_slot: Rc<RefCell<Option<PopoverController>>> = Rc::new(RefCell::new(None));
    let async_sig_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let mut rt3 = Runtime::with_clock(FakeClock::new());
    rt3.mount({
        let async_ctrl_slot = Rc::clone(&async_ctrl_slot);
        let async_sig_slot = Rc::clone(&async_sig_slot);
        move || {
            let open_sig = signal(true);
            *async_sig_slot.borrow_mut() = Some(open_sig);
            let ctrl = PopoverController::new(
                PopoverOptions::default()
                    .open(PopoverOpen::Controlled(open_sig))
                    .on_open_change(|_open: bool, _details: ChangeDetails| {
                        // 故意不同步写回 open_sig，等待后续回合异步写回。
                    }),
            )?;
            *async_ctrl_slot.borrow_mut() = Some(ctrl.clone());
            view! {
                <view>
                    <button aria:label="Other focus">"Other"</button>
                    <Popover
                        label="AsyncOutside"
                        trigger_label="AsyncOutside trigger"
                        controller={ctrl}
                        trigger={trigger("AsyncOutside")}
                    >
                        <text>"Body"</text>
                    </Popover>
                </view>
            }
        }
    })
    .expect("mount async outside popover");

    let async_ctrl = async_ctrl_slot.borrow().clone().expect("async ctrl");
    let async_sig = async_sig_slot.borrow().expect("async sig");
    let other_id = label_id(&rt3, "Other focus");
    let trigger_id = label_id(&rt3, "AsyncOutside trigger");
    rt3.focus_node(other_id).expect("focus other");
    let scope3 = rt3.task_scope();
    let t_out = rt3.spawn_task(scope3, |_| ()).expect("spawn outside");
    rt3.task_done(t_out, {
        let c = async_ctrl.clone();
        move |_| {
            c.outside_press_with_source(Some(ChangeSource::Mouse));
            Ok(())
        }
    })
    .expect("task outside");
    rt3.settle_tasks().expect("settle outside");
    rt3.settle_observations().expect("obs while pending");
    assert!(async_ctrl.is_open());

    let t_wb = rt3.spawn_task(scope3, |_| ()).expect("spawn writeback");
    rt3.task_done(t_wb, move |_| {
        async_sig.set(false);
        Ok(())
    })
    .expect("task writeback");
    rt3.settle_tasks().expect("settle writeback");
    rt3.settle_observations().expect("obs writeback");
    assert!(!async_ctrl.is_open());
    assert_ne!(
        rt3.presentation().expect("snapshot").focus(),
        Some(trigger_id),
        "async OutsidePress writeback must preserve OutsidePress reason and not restore focus to trigger"
    );
}

#[test]
fn controlled_popover_async_hover_open_child_cascade_source_and_passive_hover_preserve_close() {
    use zenui::ui::behavior::kernel::ChangeOptions;

    // 1. 受控父级延迟关闭（来源 Agent）必须把 `ParentClose + Agent` 级联到已打开的子 Popover，
    //    而不是退化成 `Programmatic`。
    let parent_slot: Rc<RefCell<Option<PopoverController>>> = Rc::new(RefCell::new(None));
    let parent_sig_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let child_events: Rc<RefCell<Vec<(bool, ChangeReason, ChangeSource)>>> =
        Rc::new(RefCell::new(Vec::new()));
    let mut rt1 = Runtime::with_clock(FakeClock::new());
    rt1.mount({
        let parent_slot = Rc::clone(&parent_slot);
        let parent_sig_slot = Rc::clone(&parent_sig_slot);
        let child_events = Rc::clone(&child_events);
        move || {
            let parent_open = signal(true);
            *parent_sig_slot.borrow_mut() = Some(parent_open);
            let parent = PopoverController::new(
                PopoverOptions::default()
                    .open(PopoverOpen::Controlled(parent_open))
                    .on_open_change(|_open: bool, _details: ChangeDetails| {
                        // 故意异步延迟写回。
                    }),
            )?;
            let child_cb = Rc::clone(&child_events);
            let child = PopoverController::child_of(
                &parent,
                PopoverOptions::default()
                    .open(PopoverOpen::Uncontrolled(true))
                    .on_open_change(move |open: bool, details: ChangeDetails| {
                        child_cb
                            .borrow_mut()
                            .push((open, details.reason(), details.source()));
                    }),
            )?;
            *parent_slot.borrow_mut() = Some(parent.clone());
            view! {
                <Popover
                    label="AsyncParent"
                    trigger_label="AsyncParent trigger"
                    controller={parent}
                    trigger={trigger("AsyncParent")}
                >
                    <Popover
                        label="AsyncChild"
                        trigger_label="AsyncChild trigger"
                        controller={child}
                        trigger={trigger("AsyncChild")}
                    >
                        <text>"Child body"</text>
                    </Popover>
                </Popover>
            }
        }
    })
    .expect("mount nested async close popover");

    let parent_ctrl = parent_slot.borrow().clone().expect("parent ctrl");
    let parent_sig = parent_sig_slot.borrow().expect("parent sig");
    let scope1 = rt1.task_scope();
    let t_close = rt1.spawn_task(scope1, |_| ()).expect("spawn agent close");
    rt1.task_done(t_close, {
        let p = parent_ctrl.clone();
        move |_| {
            p.close_with_options(ChangeOptions::new().with_source(ChangeSource::Agent));
            Ok(())
        }
    })
    .expect("task agent close");
    rt1.settle_tasks().expect("settle agent close");
    rt1.settle_observations().expect("obs pending close");
    assert!(parent_ctrl.is_open());
    assert!(child_events.borrow().is_empty());

    let t_wb = rt1.spawn_task(scope1, |_| ()).expect("spawn writeback");
    rt1.task_done(t_wb, move |_| {
        parent_sig.set(false);
        Ok(())
    })
    .expect("task writeback");
    rt1.settle_tasks().expect("settle writeback");
    rt1.settle_observations().expect("obs writeback");
    assert!(!parent_ctrl.is_open());
    assert_eq!(
        *child_events.borrow(),
        vec![(false, ChangeReason::ParentClose, ChangeSource::Agent)],
        "delayed controlled parent close must forward original ChangeSource to child cascade"
    );

    // 2. 受控悬停 Popover（`CLICK | HOVER`）异步写回打开：
    //    不得抢走键盘焦点、离开后能关闭，且悬停打开期间点击触发器应固定（不立刻关闭）。
    let hover_slot: Rc<RefCell<Option<PopoverController>>> = Rc::new(RefCell::new(None));
    let hover_sig_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let hover_events: Rc<RefCell<Vec<(bool, ChangeReason)>>> = Rc::new(RefCell::new(Vec::new()));
    let mut rt2 = Runtime::with_clock(FakeClock::new());
    rt2.mount({
        let hover_slot = Rc::clone(&hover_slot);
        let hover_sig_slot = Rc::clone(&hover_sig_slot);
        let hover_events = Rc::clone(&hover_events);
        move || {
            let open_sig = signal(false);
            *hover_sig_slot.borrow_mut() = Some(open_sig);
            let ev_cb = Rc::clone(&hover_events);
            let ctrl = PopoverController::new(
                PopoverOptions::default()
                    .open(PopoverOpen::Controlled(open_sig))
                    .triggers(PopoverTrigger::CLICK | PopoverTrigger::HOVER)
                    .on_open_change(move |open: bool, details: ChangeDetails| {
                        ev_cb.borrow_mut().push((open, details.reason()));
                    }),
            )?;
            *hover_slot.borrow_mut() = Some(ctrl.clone());
            view! {
                <view>
                    <button aria:label="KeepFocus">"Keep"</button>
                    <Popover
                        label="AsyncHoverPanel"
                        trigger_label="AsyncHover trigger"
                        controller={ctrl}
                        trigger={trigger("AsyncHover")}
                    >
                        <button aria:label="InsidePanel">"Inside"</button>
                    </Popover>
                </view>
            }
        }
    })
    .expect("mount async hover popover");

    let hover_ctrl = hover_slot.borrow().clone().expect("hover ctrl");
    let hover_sig = hover_sig_slot.borrow().expect("hover sig");
    let keep_id = label_id(&rt2, "KeepFocus");
    let hover_trigger = label_id(&rt2, "AsyncHover trigger");
    rt2.focus_node(keep_id).expect("focus keep");
    send_pointer(
        &mut rt2,
        PointerEventKind::Move,
        PointerType::Mouse,
        Some(hover_trigger),
    );
    // 中间先结算一次观察（仍为 false），再由后续任务写回 true。
    rt2.settle_observations().expect("obs while closed");
    assert!(!hover_ctrl.is_open());

    let scope2 = rt2.task_scope();
    let t_open = rt2.spawn_task(scope2, |_| ()).expect("spawn hover open");
    rt2.task_done(t_open, move |_| {
        hover_sig.set(true);
        Ok(())
    })
    .expect("task hover open");
    rt2.settle_tasks().expect("settle hover open");
    rt2.settle_observations().expect("obs hover open");
    assert!(hover_ctrl.is_open());
    assert_eq!(
        rt2.presentation().expect("snapshot").focus(),
        Some(keep_id),
        "controlled async hover open must not steal keyboard focus"
    );

    // 悬停打开后点击触发器应固定面板，不提出关闭提案。
    rt2.click_node(hover_trigger).expect("click to pin");
    assert_eq!(
        *hover_events.borrow(),
        vec![(true, ChangeReason::TriggerHover)],
        "clicking trigger while hover-opened must pin instead of proposing close"
    );

    // 再次从关闭态异步悬停打开，不点击固定，直接指针离开 -> 必须提出 `TriggerHover` 关闭。
    let t_reset = rt2.spawn_task(scope2, |_| ()).expect("spawn reset");
    rt2.task_done(t_reset, move |_| {
        hover_sig.set(false);
        Ok(())
    })
    .expect("task reset");
    rt2.settle_tasks().expect("settle reset");
    rt2.settle_observations().expect("obs reset");
    send_pointer(
        &mut rt2,
        PointerEventKind::Move,
        PointerType::Mouse,
        Some(keep_id),
    );
    send_pointer(
        &mut rt2,
        PointerEventKind::Move,
        PointerType::Mouse,
        Some(hover_trigger),
    );
    let t_open2 = rt2.spawn_task(scope2, |_| ()).expect("spawn hover open 2");
    rt2.task_done(t_open2, move |_| {
        hover_sig.set(true);
        Ok(())
    })
    .expect("task hover open 2");
    rt2.settle_tasks().expect("settle hover open 2");
    rt2.settle_observations().expect("obs hover open 2");
    assert!(hover_ctrl.is_open());
    send_pointer(
        &mut rt2,
        PointerEventKind::Move,
        PointerType::Mouse,
        Some(keep_id),
    );
    assert_eq!(
        hover_events.borrow().last().copied(),
        Some((false, ChangeReason::TriggerHover)),
        "controlled async hover open must dismiss on pointer leave"
    );

    // 3. 受控悬停 Popover 在 `OutsidePress` 待异步写回期间发生被动悬停进入：
    //    不得清掉待消费的 `OutsidePress` 原因，延迟写回 `false` 后焦点不能被错误拉回 trigger。
    let passive_slot: Rc<RefCell<Option<PopoverController>>> = Rc::new(RefCell::new(None));
    let passive_sig_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let mut rt3 = Runtime::with_clock(FakeClock::new());
    rt3.mount({
        let passive_slot = Rc::clone(&passive_slot);
        let passive_sig_slot = Rc::clone(&passive_sig_slot);
        move || {
            let open_sig = signal(true);
            *passive_sig_slot.borrow_mut() = Some(open_sig);
            let ctrl = PopoverController::new(
                PopoverOptions::default()
                    .open(PopoverOpen::Controlled(open_sig))
                    .triggers(PopoverTrigger::CLICK | PopoverTrigger::HOVER)
                    .on_open_change(|_open: bool, _details: ChangeDetails| {}),
            )?;
            *passive_slot.borrow_mut() = Some(ctrl.clone());
            view! {
                <view>
                    <button aria:label="OutsideBtn">"Outside"</button>
                    <Popover
                        label="PassiveHoverClose"
                        trigger_label="PassiveHover trigger"
                        controller={ctrl}
                        trigger={trigger("PassiveHover")}
                    >
                        <text>"Body"</text>
                    </Popover>
                </view>
            }
        }
    })
    .expect("mount passive hover close popover");

    let passive_ctrl = passive_slot.borrow().clone().expect("passive ctrl");
    let passive_sig = passive_sig_slot.borrow().expect("passive sig");
    let outside_btn = label_id(&rt3, "OutsideBtn");
    let passive_trigger = label_id(&rt3, "PassiveHover trigger");
    rt3.focus_node(outside_btn).expect("focus outside");
    let scope3 = rt3.task_scope();
    let t_out = rt3.spawn_task(scope3, |_| ()).expect("spawn outside");
    rt3.task_done(t_out, {
        let c = passive_ctrl.clone();
        move |_| {
            c.outside_press_with_source(Some(ChangeSource::Mouse));
            Ok(())
        }
    })
    .expect("task outside");
    rt3.settle_tasks().expect("settle outside");
    // 在父级异步写回前，指针被动滑过 trigger：不得抹掉 pending OutsidePress。
    send_pointer(
        &mut rt3,
        PointerEventKind::Move,
        PointerType::Mouse,
        Some(passive_trigger),
    );
    let t_wb3 = rt3.spawn_task(scope3, |_| ()).expect("spawn wb3");
    rt3.task_done(t_wb3, move |_| {
        passive_sig.set(false);
        Ok(())
    })
    .expect("task wb3");
    rt3.settle_tasks().expect("settle wb3");
    rt3.settle_observations().expect("obs wb3");
    assert!(!passive_ctrl.is_open());
    assert_ne!(
        rt3.presentation().expect("snapshot").focus(),
        Some(passive_trigger),
        "passive pointer hover during pending async OutsidePress must not clear reason or restore focus to trigger"
    );

    // 4. 在途异步关闭（含子级联来源）与在途异步悬停打开期间收到 `anchor_visible(true)`：
    //    均不得抹掉 `pending_async_close` / `pending_async_open` 或弹层栈的待消费原因。
    let vis_close_parent: Rc<RefCell<Option<PopoverController>>> = Rc::new(RefCell::new(None));
    let vis_close_sig: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let vis_child_events: Rc<RefCell<Vec<(bool, ChangeReason, ChangeSource)>>> =
        Rc::new(RefCell::new(Vec::new()));
    let mut rt4 = Runtime::with_clock(FakeClock::new());
    rt4.mount({
        let vis_close_parent = Rc::clone(&vis_close_parent);
        let vis_close_sig = Rc::clone(&vis_close_sig);
        let vis_child_events = Rc::clone(&vis_child_events);
        move || {
            let open_sig = signal(true);
            *vis_close_sig.borrow_mut() = Some(open_sig);
            let parent = PopoverController::new(
                PopoverOptions::default()
                    .open(PopoverOpen::Controlled(open_sig))
                    .on_open_change(|_open: bool, _details: ChangeDetails| {}),
            )?;
            let child_cb = Rc::clone(&vis_child_events);
            let child = PopoverController::child_of(
                &parent,
                PopoverOptions::default()
                    .open(PopoverOpen::Uncontrolled(true))
                    .on_open_change(move |open: bool, details: ChangeDetails| {
                        child_cb
                            .borrow_mut()
                            .push((open, details.reason(), details.source()));
                    }),
            )?;
            *vis_close_parent.borrow_mut() = Some(parent.clone());
            view! {
                <view>
                    <button aria:label="VisOutside">"Outside"</button>
                    <Popover
                        label="VisParent"
                        trigger_label="VisParent trigger"
                        controller={parent}
                        trigger={trigger("VisParent")}
                    >
                        <Popover
                            label="VisChild"
                            trigger_label="VisChild trigger"
                            controller={child}
                            trigger={trigger("VisChild")}
                        >
                            <text>"Child"</text>
                        </Popover>
                    </Popover>
                </view>
            }
        }
    })
    .expect("mount anchor_visible async close popover");

    let p4 = vis_close_parent.borrow().clone().expect("p4");
    let sig4 = vis_close_sig.borrow().expect("sig4");
    let vis_outside = label_id(&rt4, "VisOutside");
    let vis_trigger = label_id(&rt4, "VisParent trigger");
    rt4.focus_node(vis_outside).expect("focus vis outside");
    let scope4 = rt4.task_scope();
    let t_out4 = rt4.spawn_task(scope4, |_| ()).expect("spawn out4");
    rt4.task_done(t_out4, {
        let p = p4.clone();
        move |_| {
            p.outside_press_with_source(Some(ChangeSource::Mouse));
            // 异步关闭待写回期间到达 `anchor_visible(true)`：必须保持 OutsidePress 与 Mouse 来源。
            p.anchor_visible(true);
            Ok(())
        }
    })
    .expect("task out4");
    rt4.settle_tasks().expect("settle out4");
    let t_wb4 = rt4.spawn_task(scope4, |_| ()).expect("spawn wb4");
    rt4.task_done(t_wb4, move |_| {
        sig4.set(false);
        Ok(())
    })
    .expect("task wb4");
    rt4.settle_tasks().expect("settle wb4");
    rt4.settle_observations().expect("obs wb4");
    assert!(!p4.is_open());
    assert_ne!(
        rt4.presentation().expect("snapshot").focus(),
        Some(vis_trigger),
        "anchor_visible(true) during pending async OutsidePress must not restore focus to trigger"
    );
    assert_eq!(
        *vis_child_events.borrow(),
        vec![(false, ChangeReason::ParentClose, ChangeSource::Mouse)],
        "anchor_visible(true) during pending async close must preserve child cascade source"
    );

    // 5. `anchor_hidden_dismiss(false)` 的受控 Popover 在途异步 `OutsidePress` 关闭期间收到 `anchor_visible(false)` + `anchor_visible(true)`：
    //    不触发关闭时不得清除 `pending_async_close`，延迟写回后仍保留 `OutsidePress` 与子级联来源 `Mouse`。
    let nh_parent_slot: Rc<RefCell<Option<PopoverController>>> = Rc::new(RefCell::new(None));
    let nh_sig_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let nh_child_events: Rc<RefCell<Vec<(bool, ChangeReason, ChangeSource)>>> =
        Rc::new(RefCell::new(Vec::new()));
    let mut rt5 = Runtime::with_clock(FakeClock::new());
    rt5.mount({
        let nh_parent_slot = Rc::clone(&nh_parent_slot);
        let nh_sig_slot = Rc::clone(&nh_sig_slot);
        let nh_child_events = Rc::clone(&nh_child_events);
        move || {
            let open_sig = signal(true);
            *nh_sig_slot.borrow_mut() = Some(open_sig);
            let parent = PopoverController::new(
                PopoverOptions::default()
                    .open(PopoverOpen::Controlled(open_sig))
                    .anchor_hidden_dismiss(false)
                    .on_open_change(|_open: bool, _details: ChangeDetails| {}),
            )?;
            let child_cb = Rc::clone(&nh_child_events);
            let child = PopoverController::child_of(
                &parent,
                PopoverOptions::default()
                    .open(PopoverOpen::Uncontrolled(true))
                    .on_open_change(move |open: bool, details: ChangeDetails| {
                        child_cb
                            .borrow_mut()
                            .push((open, details.reason(), details.source()));
                    }),
            )?;
            *nh_parent_slot.borrow_mut() = Some(parent.clone());
            view! {
                <view>
                    <button aria:label="NhOutside">"Outside"</button>
                    <Popover
                        label="NhParent"
                        trigger_label="NhParent trigger"
                        controller={parent}
                        trigger={trigger("NhParent")}
                    >
                        <Popover
                            label="NhChild"
                            trigger_label="NhChild trigger"
                            controller={child}
                            trigger={trigger("NhChild")}
                        >
                            <text>"Child"</text>
                        </Popover>
                    </Popover>
                </view>
            }
        }
    })
    .expect("mount anchor_hidden_dismiss(false) popover");

    let p5 = nh_parent_slot.borrow().clone().expect("p5");
    let sig5 = nh_sig_slot.borrow().expect("sig5");
    let nh_outside = label_id(&rt5, "NhOutside");
    let nh_trigger = label_id(&rt5, "NhParent trigger");
    rt5.focus_node(nh_outside).expect("focus nh outside");
    let scope5 = rt5.task_scope();
    let t5_a = rt5.spawn_task(scope5, |_| ()).expect("spawn t5a");
    rt5.task_done(t5_a, {
        let p = p5.clone();
        move |_| {
            p.outside_press_with_source(Some(ChangeSource::Mouse));
            p.anchor_visible(false);
            p.anchor_visible(true);
            Ok(())
        }
    })
    .expect("task t5a");
    rt5.settle_tasks().expect("settle t5a");
    rt5.settle_observations().expect("obs while pending t5");
    let t5_b = rt5.spawn_task(scope5, |_| ()).expect("spawn t5b");
    rt5.task_done(t5_b, move |_| {
        sig5.set(false);
        Ok(())
    })
    .expect("task t5b");
    rt5.settle_tasks().expect("settle t5b");
    rt5.settle_observations().expect("obs t5b");
    assert!(!p5.is_open());
    assert_ne!(
        rt5.presentation().expect("snapshot").focus(),
        Some(nh_trigger),
        "anchor_visible(false) with anchor_hidden_dismiss(false) must not clear pending OutsidePress reason"
    );
    assert_eq!(
        *nh_child_events.borrow(),
        vec![(false, ChangeReason::ParentClose, ChangeSource::Mouse)],
        "anchor_visible(false) with anchor_hidden_dismiss(false) must preserve child cascade source"
    );

    // 6. 受控纯 HOVER Popover 在途异步悬停打开期间触发器被动获得焦点（且未启用 FOCUS 触发器）：
    //    不得清空 `pending_async_open`，异步写回 `true` 后仍不得抢焦点且离开可正常关闭。
    let hf_slot: Rc<RefCell<Option<PopoverController>>> = Rc::new(RefCell::new(None));
    let hf_sig_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let hf_events: Rc<RefCell<Vec<(bool, ChangeReason)>>> = Rc::new(RefCell::new(Vec::new()));
    let mut rt6 = Runtime::with_clock(FakeClock::new());
    rt6.mount({
        let hf_slot = Rc::clone(&hf_slot);
        let hf_sig_slot = Rc::clone(&hf_sig_slot);
        let hf_events = Rc::clone(&hf_events);
        move || {
            let open_sig = signal(false);
            *hf_sig_slot.borrow_mut() = Some(open_sig);
            let ev_cb = Rc::clone(&hf_events);
            let ctrl = PopoverController::new(
                PopoverOptions::default()
                    .open(PopoverOpen::Controlled(open_sig))
                    .triggers(PopoverTrigger::HOVER)
                    .on_open_change(move |open: bool, details: ChangeDetails| {
                        ev_cb.borrow_mut().push((open, details.reason()));
                    }),
            )?;
            *hf_slot.borrow_mut() = Some(ctrl.clone());
            view! {
                <view>
                    <button aria:label="HfOther">"Other"</button>
                    <Popover
                        label="HfPanel"
                        trigger_label="HfPanel trigger"
                        controller={ctrl}
                        trigger={trigger("HfPanel")}
                    >
                        <button aria:label="HfInside">"Inside"</button>
                    </Popover>
                </view>
            }
        }
    })
    .expect("mount hover focus passive popover");

    let p6 = hf_slot.borrow().clone().expect("p6");
    let sig6 = hf_sig_slot.borrow().expect("sig6");
    let hf_other = label_id(&rt6, "HfOther");
    let hf_trigger = label_id(&rt6, "HfPanel trigger");
    send_pointer(
        &mut rt6,
        PointerEventKind::Move,
        PointerType::Mouse,
        Some(hf_trigger),
    );
    // 异步悬停打开待写回期间，触发器收到被动焦点（未启用 FOCUS 触发器）。
    rt6.focus_node(hf_trigger).expect("focus trigger passively");
    let scope6 = rt6.task_scope();
    let t6 = rt6.spawn_task(scope6, |_| ()).expect("spawn t6");
    rt6.task_done(t6, move |_| {
        sig6.set(true);
        Ok(())
    })
    .expect("task t6");
    rt6.settle_tasks().expect("settle t6");
    rt6.settle_observations().expect("obs t6");
    assert!(p6.is_open());
    assert_eq!(
        rt6.presentation().expect("snapshot").focus(),
        Some(hf_trigger),
        "passive trigger focus on HOVER-only popover must not corrupt async hover open into focus-stealing open"
    );
    send_pointer(
        &mut rt6,
        PointerEventKind::Move,
        PointerType::Mouse,
        Some(hf_other),
    );
    assert_eq!(
        hf_events.borrow().last().copied(),
        Some((false, ChangeReason::TriggerHover)),
        "hover-only popover must still dismiss on pointer leave after passive trigger focus"
    );

    // 7. 关闭态受控 HOVER Popover 在途异步悬停打开期间收到 `anchor_lost()`：
    //    锚点恢复后父级命令式写回 `open=true` 不得继承过期 `TriggerHover`，
    //    必须作为命令式打开聚焦面板且指针离开不得关闭。
    let al_slot: Rc<RefCell<Option<PopoverController>>> = Rc::new(RefCell::new(None));
    let al_sig_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let al_events: Rc<RefCell<Vec<(bool, ChangeReason)>>> = Rc::new(RefCell::new(Vec::new()));
    let mut rt7 = Runtime::with_clock(FakeClock::new());
    rt7.mount({
        let al_slot = Rc::clone(&al_slot);
        let al_sig_slot = Rc::clone(&al_sig_slot);
        let al_events = Rc::clone(&al_events);
        move || {
            let open_sig = signal(false);
            *al_sig_slot.borrow_mut() = Some(open_sig);
            let ev_cb = Rc::clone(&al_events);
            let ctrl = PopoverController::new(
                PopoverOptions::default()
                    .open(PopoverOpen::Controlled(open_sig))
                    .triggers(PopoverTrigger::HOVER)
                    .on_open_change(move |open: bool, details: ChangeDetails| {
                        ev_cb.borrow_mut().push((open, details.reason()));
                    }),
            )?;
            *al_slot.borrow_mut() = Some(ctrl.clone());
            view! {
                <view>
                    <button aria:label="AlOther">"Other"</button>
                    <Popover
                        label="AlPanel"
                        trigger_label="AlPanel trigger"
                        controller={ctrl}
                        trigger={trigger("AlPanel")}
                    >
                        <button aria:label="AlInside">"Inside"</button>
                    </Popover>
                </view>
            }
        }
    })
    .expect("mount anchor_lost hover popover");

    let p7 = al_slot.borrow().clone().expect("p7");
    let sig7 = al_sig_slot.borrow().expect("sig7");
    let al_other = label_id(&rt7, "AlOther");
    let al_trigger = label_id(&rt7, "AlPanel trigger");
    rt7.focus_node(al_other).expect("focus al other");
    send_pointer(
        &mut rt7,
        PointerEventKind::Move,
        PointerType::Mouse,
        Some(al_trigger),
    );
    // HOVER-only 模式下点击触发器、按 ArrowDown 或关闭态按 Escape 均是无操作，不得抹掉在途 hover 打开；
    // 先验证无操作不破坏在途状态，再由 `anchor_lost()` 清除它。
    rt7.click_node(al_trigger)
        .expect("click hover-only trigger");
    rt7.keydown_node(al_trigger, Key::ArrowDown)
        .expect("arrow down hover-only trigger");
    rt7.keydown_node(al_trigger, Key::Escape)
        .expect("escape closed hover-only trigger");
    let scope7 = rt7.task_scope();
    let t7_open_hover = rt7.spawn_task(scope7, |_| ()).expect("spawn t7 hover");
    rt7.task_done(t7_open_hover, move |_| {
        sig7.set(true);
        Ok(())
    })
    .expect("task t7 hover");
    rt7.settle_tasks().expect("settle t7 hover");
    rt7.settle_observations().expect("obs t7 hover");
    assert!(p7.is_open());
    assert_eq!(
        rt7.presentation().expect("snapshot").focus(),
        Some(al_other),
        "no-op click/ArrowDown/Escape on HOVER-only popover must not corrupt pending async hover open into focus-stealing open"
    );
    // 关闭后再测 `anchor_lost()` 清除过期 hover 提案。
    let t7_close = rt7.spawn_task(scope7, |_| ()).expect("spawn t7 close");
    rt7.task_done(t7_close, move |_| {
        sig7.set(false);
        Ok(())
    })
    .expect("task t7 close");
    rt7.settle_tasks().expect("settle t7 close");
    rt7.settle_observations().expect("obs t7 close");
    send_pointer(
        &mut rt7,
        PointerEventKind::Move,
        PointerType::Mouse,
        Some(al_other),
    );
    send_pointer(
        &mut rt7,
        PointerEventKind::Move,
        PointerType::Mouse,
        Some(al_trigger),
    );
    let t7_lost = rt7.spawn_task(scope7, |_| ()).expect("spawn t7 lost");
    rt7.task_done(t7_lost, {
        let p = p7.clone();
        move |_| {
            p.anchor_lost();
            p.anchor_visible(true);
            sig7.set(true);
            Ok(())
        }
    })
    .expect("task t7 lost");
    rt7.settle_tasks().expect("settle t7 lost");
    rt7.settle_observations().expect("obs t7 lost");
    assert!(p7.is_open());
    let al_panel = label_id(&rt7, "AlPanel");
    assert_eq!(
        rt7.presentation().expect("snapshot").focus(),
        Some(al_panel),
        "anchor_lost while closed must clear stale TriggerHover so later imperative open focuses panel"
    );
    al_events.borrow_mut().clear();
    send_pointer(
        &mut rt7,
        PointerEventKind::Move,
        PointerType::Mouse,
        Some(al_other),
    );
    assert!(
        al_events.borrow().is_empty(),
        "imperative open after anchor_lost must not behave as hover_open on pointer leave"
    );

    // 8. 默认 `focus_loss_dismiss(false)` 且 `escape_dismiss(false)` 的受控 Popover：
    //    在途异步 `OutsidePress` 关闭期间收到 `focus_changed(true/false)` 与 `Escape`，
    //    不得清除 `pending_async_close` 或子级联来源 `Mouse`。
    let fc_parent_slot: Rc<RefCell<Option<PopoverController>>> = Rc::new(RefCell::new(None));
    let fc_sig_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let fc_child_events: Rc<RefCell<Vec<(bool, ChangeReason, ChangeSource)>>> =
        Rc::new(RefCell::new(Vec::new()));
    let mut rt8 = Runtime::with_clock(FakeClock::new());
    rt8.mount({
        let fc_parent_slot = Rc::clone(&fc_parent_slot);
        let fc_sig_slot = Rc::clone(&fc_sig_slot);
        let fc_child_events = Rc::clone(&fc_child_events);
        move || {
            let open_sig = signal(true);
            *fc_sig_slot.borrow_mut() = Some(open_sig);
            let parent = PopoverController::new(
                PopoverOptions::default()
                    .open(PopoverOpen::Controlled(open_sig))
                    .escape_dismiss(false)
                    .on_open_change(|_open: bool, _details: ChangeDetails| {}),
            )?;
            let child_cb = Rc::clone(&fc_child_events);
            let child = PopoverController::child_of(
                &parent,
                PopoverOptions::default()
                    .open(PopoverOpen::Uncontrolled(true))
                    .on_open_change(move |open: bool, details: ChangeDetails| {
                        child_cb
                            .borrow_mut()
                            .push((open, details.reason(), details.source()));
                    }),
            )?;
            *fc_parent_slot.borrow_mut() = Some(parent.clone());
            view! {
                <view>
                    <button aria:label="FcOutside">"Outside"</button>
                    <Popover
                        label="FcParent"
                        trigger_label="FcParent trigger"
                        controller={parent}
                        trigger={trigger("FcParent")}
                    >
                        <Popover
                            label="FcChild"
                            trigger_label="FcChild trigger"
                            controller={child}
                            trigger={trigger("FcChild")}
                        >
                            <text>"Child"</text>
                        </Popover>
                    </Popover>
                </view>
            }
        }
    })
    .expect("mount focus_changed/escape noop popover");

    let p8 = fc_parent_slot.borrow().clone().expect("p8");
    let sig8 = fc_sig_slot.borrow().expect("sig8");
    let fc_outside = label_id(&rt8, "FcOutside");
    let fc_trigger = label_id(&rt8, "FcParent trigger");
    rt8.focus_node(fc_outside).expect("focus fc outside");
    let scope8 = rt8.task_scope();
    let t8_a = rt8.spawn_task(scope8, |_| ()).expect("spawn t8a");
    rt8.task_done(t8_a, {
        let p = p8.clone();
        move |_| {
            p.outside_press_with_source(Some(ChangeSource::Mouse));
            p.focus_changed(true);
            p.focus_changed(false);
            Ok(())
        }
    })
    .expect("task t8a");
    rt8.settle_tasks().expect("settle t8a");
    rt8.keydown_node(fc_trigger, Key::Escape)
        .expect("escape disabled on popover");
    let t8_b = rt8.spawn_task(scope8, |_| ()).expect("spawn t8b");
    rt8.task_done(t8_b, move |_| {
        sig8.set(false);
        Ok(())
    })
    .expect("task t8b");
    rt8.settle_tasks().expect("settle t8b");
    rt8.settle_observations().expect("obs t8b");
    assert!(!p8.is_open());
    assert_ne!(
        rt8.presentation().expect("snapshot").focus(),
        Some(fc_trigger),
        "no-op focus_changed / escape_dismiss(false) Escape must preserve pending OutsidePress close reason"
    );
    assert_eq!(
        *fc_child_events.borrow(),
        vec![(false, ChangeReason::ParentClose, ChangeSource::Mouse)],
        "no-op focus_changed / escape_dismiss(false) Escape must preserve child cascade source"
    );

    // 9. 父 Popover 关闭时必须清除未打开受控子 Popover 的在途异步 hover 打开，
    //    重开父项后再次悬停可正常提议，且命令式打开不再误成 hover_open。
    let cc_parent_slot: Rc<RefCell<Option<PopoverController>>> = Rc::new(RefCell::new(None));
    let cc_child_slot: Rc<RefCell<Option<PopoverController>>> = Rc::new(RefCell::new(None));
    let cc_child_sig_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let cc_child_events: Rc<RefCell<Vec<(bool, ChangeReason)>>> = Rc::new(RefCell::new(Vec::new()));
    let mut rt9 = Runtime::with_clock(FakeClock::new());
    rt9.mount({
        let cc_parent_slot = Rc::clone(&cc_parent_slot);
        let cc_child_slot = Rc::clone(&cc_child_slot);
        let cc_child_sig_slot = Rc::clone(&cc_child_sig_slot);
        let cc_child_events = Rc::clone(&cc_child_events);
        move || {
            let child_sig = signal(false);
            *cc_child_sig_slot.borrow_mut() = Some(child_sig);
            let parent = PopoverController::new(
                PopoverOptions::default().open(PopoverOpen::Uncontrolled(true)),
            )?;
            let cb = Rc::clone(&cc_child_events);
            let child = PopoverController::child_of(
                &parent,
                PopoverOptions::default()
                    .open(PopoverOpen::Controlled(child_sig))
                    .triggers(PopoverTrigger::HOVER)
                    .on_open_change(move |open: bool, details: ChangeDetails| {
                        cb.borrow_mut().push((open, details.reason()));
                    }),
            )?;
            *cc_parent_slot.borrow_mut() = Some(parent.clone());
            *cc_child_slot.borrow_mut() = Some(child.clone());
            view! {
                <view>
                    <button aria:label="CcOther">"Other"</button>
                    <Popover
                        label="CcParent"
                        trigger_label="CcParent trigger"
                        controller={parent}
                        trigger={trigger("CcParent")}
                    >
                        <Popover
                            label="CcChild"
                            trigger_label="CcChild trigger"
                            controller={child}
                            trigger={trigger("CcChild")}
                        >
                            <button aria:label="CcChildInside">"ChildInside"</button>
                        </Popover>
                    </Popover>
                </view>
            }
        }
    })
    .expect("mount closed child cascade popover");

    let cc_parent = cc_parent_slot.borrow().clone().expect("cc_parent");
    let cc_child = cc_child_slot.borrow().clone().expect("cc_child");
    let cc_child_sig = cc_child_sig_slot.borrow().expect("cc_child_sig");
    let cc_other = label_id(&rt9, "CcOther");
    let cc_child_trigger = label_id(&rt9, "CcChild trigger");
    send_pointer(
        &mut rt9,
        PointerEventKind::Move,
        PointerType::Mouse,
        Some(cc_child_trigger),
    );
    assert_eq!(
        *cc_child_events.borrow(),
        vec![(true, ChangeReason::TriggerHover)]
    );
    let scope9 = rt9.task_scope();
    let t9_close_reopen = rt9.spawn_task(scope9, |_| ()).expect("spawn t9");
    rt9.task_done(t9_close_reopen, {
        let p = cc_parent.clone();
        move |_| {
            p.close();
            p.open();
            Ok(())
        }
    })
    .expect("task t9");
    rt9.settle_tasks().expect("settle t9");
    // 移出再移入子触发器：若旧 `pending_async_open` 未被父关闭清除，此次悬停会被误拦。
    cc_child_events.borrow_mut().clear();
    send_pointer(
        &mut rt9,
        PointerEventKind::Move,
        PointerType::Mouse,
        Some(cc_other),
    );
    let cc_child_trigger2 = label_id(&rt9, "CcChild trigger");
    send_pointer(
        &mut rt9,
        PointerEventKind::Move,
        PointerType::Mouse,
        Some(cc_child_trigger2),
    );
    assert_eq!(
        *cc_child_events.borrow(),
        vec![(true, ChangeReason::TriggerHover)],
        "closing parent must clear closed child pending_async_open so subsequent hover open still fires"
    );
    // 再次关闭并重开父项后，直接命令式打开子项：必须聚焦子面板且指针离开不关闭。
    let t9_imp = rt9.spawn_task(scope9, |_| ()).expect("spawn t9 imp");
    rt9.task_done(t9_imp, {
        let p = cc_parent.clone();
        move |_| {
            p.close();
            p.open();
            cc_child_sig.set(true);
            Ok(())
        }
    })
    .expect("task t9 imp");
    rt9.settle_tasks().expect("settle t9 imp");
    rt9.settle_observations().expect("obs t9 imp");
    assert!(cc_child.is_open());
    let cc_child_panel = label_id(&rt9, "CcChild");
    assert_eq!(
        rt9.presentation().expect("snapshot").focus(),
        Some(cc_child_panel),
        "imperative child open after parent close must focus child panel rather than inheriting stale hover cause"
    );
    cc_child_events.borrow_mut().clear();
    send_pointer(
        &mut rt9,
        PointerEventKind::Move,
        PointerType::Mouse,
        Some(cc_other),
    );
    assert!(
        cc_child_events.borrow().is_empty(),
        "imperative child open after parent close must not dismiss on pointer leave"
    );

    // 10. 打开态受控 CLICK Popover 在途异步 `OutsidePress` 关闭期间按触发器 `ArrowDown`：
    //     只聚焦面板，不得抹掉 `pending_async_close` 或子级联来源 `Mouse`。
    let ad_parent_slot: Rc<RefCell<Option<PopoverController>>> = Rc::new(RefCell::new(None));
    let ad_sig_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let ad_child_events: Rc<RefCell<Vec<(bool, ChangeReason, ChangeSource)>>> =
        Rc::new(RefCell::new(Vec::new()));
    let mut rt10 = Runtime::with_clock(FakeClock::new());
    rt10.mount({
        let ad_parent_slot = Rc::clone(&ad_parent_slot);
        let ad_sig_slot = Rc::clone(&ad_sig_slot);
        let ad_child_events = Rc::clone(&ad_child_events);
        move || {
            let open_sig = signal(true);
            *ad_sig_slot.borrow_mut() = Some(open_sig);
            let parent = PopoverController::new(
                PopoverOptions::default()
                    .open(PopoverOpen::Controlled(open_sig))
                    .on_open_change(|_open: bool, _details: ChangeDetails| {}),
            )?;
            let cb = Rc::clone(&ad_child_events);
            let child = PopoverController::child_of(
                &parent,
                PopoverOptions::default()
                    .open(PopoverOpen::Uncontrolled(true))
                    .on_open_change(move |open: bool, details: ChangeDetails| {
                        cb.borrow_mut()
                            .push((open, details.reason(), details.source()));
                    }),
            )?;
            *ad_parent_slot.borrow_mut() = Some(parent.clone());
            view! {
                <view>
                    <button aria:label="AdOutside">"Outside"</button>
                    <Popover
                        label="AdParent"
                        trigger_label="AdParent trigger"
                        controller={parent}
                        trigger={trigger("AdParent")}
                    >
                        <Popover
                            label="AdChild"
                            trigger_label="AdChild trigger"
                            controller={child}
                            trigger={trigger("AdChild")}
                        >
                            <text>"Child"</text>
                        </Popover>
                    </Popover>
                </view>
            }
        }
    })
    .expect("mount arrow_down pending close popover");

    let p10 = ad_parent_slot.borrow().clone().expect("p10");
    let sig10 = ad_sig_slot.borrow().expect("sig10");
    let ad_outside = label_id(&rt10, "AdOutside");
    let ad_trigger = label_id(&rt10, "AdParent trigger");
    rt10.focus_node(ad_outside).expect("focus ad outside");
    let scope10 = rt10.task_scope();
    let t10_a = rt10.spawn_task(scope10, |_| ()).expect("spawn t10a");
    rt10.task_done(t10_a, {
        let p = p10.clone();
        move |_| {
            p.outside_press_with_source(Some(ChangeSource::Mouse));
            Ok(())
        }
    })
    .expect("task t10a");
    rt10.settle_tasks().expect("settle t10a");
    rt10.keydown_node(ad_trigger, Key::ArrowDown)
        .expect("arrow down while pending close");
    let t10_b = rt10.spawn_task(scope10, |_| ()).expect("spawn t10b");
    rt10.task_done(t10_b, move |_| {
        sig10.set(false);
        Ok(())
    })
    .expect("task t10b");
    rt10.settle_tasks().expect("settle t10b");
    rt10.settle_observations().expect("obs t10b");
    assert!(!p10.is_open());
    assert_ne!(
        rt10.presentation().expect("snapshot").focus(),
        Some(ad_trigger),
        "ArrowDown on already-open popover must not overwrite pending OutsidePress close reason"
    );
    assert_eq!(
        *ad_child_events.borrow(),
        vec![(false, ChangeReason::ParentClose, ChangeSource::Mouse)],
        "ArrowDown on already-open popover must preserve child cascade source"
    );

    // 11. 受控纯 FOCUS Popover 点击触发器（先聚焦触发异步打开，再触发 click）：
    //     只发出一次 `TriggerFocus` 提案，不得在同一次点击手势里重复发出 `TriggerPress`。
    let focus_only_slot: Rc<RefCell<Option<PopoverController>>> = Rc::new(RefCell::new(None));
    let focus_only_sig_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let focus_only_events: Rc<RefCell<Vec<(bool, ChangeReason, ChangeSource)>>> =
        Rc::new(RefCell::new(Vec::new()));
    let mut rt11 = Runtime::with_clock(FakeClock::new());
    rt11.mount({
        let focus_only_slot = Rc::clone(&focus_only_slot);
        let focus_only_sig_slot = Rc::clone(&focus_only_sig_slot);
        let focus_only_events = Rc::clone(&focus_only_events);
        move || {
            let open_sig = signal(false);
            *focus_only_sig_slot.borrow_mut() = Some(open_sig);
            let cb = Rc::clone(&focus_only_events);
            let ctrl = PopoverController::new(
                PopoverOptions::default()
                    .open(PopoverOpen::Controlled(open_sig))
                    .triggers(PopoverTrigger::FOCUS)
                    .on_open_change(move |open: bool, details: ChangeDetails| {
                        cb.borrow_mut()
                            .push((open, details.reason(), details.source()));
                    }),
            )?;
            *focus_only_slot.borrow_mut() = Some(ctrl.clone());
            view! {
                <view>
                    <Popover
                        label="FocusOnlyPanel"
                        trigger_label="FocusOnlyPanel trigger"
                        controller={ctrl}
                        trigger={trigger("FocusOnlyPanel")}
                    >
                        <button aria:label="FocusOnlyInside">"Inside"</button>
                    </Popover>
                </view>
            }
        }
    })
    .expect("mount focus-only async popover");

    let p11 = focus_only_slot.borrow().clone().expect("p11");
    let sig11 = focus_only_sig_slot.borrow().expect("sig11");
    let focus_only_trigger = label_id(&rt11, "FocusOnlyPanel trigger");
    rt11.focus_node_with_origin(
        focus_only_trigger,
        zenui_runtime::FocusOrigin::Pointer(Some(PointerType::Mouse)),
    )
    .expect("pointer focus trigger");
    rt11.click_node(focus_only_trigger)
        .expect("click focus-only trigger during pending async focus open");
    assert_eq!(
        *focus_only_events.borrow(),
        vec![(true, ChangeReason::TriggerFocus, ChangeSource::Mouse)],
        "click on FOCUS-only popover during in-flight async focus open must not emit a duplicate TriggerPress proposal"
    );
    let scope11 = rt11.task_scope();
    let t11 = rt11.spawn_task(scope11, |_| ()).expect("spawn t11");
    rt11.task_done(t11, move |_| {
        sig11.set(true);
        Ok(())
    })
    .expect("task t11");
    rt11.settle_tasks().expect("settle t11");
    rt11.settle_observations().expect("obs t11");
    assert!(p11.is_open());

    // 12. 关闭态受控 HOVER Popover 在途异步悬停打开期间收到 `anchor_visible(false)`：
    //     必须清除 `pending_async_open`，恢复可见后再次悬停不得死锁，且命令式打开不再误成 hover_open。
    let hidden_hover_slot: Rc<RefCell<Option<PopoverController>>> = Rc::new(RefCell::new(None));
    let hidden_hover_sig_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let hidden_hover_events: Rc<RefCell<Vec<(bool, ChangeReason)>>> =
        Rc::new(RefCell::new(Vec::new()));
    let mut rt12 = Runtime::with_clock(FakeClock::new());
    rt12.mount({
        let hidden_hover_slot = Rc::clone(&hidden_hover_slot);
        let hidden_hover_sig_slot = Rc::clone(&hidden_hover_sig_slot);
        let hidden_hover_events = Rc::clone(&hidden_hover_events);
        move || {
            let open_sig = signal(false);
            *hidden_hover_sig_slot.borrow_mut() = Some(open_sig);
            let cb = Rc::clone(&hidden_hover_events);
            let ctrl = PopoverController::new(
                PopoverOptions::default()
                    .open(PopoverOpen::Controlled(open_sig))
                    .triggers(PopoverTrigger::HOVER)
                    .on_open_change(move |open: bool, details: ChangeDetails| {
                        cb.borrow_mut().push((open, details.reason()));
                    }),
            )?;
            *hidden_hover_slot.borrow_mut() = Some(ctrl.clone());
            view! {
                <view>
                    <button aria:label="HiddenHoverOther">"Other"</button>
                    <Popover
                        label="HiddenHoverPanel"
                        trigger_label="HiddenHoverPanel trigger"
                        controller={ctrl}
                        trigger={trigger("HiddenHoverPanel")}
                    >
                        <button aria:label="HiddenHoverInside">"Inside"</button>
                    </Popover>
                </view>
            }
        }
    })
    .expect("mount hidden hover popover");

    let p12 = hidden_hover_slot.borrow().clone().expect("p12");
    let sig12 = hidden_hover_sig_slot.borrow().expect("sig12");
    let hidden_hover_other = label_id(&rt12, "HiddenHoverOther");
    let hidden_hover_trigger = label_id(&rt12, "HiddenHoverPanel trigger");
    rt12.focus_node(hidden_hover_other)
        .expect("focus hidden hover other");
    send_pointer(
        &mut rt12,
        PointerEventKind::Move,
        PointerType::Mouse,
        Some(hidden_hover_trigger),
    );
    assert_eq!(
        *hidden_hover_events.borrow(),
        vec![(true, ChangeReason::TriggerHover)]
    );
    let scope12 = rt12.task_scope();
    let t12_hide = rt12.spawn_task(scope12, |_| ()).expect("spawn t12 hide");
    rt12.task_done(t12_hide, {
        let p = p12.clone();
        move |_| {
            p.anchor_visible(false);
            p.anchor_visible(true);
            Ok(())
        }
    })
    .expect("task t12 hide");
    rt12.settle_tasks().expect("settle t12 hide");
    hidden_hover_events.borrow_mut().clear();
    send_pointer(
        &mut rt12,
        PointerEventKind::Move,
        PointerType::Mouse,
        Some(hidden_hover_other),
    );
    send_pointer(
        &mut rt12,
        PointerEventKind::Move,
        PointerType::Mouse,
        Some(hidden_hover_trigger),
    );
    assert_eq!(
        *hidden_hover_events.borrow(),
        vec![(true, ChangeReason::TriggerHover)],
        "closed anchor_visible(false) must clear pending_async_open so subsequent hover open does not deadlock"
    );
    // 再次 `anchor_visible(false)` -> `anchor_visible(true)` 后命令式打开：必须聚焦面板且离开不关闭。
    let t12_imp = rt12.spawn_task(scope12, |_| ()).expect("spawn t12 imp");
    rt12.task_done(t12_imp, {
        let p = p12.clone();
        move |_| {
            p.anchor_visible(false);
            p.anchor_visible(true);
            sig12.set(true);
            Ok(())
        }
    })
    .expect("task t12 imp");
    rt12.settle_tasks().expect("settle t12 imp");
    rt12.settle_observations().expect("obs t12 imp");
    assert!(p12.is_open());
    let hidden_hover_panel = label_id(&rt12, "HiddenHoverPanel");
    assert_eq!(
        rt12.presentation().expect("snapshot").focus(),
        Some(hidden_hover_panel),
        "imperative open after closed anchor_visible(false) must focus panel instead of inheriting hover_open"
    );
    hidden_hover_events.borrow_mut().clear();
    send_pointer(
        &mut rt12,
        PointerEventKind::Move,
        PointerType::Mouse,
        Some(hidden_hover_other),
    );
    assert!(
        hidden_hover_events.borrow().is_empty(),
        "imperative open after closed anchor_visible(false) must not dismiss on pointer leave"
    );

    // 13. 受控 Popover 在不同来源的打开提案被拒绝后，不得死锁悬停/焦点/焦点点击及跨触发器重试：
    //     (a) HOVER-only 拒绝 `open()` 后悬停仍可提议；
    //     (b) FOCUS-only 拒绝 `ArrowDown`/`open()` 后焦点与点击仍可提议；
    //     (c) CLICK | HOVER 拒绝点击后悬停仍可提议；
    //     (d) HOVER | FOCUS 悬停拒绝后聚焦仍可提议，聚焦拒绝后悬停仍可提议。
    let mount_refused_case = |label: &'static str, triggers: PopoverTrigger| {
        let ctrl_slot: Rc<RefCell<Option<PopoverController>>> = Rc::new(RefCell::new(None));
        let events: Rc<RefCell<Vec<(bool, ChangeReason)>>> = Rc::new(RefCell::new(Vec::new()));
        let mut rt = Runtime::with_clock(FakeClock::new());
        let trigger_label = format!("{label} trigger");
        rt.mount({
            let ctrl_slot = Rc::clone(&ctrl_slot);
            let events = Rc::clone(&events);
            let trigger_label = trigger_label.clone();
            move || {
                let open_sig = signal(false);
                let cb = Rc::clone(&events);
                let ctrl = PopoverController::new(
                    PopoverOptions::default()
                        .open(PopoverOpen::Controlled(open_sig))
                        .triggers(triggers)
                        .on_open_change(move |open: bool, details: ChangeDetails| {
                            cb.borrow_mut().push((open, details.reason()));
                        }),
                )?;
                *ctrl_slot.borrow_mut() = Some(ctrl.clone());
                view! {
                    <view>
                        <button aria:label="RefusedOther">"Other"</button>
                        <Popover
                            label={label}
                            trigger_label={trigger_label}
                            controller={ctrl}
                            trigger={trigger(label)}
                        >
                            <text>"Body"</text>
                        </Popover>
                    </view>
                }
            }
        })
        .expect("mount refused trigger popover");
        let ctrl = ctrl_slot.borrow().clone().expect("ctrl");
        let trigger_id = label_id(&rt, &trigger_label);
        let other_id = label_id(&rt, "RefusedOther");
        (rt, ctrl, events, trigger_id, other_id)
    };

    // (a) HOVER-only: 拒绝 `open()` 后悬停仍可正常提议打开。
    let (mut rt_hover, ctrl_hover, events_hover, trigger_hover, _other_hover) =
        mount_refused_case("RefusedHoverOpen", PopoverTrigger::HOVER);
    let scope_hover = rt_hover.task_scope();
    let task_hover = rt_hover
        .spawn_task(scope_hover, |_| ())
        .expect("spawn hover");
    rt_hover
        .task_done(task_hover, {
            let c = ctrl_hover.clone();
            move |_| {
                c.open();
                Ok(())
            }
        })
        .expect("task hover");
    rt_hover.settle_tasks().expect("settle hover");
    rt_hover.settle_observations().expect("obs hover");
    events_hover.borrow_mut().clear();
    send_pointer(
        &mut rt_hover,
        PointerEventKind::Move,
        PointerType::Mouse,
        Some(trigger_hover),
    );
    assert_eq!(
        *events_hover.borrow(),
        vec![(true, ChangeReason::TriggerHover)],
        "refused open() must not deadlock subsequent hover on HOVER-only controlled popover"
    );

    // (b) FOCUS-only: 拒绝 `ArrowDown` 与 `open()` 后，失焦再聚焦及点击仍可提议。
    let (mut rt_focus, ctrl_focus, events_focus, trigger_focus, other_focus) =
        mount_refused_case("RefusedFocusOpen", PopoverTrigger::FOCUS);
    rt_focus.focus_node(other_focus).expect("focus other focus");
    rt_focus
        .keydown_node(trigger_focus, Key::ArrowDown)
        .expect("arrow down focus");
    rt_focus
        .settle_observations()
        .expect("obs arrow down focus");
    events_focus.borrow_mut().clear();
    rt_focus
        .focus_node(trigger_focus)
        .expect("focus trigger after refused arrow down");
    assert_eq!(
        *events_focus.borrow(),
        vec![(true, ChangeReason::TriggerFocus)],
        "refused ArrowDown must not deadlock subsequent focus on FOCUS-only controlled popover"
    );
    rt_focus
        .focus_node(other_focus)
        .expect("blur trigger focus");
    let scope_focus = rt_focus.task_scope();
    let task_focus = rt_focus
        .spawn_task(scope_focus, |_| ())
        .expect("spawn focus");
    rt_focus
        .task_done(task_focus, {
            let c = ctrl_focus.clone();
            move |_| {
                c.open();
                Ok(())
            }
        })
        .expect("task focus");
    rt_focus.settle_tasks().expect("settle focus");
    rt_focus.settle_observations().expect("obs focus");
    events_focus.borrow_mut().clear();
    rt_focus
        .click_node(trigger_focus)
        .expect("click trigger after refused open");
    assert_eq!(
        *events_focus.borrow(),
        vec![(true, ChangeReason::TriggerPress)],
        "refused open() must not deadlock subsequent click on FOCUS-only controlled popover"
    );

    // (c) CLICK | HOVER: 拒绝点击后悬停仍可提议。
    let (mut rt_click_hover, _ctrl_click_hover, events_click_hover, trigger_click_hover, _) =
        mount_refused_case(
            "RefusedClickHover",
            PopoverTrigger::CLICK | PopoverTrigger::HOVER,
        );
    rt_click_hover
        .click_node(trigger_click_hover)
        .expect("refused click");
    rt_click_hover
        .settle_observations()
        .expect("obs click hover");
    events_click_hover.borrow_mut().clear();
    send_pointer(
        &mut rt_click_hover,
        PointerEventKind::Move,
        PointerType::Mouse,
        Some(trigger_click_hover),
    );
    assert_eq!(
        *events_click_hover.borrow(),
        vec![(true, ChangeReason::TriggerHover)],
        "refused click must not deadlock subsequent hover on CLICK | HOVER controlled popover"
    );

    // (d) HOVER | FOCUS: 悬停拒绝（指针未移出）时聚焦仍可提议，聚焦拒绝（未失焦）时悬停仍可提议。
    let (
        mut rt_hover_focus,
        _ctrl_hover_focus,
        events_hover_focus,
        trigger_hover_focus,
        other_hover_focus,
    ) = mount_refused_case(
        "RefusedHoverFocus",
        PopoverTrigger::HOVER | PopoverTrigger::FOCUS,
    );
    send_pointer(
        &mut rt_hover_focus,
        PointerEventKind::Move,
        PointerType::Mouse,
        Some(trigger_hover_focus),
    );
    rt_hover_focus
        .settle_observations()
        .expect("obs hover focus");
    events_hover_focus.borrow_mut().clear();
    rt_hover_focus
        .focus_node(trigger_hover_focus)
        .expect("focus while pointer stays on trigger");
    assert_eq!(
        *events_hover_focus.borrow(),
        vec![(true, ChangeReason::TriggerFocus)],
        "refused hover while pointer stays on trigger must not block focus open on HOVER | FOCUS popover"
    );
    // 移出指针再重新移入，同时触发器保持聚焦：悬停仍必须可提议。
    send_pointer(
        &mut rt_hover_focus,
        PointerEventKind::Move,
        PointerType::Mouse,
        Some(other_hover_focus),
    );
    events_hover_focus.borrow_mut().clear();
    send_pointer(
        &mut rt_hover_focus,
        PointerEventKind::Move,
        PointerType::Mouse,
        Some(trigger_hover_focus),
    );
    assert_eq!(
        *events_hover_focus.borrow(),
        vec![(true, ChangeReason::TriggerHover)],
        "refused focus while trigger stays focused must not block hover open on HOVER | FOCUS popover"
    );
}

#[test]
fn closed_parent_window_lifecycle_cascades_to_closed_child_pending_async_open() {
    let parent_slot: Rc<RefCell<Option<PopoverController>>> = Rc::new(RefCell::new(None));
    let child_slot: Rc<RefCell<Option<PopoverController>>> = Rc::new(RefCell::new(None));
    let child_sig_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let child_events: Rc<RefCell<Vec<(bool, ChangeReason)>>> = Rc::new(RefCell::new(Vec::new()));
    let mut rt = Runtime::with_clock(FakeClock::new());
    rt.mount({
        let parent_slot = Rc::clone(&parent_slot);
        let child_slot = Rc::clone(&child_slot);
        let child_sig_slot = Rc::clone(&child_sig_slot);
        let child_events = Rc::clone(&child_events);
        move || {
            let child_open = signal(false);
            *child_sig_slot.borrow_mut() = Some(child_open);
            let parent = PopoverController::new(
                PopoverOptions::default().open(PopoverOpen::Uncontrolled(false)),
            )?;
            let cb = Rc::clone(&child_events);
            let child = PopoverController::child_of(
                &parent,
                PopoverOptions::default()
                    .open(PopoverOpen::Controlled(child_open))
                    .triggers(PopoverTrigger::HOVER)
                    .on_open_change(move |open: bool, details: ChangeDetails| {
                        cb.borrow_mut().push((open, details.reason()));
                    }),
            )?;
            *parent_slot.borrow_mut() = Some(parent.clone());
            *child_slot.borrow_mut() = Some(child.clone());
            view! {
                <view>
                    <button aria:label="SiblingOther">"Other"</button>
                    <Popover
                        label="ClosedParent"
                        trigger_label="ClosedParent trigger"
                        controller={parent}
                        trigger={trigger("ClosedParent")}
                    >
                        <text>"Parent body"</text>
                    </Popover>
                    <Popover
                        label="SiblingChild"
                        trigger_label="SiblingChild trigger"
                        controller={child}
                        trigger={trigger("SiblingChild")}
                    >
                        <text>"Child body"</text>
                    </Popover>
                </view>
            }
        }
    })
    .expect("mount closed parent with sibling child popover");

    let parent = parent_slot.borrow().clone().expect("parent");
    let child = child_slot.borrow().clone().expect("child");
    let child_sig = child_sig_slot.borrow().expect("child_sig");
    let other_id = label_id(&rt, "SiblingOther");
    let child_trigger = label_id(&rt, "SiblingChild trigger");
    let scope = rt.task_scope();

    // 悬停打开子项使子项进入 `pending_async_open = Some(Hover)`，再由已关闭的父项收到 `window_hidden()`。
    send_pointer(
        &mut rt,
        PointerEventKind::Move,
        PointerType::Mouse,
        Some(child_trigger),
    );
    assert_eq!(
        *child_events.borrow(),
        vec![(true, ChangeReason::TriggerHover)]
    );
    let task_hide = rt.spawn_task(scope, |_| ()).expect("spawn window_hidden");
    rt.task_done(task_hide, {
        let p = parent.clone();
        move |_| {
            p.window_hidden();
            Ok(())
        }
    })
    .expect("task window_hidden");
    rt.settle_tasks().expect("settle window_hidden");

    // 已关闭父项收到 `window_hidden()` 后级联清理子项 `pending_async_open`：重新移入子触发器不得死锁。
    child_events.borrow_mut().clear();
    send_pointer(
        &mut rt,
        PointerEventKind::Move,
        PointerType::Mouse,
        Some(other_id),
    );
    send_pointer(
        &mut rt,
        PointerEventKind::Move,
        PointerType::Mouse,
        Some(child_trigger),
    );
    assert_eq!(
        *child_events.borrow(),
        vec![(true, ChangeReason::TriggerHover)],
        "closed parent window_hidden must cascade cleanup to closed child pending_async_open"
    );

    // 同样验证已关闭父项收到 `window_closed()` 会级联清理子项 `pending_async_open`：
    // 命令式打开子项时，面板应按 User 打开获得焦点，且离开不关闭。
    let task_close = rt.spawn_task(scope, |_| ()).expect("spawn window_closed");
    rt.task_done(task_close, {
        let p = parent.clone();
        move |_| {
            p.window_closed();
            Ok(())
        }
    })
    .expect("task window_closed");
    rt.settle_tasks().expect("settle window_closed");

    let task_reopen = rt.spawn_task(scope, |_| ()).expect("spawn reopen");
    rt.task_done(task_reopen, move |_| {
        child_sig.set(true);
        Ok(())
    })
    .expect("task reopen");
    rt.settle_tasks().expect("settle reopen");
    rt.settle_observations().expect("obs reopen");
    assert!(child.is_open());
    let child_panel = label_id(&rt, "SiblingChild");
    assert_eq!(
        rt.presentation().expect("snapshot").focus(),
        Some(child_panel),
        "closed parent window_closed must clear child stale hover pending_async_open"
    );
}

#[test]
fn focus_only_popover_drag_off_and_pointer_cancel_clear_one_shot_click_suppression() {
    use zenui::view::{FocusOrigin, PointerEventKind, PointerType};

    let events: Rc<RefCell<Vec<(bool, ChangeReason, ChangeSource)>>> =
        Rc::new(RefCell::new(Vec::new()));
    let ctrl_slot: Rc<RefCell<Option<PopoverController>>> = Rc::new(RefCell::new(None));
    let mut rt = Runtime::with_clock(FakeClock::new());
    rt.mount({
        let events = Rc::clone(&events);
        let ctrl_slot = Rc::clone(&ctrl_slot);
        move || {
            let recorded = Rc::clone(&events);
            let ctrl = PopoverController::new(
                PopoverOptions::default()
                    .triggers(PopoverTrigger::FOCUS)
                    .on_open_change(move |open: bool, details: ChangeDetails| {
                        recorded
                            .borrow_mut()
                            .push((open, details.reason(), details.source()));
                        if details.reason() == ChangeReason::TriggerFocus {
                            details.cancel();
                        }
                    }),
            )?;
            *ctrl_slot.borrow_mut() = Some(ctrl.clone());
            view! {
                <view>
                    <button aria:label="OutsideDragTarget">"Outside"</button>
                    <Popover
                        label="FocusDragPanel"
                        trigger_label="FocusDrag trigger"
                        controller={ctrl}
                        trigger={trigger("FocusDrag")}
                    >
                        <text>"Body"</text>
                    </Popover>
                </view>
            }
        }
    })
    .expect("mount focus drag popover");

    let ctrl = ctrl_slot.borrow().clone().expect("controller");
    let trigger_id = label_id(&rt, "FocusDrag trigger");
    let outside_id = label_id(&rt, "OutsideDragTarget");

    // 1. 指针按下聚焦触发 `TriggerFocus` 并取消后，移出触发器（无 click）必须清除一次性抑制标记，
    //    随后点击已聚焦触发器应直接触发 `TriggerPress` 打开。
    send_pointer(
        &mut rt,
        PointerEventKind::Move,
        PointerType::Mouse,
        Some(trigger_id),
    );
    rt.focus_node_with_origin(trigger_id, FocusOrigin::Pointer(Some(PointerType::Mouse)))
        .expect("pointer focus trigger");
    assert!(!ctrl.is_open());
    send_pointer(
        &mut rt,
        PointerEventKind::Move,
        PointerType::Mouse,
        Some(outside_id),
    );
    send_pointer(
        &mut rt,
        PointerEventKind::Down,
        PointerType::Mouse,
        Some(trigger_id),
    );
    send_pointer(
        &mut rt,
        PointerEventKind::Up,
        PointerType::Mouse,
        Some(trigger_id),
    );
    assert!(
        ctrl.is_open(),
        "pointer leave after canceled pointer-down must clear one-shot click suppression"
    );
    assert_eq!(
        *events.borrow(),
        vec![
            (true, ChangeReason::TriggerFocus, ChangeSource::Mouse),
            (true, ChangeReason::TriggerPress, ChangeSource::Mouse),
        ]
    );

    // 2. 失焦关闭后重测 `PointerCancel`：按下聚焦取消 + `PointerCancel` 同样必须清除抑制标记。
    let scope = rt.task_scope();
    let close_task = rt.spawn_task(scope, |_| ()).expect("spawn close");
    rt.task_done(close_task, {
        let c = ctrl.clone();
        move |_| {
            c.close();
            Ok(())
        }
    })
    .expect("task close");
    rt.settle_tasks().expect("settle close");
    rt.focus_node(outside_id).expect("blur trigger");
    events.borrow_mut().clear();

    rt.focus_node_with_origin(trigger_id, FocusOrigin::Pointer(Some(PointerType::Touch)))
        .expect("touch pointer focus trigger");
    assert!(!ctrl.is_open());
    send_pointer(
        &mut rt,
        PointerEventKind::Cancel,
        PointerType::Touch,
        Some(trigger_id),
    );
    send_pointer(
        &mut rt,
        PointerEventKind::Down,
        PointerType::Touch,
        Some(trigger_id),
    );
    send_pointer(
        &mut rt,
        PointerEventKind::Up,
        PointerType::Touch,
        Some(trigger_id),
    );
    assert!(
        ctrl.is_open(),
        "pointer cancel after canceled pointer-down must clear one-shot click suppression"
    );
    assert_eq!(
        *events.borrow(),
        vec![
            (true, ChangeReason::TriggerFocus, ChangeSource::Touch),
            (true, ChangeReason::TriggerPress, ChangeSource::Touch),
        ]
    );

    // 3. 按住按键不放滑出触发器再滑回触发器松手：同一次按压期间带按键的 `PointerLeave`
    //    不得提前清掉抑制标记，松手合成的 click 仍须被抑制，不额外发出 `TriggerPress`。
    let close_task2 = rt.spawn_task(scope, |_| ()).expect("spawn close 2");
    rt.task_done(close_task2, {
        let c = ctrl.clone();
        move |_| {
            c.close();
            Ok(())
        }
    })
    .expect("task close 2");
    rt.settle_tasks().expect("settle close 2");
    rt.focus_node(outside_id).expect("blur trigger 2");
    events.borrow_mut().clear();

    let send_held_move = |runtime: &mut Runtime, target: NodeId| {
        let rect = Rect::new(0.0, 0.0, 120.0, 40.0);
        let path = Some(HitPath::new(vec![HitLevel::new(target, rect)]));
        let input = PointerInput::new(
            PointerEventKind::Move,
            1,
            PointerType::Mouse,
            Point::new(10.0, 10.0),
        )
        .with_hit_path(path)
        .with_buttons(PointerButtons::new(true, false, false));
        runtime.dispatch_pointer(input).expect("held move turn");
    };
    send_pointer(
        &mut rt,
        PointerEventKind::Down,
        PointerType::Mouse,
        Some(trigger_id),
    );
    rt.focus_node_with_origin(trigger_id, FocusOrigin::Pointer(Some(PointerType::Mouse)))
        .expect("pointer focus for held leave");
    send_held_move(&mut rt, outside_id);
    send_held_move(&mut rt, trigger_id);
    send_pointer(
        &mut rt,
        PointerEventKind::Up,
        PointerType::Mouse,
        Some(trigger_id),
    );
    assert!(
        !ctrl.is_open(),
        "mid-press held pointer leave and re-enter must keep one-shot click suppression for the same press"
    );
    assert_eq!(
        *events.borrow(),
        vec![(true, ChangeReason::TriggerFocus, ChangeSource::Mouse)],
        "same press after held leave/re-enter must not emit trailing TriggerPress"
    );

    // 4. 若某次按压触发了 `TriggerFocus` 取消后未产生 click、leave、cancel 或 blur，
    //    下一次新按压起始的 `on_pointer_down_capture` 必须清掉陈旧抑制标记，避免吞掉下次点击。
    rt.focus_node(outside_id).expect("blur trigger 3");
    events.borrow_mut().clear();
    rt.focus_node_with_origin(trigger_id, FocusOrigin::Pointer(Some(PointerType::Mouse)))
        .expect("clickless pointer focus");
    assert!(!ctrl.is_open());
    // 紧接着直接发起下一次完整指针按压（触发器已聚焦，不会重发 focus）：
    send_pointer(
        &mut rt,
        PointerEventKind::Down,
        PointerType::Mouse,
        Some(trigger_id),
    );
    send_pointer(
        &mut rt,
        PointerEventKind::Up,
        PointerType::Mouse,
        Some(trigger_id),
    );
    assert!(
        ctrl.is_open(),
        "next press capture pointer_down must clear stale suppression from a prior clickless press"
    );
    assert_eq!(
        *events.borrow(),
        vec![
            (true, ChangeReason::TriggerFocus, ChangeSource::Mouse),
            (true, ChangeReason::TriggerPress, ChangeSource::Mouse),
        ]
    );
}
