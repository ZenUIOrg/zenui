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
