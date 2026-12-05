//! 手势识别与派发的 runtime 契约：阈值、假时钟、多指、取消与 long-press 菜单。
//!
//! 识别器本身的状态机由 crate 内单元测试覆盖；这里验证事件路由、click
//! 二选一、禁用/inert 门禁与 window 级菜单请求。

#![allow(unused_braces)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use zenui_macro::{component, view};
use zenui_runtime::prelude::*;

fn node(app: &Runtime, label: &str) -> NodeId {
    app.presentation()
        .expect("snapshot")
        .find_label(label)
        .unwrap_or_else(|| panic!("labelled element `{label}`"))
        .id()
}

fn node_of(app: &Runtime, window: WindowCtx, label: &str) -> NodeId {
    app.presentation_of(window)
        .expect("window snapshot")
        .find_label(label)
        .unwrap_or_else(|| panic!("labelled element `{label}`"))
        .id()
}

fn path(node: NodeId) -> HitPath {
    HitPath::new(vec![HitLevel::new(node, Rect::new(0.0, 0.0, 200.0, 40.0))])
}

fn at(app: &Runtime, millis: u64) {
    // 指针输入不再携带时间；派发前把 runtime 假时钟设到测试时间线。
    if let Some(clock) = app.fake_clock() {
        clock.set(Duration::from_millis(millis));
    }
}

fn deadline(app: &mut Runtime) -> Option<Duration> {
    app.next_timeout().next_timeout()
}

fn tick_at(app: &mut Runtime, millis: u64) -> TurnReport {
    at(app, millis);
    app.dispatch_tick().expect("tick")
}

fn input(
    kind: PointerEventKind,
    pointer_type: PointerType,
    id: u32,
    position: Point,
    path: Option<HitPath>,
) -> PointerInput {
    let mut input = PointerInput::new(kind, id, pointer_type, position).with_hit_path(path);
    if pointer_type == PointerType::Mouse {
        let pressing = matches!(kind, PointerEventKind::Down | PointerEventKind::Up);
        input = input
            .with_button(pressing.then_some(MouseButton::Primary))
            .with_buttons(if kind == PointerEventKind::Down {
                PointerButtons::new(true, false, false)
            } else {
                PointerButtons::NONE
            });
    }
    input
}

fn down(
    app: &mut Runtime,
    node: NodeId,
    pointer_type: PointerType,
    id: u32,
    position: Point,
    time: u64,
) {
    at(app, time);
    app.dispatch_pointer(input(
        PointerEventKind::Down,
        pointer_type,
        id,
        position,
        Some(path(node)),
    ))
    .expect("pointer down");
}

fn moved(
    app: &mut Runtime,
    node: NodeId,
    pointer_type: PointerType,
    id: u32,
    position: Point,
    time: u64,
) {
    at(app, time);
    app.dispatch_pointer(input(
        PointerEventKind::Move,
        pointer_type,
        id,
        position,
        Some(path(node)),
    ))
    .expect("pointer move");
}

fn up(
    app: &mut Runtime,
    node: NodeId,
    pointer_type: PointerType,
    id: u32,
    position: Point,
    time: u64,
) {
    at(app, time);
    app.dispatch_pointer(input(
        PointerEventKind::Up,
        pointer_type,
        id,
        position,
        Some(path(node)),
    ))
    .expect("pointer up");
}

fn cancel(
    app: &mut Runtime,
    node: NodeId,
    pointer_type: PointerType,
    id: u32,
    position: Point,
    time: u64,
) {
    at(app, time);
    app.dispatch_pointer(input(
        PointerEventKind::Cancel,
        pointer_type,
        id,
        position,
        Some(path(node)),
    ))
    .expect("pointer cancel");
}

#[test]
fn a_touch_tap_runs_the_gesture_handler_instead_of_click() {
    thread_local! {
        static TAPS: Cell<u32> = const { Cell::new(0) };
        static CLICKS: Cell<u32> = const { Cell::new(0) };
    }
    #[component]
    fn Probe() -> MountResult<MountPlan> {
        view! {
            <view
                aria:label="surface"
                on:tap={move |event: &mut GestureEvent| {
                    assert_eq!(event.kind(), GestureEventKind::Tap);
                    assert_eq!(event.target(), event.current_target());
                    TAPS.with(|taps| taps.set(taps.get() + 1));
                }}
                on:click={move || CLICKS.with(|clicks| clicks.set(clicks.get() + 1))}
            >"Surface"</view>
        }
    }

    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <Probe /> }).expect("mount");
    let surface = node(&app, "surface");
    for (pointer_type, id) in [(PointerType::Touch, 7), (PointerType::Pen, 8)] {
        down(
            &mut app,
            surface,
            pointer_type,
            id,
            Point::new(10.0, 10.0),
            0,
        );
        up(
            &mut app,
            surface,
            pointer_type,
            id,
            Point::new(10.0, 10.0),
            100,
        );
    }

    assert_eq!(TAPS.with(Cell::get), 2, "tap runs for touch and pen");
    assert_eq!(
        CLICKS.with(Cell::get),
        0,
        "a handled tap and click never both fire"
    );
}

#[test]
fn a_touch_without_a_tap_handler_still_synthesizes_click() {
    let clicks = Rc::new(Cell::new(0));
    let handler = Rc::clone(&clicks);
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(move || {
        let handler = Rc::clone(&handler);
        view! {
            <view
                aria:label="surface"
                on:click={move || handler.set(handler.get() + 1)}
            >"Surface"</view>
        }
    })
    .expect("mount");
    let surface = node(&app, "surface");
    down(
        &mut app,
        surface,
        PointerType::Touch,
        7,
        Point::new(10.0, 10.0),
        0,
    );
    up(
        &mut app,
        surface,
        PointerType::Touch,
        7,
        Point::new(10.0, 10.0),
        100,
    );
    assert_eq!(clicks.get(), 1, "click is the activation event without tap");
}

#[test]
fn a_mouse_click_never_emits_tap() {
    thread_local! {
        static TAPS: Cell<u32> = const { Cell::new(0) };
        static CLICKS: Cell<u32> = const { Cell::new(0) };
    }
    #[component]
    fn Probe() -> MountResult<MountPlan> {
        view! {
            <view
                aria:label="surface"
                on:tap={move |_event: &mut GestureEvent| {
                    TAPS.with(|taps| taps.set(taps.get() + 1));
                }}
                on:click={move || CLICKS.with(|clicks| clicks.set(clicks.get() + 1))}
            >"Surface"</view>
        }
    }

    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <Probe /> }).expect("mount");
    let surface = node(&app, "surface");
    down(
        &mut app,
        surface,
        PointerType::Mouse,
        1,
        Point::new(10.0, 10.0),
        0,
    );
    up(
        &mut app,
        surface,
        PointerType::Mouse,
        1,
        Point::new(10.0, 10.0),
        100,
    );
    assert_eq!(TAPS.with(Cell::get), 0, "mouse tap belongs to click");
    assert_eq!(CLICKS.with(Cell::get), 1);
}

#[test]
fn long_press_uses_the_injected_clock_and_requests_a_context_menu() {
    thread_local! {
        static PRESSES: Cell<u32> = const { Cell::new(0) };
        static MENUS: Cell<u32> = const { Cell::new(0) };
        static CLICKS: Cell<u32> = const { Cell::new(0) };
    }
    #[component]
    fn Probe(window: WindowCtx) -> MountResult<MountPlan> {
        view! {
            <view
                aria:label="surface"
                on:longpress={move |event: &mut GestureEvent| {
                    assert_eq!(event.kind(), GestureEventKind::LongPress);
                    PRESSES.with(|presses| presses.set(presses.get() + 1));
                }}
                on:contextmenu={move |event: &mut ContextMenuEvent| -> Result<(), ContextMenuError> {
                    MENUS.with(|menus| menus.set(menus.get() + 1));
                    window.show_context_menu(event.target(), MenuSpec::new().command("row.delete", "Delete"))?;
                    Ok(())
                }}
                on:click={move || CLICKS.with(|clicks| clicks.set(clicks.get() + 1))}
            >"Surface"</view>
        }
    }

    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |window| {
            view! { <Probe window={window} /> }
        })?;
        Ok(())
    })
    .expect("declare the window");
    let main = app.show("main").expect("show the window");
    let surface = node_of(&app, main, "surface");

    down(
        &mut app,
        surface,
        PointerType::Touch,
        9,
        Point::new(10.0, 10.0),
        1_000,
    );
    assert_eq!(
        deadline(&mut app),
        Some(Duration::from_millis(500)),
        "the host can schedule the long-press deadline"
    );
    let early = tick_at(&mut app, 1_499);
    assert!(early.is_ok());
    assert_eq!(PRESSES.with(Cell::get), 0);
    let report = tick_at(&mut app, 1_500);
    assert!(report.is_ok());
    assert_eq!(
        PRESSES.with(Cell::get),
        1,
        "long-press fires at the deadline"
    );
    assert_eq!(MENUS.with(Cell::get), 0, "contextmenu waits for the host");
    assert_eq!(deadline(&mut app), None);

    let request = app
        .take_long_press_menu(main)
        .expect("long-press queues a menu anchor");
    assert_eq!(request.target(), surface);
    assert_eq!(request.position(), Point::new(10.0, 10.0));

    tick_at(&mut app, 1_600);
    assert_eq!(PRESSES.with(Cell::get), 1, "the deadline fires once");

    let outcome = app
        .dispatch_context_menu(
            main,
            request.target(),
            Some(request.position()),
            Modifiers::default(),
        )
        .expect("dispatch the context menu");
    assert!(outcome.handled());
    assert!(outcome.request_pending());
    assert_eq!(
        MENUS.with(Cell::get),
        1,
        "the contextmenu handler runs once"
    );
    assert!(
        app.take_context_menu_request(main)
            .expect("take menu")
            .is_some()
    );

    at(&app, 1_700);
    let report = {
        app.dispatch_pointer(input(
            PointerEventKind::Up,
            PointerType::Touch,
            9,
            Point::new(10.0, 10.0),
            Some(path(surface)),
        ))
        .expect("pointer up")
    };
    assert!(report.is_ok());
    assert_eq!(
        CLICKS.with(Cell::get),
        0,
        "long-press owns the interaction; up does not click"
    );
}

#[test]
fn long_press_prevent_default_skips_the_menu_request() {
    thread_local! {
        static PRESSES: Cell<u32> = const { Cell::new(0) };
    }
    #[component]
    fn Probe() -> MountResult<MountPlan> {
        view! {
            <view
                aria:label="surface"
                on:longpress={move |event: &mut GestureEvent| {
                    PRESSES.with(|presses| presses.set(presses.get() + 1));
                    event.prevent_default();
                }}
            >"Surface"</view>
        }
    }

    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <Probe /> }
        })?;
        Ok(())
    })
    .expect("declare the window");
    let main = app.show("main").expect("show the window");
    let surface = node_of(&app, main, "surface");
    down(
        &mut app,
        surface,
        PointerType::Touch,
        9,
        Point::new(10.0, 10.0),
        0,
    );
    let report = tick_at(&mut app, 500);
    assert!(report.outcome().prevent_default());
    assert_eq!(PRESSES.with(Cell::get), 1);
    assert_eq!(app.take_long_press_menu(main), None);
}

#[test]
fn pan_runs_start_move_end_and_suppresses_click() {
    thread_local! {
        static LOG: RefCell<Vec<(&'static str, f32, f32)>> = const { RefCell::new(Vec::new()) };
        static CLICKS: Cell<u32> = const { Cell::new(0) };
    }
    #[component]
    fn Probe() -> MountResult<MountPlan> {
        view! {
            <view
                aria:label="surface"
                on:panstart={move |event: &mut GestureEvent| {
                    LOG.with(|log| log.borrow_mut().push(("start", event.translation().x(), event.translation().y())));
                }}
                on:panmove={move |event: &mut GestureEvent| {
                    LOG.with(|log| log.borrow_mut().push(("move", event.delta().x(), event.delta().y())));
                }}
                on:panend={move |event: &mut GestureEvent| {
                    LOG.with(|log| log.borrow_mut().push(("end", event.translation().x(), event.translation().y())));
                }}
                on:click={move || CLICKS.with(|clicks| clicks.set(clicks.get() + 1))}
            >"Surface"</view>
        }
    }

    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <Probe /> }).expect("mount");
    let surface = node(&app, "surface");
    down(
        &mut app,
        surface,
        PointerType::Mouse,
        1,
        Point::new(0.0, 0.0),
        0,
    );
    moved(
        &mut app,
        surface,
        PointerType::Mouse,
        1,
        Point::new(4.0, 0.0),
        10,
    );
    moved(
        &mut app,
        surface,
        PointerType::Mouse,
        1,
        Point::new(20.0, 5.0),
        20,
    );
    moved(
        &mut app,
        surface,
        PointerType::Mouse,
        1,
        Point::new(30.0, 5.0),
        30,
    );
    up(
        &mut app,
        surface,
        PointerType::Mouse,
        1,
        Point::new(32.0, 6.0),
        40,
    );

    LOG.with(|log| {
        assert_eq!(
            log.borrow().as_slice(),
            [
                ("start", 20.0, 5.0),
                ("move", 10.0, 0.0),
                ("end", 32.0, 6.0),
            ]
        );
    });
    assert_eq!(CLICKS.with(Cell::get), 0, "a pan is not a click");
}

#[test]
fn pointer_cancel_emits_pan_cancel_and_never_clicks() {
    thread_local! {
        static CANCELLED: Cell<u32> = const { Cell::new(0) };
        static CLICKS: Cell<u32> = const { Cell::new(0) };
    }
    #[component]
    fn Probe() -> MountResult<MountPlan> {
        view! {
            <view
                aria:label="surface"
                on:pancancel={move |_event: &mut GestureEvent| {
                    CANCELLED.with(|cancelled| cancelled.set(cancelled.get() + 1));
                }}
                on:click={move || CLICKS.with(|clicks| clicks.set(clicks.get() + 1))}
            >"Surface"</view>
        }
    }

    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <Probe /> }).expect("mount");
    let surface = node(&app, "surface");
    down(
        &mut app,
        surface,
        PointerType::Touch,
        5,
        Point::new(0.0, 0.0),
        0,
    );
    moved(
        &mut app,
        surface,
        PointerType::Touch,
        5,
        Point::new(20.0, 0.0),
        10,
    );
    cancel(
        &mut app,
        surface,
        PointerType::Touch,
        5,
        Point::new(20.0, 0.0),
        20,
    );
    assert_eq!(CANCELLED.with(Cell::get), 1);
    assert_eq!(CLICKS.with(Cell::get), 0);
}

#[test]
fn two_touch_pointers_drive_pinch_and_never_click() {
    thread_local! {
        static LOG: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
        static CLICKS: Cell<u32> = const { Cell::new(0) };
    }
    #[component]
    fn Probe() -> MountResult<MountPlan> {
        view! {
            <view
                aria:label="surface"
                on:pinchstart={move |event: &mut GestureEvent| {
                    assert!(event.scale() > 1.0);
                    LOG.with(|log| log.borrow_mut().push("start"));
                }}
                on:pinchmove={move |_event: &mut GestureEvent| {
                    LOG.with(|log| log.borrow_mut().push("move"));
                }}
                on:pinchend={move |_event: &mut GestureEvent| {
                    LOG.with(|log| log.borrow_mut().push("end"));
                }}
                on:click={move || CLICKS.with(|clicks| clicks.set(clicks.get() + 1))}
            >"Surface"</view>
        }
    }

    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <Probe /> }).expect("mount");
    let surface = node(&app, "surface");
    down(
        &mut app,
        surface,
        PointerType::Touch,
        1,
        Point::new(0.0, 0.0),
        0,
    );
    down(
        &mut app,
        surface,
        PointerType::Touch,
        2,
        Point::new(100.0, 0.0),
        10,
    );
    moved(
        &mut app,
        surface,
        PointerType::Touch,
        2,
        Point::new(120.0, 0.0),
        20,
    );
    moved(
        &mut app,
        surface,
        PointerType::Touch,
        2,
        Point::new(140.0, 0.0),
        30,
    );
    up(
        &mut app,
        surface,
        PointerType::Touch,
        2,
        Point::new(140.0, 0.0),
        40,
    );
    up(
        &mut app,
        surface,
        PointerType::Touch,
        1,
        Point::new(0.0, 0.0),
        50,
    );

    LOG.with(|log| {
        assert_eq!(log.borrow().as_slice(), ["start", "move", "end"]);
    });
    assert_eq!(CLICKS.with(Cell::get), 0);
}

#[test]
fn releasing_capture_drops_the_gesture_and_the_click() {
    thread_local! {
        static TAPS: Cell<u32> = const { Cell::new(0) };
        static CLICKS: Cell<u32> = const { Cell::new(0) };
    }
    #[component]
    fn Probe() -> MountResult<MountPlan> {
        view! {
            <view
                aria:label="surface"
                on:tap={move |_event: &mut GestureEvent| {
                    TAPS.with(|taps| taps.set(taps.get() + 1));
                }}
                on:click={move || CLICKS.with(|clicks| clicks.set(clicks.get() + 1))}
            >"Surface"</view>
        }
    }

    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <Probe /> }
        })?;
        Ok(())
    })
    .expect("declare the window");
    let main = app.show("main").expect("show the window");
    let surface = node_of(&app, main, "surface");
    down(
        &mut app,
        surface,
        PointerType::Touch,
        3,
        Point::new(0.0, 0.0),
        0,
    );
    app.release_pointer_capture_of(main).expect("release");
    assert_eq!(deadline(&mut app), None);
    up(
        &mut app,
        surface,
        PointerType::Touch,
        3,
        Point::new(0.0, 0.0),
        100,
    );
    assert_eq!(TAPS.with(Cell::get), 0);
    assert_eq!(
        CLICKS.with(Cell::get),
        0,
        "the sequence is gone with the gesture"
    );
}

#[test]
fn long_press_deadline_changes_advance_the_schedule_revision() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| {
        view! { <view aria:label="surface" style:height={once(px(40.0))}>"Surface"</view> }
    })
    .expect("mount");
    let surface = node(&app, "surface");

    let before = app.schedule_revision();
    down(
        &mut app,
        surface,
        PointerType::Touch,
        4,
        Point::new(0.0, 0.0),
        0,
    );
    assert!(
        app.schedule_revision() > before,
        "touch down arms a long-press deadline"
    );
    assert_eq!(deadline(&mut app), Some(Duration::from_millis(500)));

    let armed = app.schedule_revision();
    moved(
        &mut app,
        surface,
        PointerType::Touch,
        4,
        Point::new(50.0, 0.0),
        100,
    );
    assert!(
        app.schedule_revision() > armed,
        "moving past the slop cancels the deadline"
    );
    assert_eq!(deadline(&mut app), None);

    down(
        &mut app,
        surface,
        PointerType::Touch,
        4,
        Point::new(0.0, 0.0),
        200,
    );
    let armed = app.schedule_revision();
    up(
        &mut app,
        surface,
        PointerType::Touch,
        4,
        Point::new(0.0, 0.0),
        300,
    );
    assert!(
        app.schedule_revision() > armed,
        "releasing before the deadline removes it"
    );
    assert_eq!(deadline(&mut app), None);

    down(
        &mut app,
        surface,
        PointerType::Touch,
        4,
        Point::new(0.0, 0.0),
        400,
    );
    let armed = app.schedule_revision();
    app.set_gesture_settings(GestureSettings::new(
        Duration::from_millis(100),
        4.0,
        8.0,
        8.0,
    ));
    assert!(
        app.schedule_revision() > armed,
        "changing the long-press duration moves the deadline"
    );
    assert_eq!(deadline(&mut app), Some(Duration::from_millis(100)));
}

#[test]
fn releasing_root_pointer_capture_works_outside_a_turn() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| {
        view! { <view aria:label="surface" style:height={once(px(40.0))}>"Surface"</view> }
    })
    .expect("mount");
    let surface = node(&app, "surface");
    down(
        &mut app,
        surface,
        PointerType::Touch,
        4,
        Point::new(0.0, 0.0),
        0,
    );
    let armed = app.schedule_revision();
    assert!(
        app.release_pointer_capture(),
        "a touch down leaves root pointer capture or sequence state"
    );
    assert!(
        app.schedule_revision() > armed,
        "releasing the root capture drops the pending deadline"
    );
    assert_eq!(deadline(&mut app), None);
}

#[test]
fn releasing_pointer_capture_advances_the_schedule_revision() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <view aria:label="surface" style:height={once(px(40.0))}>"Surface"</view> }
        })?;
        Ok(())
    })
    .expect("declare the window");
    let main = app.show("main").expect("show the window");
    let surface = node_of(&app, main, "surface");
    down(
        &mut app,
        surface,
        PointerType::Touch,
        4,
        Point::new(0.0, 0.0),
        0,
    );
    let armed = app.schedule_revision();
    app.release_pointer_capture_of(main)
        .expect("release the window capture");
    assert!(
        app.schedule_revision() > armed,
        "releasing the capture drops the pending deadline"
    );
    assert_eq!(deadline(&mut app), None);
}

#[test]
fn hiding_the_window_cancels_a_pending_long_press() {
    thread_local! {
        static PRESSES: Cell<u32> = const { Cell::new(0) };
    }
    #[component]
    fn Probe() -> MountResult<MountPlan> {
        view! {
            <view
                aria:label="surface"
                on:longpress={move |_event: &mut GestureEvent| {
                    PRESSES.with(|presses| presses.set(presses.get() + 1));
                }}
            >"Surface"</view>
        }
    }

    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <Probe /> }
        })?;
        Ok(())
    })
    .expect("declare the window");
    let main = app.show("main").expect("show the window");
    let surface = node_of(&app, main, "surface");
    down(
        &mut app,
        surface,
        PointerType::Touch,
        4,
        Point::new(0.0, 0.0),
        0,
    );
    assert!(deadline(&mut app).is_some());
    app.hide(main).expect("hide the window");
    assert_eq!(deadline(&mut app), None);
    tick_at(&mut app, 1_000);
    assert_eq!(PRESSES.with(Cell::get), 0, "hidden windows cancel gestures");
    assert_eq!(app.take_long_press_menu(main), None);
}

#[test]
fn disabled_and_inert_targets_never_start_gestures() {
    thread_local! {
        static TAPS: Cell<u32> = const { Cell::new(0) };
    }
    #[component]
    fn Probe() -> MountResult<MountPlan> {
        view! {
            <view>
                <view
                    aria:label="blocked"
                    disabled={true}
                    on:tap={move |_event: &mut GestureEvent| {
                        TAPS.with(|taps| taps.set(taps.get() + 1));
                    }}
                >"Blocked"</view>
                <view role="dialog" modal={true} aria:label="dialog">
                    <text>"Dialog"</text>
                </view>
                <view
                    aria:label="background"
                    on:tap={move |_event: &mut GestureEvent| {
                        TAPS.with(|taps| taps.set(taps.get() + 1));
                    }}
                >"Background"</view>
            </view>
        }
    }

    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <Probe /> }
        })?;
        Ok(())
    })
    .expect("declare the window");
    let main = app.show("main").expect("show the window");
    let blocked = node_of(&app, main, "blocked");
    let background = node_of(&app, main, "background");

    down(
        &mut app,
        blocked,
        PointerType::Touch,
        1,
        Point::new(0.0, 0.0),
        0,
    );
    up(
        &mut app,
        blocked,
        PointerType::Touch,
        1,
        Point::new(0.0, 0.0),
        100,
    );
    down(
        &mut app,
        background,
        PointerType::Touch,
        2,
        Point::new(0.0, 0.0),
        200,
    );
    up(
        &mut app,
        background,
        PointerType::Touch,
        2,
        Point::new(0.0, 0.0),
        300,
    );
    assert_eq!(
        TAPS.with(Cell::get),
        0,
        "disabled and inert subtrees never receive gestures"
    );
}

#[test]
fn long_press_and_a_delayed_task_share_the_earliest_deadline() {
    thread_local! {
        static PRESSES: Cell<u32> = const { Cell::new(0) };
    }
    #[component]
    fn Probe() -> MountResult<MountPlan> {
        view! {
            <view
                aria:label="surface"
                on:longpress={move |_event: &mut GestureEvent| {
                    PRESSES.with(|presses| presses.set(presses.get() + 1));
                }}
            >"Surface"</view>
        }
    }

    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <Probe /> }).expect("mount");
    let scope = app.task_scope();
    let task = app
        .spawn_task_after(scope, Duration::from_secs(5), |_| ())
        .expect("schedule the app task");
    let surface = node(&app, "surface");

    down(
        &mut app,
        surface,
        PointerType::Touch,
        3,
        Point::new(1.0, 1.0),
        1_000,
    );
    assert_eq!(
        deadline(&mut app),
        Some(Duration::from_millis(500)),
        "the long-press remainder is earlier than the app task"
    );

    let report = tick_at(&mut app, 1_600);
    assert!(report.is_ok());
    assert_eq!(PRESSES.with(Cell::get), 1);
    assert_eq!(
        deadline(&mut app),
        Some(Duration::from_millis(3_400)),
        "the app task keeps its absolute deadline after the long press fires"
    );

    app.cancel_task(task).expect("cancel the app task");
    assert_eq!(deadline(&mut app), None);
}
