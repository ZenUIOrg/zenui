//! 锚点可见性与窗口生命周期事实的公共宿主端到端场景（ADR-0064）。
//!
//! 场景由结算管线构建并交回 runtime；这里覆盖滚动裁掉锚点后的强制关闭、
//! 受控来源的失效记忆与窗口隐藏/关闭时的组件收尾。

#![allow(unused_braces)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use zenui::TurnError;
use zenui::WindowSpec;
use zenui::prelude::*;
use zenui::ui::{
    Popover, PopoverController, PopoverOpen, PopoverOptions, ScrollView, ScrollViewOptions,
};
use zenui_render::ScrollOffset;
use zenui_test::TestApp;

type ControllerHandle = Rc<RefCell<Option<PopoverController>>>;

fn trigger(text: &'static str) -> impl Fn() -> MountResult<MountPlan> + 'static {
    move || {
        view! {
            <text>{text}</text>
        }
    }
}

fn scrolling_popover_window(
    handle: ControllerHandle,
) -> impl Fn(WindowCtx) -> MountResult<MountPlan> {
    move |_| {
        let controller = PopoverController::new(PopoverOptions::default())?;
        *handle.borrow_mut() = Some(controller.clone());
        view! {
            <view class="w-full h-full">
                <ScrollView
                    label="Scroller"
                    options={ScrollViewOptions::default().max_height(px(120.0))}
                >
                    <view style:height={once(px(20.0))} />
                    <Popover
                        label="Settings"
                        trigger_label="Open settings"
                        controller={controller}
                        trigger={trigger("Open settings")}
                    >
                        <text aria:label="Panel body">"Panel body"</text>
                    </Popover>
                    <view style:height={once(px(400.0))} />
                </ScrollView>
            </view>
        }
    }
}

fn nested_clip_window(handle: ControllerHandle) -> impl Fn(WindowCtx) -> MountResult<MountPlan> {
    move |_| {
        let controller = PopoverController::new(PopoverOptions::default())?;
        *handle.borrow_mut() = Some(controller.clone());
        view! {
            <view class="w-full h-full">
                <view style:height={once(px(100.0))} />
                <ScrollView
                    label="Scroller"
                    options={ScrollViewOptions::default().max_height(px(120.0))}
                >
                    <view style:height={once(px(50.0))} />
                    <Popover
                        label="Settings"
                        trigger_label="Open settings"
                        controller={controller}
                        trigger={trigger("Open settings")}
                    >
                        <text aria:label="Panel body">"Panel body"</text>
                    </Popover>
                    <view style:height={once(px(400.0))} />
                </ScrollView>
            </view>
        }
    }
}

fn root_scroll_window(handle: ControllerHandle) -> impl Fn(WindowCtx) -> MountResult<MountPlan> {
    move |_| {
        let controller = PopoverController::new(PopoverOptions::default())?;
        *handle.borrow_mut() = Some(controller.clone());
        view! {
            <view style:height={once(px(600.0))}>
                <view style:height={once(px(20.0))} />
                <Popover
                    label="Settings"
                    trigger_label="Open settings"
                    controller={controller}
                    trigger={trigger("Open settings")}
                >
                    <text aria:label="Panel body">"Panel body"</text>
                </Popover>
                <view style:height={once(px(500.0))} />
            </view>
        }
    }
}

fn initially_open_root_scroll_window(
    handle: ControllerHandle,
) -> impl Fn(WindowCtx) -> MountResult<MountPlan> {
    move |_| {
        let controller = PopoverController::new(
            PopoverOptions::default().open(PopoverOpen::Uncontrolled(true)),
        )?;
        *handle.borrow_mut() = Some(controller.clone());
        view! {
            <view style:height={once(px(600.0))}>
                <view style:height={once(px(20.0))} />
                <Popover
                    label="Settings"
                    trigger_label="Open settings"
                    controller={controller}
                    trigger={trigger("Open settings")}
                >
                    <text aria:label="Panel body">"Panel body"</text>
                </Popover>
                <view style:height={once(px(500.0))} />
            </view>
        }
    }
}

fn controlled_window(
    open: Signal<bool>,
    handle: ControllerHandle,
) -> impl Fn(WindowCtx) -> MountResult<MountPlan> {
    move |_| {
        let controller =
            PopoverController::new(PopoverOptions::default().open(PopoverOpen::Controlled(open)))?;
        *handle.borrow_mut() = Some(controller.clone());
        view! {
            <view class="w-full h-full">
                <Popover
                    label="Settings"
                    trigger_label="Open settings"
                    controller={controller}
                    trigger={trigger("Open settings")}
                >
                    <text aria:label="Panel body">"Panel body"</text>
                </Popover>
                <button aria:label="Parent true" on:click={move || open.set(true)}>
                    "Parent true"
                </button>
                <button aria:label="Parent false" on:click={move || open.set(false)}>
                    "Parent false"
                </button>
            </view>
        }
    }
}

fn open<F>(factory: F) -> (TestApp, WindowCtx)
where
    F: Fn(WindowCtx) -> MountResult<MountPlan> + 'static,
{
    let mut app = TestApp::new();
    app.declare_windows(move |catalog| {
        catalog.window(WindowSpec::new("main").primary().sized(320, 240), factory)?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    (app, window)
}

fn controller(handle: &ControllerHandle) -> PopoverController {
    handle
        .borrow()
        .as_ref()
        .expect("the popover controller is mounted")
        .clone()
}

fn is_open(handle: &ControllerHandle) -> bool {
    controller(handle).is_open()
}

fn node_of(win: &mut zenui_test::TestWindow<'_>, label: &str) -> NodeId {
    win.snapshot()
        .expect("snapshot")
        .find_label(label)
        .unwrap_or_else(|| panic!("no element labelled {label:?}"))
        .id()
}

#[test]
fn scrolling_the_anchor_out_closes_the_popover_and_scrolling_back_does_not_reopen() {
    let handle: ControllerHandle = Rc::new(RefCell::new(None));
    let (mut app, window) = open(scrolling_popover_window(Rc::clone(&handle)));
    let mut win = app.window(window).expect("view");
    let scroller = node_of(&mut win, "Scroller");

    win.click("Open settings").expect("open the popover");
    assert!(is_open(&handle), "the trigger opens the popover");

    win.scroll_container_to(scroller, ScrollOffset::new(0, 120))
        .expect("scroll the anchor out of the container clip");
    assert!(
        !is_open(&handle),
        "the anchor is clipped by its scroll container; the popover closes"
    );
    controller(&handle).open();
    assert!(
        !is_open(&handle),
        "an explicit open is refused while the latest anchor fact is invisible"
    );

    win.scroll_container_to(scroller, ScrollOffset::new(0, 0))
        .expect("scroll back");
    win.tick().expect("settle after scrolling back");
    assert!(
        !is_open(&handle),
        "returning the anchor does not revive the lifecycle-closed popover"
    );

    win.click("Open settings").expect("explicit reopen");
    assert!(
        is_open(&handle),
        "a new explicit intent after the anchor is visible opens again"
    );
}

#[test]
fn scrolling_the_window_root_out_of_view_closes_the_popover() {
    let handle: ControllerHandle = Rc::new(RefCell::new(None));
    let (mut app, window) = open(root_scroll_window(Rc::clone(&handle)));
    let mut win = app.window(window).expect("view");

    win.click("Open settings").expect("open the popover");
    assert!(is_open(&handle));

    win.scroll_to(160).expect("scroll the window root");
    assert!(
        !is_open(&handle),
        "the page root scroll moved the anchor out of the viewport"
    );

    win.scroll_to(0).expect("scroll back");
    win.tick().expect("settle");
    assert!(
        !is_open(&handle),
        "scrolling back does not reopen the popover"
    );
}

#[test]
fn an_initially_open_popover_still_closes_when_the_root_scrolls_its_anchor_out() {
    let handle: ControllerHandle = Rc::new(RefCell::new(None));
    let (mut app, window) = open(initially_open_root_scroll_window(Rc::clone(&handle)));
    let mut win = app.window(window).expect("view");
    assert!(is_open(&handle), "the initial open state committed");

    win.scroll_to(160).expect("scroll the window root");
    assert!(
        !is_open(&handle),
        "initial open does not bypass the anchor fact"
    );
    assert!(
        !win.scene()
            .expect("scene")
            .elements()
            .iter()
            .any(|element| element.tag() == "overlay"),
        "the committed scene drops the closed overlay"
    );
}

#[test]
fn an_ancestor_scroll_clip_that_stays_inside_the_viewport_closes_the_popover() {
    let handle: ControllerHandle = Rc::new(RefCell::new(None));
    let (mut app, window) = open(nested_clip_window(Rc::clone(&handle)));
    let mut win = app.window(window).expect("view");
    let scroller = node_of(&mut win, "Scroller");

    win.click("Open settings").expect("open the popover");
    assert!(is_open(&handle));

    win.scroll_container_to(scroller, ScrollOffset::new(0, 100))
        .expect("scroll inside the nested pane");
    let anchor = node_of(&mut win, "Open settings");
    let rect = win
        .scene()
        .expect("scene")
        .node(anchor)
        .expect("the anchor retains geometry")
        .rect();
    assert!(
        rect.y >= 0.0 && rect.bottom() <= 240.0,
        "the anchor is still inside the window viewport: {rect:?}"
    );
    assert!(
        !is_open(&handle),
        "the ancestor scroll clip alone marks the anchor invisible"
    );

    win.scroll_container_to(scroller, ScrollOffset::new(0, 0))
        .expect("scroll back");
    win.tick().expect("settle");
    assert!(!is_open(&handle), "no reopen without a new intent");
}

#[test]
fn a_controlled_popover_needs_a_new_false_true_cycle_after_hide_show() {
    let mut app = TestApp::new();
    let open_signal = app
        .setup(|| signal(false))
        .expect("create the controlled source");
    let handle: ControllerHandle = Rc::new(RefCell::new(None));
    let factory = controlled_window(open_signal, Rc::clone(&handle));
    app.declare_windows(move |catalog| {
        catalog.window(WindowSpec::new("main").primary().sized(320, 240), factory)?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");

    win.click("Parent true").expect("the parent opens");
    assert!(is_open(&handle), "the observed true opens the popover");

    win.hide().expect("hide the window");
    assert!(
        !is_open(&handle),
        "WindowHidden closes the overlay before the window disappears"
    );

    win.show().expect("show the window");
    win.tick().expect("settle with the parent still true");
    assert!(
        !is_open(&handle),
        "the old true expectation is invalidated; showing does not revive it"
    );

    win.click("Parent false").expect("the parent declines");
    assert!(!is_open(&handle), "the observed false is recorded");
    win.click("Parent true").expect("the parent opens again");
    assert!(
        is_open(&handle),
        "a delivered false->true cycle reopens exactly once"
    );
}

#[test]
fn closing_the_window_delivers_window_closed_before_the_tree_is_released() {
    let handle: ControllerHandle = Rc::new(RefCell::new(None));
    let (mut app, window) = open(scrolling_popover_window(Rc::clone(&handle)));
    {
        let mut win = app.window(window).expect("view");
        win.click("Open settings").expect("open the popover");
        assert!(is_open(&handle));
        win.close_now().expect("close the window");
    }
    assert!(
        !is_open(&handle),
        "WindowClosed ran while the controller was still alive"
    );
    assert!(
        app.window(window).is_err(),
        "the activation is released after the fact"
    );
}

#[test]
fn scene_motion_completion_reaches_overlay_slots_through_the_test_host() {
    let entered = Rc::new(Cell::new(0_u32));
    let exited = Rc::new(Cell::new(0_u32));
    let (entered_factory, exited_factory) = (Rc::clone(&entered), Rc::clone(&exited));
    let mut app = TestApp::new();
    app.declare_windows(move |catalog| {
        let entered = Rc::clone(&entered_factory);
        let exited = Rc::clone(&exited_factory);
        catalog.window(WindowSpec::new("main").primary(), move |_| {
            let open = signal(false);
            let trigger = element_ref();
            let entered = Rc::clone(&entered);
            let exited = Rc::clone(&exited);
            view! {
                <view>
                    <button
                        ref={trigger}
                        aria:label="toggle"
                        on:click={move || open.set(!open.get())}
                    >"Toggle"</button>
                    <overlay
                        anchor={trigger}
                        open={open}
                        on:anchorvisibility={move |_event: &mut AnchorVisibilityEvent| {}}
                        on:anchorlost={move |_event: &mut AnchorLostEvent| {}}
                        on:enterfinished={move |_event: &mut EnterFinishedEvent| {
                            entered.set(entered.get() + 1);
                        }}
                        on:exitfinished={move |_event: &mut ExitFinishedEvent| {
                            exited.set(exited.get() + 1);
                        }}
                    >
                        <text>"panel"</text>
                    </overlay>
                </view>
            }
        })?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");

    win.click("toggle").expect("open the overlay");
    assert_eq!(
        entered.get(),
        1,
        "the first scene after opening reports enter"
    );
    assert_eq!(exited.get(), 0);

    win.click("toggle").expect("close the overlay");
    assert_eq!(
        exited.get(),
        1,
        "the first scene after closing reports exit"
    );
}

#[test]
fn settle_keeps_anchor_fact_handler_failures_in_its_report() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            let trigger = element_ref();
            view! {
                <view>
                    <button ref={trigger} aria:label="trigger">"Trigger"</button>
                    <overlay
                        anchor={trigger}
                        open={true}
                        on:anchorvisibility={move |_event: &mut AnchorVisibilityEvent| {
                            panic!("fact handler failed");
                            #[allow(unreachable_code)]
                            ()
                        }}
                        on:anchorlost={move |_event: &mut AnchorLostEvent| {}}
                    >
                        <text>"panel"</text>
                    </overlay>
                </view>
            }
        })?;
        Ok(())
    })
    .expect("catalog");
    let _window = app.show("main").expect("show");

    let report = app.settle().expect("the settle itself completes");
    assert!(
        !report.is_ok(),
        "a panicking fact handler is not silently dropped"
    );
    assert!(
        report
            .errors()
            .any(|error| matches!(error, TurnError::HandlerPanicked(_))),
        "the handler panic is preserved in the report: {report:?}"
    );
    assert_eq!(
        report.rounds(),
        1,
        "the panic commits no new feedback round"
    );
}
