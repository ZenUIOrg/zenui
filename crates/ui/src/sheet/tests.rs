//! Sheet/Drawer 控制器与组件的单元测试。

#![allow(unused_braces)]

use std::cell::RefCell;
use std::rc::Rc;

use zenui_behavior::kernel::ChangeReason;
use zenui_macro::view;
use zenui_presentation::{SnapshotAttr, SnapshotElement, SnapshotState};
use zenui_runtime::{Intent, Key, Runtime, Signal, element_ref, signal};
use zenui_style::Property;
use zenui_style::vocabulary::Role;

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

fn frame(runtime: &Runtime) -> SnapshotElement {
    runtime
        .presentation()
        .expect("snapshot")
        .elements()
        .find(|element| element.tag() == "overlay")
        .expect("the sheet frame")
        .clone()
}

fn panel(runtime: &Runtime) -> SnapshotElement {
    runtime
        .presentation()
        .expect("snapshot")
        .elements()
        .find(|element| element.attr("slide-from").is_some())
        .expect("the sheet panel")
        .clone()
}

fn backdrop(runtime: &Runtime) -> bool {
    runtime
        .presentation()
        .expect("snapshot")
        .elements()
        .any(|element| {
            element.styles().iter().any(|declaration| {
                declaration.property() == Property::Background
                    && matches!(
                        declaration.value(),
                        zenui_style::StyleValue::Color(zenui_style::Color::Token(
                            zenui_style::token::ColorToken::Overlay
                        ))
                    )
            })
        })
}

fn mount_sheet(options: SheetOptions) -> (Runtime, SheetController) {
    let slot = Rc::new(RefCell::new(None));
    let capture = Rc::clone(&slot);
    let mut runtime = Runtime::new();
    runtime
        .mount(move || {
            let controller = SheetController::new(options)?;
            *capture.borrow_mut() = Some(controller.clone());
            let open = controller.clone();
            let outside = controller.clone();
            let cancel = controller.clone();
            let close_part = controller.clone();
            view! {
                root = ::zenui_runtime;
                <view>
                    <button aria:label="Open" on:click={move |_| open.open()}>"Open"</button>
                    <Sheet
                        title="Filters"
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
                    </Sheet>
                </view>
            }
        })
        .expect("mount sheet");
    let controller = slot.borrow().clone().expect("controller");
    (runtime, controller)
}

fn mount_drawer(options: SheetOptions) -> (Runtime, SheetController) {
    let slot = Rc::new(RefCell::new(None));
    let capture = Rc::clone(&slot);
    let mut runtime = Runtime::new();
    runtime
        .mount(move || {
            let controller = SheetController::new(options)?;
            *capture.borrow_mut() = Some(controller.clone());
            let open = controller.clone();
            let close = controller.clone();
            view! {
                root = ::zenui_runtime;
                <view>
                    <button aria:label="Open drawer" on:click={move |_| open.open()}>"Open drawer"</button>
                    <Drawer
                        title="Navigation"
                        description=""
                        controller={controller}
                    >
                        <button aria:label="Close drawer" on:click={move |_| close.close()}>
                            "Close"
                        </button>
                    </Drawer>
                </view>
            }
        })
        .expect("mount drawer");
    let controller = slot.borrow().clone().expect("controller");
    (runtime, controller)
}

#[test]
fn options_defaults_are_stable() {
    let options = SheetOptions::default();
    assert!(matches!(
        options.open_source(),
        SheetOpen::Uncontrolled(false)
    ));
    assert_eq!(options.side_value(), SheetSide::End);
    assert!(options.is_modal());
    assert!(options.dismisses_on_outside_press());
    assert!(options.dismisses_on_escape());
    assert!(options.has_enter_motion());
    assert!(options.has_exit_motion());

    let drawer = SheetOptions::drawer();
    assert!(!drawer.is_modal());
    assert!(
        !drawer.dismisses_on_outside_press(),
        "a non-modal drawer leaves the page interactive by default"
    );
    assert!(drawer.dismisses_on_escape());
}

#[test]
fn a_programmatic_open_publishes_a_modal_dialog_frame() {
    let (mut runtime, _) = mount_sheet(SheetOptions::default());
    assert_eq!(overlay_open(&runtime), Some(false));
    runtime.click_label("Open").expect("open");
    assert_eq!(overlay_open(&runtime), Some(true));

    let snapshot = runtime.presentation().expect("snapshot");
    let frame = snapshot
        .elements()
        .find(|element| element.tag() == "overlay")
        .expect("the sheet frame");
    let semantics = frame.semantics();
    assert_eq!(semantics.role(), Some(Role::Dialog));
    assert_eq!(semantics.state(SnapshotState::Modal), Some(true));
    let relations = semantics.relations().expect("frame relations");
    let title = snapshot
        .node(relations.labelled_by().expect("labelled-by"))
        .expect("title node");
    assert_eq!(title.text(), "Filters");
    let description = snapshot
        .node(relations.described_by().expect("described-by"))
        .expect("description node");
    assert_eq!(description.text(), "The modal scope blocks the background.");
    assert!(
        frame.attr("hit-transparent").is_none(),
        "modal panels keep the backdrop in the hit path"
    );
    assert!(backdrop(&runtime));

    let panel = panel(&runtime);
    assert_eq!(
        panel.attr("slide-from").and_then(SnapshotAttr::as_text),
        Some("end")
    );
    assert_eq!(
        panel.attr("tab-index").and_then(SnapshotAttr::as_text),
        Some("-1"),
        "the modal panel is a programmatically focusable surface"
    );

    runtime.click_label("Cancel").expect("close");
    assert_eq!(overlay_open(&runtime), Some(false));
}

#[test]
fn sheet_rejects_a_non_modal_controller() {
    let mut runtime = Runtime::new();
    let mounted = runtime.mount(|| {
        let controller = SheetController::new(SheetOptions::drawer())?;
        view! {
            root = ::zenui_runtime;
            <Sheet title="Not modal" description="" controller={controller} />
        }
    });
    assert!(
        mounted.is_err(),
        "Sheet is the modal component; Drawer carries the non-modal variant"
    );
}

#[test]
fn escape_closes_an_open_sheet() {
    let (mut runtime, controller) = mount_sheet(SheetOptions::default());
    runtime.click_label("Open").expect("open");
    assert!(controller.is_open());
    let focused = runtime
        .presentation()
        .expect("snapshot")
        .focus()
        .expect("the panel takes initial focus");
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
    let (mut runtime, controller) = mount_sheet(SheetOptions::default());
    runtime.click_label("Open").expect("open");
    runtime.click_label("Press outside").expect("outside press");
    assert!(!controller.is_open());
    assert_eq!(overlay_open(&runtime), Some(false));

    let (mut runtime, controller) =
        mount_sheet(SheetOptions::default().outside_press_dismiss(false));
    runtime.click_label("Open").expect("open");
    runtime.click_label("Press outside").expect("outside press");
    assert!(
        controller.is_open(),
        "outside dismissal is disabled for this sheet"
    );
}

#[test]
fn a_controlled_source_only_opens_after_the_parent_writes_the_signal() {
    let slot = Rc::new(RefCell::new(None::<(SheetController, Signal<bool>)>));
    let capture = Rc::clone(&slot);
    let mut runtime = Runtime::new();
    runtime
        .mount(move || {
            let open = signal(false);
            let write = open;
            let changes = Rc::new(RefCell::new(Vec::new()));
            let recorded = Rc::clone(&changes);
            let controller = SheetController::new(
                SheetOptions::default()
                    .open(SheetOpen::Controlled(open))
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
                    <Sheet title="Controlled" description="" controller={controller}>
                        <button aria:label="Inside" on:click={move |_| {}}>"Inside"</button>
                    </Sheet>
                </view>
            }
        })
        .expect("mount sheet");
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
    let (mut runtime, _) = mount_sheet(SheetOptions::default().on_close(move |reason| {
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

#[test]
fn a_drawer_defaults_to_a_non_modal_hit_transparent_panel() {
    let (mut runtime, controller) = mount_drawer(SheetOptions::drawer());
    runtime.click_label("Open drawer").expect("open");
    assert!(controller.is_open());
    assert!(!controller.is_modal());

    let frame = frame(&runtime);
    assert_eq!(frame.semantics().role(), Some(Role::Dialog));
    assert_eq!(
        frame.semantics().state(SnapshotState::Modal),
        Some(false),
        "the non-modal drawer publishes explicit non-modal semantics"
    );
    assert_eq!(
        frame
            .attr("hit-transparent")
            .and_then(SnapshotAttr::as_bool),
        Some(true),
        "the page stays hit-testable beside the drawer"
    );
    assert!(
        !backdrop(&runtime),
        "a non-modal drawer has no overlay backdrop"
    );
    assert!(
        panel(&runtime).attr("tab-index").is_none(),
        "a non-modal panel is not an automatic focus surface"
    );
}

#[test]
fn a_drawer_with_a_trigger_takes_focus_and_returns_it_on_escape() {
    let slot = Rc::new(RefCell::new(None));
    let capture = Rc::clone(&slot);
    let mut runtime = Runtime::new();
    runtime
        .mount(move || {
            let controller = SheetController::new(SheetOptions::drawer())?;
            *capture.borrow_mut() = Some(controller.clone());
            let open = controller.clone();
            let trigger = element_ref();
            view! {
                root = ::zenui_runtime;
                <view>
                    <button ref={trigger} aria:label="Open drawer" on:click={move |_| open.open()}>
                        "Open drawer"
                    </button>
                    <Drawer
                        title="Navigation"
                        description=""
                        controller={controller}
                        trigger={trigger}
                    >
                        <text>"Links"</text>
                    </Drawer>
                </view>
            }
        })
        .expect("mount drawer");
    let trigger = runtime
        .presentation()
        .expect("snapshot")
        .find_label("Open drawer")
        .expect("the trigger")
        .id();

    runtime.click_label("Open drawer").expect("open");
    let presenting = runtime.presentation().expect("snapshot");
    assert_eq!(
        presenting.focus(),
        Some(panel(&runtime).id()),
        "the panel takes focus when the trigger opens it"
    );
    assert_eq!(
        panel(&runtime)
            .attr("tab-index")
            .and_then(SnapshotAttr::as_text),
        Some("-1")
    );

    runtime
        .dispatch_intent(Intent::keydown_with(
            panel(&runtime).id(),
            Key::Escape,
            zenui_runtime::Code::Other(0),
            zenui_runtime::Modifiers::new(false, false, false, false),
            false,
        ))
        .expect("escape");
    assert_eq!(overlay_open(&runtime), Some(false));
    assert_eq!(
        runtime.presentation().expect("snapshot").focus(),
        Some(trigger),
        "focus returns to the trigger"
    );
}

#[test]
fn a_drawer_can_be_modal_and_an_explicit_outside_layer() {
    let (mut runtime, controller) = mount_drawer(SheetOptions::default());
    runtime.click_label("Open drawer").expect("open");
    assert!(controller.is_modal());
    assert_eq!(
        frame(&runtime).semantics().state(SnapshotState::Modal),
        Some(true)
    );
    assert!(backdrop(&runtime));
    assert!(
        frame(&runtime).attr("hit-transparent").is_none(),
        "a modal drawer keeps its backdrop in the hit path"
    );

    let (mut runtime, controller) =
        mount_drawer(SheetOptions::drawer().outside_press_dismiss(true));
    runtime.click_label("Open drawer").expect("open");
    assert_eq!(
        frame(&runtime)
            .attr("hit-transparent")
            .and_then(SnapshotAttr::as_bool),
        Some(true)
    );
    // 显式外点层是框架里的绝对定位视图；默认非模态没有它。
    let snapshot = runtime.presentation().expect("snapshot");
    let frame = snapshot
        .elements()
        .find(|element| element.tag() == "overlay")
        .expect("frame");
    let absolute_children = frame
        .children()
        .filter_map(|child| match child {
            zenui_presentation::SnapshotNode::Element(element) => Some(element),
            zenui_presentation::SnapshotNode::Text(_) => None,
        })
        .filter(|element| {
            element.styles().iter().any(|declaration| {
                declaration.property() == Property::Position
                    && matches!(
                        declaration.value(),
                        zenui_style::StyleValue::Position(zenui_style::Position::Absolute)
                    )
            })
        })
        .count();
    assert_eq!(
        absolute_children, 1,
        "the explicit outside layer is the only absolute child"
    );
    assert!(controller.is_open());
}

#[test]
fn sides_select_physical_insets_or_logical_row_edges() {
    for (side, expected, forbidden) in [
        (
            SheetSide::Left,
            vec![
                Property::InsetLeft,
                Property::InsetTop,
                Property::InsetBottom,
            ],
            vec![Property::InsetRight],
        ),
        (
            SheetSide::Right,
            vec![
                Property::InsetRight,
                Property::InsetTop,
                Property::InsetBottom,
            ],
            vec![Property::InsetLeft],
        ),
        (
            SheetSide::Top,
            vec![
                Property::InsetTop,
                Property::InsetLeft,
                Property::InsetRight,
            ],
            vec![Property::InsetBottom],
        ),
        (
            SheetSide::Bottom,
            vec![
                Property::InsetBottom,
                Property::InsetLeft,
                Property::InsetRight,
            ],
            vec![Property::InsetTop],
        ),
    ] {
        let (mut runtime, _) = mount_sheet(SheetOptions::default().side(side));
        runtime.click_label("Open").expect("open");
        let panel = panel(&runtime);
        for property in expected {
            assert!(
                panel
                    .styles()
                    .iter()
                    .any(|declaration| declaration.property() == property),
                "{side:?} panel is missing {property:?}"
            );
        }
        for property in forbidden {
            assert!(
                !panel
                    .styles()
                    .iter()
                    .any(|declaration| declaration.property() == property),
                "{side:?} panel must not declare {property:?}"
            );
        }
    }

    for side in [SheetSide::Start, SheetSide::End] {
        let (mut runtime, _) = mount_sheet(SheetOptions::default().side(side));
        runtime.click_label("Open").expect("open");
        let panel = panel(&runtime);
        assert!(
            !panel.styles().iter().any(|declaration| matches!(
                declaration.property(),
                Property::InsetLeft
                    | Property::InsetRight
                    | Property::InsetTop
                    | Property::InsetBottom
            )),
            "{side:?} is a logical edge and must not use physical insets"
        );
        assert!(
            panel
                .styles()
                .iter()
                .any(|declaration| declaration.property() == Property::Height),
            "{side:?} fills the frame height in the logical row"
        );
        let frame = frame(&runtime);
        assert!(
            frame
                .styles()
                .iter()
                .any(|declaration| declaration.property() == Property::FlexDirection),
            "{side:?} lays the panel out in the logical row"
        );
        assert_eq!(
            panel.attr("slide-from").and_then(SnapshotAttr::as_text),
            Some(side.name())
        );
    }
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
            let controller = SheetController::new(
                SheetOptions::default()
                    .open(SheetOpen::Controlled(open))
                    .on_open_change(move |value, _details| cancel.borrow_mut().push(value)),
            )?;
            let close = controller.clone();
            view! {
                root = ::zenui_runtime;
                <view>
                    <Sheet title="Controlled" description="" controller={controller}>
                        <button aria:label="Cancel" on:click={move || close.close()}>"Cancel"</button>
                    </Sheet>
                </view>
            }
        })
        .expect("mount sheet");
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
fn the_open_frame_is_a_modal_scope() {
    let (mut runtime, _) = mount_sheet(SheetOptions::default());
    runtime.click_label("Open").expect("open");
    assert!(runtime.has_modal_scope(), "the sheet frame is a modal root");
}

#[test]
fn an_initial_open_sheet_commits_the_stack_before_the_first_frame() {
    let (runtime, controller) =
        mount_sheet(SheetOptions::default().open(SheetOpen::Uncontrolled(true)));
    assert!(controller.is_open());
    assert_eq!(overlay_open(&runtime), Some(true));
}
