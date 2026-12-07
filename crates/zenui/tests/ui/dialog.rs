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
                            <button aria:label="Dismiss part" on:click={move || close_part.close_pressed()}>"X"</button>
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
        runtime.click_label("Dismiss part").expect("close press");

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
