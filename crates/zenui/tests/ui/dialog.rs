//! Dialog 与 AlertDialog 的公共规范路径测试。
//!
//! 组件实现留在内部 crate；本 harness 只经 facade 的 `zenui::ui` 与默认宏根
//! 验证组件可挂载、可打开、可确认，避免内部路径泄漏到应用侧。

#![allow(unused_braces)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use zenui::prelude::*;
use zenui::presentation::SnapshotAttr;
use zenui::style::Property;
use zenui::ui::behavior::kernel::{ChangeDetails, ChangeReason, ChangeSource};
use zenui::ui::{
    AlertDialog, AlertDialogOptions, Dialog, DialogController, DialogOpen, DialogOptions,
};

fn overlay_open(runtime: &Runtime) -> Option<bool> {
    runtime
        .presentation()
        .expect("snapshot")
        .elements()
        .find(|element| element.tag() == "overlay")
        .and_then(|element| element.attr("open"))
        .and_then(SnapshotAttr::as_bool)
}

#[test]
fn a_dialog_mounts_and_opens_through_the_public_component_path() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let controller = DialogController::new(DialogOptions::default())?;
            let open = controller.clone();
            let close = controller.clone();
            view! {
                <view>
                    <button aria:label="Open" on:click={move || open.open()}>"Open"</button>
                    <Dialog
                        title="Rename this file?"
                        description="The public path mounts the modal frame."
                        controller={controller}
                    >
                        <button aria:label="Close" on:click={move || close.close()}>"Close"</button>
                    </Dialog>
                </view>
            }
        })
        .expect("mount dialog");
    assert_eq!(overlay_open(&runtime), Some(false));
    runtime.click_label("Open").expect("open");
    assert_eq!(overlay_open(&runtime), Some(true));
    assert!(
        runtime
            .texts()
            .iter()
            .any(|text| text == "The public path mounts the modal frame.")
    );
    runtime.click_label("Close").expect("close");
    assert_eq!(overlay_open(&runtime), Some(false));
}

#[test]
fn an_alert_dialog_confirms_through_the_public_component_path() {
    let confirms = Rc::new(Cell::new(0));
    let count = Rc::clone(&confirms);
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let controller = DialogController::new(DialogOptions::default())?;
            let open = controller.clone();
            view! {
                <view>
                    <button aria:label="Open" on:click={move || open.open()}>"Open"</button>
                    <AlertDialog
                        title="Delete this file?"
                        message="This cannot be undone."
                        on_confirm={move || count.set(count.get() + 1)}
                        controller={controller}
                        options={AlertDialogOptions::default().danger(true)}
                    />
                </view>
            }
        })
        .expect("mount alert");
    runtime.click_label("Open").expect("open");
    runtime.click_label("Confirm").expect("confirm");
    assert_eq!(confirms.get(), 1);
    assert_eq!(overlay_open(&runtime), Some(false));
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
        .expect("dialog backdrop")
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
fn dialog_open_change_delivers_reason_and_source_across_inputs() {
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
                let controller = DialogController::new(DialogOptions::default().on_open_change(
                    move |open: bool, details: ChangeDetails| {
                        record
                            .borrow_mut()
                            .push((open, details.reason(), details.source()));
                    },
                ))?;
                let open_btn = controller.clone();
                let close_btn = controller.clone();
                let close_part = controller.clone();
                view! {
                    <view>
                        <button aria:label="Open" on:click={move || open_btn.open()}>"Open"</button>
                        <Dialog title="Rename" description="" controller={controller}>
                            <button aria:label="Close" on:click={move || close_btn.close()}>"Close"</button>
                            <button
                                aria:label="Dismiss part"
                                on:click={move |event: &mut ClickEvent| {
                                    let source = ChangeSource::of_input(
                                        event.source(),
                                        event.pointer_type(),
                                    );
                                    close_part.close_pressed_with_source(Some(source));
                                }}
                            >"X"</button>
                        </Dialog>
                    </view>
                }
            })
            .expect("mount dialog");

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
        let dismiss_part = runtime
            .presentation()
            .expect("snapshot")
            .find_label("Dismiss part")
            .expect("dismiss part")
            .id();
        let rect = Rect::new(0.0, 0.0, 120.0, 40.0);
        let path = HitPath::new(vec![HitLevel::new(dismiss_part, rect)]);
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
                .expect("pointer click dismiss part");
        }

        assert_eq!(
            *seen.borrow(),
            vec![
                (true, ChangeReason::Imperative, ChangeSource::Programmatic),
                (false, ChangeReason::OutsidePress, expected_pointer),
                (true, ChangeReason::Imperative, ChangeSource::Programmatic),
                (false, ChangeReason::EscapeKey, ChangeSource::Keyboard),
                (true, ChangeReason::Imperative, ChangeSource::Programmatic),
                (false, ChangeReason::ClosePress, expected_pointer),
            ]
        );
    }
}

#[test]
fn dialog_cancel_blocks_uncontrolled_commit_and_withdraws_controlled_proposal() {
    let seen: SeenOpen = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&seen);
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let controller = DialogController::new(DialogOptions::default().on_open_change(
                move |open: bool, details: ChangeDetails| {
                    record
                        .borrow_mut()
                        .push((open, details.reason(), details.source()));
                    details.cancel();
                },
            ))?;
            let open_btn = controller.clone();
            view! {
                <view>
                    <button aria:label="Open" on:click={move || open_btn.open()}>"Open"</button>
                    <Dialog title="Blocked" description="" controller={controller}>
                        <text>"Body"</text>
                    </Dialog>
                </view>
            }
        })
        .expect("mount dialog");

    runtime.click_label("Open").expect("canceled open");
    assert_eq!(overlay_open(&runtime), Some(false));
    assert_eq!(seen.borrow().len(), 1);

    // 受控模式下 cancel 只撤回本次提案，父级自己写入 signal 仍然生效。
    let controlled_seen: SeenOpen = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&controlled_seen);
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let open = signal(false);
            let controller = DialogController::new(
                DialogOptions::default()
                    .open(DialogOpen::Controlled(open))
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
                    <Dialog title="Controlled" description="" controller={controller}>
                        <text>"Body"</text>
                    </Dialog>
                </view>
            }
        })
        .expect("mount controlled dialog");

    runtime.click_label("Request").expect("first proposal");
    runtime.click_label("Request").expect("second proposal");
    assert_eq!(overlay_open(&runtime), Some(false));
    assert_eq!(controlled_seen.borrow().len(), 2);

    runtime.click_label("Force").expect("parent write");
    runtime.settle_observations().expect("settle observations");
    assert_eq!(overlay_open(&runtime), Some(true));
    assert_eq!(controlled_seen.borrow().len(), 2);
}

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
fn alert_dialog_confirm_and_cancel_report_close_press_on_public_callbacks() {
    type CloseSeen = Rc<RefCell<Vec<ChangeReason>>>;
    let open_seen: SeenOpen = Rc::new(RefCell::new(Vec::new()));
    let close_seen: CloseSeen = Rc::new(RefCell::new(Vec::new()));
    let confirms = Rc::new(Cell::new(0usize));
    let cancel_close = Rc::new(Cell::new(false));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let open_seen = Rc::clone(&open_seen);
            let close_seen = Rc::clone(&close_seen);
            let confirms = Rc::clone(&confirms);
            let cancel_close = Rc::clone(&cancel_close);
            move || {
                let controller = DialogController::new(
                    DialogOptions::default()
                        .on_open_change(move |open: bool, details: ChangeDetails| {
                            open_seen
                                .borrow_mut()
                                .push((open, details.reason(), details.source()));
                            if !open && cancel_close.get() {
                                details.cancel();
                            }
                        })
                        .on_close(move |reason: ChangeReason| {
                            close_seen.borrow_mut().push(reason);
                        }),
                )?;
                let open_btn = controller.clone();
                view! {
                    <view>
                        <button aria:label="Open" on:click={move || open_btn.open()}>"Open"</button>
                        <AlertDialog
                            title="Delete this file?"
                            message="This cannot be undone."
                            on_confirm={move || confirms.set(confirms.get() + 1)}
                            controller={controller}
                            options={AlertDialogOptions::default().danger(true)}
                        />
                    </view>
                }
            }
        })
        .expect("mount alert dialog");

    // 1. 触控点击确认按钮：on_open_change 收到 (false, ClosePress, Touch)，on_close 收到 ClosePress。
    runtime.click_label("Open").expect("open");
    let confirm = runtime
        .presentation()
        .expect("snapshot")
        .find_label("Confirm")
        .expect("Confirm")
        .id();
    press_pointer(&mut runtime, confirm, PointerType::Touch);
    assert_eq!(confirms.get(), 1);
    assert_eq!(overlay_open(&runtime), Some(false));

    // 2. UIA 调用确认按钮：on_open_change 收到 (false, ClosePress, Virtual)，on_close 收到 ClosePress。
    runtime.click_label("Open").expect("reopen");
    runtime.click_label("Confirm").expect("uia confirm");
    assert_eq!(confirms.get(), 2);
    assert_eq!(overlay_open(&runtime), Some(false));

    // 3. 背板按下不产生 OutsidePress（AlertDialogOpenChangeReason 排除 outside-press/swipe）。
    runtime.click_label("Open").expect("reopen");
    let backdrop = backdrop_id(&runtime);
    pointer_down(&mut runtime, backdrop, PointerType::Mouse);
    assert_eq!(overlay_open(&runtime), Some(true));

    // 4. 取消关闭：on_open_change 调用 details.cancel() 保持 AlertDialog 打开且不触发 on_close。
    cancel_close.set(true);
    let cancel_btn = runtime
        .presentation()
        .expect("snapshot")
        .find_label("Cancel")
        .expect("Cancel")
        .id();
    press_pointer(&mut runtime, cancel_btn, PointerType::Mouse);
    assert_eq!(overlay_open(&runtime), Some(true));
    assert_eq!(close_seen.borrow().len(), 2);

    // 5. 放开后按 Escape：on_open_change 收到 (false, EscapeKey, Keyboard)，on_close 收到 EscapeKey。
    cancel_close.set(false);
    let focused = runtime
        .presentation()
        .expect("snapshot")
        .focus()
        .expect("cancel focus");
    runtime
        .dispatch_intent(Intent::keydown_with(
            focused,
            Key::Escape,
            Code::Other(0),
            Modifiers::new(false, false, false, false),
            false,
        ))
        .expect("escape alert");
    assert_eq!(overlay_open(&runtime), Some(false));
    assert_eq!(confirms.get(), 2, "Cancel and Escape never call on_confirm");

    assert_eq!(
        *open_seen.borrow(),
        vec![
            (true, ChangeReason::Imperative, ChangeSource::Programmatic),
            (false, ChangeReason::ClosePress, ChangeSource::Touch),
            (true, ChangeReason::Imperative, ChangeSource::Programmatic),
            (false, ChangeReason::ClosePress, ChangeSource::Virtual),
            (true, ChangeReason::Imperative, ChangeSource::Programmatic),
            (false, ChangeReason::ClosePress, ChangeSource::Mouse),
            (false, ChangeReason::EscapeKey, ChangeSource::Keyboard),
        ]
    );
    assert_eq!(
        *close_seen.borrow(),
        vec![
            ChangeReason::ClosePress,
            ChangeReason::ClosePress,
            ChangeReason::EscapeKey,
        ]
    );
}

#[test]
fn unified_controller_handles_report_detached_diagnostics_and_forward_change_options() {
    use zenui::ui::behavior::kernel::{
        ChangeOptions, ControllerDiagnostic, ControllerDiagnosticKind,
    };
    use zenui::ui::{ListEntry, ListOption, Select, SelectHandle, SelectOptions};

    let handle = SelectHandle::new();
    assert!(!handle.is_attached());
    // 只读查询在未挂载时静默，不产生诊断。
    assert!(!handle.is_open());
    assert!(handle.take_diagnostics().is_empty());

    // 未挂载写入无副作用并记录 BeforeAttach。
    handle.open();
    assert_eq!(
        handle.take_diagnostics(),
        vec![ControllerDiagnostic {
            controller: "SelectHandle",
            method: "open",
            kind: ControllerDiagnosticKind::BeforeAttach,
        }]
    );

    let select_seen = Rc::new(RefCell::new(
        Vec::<(bool, ChangeReason, ChangeSource)>::new(),
    ));
    let dialog_seen = Rc::new(RefCell::new(
        Vec::<(bool, ChangeReason, ChangeSource)>::new(),
    ));
    let dialog_slot: Rc<RefCell<Option<DialogController>>> = Rc::new(RefCell::new(None));
    let mut runtime = Runtime::new();
    runtime
        .mount({
            let handle = handle.clone();
            let select_seen = Rc::clone(&select_seen);
            let dialog_seen = Rc::clone(&dialog_seen);
            let dialog_slot = Rc::clone(&dialog_slot);
            move || {
                let show_select = signal(true);
                let dialog_controller =
                    DialogController::new(DialogOptions::default().on_open_change({
                        let dialog_seen = Rc::clone(&dialog_seen);
                        move |open: bool, details: ChangeDetails| {
                            dialog_seen.borrow_mut().push((
                                open,
                                details.reason(),
                                details.source(),
                            ));
                        }
                    }))?;
                *dialog_slot.borrow_mut() = Some(dialog_controller.clone());
                let open_shortcut_handle = handle.clone();
                let close_agent_handle = handle.clone();
                let open_shortcut_dialog = dialog_controller.clone();
                let close_agent_dialog = dialog_controller.clone();
                let select_on_open = zenui::ui::SelectOpenChange::new({
                    let select_seen = Rc::clone(&select_seen);
                    move |open: bool, details: ChangeDetails| {
                        select_seen
                            .borrow_mut()
                            .push((open, details.reason(), details.source()));
                    }
                });
                let select_branch = {
                    let handle = handle.clone();
                    let select_on_open = select_on_open.clone();
                    move || {
                        let handle = handle.clone();
                        let select_on_open = select_on_open.clone();
                        zenui::view::ChildrenFactory::from(move || {
                            let handle = handle.clone();
                            let on_open = select_on_open.clone();
                            view! {
                                <Select
                                    items={vec![ListEntry::option(ListOption::new("a", "Alpha"))]}
                                    selected={Vec::<String>::new()}
                                    label="Fruit"
                                    on_change={|_: Vec<String>, _: ChangeDetails| {}}
                                    options={SelectOptions::new().on_open_change(on_open)}
                                    handle={handle}
                                />
                            }
                        })
                    }
                };
                view! {
                    <view>
                        <Show when={show_select}>{select_branch()}</Show>
                        <Dialog title="Panel" description="" controller={dialog_controller}>
                            <text>"Body"</text>
                            <button
                                aria:label="Close Dialog Agent"
                                on:click={move || {
                                    close_agent_dialog.close_with_options(
                                        ChangeOptions::new().with_source(ChangeSource::Agent),
                                    );
                                }}
                            >"Close Dialog"</button>
                        </Dialog>
                        <button
                            aria:label="Open Select Shortcut"
                            on:click={move || {
                                open_shortcut_handle.open_with_options(
                                    ChangeOptions::new()
                                        .with_reason(ChangeReason::Shortcut)
                                        .with_source(ChangeSource::Keyboard),
                                );
                            }}
                        >"Open Select"</button>
                        <button
                            aria:label="Close Select Agent"
                            on:click={move || {
                                close_agent_handle.close_with_options(
                                    ChangeOptions::new().with_source(ChangeSource::Agent),
                                );
                            }}
                        >"Close Select"</button>
                        <button
                            aria:label="Unmount Select"
                            on:click={move || show_select.set(false)}
                        >"Unmount Select"</button>
                        <button
                            aria:label="Open Dialog Shortcut"
                            on:click={move || {
                                open_shortcut_dialog.open_with_options(
                                    ChangeOptions::new()
                                        .with_reason(ChangeReason::Shortcut)
                                        .with_source(ChangeSource::Keyboard),
                                );
                            }}
                        >"Open Dialog"</button>
                    </view>
                }
            }
        })
        .expect("mount");

    assert!(handle.is_attached());
    let select_sub_hits = Rc::new(Cell::new(0usize));
    let _select_sub = handle.subscribe({
        let hits = Rc::clone(&select_sub_hits);
        move || hits.set(hits.get() + 1)
    });
    let dialog_ctrl = dialog_slot.borrow().clone().expect("dialog controller");
    assert!(dialog_ctrl.is_attached());
    let dialog_sub_hits = Rc::new(Cell::new(0usize));
    let _dialog_sub = dialog_ctrl.subscribe({
        let hits = Rc::clone(&dialog_sub_hits);
        move || hits.set(hits.get() + 1)
    });

    runtime
        .click_label("Open Select Shortcut")
        .expect("open select via shortcut options");
    runtime
        .click_label("Close Select Agent")
        .expect("close select via agent options");
    assert_eq!(
        *select_seen.borrow(),
        vec![
            (true, ChangeReason::Shortcut, ChangeSource::Keyboard),
            (false, ChangeReason::Imperative, ChangeSource::Agent),
        ]
    );
    assert!(
        select_sub_hits.get() >= 2,
        "SelectHandle::subscribe must fire on committed open/close transitions"
    );

    runtime
        .click_label("Open Dialog Shortcut")
        .expect("open dialog via shortcut options");
    runtime
        .click_label("Close Dialog Agent")
        .expect("close dialog via agent options");
    assert_eq!(
        *dialog_seen.borrow(),
        vec![
            (true, ChangeReason::Shortcut, ChangeSource::Keyboard),
            (false, ChangeReason::Imperative, ChangeSource::Agent),
        ]
    );
    assert!(
        dialog_sub_hits.get() >= 2,
        "DialogController::subscribe must fire on committed open/close transitions"
    );

    // 卸载 Select 子树后句柄自动解绑：写入无副作用并记录 AfterDetach，读取静默。
    runtime
        .click_label("Unmount Select")
        .expect("unmount select");
    assert!(!handle.is_attached());
    assert!(!handle.is_open());
    assert!(handle.take_diagnostics().is_empty());
    handle.close();
    assert_eq!(
        handle.take_diagnostics(),
        vec![ControllerDiagnostic {
            controller: "SelectHandle",
            method: "close",
            kind: ControllerDiagnosticKind::AfterDetach,
        }]
    );

    // 直接释放 runtime 不再执行 cleanup：弱引用失效后 DialogController 报告 StaleTarget。
    drop(runtime);
    assert!(!dialog_ctrl.is_attached());
    assert!(!dialog_ctrl.is_open());
    assert!(dialog_ctrl.take_diagnostics().is_empty());
    dialog_ctrl.open();
    assert_eq!(
        dialog_ctrl.take_diagnostics(),
        vec![ControllerDiagnostic {
            controller: "DialogController",
            method: "open",
            kind: ControllerDiagnosticKind::StaleTarget,
        }]
    );
}

#[test]
fn controlled_dialog_external_close_sync_in_escape_notifies_subscribers() {
    let ctrl_slot: Rc<RefCell<Option<DialogController>>> = Rc::new(RefCell::new(None));
    let open_sig_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let ctrl_slot = Rc::clone(&ctrl_slot);
            let open_sig_slot = Rc::clone(&open_sig_slot);
            move || {
                let open_sig = signal(true);
                *open_sig_slot.borrow_mut() = Some(open_sig);
                let controller = DialogController::new(
                    DialogOptions::default().open(zenui::ui::DialogOpen::Controlled(open_sig)),
                )?;
                *ctrl_slot.borrow_mut() = Some(controller.clone());
                view! {
                    <Dialog title="Controlled" description="" controller={controller}>
                        <text>"Body"</text>
                    </Dialog>
                }
            }
        })
        .expect("mount controlled dialog");

    let ctrl = ctrl_slot.borrow().clone().expect("controller");
    let open_sig = open_sig_slot.borrow().expect("open signal");
    let hits = Rc::new(Cell::new(0usize));
    let _sub = ctrl.subscribe({
        let hits = Rc::clone(&hits);
        move || hits.set(hits.get() + 1)
    });

    // 在合法任务回合内先写外部受控 signal 为 false，再直接调用 escape()：
    // escape() 内 sync_from_source 同步到外部关闭状态后，必须触发 subscribe() 通知。
    let scope = runtime.task_scope();
    let t = runtime.spawn_task(scope, |_| ()).expect("spawn");
    let c = ctrl.clone();
    runtime
        .task_done(t, move |_| {
            open_sig.set(false);
            assert!(
                !c.escape(),
                "externally closed dialog must not consume Escape"
            );
            Ok(())
        })
        .expect("task");
    runtime.settle_tasks().expect("settle");
    assert!(!ctrl.is_open());
    assert!(
        hits.get() >= 1,
        "sync_from_source closing controlled Dialog inside escape() must notify subscribers"
    );

    // 非受控 Dialog 在 `on_open_change(true)` 回调内重入调用 `close()`：内层取代外层，最终保持关闭；
    // 回调内同值重入调用 `open()` 时去重不递归，最终正常打开。
    let re_slot: Rc<RefCell<Option<DialogController>>> = Rc::new(RefCell::new(None));
    let close_inside = Rc::new(Cell::new(true));
    let cb_count = Rc::new(Cell::new(0usize));
    let mut rt2 = Runtime::with_clock(FakeClock::new());
    rt2.mount({
        let re_slot = Rc::clone(&re_slot);
        let close_inside = Rc::clone(&close_inside);
        let cb_count = Rc::clone(&cb_count);
        move || {
            let holder = Rc::clone(&re_slot);
            let ctrl = DialogController::new(DialogOptions::default().on_open_change(
                move |open, _details| {
                    cb_count.set(cb_count.get() + 1);
                    if open && let Some(c) = holder.borrow().as_ref() {
                        if close_inside.get() {
                            c.close();
                        } else {
                            c.open();
                        }
                    }
                },
            ))?;
            *re_slot.borrow_mut() = Some(ctrl.clone());
            view! {
                <Dialog title="Reentrant" description="" controller={ctrl}>
                    <text>"Body"</text>
                </Dialog>
            }
        }
    })
    .expect("mount reentrant dialog");

    let re_ctrl = re_slot.borrow().clone().expect("reentrant dialog");
    let scope2 = rt2.task_scope();
    let t1 = rt2.spawn_task(scope2, |_| ()).expect("spawn 1");
    let c1 = re_ctrl.clone();
    rt2.task_done(t1, move |_| {
        c1.open();
        Ok(())
    })
    .expect("task 1");
    rt2.settle_tasks().expect("settle 1");
    assert!(
        !re_ctrl.is_open(),
        "re-entrant close() inside Dialog on_open_change(true) must supersede outer open()"
    );

    close_inside.set(false);
    cb_count.set(0);
    let t2 = rt2.spawn_task(scope2, |_| ()).expect("spawn 2");
    let c2 = re_ctrl.clone();
    rt2.task_done(t2, move |_| {
        c2.open();
        Ok(())
    })
    .expect("task 2");
    rt2.settle_tasks().expect("settle 2");
    assert!(re_ctrl.is_open());
    assert_eq!(
        cb_count.get(),
        1,
        "same-value re-entrant open() must deduplicate"
    );
}

#[test]
fn controlled_dialog_presyncs_before_close_and_aborts_stale_event_on_subscriber_preemption() {
    // 1. 受控 Dialog：同回合 `open_sig.set(true); ctrl.close()` 与回调内同步写回+反向关闭
    //    （`open_sig.set(open); if open { ctrl.close(); }`）均必须交付 `on_open_change(false)` 并最终保持关闭。
    let ctrl_slot: Rc<RefCell<Option<DialogController>>> = Rc::new(RefCell::new(None));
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
            let ctrl = DialogController::new(
                DialogOptions::default()
                    .open(zenui::ui::DialogOpen::Controlled(open_sig))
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
                <Dialog title="SyncClose" description="" controller={ctrl}>
                    <text>"Body"</text>
                </Dialog>
            }
        }
    })
    .expect("mount controlled dialog");

    let ctrl = ctrl_slot.borrow().clone().expect("dialog controller");
    let open_sig = sig_slot.borrow().expect("open_sig");
    let scope = rt.task_scope();

    // 1a. 同一事件/任务回合内先写 open_sig = true 再调用 ctrl.close()。
    let t1 = rt.spawn_task(scope, |_| ()).expect("spawn same-turn close");
    rt.task_done(t1, {
        let c = ctrl.clone();
        move |_| {
            open_sig.set(true);
            c.close();
            Ok(())
        }
    })
    .expect("task same-turn close");
    rt.settle_tasks().expect("settle same-turn close");
    rt.settle_observations().expect("settle obs 1a");
    assert!(!ctrl.is_open());
    assert_eq!(*seen.borrow(), vec![(false, ChangeReason::Imperative)]);

    // 1b. 回调同步写回 open_sig = true 后立即重入 ctrl.close()。
    seen.borrow_mut().clear();
    veto_open.set(true);
    let t2 = rt.spawn_task(scope, |_| ()).expect("spawn veto open");
    rt.task_done(t2, {
        let c = ctrl.clone();
        move |_| {
            c.open();
            assert!(!open_sig.get());
            Ok(())
        }
    })
    .expect("task veto open");
    rt.settle_tasks().expect("settle veto open");
    rt.settle_observations().expect("settle obs 1b");
    assert!(!ctrl.is_open());
    assert_eq!(
        *seen.borrow(),
        vec![
            (true, ChangeReason::Imperative),
            (false, ChangeReason::Imperative),
        ]
    );

    // 2. 订阅者在 `outside_press()` 的预同步通知内执行 `close() -> open()`：
    //    外层陈旧的 `outside_press()` 必须被抢占放弃，不再向父级发出过期的 `on_open_change(false)`。
    let ctrl2_slot: Rc<RefCell<Option<DialogController>>> = Rc::new(RefCell::new(None));
    let sig2_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let seen2: Rc<RefCell<Vec<(bool, ChangeReason)>>> = Rc::new(RefCell::new(Vec::new()));
    let mut rt2 = Runtime::with_clock(FakeClock::new());
    rt2.mount({
        let ctrl2_slot = Rc::clone(&ctrl2_slot);
        let sig2_slot = Rc::clone(&sig2_slot);
        let seen2 = Rc::clone(&seen2);
        move || {
            let open_sig = signal(false);
            *sig2_slot.borrow_mut() = Some(open_sig);
            let seen_cb = Rc::clone(&seen2);
            let ctrl = DialogController::new(
                DialogOptions::default()
                    .open(zenui::ui::DialogOpen::Controlled(open_sig))
                    .on_open_change(move |open: bool, details: ChangeDetails| {
                        seen_cb.borrow_mut().push((open, details.reason()));
                        open_sig.set(open);
                    }),
            )?;
            *ctrl2_slot.borrow_mut() = Some(ctrl.clone());
            view! {
                <Dialog title="PreemptOutside" description="" controller={ctrl}>
                    <text>"Body"</text>
                </Dialog>
            }
        }
    })
    .expect("mount preempt dialog");

    let ctrl2 = ctrl2_slot.borrow().clone().expect("ctrl2");
    let open_sig2 = sig2_slot.borrow().expect("open_sig2");
    let sub_fired = Rc::new(Cell::new(false));
    let _sub2 = ctrl2.subscribe({
        let c = ctrl2.clone();
        let fired = Rc::clone(&sub_fired);
        move || {
            if c.is_open() && !fired.replace(true) {
                c.close();
                c.open();
            }
        }
    });
    let scope2 = rt2.task_scope();
    let t_pre = rt2.spawn_task(scope2, |_| ()).expect("spawn preempt");
    rt2.task_done(t_pre, {
        let c = ctrl2.clone();
        move |_| {
            open_sig2.set(true);
            c.outside_press();
            assert!(open_sig2.get());
            Ok(())
        }
    })
    .expect("task preempt");
    rt2.settle_tasks().expect("settle preempt");
    rt2.settle_observations().expect("settle obs 2");
    assert!(sub_fired.get());
    assert!(
        ctrl2.is_open(),
        "stale outer outside_press must not override subscriber close()->open()"
    );
    assert_eq!(
        *seen2.borrow(),
        vec![
            (false, ChangeReason::Imperative),
            (true, ChangeReason::Imperative),
        ],
        "outer OutsidePress must not fire after subscriber preemption"
    );
}

#[test]
fn controlled_dialog_async_close_preserves_dismiss_reason_and_retries_on_refusal() {
    let ctrl_slot: Rc<RefCell<Option<DialogController>>> = Rc::new(RefCell::new(None));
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
            let ctrl = DialogController::new(
                DialogOptions::default()
                    .open(zenui::ui::DialogOpen::Controlled(open_sig))
                    .enter_motion(true)
                    .on_open_change(move |open: bool, details: ChangeDetails| {
                        // 故意延迟写回：不在此处同步修改 `open_sig`。
                        prop.borrow_mut().push((open, details.reason()));
                    })
                    .on_close(move |reason: ChangeReason| {
                        closed.borrow_mut().push(reason);
                    }),
            )?;
            *ctrl_slot.borrow_mut() = Some(ctrl.clone());
            view! {
                <Dialog title="AsyncDialog" description="" controller={ctrl}>
                    <text>"Body"</text>
                </Dialog>
            }
        }
    })
    .expect("mount async controlled dialog");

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

    // 1. Escape + 中途 `settle_observations()` 与 `enter_finished()` -> 后续异步写回 `false` 仍保留 `EscapeKey`。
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

    // 2. 重开后 OutsidePress 异步写回保留 `OutsidePress`。
    run(&mut rt, Box::new(move || open_sig.set(true)));
    rt.settle_observations().expect("obs reopen 1");
    assert!(ctrl.is_open());
    run(&mut rt, {
        let c = ctrl.clone();
        Box::new(move || c.outside_press())
    });
    rt.settle_observations().expect("obs pending outside");
    run(&mut rt, Box::new(move || open_sig.set(false)));
    rt.settle_observations().expect("obs close outside");
    assert_eq!(
        *closed_reasons.borrow(),
        vec![ChangeReason::EscapeKey, ChangeReason::OutsidePress]
    );

    // 3. `entry.last = Some(false)` 时同回合 `open_sig.set(true); escape()`，再在无中途观察结算前异步写回 `false`。
    run(&mut rt, {
        let c = ctrl.clone();
        Box::new(move || {
            open_sig.set(true);
            assert!(c.escape());
        })
    });
    assert!(ctrl.is_open());
    run(&mut rt, Box::new(move || open_sig.set(false)));
    rt.settle_observations().expect("obs close no-intervening");
    assert!(!ctrl.is_open());
    assert_eq!(
        *closed_reasons.borrow(),
        vec![
            ChangeReason::EscapeKey,
            ChangeReason::OutsidePress,
            ChangeReason::EscapeKey,
        ]
    );

    // 4. 父级拒绝关闭时再次按 Escape 必须能重新提议；显式 `sync()` 清除待消费原因。
    proposals.borrow_mut().clear();
    run(&mut rt, Box::new(move || open_sig.set(true)));
    rt.settle_observations().expect("obs reopen 2");
    run(&mut rt, {
        let c = ctrl.clone();
        Box::new(move || {
            assert!(c.escape());
        })
    });
    rt.settle_observations().expect("obs refused escape 1");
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
        "explicit sync() must clear pending async close reason"
    );

    // 关闭态 `on_open_change(true)` 回调内重入调用 `escape()`：无操作目标 `false` 也必须取代外层打开。
    let esc_slot: Rc<RefCell<Option<DialogController>>> = Rc::new(RefCell::new(None));
    let mut rt_esc = Runtime::with_clock(FakeClock::new());
    rt_esc
        .mount({
            let slot = Rc::clone(&esc_slot);
            move || {
                let holder = Rc::clone(&slot);
                let ctrl = DialogController::new(DialogOptions::default().on_open_change(
                    move |open: bool, _details: ChangeDetails| {
                        if open && let Some(c) = holder.borrow().as_ref() {
                            let _ = c.escape();
                        }
                    },
                ))?;
                *slot.borrow_mut() = Some(ctrl.clone());
                view! {
                    <Dialog title="ReentrantEscDialog" description="Desc" controller={ctrl}>
                        <text>"Body"</text>
                    </Dialog>
                }
            }
        })
        .expect("mount reentrant escape dialog");
    let esc_ctrl = esc_slot.borrow().clone().expect("esc ctrl");
    let esc_scope = rt_esc.task_scope();
    let t_esc = rt_esc.spawn_task(esc_scope, |_| ()).expect("spawn open");
    rt_esc
        .task_done(t_esc, {
            let c = esc_ctrl.clone();
            move |_| {
                c.open();
                Ok(())
            }
        })
        .expect("task open");
    rt_esc.settle_tasks().expect("settle open");
    assert!(
        !esc_ctrl.is_open(),
        "re-entrant escape() while closed inside on_open_change(true) must supersede outer open()"
    );
}
