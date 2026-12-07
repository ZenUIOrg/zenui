//! Dialog 控制器与组件的单元测试。

#![allow(unused_braces)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use zenui_behavior::kernel::ChangeReason;
use zenui_macro::view;
use zenui_presentation::{SnapshotAttr, SnapshotState};
use zenui_runtime::{Intent, Key, Runtime, Signal, signal};
use zenui_style::Property;
use zenui_style::token::MotionDurationToken;

use super::*;

fn overlay_open(runtime: &Runtime) -> Option<bool> {
    runtime
        .presentation()
        .expect("snapshot")
        .elements()
        .find(|element| element.tag() == "overlay")
        .and_then(|element| element.attr("open"))
        .and_then(SnapshotAttr::as_bool)
}

fn frame_role(runtime: &Runtime) -> Option<Role> {
    let snapshot = runtime.presentation().expect("snapshot");
    snapshot
        .elements()
        .find(|element| element.tag() == "overlay")
        .and_then(|element| element.semantics().role())
}

/// 窗口框架声明的过渡时长；没有过渡声明时返回 `None`。
fn frame_transition(runtime: &Runtime) -> Option<MotionDurationToken> {
    runtime
        .presentation()
        .expect("snapshot")
        .elements()
        .find(|element| element.tag() == "overlay")
        .and_then(|element| {
            element.styles().iter().find_map(|declaration| {
                if declaration.property() != Property::Transition {
                    return None;
                }
                match declaration.value() {
                    zenui_style::StyleValue::Transition(transition) => Some(transition.duration()),
                    _ => None,
                }
            })
        })
}

fn mount_dialog(options: DialogOptions) -> (Runtime, DialogController) {
    let slot = Rc::new(RefCell::new(None));
    let capture = Rc::clone(&slot);
    let mut runtime = Runtime::new();
    runtime
        .mount(move || {
            let controller = DialogController::new(options)?;
            *capture.borrow_mut() = Some(controller.clone());
            let open = controller.clone();
            let outside = controller.clone();
            let cancel = controller.clone();
            let close_part = controller.clone();
            view! {
                root = ::zenui_runtime;
                <view>
                    <button aria:label="Open" on:click={move |_| open.open()}>"Open"</button>
                    <Dialog
                        title="Rename this file?"
                        description="The modal scope blocks the background."
                        controller={controller}
                    >
                        <button aria:label="Cancel" on:click={move |_| cancel.close()}>"Cancel"</button>
                        <button aria:label="Close part" on:click={move |_| close_part.close_pressed()}>
                            "X"
                        </button>
                        <button aria:label="Press outside" on:click={move |_| outside.outside_press()}>
                            "Press outside"
                        </button>
                    </Dialog>
                </view>
            }
        })
        .expect("mount dialog");
    let controller = slot.borrow().clone().expect("controller");
    (runtime, controller)
}

#[test]
fn options_defaults_are_stable() {
    let options = DialogOptions::default();
    assert!(matches!(
        options.open_source(),
        DialogOpen::Uncontrolled(false)
    ));
    assert!(options.dismisses_on_outside_press());
    assert!(options.dismisses_on_escape());
    assert!(options.has_enter_motion());
    assert!(options.has_exit_motion());

    let alert = AlertDialogOptions::default();
    assert_eq!(alert.confirm_label_value(), "Confirm");
    assert_eq!(alert.cancel_label_value(), "Cancel");
    assert!(!alert.is_danger());
}

#[test]
fn motion_options_switch_the_frame_between_animated_and_still() {
    let (runtime, _) = mount_dialog(DialogOptions::default());
    assert_eq!(
        frame_transition(&runtime),
        Some(MotionDurationToken::Fast),
        "the default dialog frame animates"
    );

    let (runtime, _) = mount_dialog(
        DialogOptions::default()
            .enter_motion(false)
            .exit_motion(false),
    );
    assert_eq!(
        frame_transition(&runtime),
        Some(MotionDurationToken::Instant),
        "disabling both directions leaves no entrance or exit frame"
    );

    let (runtime, _) = mount_dialog(DialogOptions::default().exit_motion(false));
    assert_eq!(
        frame_transition(&runtime),
        Some(MotionDurationToken::Fast),
        "one enabled direction keeps the shared root transition"
    );
}

#[test]
fn a_programmatic_open_publishes_a_modal_dialog_frame() {
    let (mut runtime, _) = mount_dialog(DialogOptions::default());
    assert_eq!(overlay_open(&runtime), Some(false));
    runtime.click_label("Open").expect("open");
    assert_eq!(overlay_open(&runtime), Some(true));

    let snapshot = runtime.presentation().expect("snapshot");
    let frame = snapshot
        .elements()
        .find(|element| element.tag() == "overlay")
        .expect("the dialog frame");
    let semantics = frame.semantics();
    assert_eq!(semantics.role(), Some(Role::Dialog));
    assert_eq!(semantics.state(SnapshotState::Modal), Some(true));
    let relations = semantics.relations().expect("frame relations");
    let title = snapshot
        .node(relations.labelled_by().expect("labelled-by"))
        .expect("title node");
    assert_eq!(title.text(), "Rename this file?");
    let description = snapshot
        .node(relations.described_by().expect("described-by"))
        .expect("description node");
    assert_eq!(description.text(), "The modal scope blocks the background.");

    runtime.click_label("Cancel").expect("close");
    assert_eq!(overlay_open(&runtime), Some(false));
}

#[test]
fn escape_closes_an_open_dialog() {
    let (mut runtime, controller) = mount_dialog(DialogOptions::default());
    runtime.click_label("Open").expect("open");
    assert!(controller.is_open());
    let focused = runtime
        .presentation()
        .expect("snapshot")
        .focus()
        .expect("the dialog surface takes initial focus");
    runtime
        .dispatch_intent(Intent::keydown_with(
            focused,
            Key::Escape,
            zenui_runtime::Code::Other(0),
            zenui_runtime::Modifiers::new(false, false, false, false),
            false,
        ))
        .expect("escape");
    assert!(!controller.is_open());
    assert_eq!(overlay_open(&runtime), Some(false));
}

#[test]
fn the_backdrop_press_closes_only_when_the_option_allows_it() {
    let (mut runtime, controller) = mount_dialog(DialogOptions::default());
    runtime.click_label("Open").expect("open");
    runtime.click_label("Press outside").expect("outside press");
    assert!(!controller.is_open());
    assert_eq!(overlay_open(&runtime), Some(false));

    let (mut runtime, controller) =
        mount_dialog(DialogOptions::default().outside_press_dismiss(false));
    runtime.click_label("Open").expect("open");
    runtime.click_label("Press outside").expect("outside press");
    assert!(
        controller.is_open(),
        "outside dismissal is disabled for this dialog"
    );
}

#[test]
fn a_controlled_source_only_opens_after_the_parent_writes_the_signal() {
    let slot = Rc::new(RefCell::new(None::<(DialogController, Signal<bool>)>));
    let capture = Rc::clone(&slot);
    let mut runtime = Runtime::new();
    runtime
        .mount(move || {
            let open = signal(false);
            let write = open;
            let changes = Rc::new(RefCell::new(Vec::new()));
            let recorded = Rc::clone(&changes);
            let controller = DialogController::new(
                DialogOptions::default()
                    .open(DialogOpen::Controlled(open))
                    .on_open_change(move |value, _details| {
                        recorded.borrow_mut().push(value);
                        write.set(value);
                    }),
            )?;
            *capture.borrow_mut() = Some((controller.clone(), open));
            let click = controller.clone();
            view! {
                root = ::zenui_runtime;
                <view>
                    <button aria:label="Open" on:click={move |_| click.open()}>"Open"</button>
                    <Dialog title="Controlled" description="" controller={controller}>
                        <button aria:label="Inside" on:click={move |_| {}}>"Inside"</button>
                    </Dialog>
                </view>
            }
        })
        .expect("mount dialog");
    let (_controller, _open) = slot.borrow().clone().expect("controller");
    runtime.click_label("Open").expect("open proposal");
    assert_eq!(
        overlay_open(&runtime),
        Some(true),
        "the callback wrote the signal and the view converged"
    );
}

#[test]
fn the_close_handler_reports_the_committed_reason() {
    let reasons = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&reasons);
    let (mut runtime, _) = mount_dialog(DialogOptions::default().on_close(move |reason| {
        record.borrow_mut().push(reason);
    }));
    runtime.click_label("Open").expect("open");
    runtime.click_label("Cancel").expect("close");
    assert_eq!(*reasons.borrow(), vec![ChangeReason::Imperative]);

    runtime.click_label("Open").expect("reopen");
    let focused = runtime
        .presentation()
        .expect("snapshot")
        .focus()
        .expect("focus");
    runtime
        .dispatch_intent(Intent::keydown_with(
            focused,
            Key::Escape,
            zenui_runtime::Code::Other(0),
            zenui_runtime::Modifiers::new(false, false, false, false),
            false,
        ))
        .expect("escape");
    assert_eq!(
        *reasons.borrow(),
        vec![ChangeReason::Imperative, ChangeReason::EscapeKey]
    );

    // Close 部件按下不是程序化关闭：回调收到的原因必须是 `ClosePress`。
    runtime.click_label("Open").expect("reopen");
    runtime.click_label("Close part").expect("close part");
    assert_eq!(
        *reasons.borrow(),
        vec![
            ChangeReason::Imperative,
            ChangeReason::EscapeKey,
            ChangeReason::ClosePress,
        ]
    );
}

fn mount_alert(options: AlertDialogOptions) -> (Runtime, DialogController, Rc<Cell<usize>>) {
    let confirms = Rc::new(Cell::new(0));
    let count = Rc::clone(&confirms);
    let slot = Rc::new(RefCell::new(None));
    let capture = Rc::clone(&slot);
    let mut runtime = Runtime::new();
    runtime
        .mount(move || {
            let controller = DialogController::new(DialogOptions::default())?;
            *capture.borrow_mut() = Some(controller.clone());
            let open = controller.clone();
            let confirm = Rc::clone(&count);
            view! {
                root = ::zenui_runtime;
                <view>
                    <button aria:label="Open" on:click={move |_| open.open()}>"Open"</button>
                    <AlertDialog
                        title="Delete this file?"
                        message="This cannot be undone."
                        on_confirm={move || confirm.set(confirm.get() + 1)}
                        controller={controller}
                        options={options}
                    />
                </view>
            }
        })
        .expect("mount alert");
    let controller = slot.borrow().clone().expect("controller");
    (runtime, controller, confirms)
}

#[test]
fn alert_confirm_and_cancel_share_one_close_path() {
    let (mut runtime, controller, confirms) = mount_alert(AlertDialogOptions::default());
    runtime.click_label("Open").expect("open");
    assert_eq!(frame_role(&runtime), Some(Role::AlertDialog));
    runtime.click_label("Cancel").expect("cancel");
    assert_eq!(confirms.get(), 0, "cancel does not confirm");
    assert!(!controller.is_open());

    runtime.click_label("Open").expect("reopen");
    runtime.click_label("Confirm").expect("confirm");
    assert_eq!(confirms.get(), 1, "confirm runs exactly once");
    assert!(!controller.is_open());
}

#[test]
fn the_open_frame_is_a_modal_scope() {
    let (mut runtime, _) = mount_dialog(DialogOptions::default());
    runtime.click_label("Open").expect("open");
    assert!(
        runtime.has_modal_scope(),
        "the dialog frame is a modal root"
    );
}

#[test]
fn a_refused_close_proposal_is_cleared_by_the_next_entry() {
    let proposals = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&proposals);
    let slot = Rc::new(RefCell::new(None::<Signal<bool>>));
    let capture = Rc::clone(&slot);
    let mut runtime = Runtime::new();
    runtime
        .mount(move || {
            let open = signal(true);
            *capture.borrow_mut() = Some(open);
            let cancel = Rc::clone(&record);
            let controller = DialogController::new(
                DialogOptions::default()
                    .open(DialogOpen::Controlled(open))
                    .on_open_change(move |value, _details| cancel.borrow_mut().push(value)),
            )?;
            let close = controller.clone();
            view! {
                root = ::zenui_runtime;
                <view>
                    <Dialog title="Controlled" description="" controller={controller}>
                        <button aria:label="Cancel" on:click={move || close.close()}>"Cancel"</button>
                    </Dialog>
                </view>
            }
        })
        .expect("mount dialog");
    // 父级拒绝关闭提案：不写回 signal；两次取消各自触发一次提案回调。
    let close = runtime
        .presentation()
        .expect("snapshot")
        .find_label("Cancel")
        .expect("cancel")
        .id();
    runtime
        .dispatch_intent(Intent::click(close))
        .expect("first proposal");
    let close = runtime
        .presentation()
        .expect("snapshot")
        .find_label("Cancel")
        .expect("cancel")
        .id();
    runtime
        .dispatch_intent(Intent::click(close))
        .expect("second proposal");
    assert_eq!(*proposals.borrow(), vec![false, false]);
}

#[test]
fn the_alert_confirm_button_closes_with_a_close_press_reason() {
    // 确认按钮是 Close 部件：栈记录的原因必须是 `ClosePress`，不是程序化关闭。
    crate::test_seam::take();
    let (mut runtime, controller, confirms) = mount_alert(AlertDialogOptions::default());
    runtime.click_label("Open").expect("open");
    crate::test_seam::take();
    runtime.click_label("Confirm").expect("confirm");
    assert_eq!(confirms.get(), 1);
    assert!(
        crate::test_seam::saw_closed(ChangeReason::ClosePress),
        "the AlertDialog confirm button must report `close-press`"
    );
    assert!(!controller.is_open());
}
