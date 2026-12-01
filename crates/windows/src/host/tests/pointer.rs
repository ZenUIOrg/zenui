//! `WM_POINTER` 翻译、DPI 换算、捕获与指针滚轮的宿主覆盖。

use super::support::*;
use super::*;

use crate::host::input::lparam_point;

fn pointer_message(host: &mut Host, message: u32, pointer_id: u32) {
    send_msg(
        host,
        MSG {
            message,
            wParam: WPARAM(pointer_id as usize),
            ..Default::default()
        },
    );
}

fn set_test_pointer(
    host: &mut Host,
    pointer_type: PointerType,
    physical: (i32, i32),
    buttons: PointerButtons,
    button: Option<MouseButton>,
    pressure: f32,
) {
    host.windows
        .get_mut(MAIN)
        .expect("main window")
        .test_pointer = Some(TestPointer {
        pointer_type,
        primary: true,
        physical_x: physical.0,
        physical_y: physical.1,
        buttons,
        button,
        pressure,
    });
}

type SeenPointer = (PointerType, u32, f32, f32, f32);

#[test]
fn pointer_messages_translate_mouse_pen_and_touch_from_physical_pixels() {
    let log: Rc<RefCell<Vec<SeenPointer>>> = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::new();
    runtime
        .declare_windows({
            let log = Rc::clone(&log);
            move |catalog| {
                let log = Rc::clone(&log);
                catalog.window(WindowSpec::new(MAIN).primary().sized(320, 240), move |_| {
                    let log = Rc::clone(&log);
                    view! {
                        <view
                            aria:label="probe"
                            style:height={once(px(120.0))}
                            on:pointerdown={move |event: &mut PointerEvent| {
                                let local = event.local_position();
                                log.borrow_mut().push((
                                    event.pointer_type(),
                                    event.pointer_id(),
                                    local.x(),
                                    local.y(),
                                    event.pressure(),
                                ));
                            }}
                        >"Probe"</view>
                    }
                })?;
                Ok(())
            }
        })
        .expect("declare the probe window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open host");
    host.render().expect("render the probe");

    let lparam = public_label_center(&host, MAIN, "probe");
    let physical = lparam_point(lparam);
    let scale = host.scene(MAIN).expect("scene").viewport().scale();
    let snapshot = host.presentation(MAIN).expect("snapshot");
    let id = snapshot.find_label("probe").expect("probe").id();
    let rect = host
        .scene(MAIN)
        .expect("scene")
        .node(id)
        .expect("probe")
        .rect();

    for (pointer_type, id) in [
        (PointerType::Mouse, 1),
        (PointerType::Pen, 7),
        (PointerType::Touch, 9),
    ] {
        set_test_pointer(
            &mut host,
            pointer_type,
            physical,
            PointerButtons::new(true, false, false),
            Some(MouseButton::Primary),
            0.6,
        );
        pointer_message(&mut host, WM_POINTERDOWN, id);
        pointer_message(&mut host, WM_POINTERUP, id);
    }

    let log = log.borrow();
    assert_eq!(log.len(), 3, "each pointer type produces one down");
    for (index, (pointer_type, id)) in [
        (PointerType::Mouse, 1),
        (PointerType::Pen, 7),
        (PointerType::Touch, 9),
    ]
    .into_iter()
    .enumerate()
    {
        let (seen_type, seen_id, x, y, pressure) = log[index];
        assert_eq!(seen_type, pointer_type);
        assert_eq!(seen_id, id);
        let expected_x = physical.0 as f32 / scale - rect.x;
        let expected_y = physical.1 as f32 / scale - rect.y;
        assert!(
            (x - expected_x).abs() < 1.5 && (y - expected_y).abs() < 1.5,
            "local position ({x}, {y}) follows the DPI conversion ({expected_x}, {expected_y})"
        );
        assert!((pressure - 0.6).abs() < f32::EPSILON);
    }
}

#[test]
fn pointer_capture_keeps_updates_and_capture_loss_routes_normally() {
    let captured = Rc::new(Cell::new(0));
    let other = Rc::new(Cell::new(0));
    let mut runtime = Runtime::new();
    runtime
        .declare_windows({
            let captured = Rc::clone(&captured);
            let other = Rc::clone(&other);
            move |catalog| {
                let captured = Rc::clone(&captured);
                let other = Rc::clone(&other);
                catalog.window(WindowSpec::new(MAIN).primary().sized(320, 240), move |_| {
                    let captured = Rc::clone(&captured);
                    let other = Rc::clone(&other);
                    let target = element_ref();
                    let down_capture = target;
                    view! {
                        <view>
                            <view
                                ref={target}
                                aria:label="capture-row"
                                style:height={once(px(60.0))}
                                on:pointerdown={move |_event: &mut PointerEvent| {
                                    let _ = down_capture.capture_pointer();
                                }}
                                on:pointermove={move |_event: &mut PointerEvent| {
                                    captured.set(captured.get() + 1);
                                }}
                            >"Row"</view>
                            <view
                                aria:label="elsewhere"
                                style:height={once(px(60.0))}
                                on:pointermove={move |_event: &mut PointerEvent| {
                                    other.set(other.get() + 1);
                                }}
                            >"Elsewhere"</view>
                        </view>
                    }
                })?;
                Ok(())
            }
        })
        .expect("declare the capture window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open host");
    host.render().expect("render the probe");

    let row = public_label_center(&host, MAIN, "capture-row");
    let elsewhere = public_label_center(&host, MAIN, "elsewhere");
    let row_physical = lparam_point(row);
    let elsewhere_physical = lparam_point(elsewhere);

    set_test_pointer(
        &mut host,
        PointerType::Mouse,
        row_physical,
        PointerButtons::new(true, false, false),
        Some(MouseButton::Primary),
        1.0,
    );
    pointer_message(&mut host, WM_POINTERDOWN, 1);
    set_test_pointer(
        &mut host,
        PointerType::Mouse,
        elsewhere_physical,
        PointerButtons::new(true, false, false),
        None,
        1.0,
    );
    pointer_message(&mut host, WM_POINTERUPDATE, 1);
    assert_eq!(captured.get(), 1);
    assert_eq!(other.get(), 0);

    // 捕获丢失后同一次按下序列结束，下一条移动回到普通命中路径。
    pointer_message(&mut host, WM_POINTERCAPTURECHANGED, 1);
    pointer_message(&mut host, WM_POINTERUPDATE, 1);
    assert_eq!(captured.get(), 1);
    assert_eq!(other.get(), 1);
}

#[test]
fn pointer_wheel_routes_a_typed_event_before_the_scroll_default() {
    let deltas: Rc<RefCell<Vec<f32>>> = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::new();
    runtime
        .declare_windows({
            let deltas = Rc::clone(&deltas);
            move |catalog| {
                let deltas = Rc::clone(&deltas);
                catalog.window(WindowSpec::new(MAIN).primary().sized(320, 240), move |_| {
                    let deltas = Rc::clone(&deltas);
                    view! {
                        <view
                            aria:label="scroller"
                            style:height={once(px(120.0))}
                            on:wheel={move |event: &mut WheelEvent| {
                                deltas.borrow_mut().push(event.delta().y());
                                event.consume();
                            }}
                        >"Scroller"</view>
                    }
                })?;
                Ok(())
            }
        })
        .expect("declare the wheel window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open host");
    host.render().expect("render the probe");

    let lparam = public_label_center(&host, MAIN, "scroller");
    set_test_pointer(
        &mut host,
        PointerType::Mouse,
        lparam_point(lparam),
        PointerButtons::NONE,
        None,
        0.0,
    );
    let wheel = WPARAM(((120u16 as u32) << 16) as usize);
    send_msg(
        &mut host,
        MSG {
            message: WM_POINTERWHEEL,
            wParam: wheel,
            ..Default::default()
        },
    );
    assert_eq!(
        deltas.borrow().as_slice(),
        [1.0],
        "one notch is reported as one logical wheel tick"
    );
}

struct SilentMenuPresenter;

impl ContextMenuPresenter for SilentMenuPresenter {
    fn show(
        &mut self,
        _request: ContextMenuRequest,
    ) -> Result<Option<&'static str>, ProviderError> {
        Ok(None)
    }
}

#[test]
fn a_secondary_pointer_release_opens_the_node_context_menu_and_skips_click() {
    let menus = Rc::new(Cell::new(0));
    let clicks = Rc::new(Cell::new(0));
    let mut runtime = Runtime::new();
    runtime
        .declare_windows({
            let menus = Rc::clone(&menus);
            let clicks = Rc::clone(&clicks);
            move |catalog| {
                let menus = Rc::clone(&menus);
                let clicks = Rc::clone(&clicks);
                catalog.window(WindowSpec::new(MAIN).primary().sized(320, 240), move |_| {
                    let menus = Rc::clone(&menus);
                    let clicks = Rc::clone(&clicks);
                    view! {
                        <view
                            aria:label="row"
                            style:height={once(px(80.0))}
                            on:contextmenu={move |_event: &mut ContextMenuEvent| {
                                menus.set(menus.get() + 1);
                            }}
                            on:click={move |_event: &mut ClickEvent| {
                                clicks.set(clicks.get() + 1);
                            }}
                        >"Row"</view>
                    }
                })?;
                Ok(())
            }
        })
        .expect("declare the context menu window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open host");
    host.set_context_menu_presenter(SilentMenuPresenter);
    host.render().expect("render the probe");

    let lparam = public_label_center(&host, MAIN, "row");
    set_test_pointer(
        &mut host,
        PointerType::Mouse,
        lparam_point(lparam),
        PointerButtons::new(false, true, false),
        Some(MouseButton::Secondary),
        1.0,
    );
    pointer_message(&mut host, WM_POINTERDOWN, 1);
    pointer_message(&mut host, WM_POINTERUP, 1);
    host.pump().expect("pump the posted context menu");

    assert_eq!(menus.get(), 1, "the secondary release routes contextmenu");
    assert_eq!(
        clicks.get(),
        0,
        "a secondary release never synthesizes click"
    );
}
