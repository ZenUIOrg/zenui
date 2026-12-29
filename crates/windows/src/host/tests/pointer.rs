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

fn set_test_pointer_full(
    host: &mut Host,
    pointer_type: PointerType,
    primary: bool,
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
        primary,
        physical_x: physical.0,
        physical_y: physical.1,
        buttons,
        button,
        pressure,
    });
}

fn mouse_msg(host: &mut Host, message: u32, wparam: usize, lparam: LPARAM) {
    send_msg(
        host,
        MSG {
            message,
            wParam: WPARAM(wparam),
            lParam: lparam,
            ..Default::default()
        },
    );
}

fn pointer_msg_wparam(host: &mut Host, message: u32, wparam: usize) {
    send_msg(
        host,
        MSG {
            message,
            wParam: WPARAM(wparam),
            ..Default::default()
        },
    );
}

#[test]
fn active_non_drag_and_pressed_none_capture_isolates_concurrent_primary_touch() {
    const POINTER_MSG_FLAG_CANCELED: usize = 0x8000 << 16;
    let leaves = Rc::new(Cell::new(0usize));
    let mut runtime = Runtime::new();
    runtime
        .declare_windows({
            let leaves = Rc::clone(&leaves);
            move |catalog| {
                let leaves = Rc::clone(&leaves);
                catalog.window(WindowSpec::new(MAIN).primary().sized(360, 320), move |_| {
                    let leaves = Rc::clone(&leaves);
                    let capture_ref = element_ref();
                    let down_capture = capture_ref;
                    let leaves_btn = Rc::clone(&leaves);
                    view! {
                        <view style:padding={once(px(8.0))} style:gap={once(px(6.0))}>
                            <text-input
                                aria:label="sel-all"
                                value={once("alpha beta".to_string())}
                                style="user-select: all; height: 28px; width: 240px;"
                            />
                            <text-input
                                aria:label="sel-none"
                                value={once("gamma delta".to_string())}
                                style="user-select: none; height: 28px; width: 240px;"
                            />
                            <view
                                ref={capture_ref}
                                aria:label="cap-box"
                                style="height: 28px; width: 240px;"
                                on:pointerdown={move |_event: &mut PointerEvent| {
                                    let _ = down_capture.capture_pointer();
                                }}
                                on:pointerleave={move |_event: &mut PointerEvent| {
                                    leaves.set(leaves.get() + 1);
                                }}
                            >"Capture"</view>
                            <button
                                aria:label="slide-btn"
                                style="height: 28px; width: 140px; cursor: pointer;"
                                on:click={|| {}}
                                on:pointerleave={move |_event: &mut PointerEvent| {
                                    leaves_btn.set(leaves_btn.get() + 1);
                                }}
                            >"Slide"</button>
                            <view aria:label="blank" style="height: 40px; width: 240px;">""</view>
                        </view>
                    }
                })?;
                Ok(())
            }
        })
        .expect("declare");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open host");
    host.render().expect("render");
    let hwnd = host.hwnd(MAIN).expect("hwnd");
    let blank_lp = public_label_center(&host, MAIN, "blank");
    let blank_phys = lparam_point(blank_lp);

    for (label, slide_off) in [
        ("sel-all", false),
        ("sel-none", false),
        ("cap-box", false),
        ("slide-btn", true),
    ] {
        leaves.set(0);
        let target_lp = public_label_center(&host, MAIN, label);
        mouse_msg(&mut host, WM_LBUTTONDOWN, 1, target_lp);
        if slide_off {
            mouse_msg(&mut host, WM_MOUSEMOVE, 1, blank_lp);
            assert!(
                host.windows[MAIN].pressed.is_none(),
                "sliding off button clears pressed while keeping active_pointer"
            );
        }
        assert_eq!(
            // 安全：只读查询测试线程当前捕获窗口。
            unsafe { GetCapture() },
            hwnd,
            "{label}: owner press must hold Win32 capture"
        );
        assert_eq!(host.windows[MAIN].active_pointer_id(), Some(1));
        let hovered_before = host.windows[MAIN].hovered;
        let cursor_before = host.windows[MAIN].cursor;
        let capture_before = host.runtime.pointer_capture_of(host.windows[MAIN].ctx);
        let leaves_before = leaves.get();

        // 并发第二设备 primary=true 触控执行完整 Down/Update/CaptureChanged/Up/Leave/Leave(CANCELED)。
        set_test_pointer_full(
            &mut host,
            PointerType::Touch,
            true,
            blank_phys,
            PointerButtons::NONE,
            None,
            0.8,
        );
        pointer_message(&mut host, WM_POINTERDOWN, 2);
        pointer_message(&mut host, WM_POINTERUPDATE, 2);
        pointer_message(&mut host, WM_POINTERCAPTURECHANGED, 2);
        pointer_message(&mut host, WM_POINTERUP, 2);
        pointer_message(&mut host, WM_POINTERLEAVE, 2);
        pointer_msg_wparam(&mut host, WM_POINTERLEAVE, POINTER_MSG_FLAG_CANCELED | 2);
        host.windows.get_mut(MAIN).expect("main").test_pointer = None;

        assert_eq!(
            // 安全：只读查询测试线程当前捕获窗口。
            unsafe { GetCapture() },
            hwnd,
            "{label}: foreign primary touch must never release owner Win32 capture"
        );
        assert!(!host.windows[MAIN].release_capture);
        assert_eq!(host.windows[MAIN].active_pointer_id(), Some(1));
        assert_eq!(host.windows[MAIN].hovered, hovered_before);
        assert_eq!(host.windows[MAIN].cursor, cursor_before);
        assert!(host.windows[MAIN].pointer_buttons.primary());
        assert_eq!(
            host.runtime.pointer_capture_of(host.windows[MAIN].ctx),
            capture_before
        );
        assert_eq!(
            leaves.get(),
            leaves_before,
            "{label}: foreign touch must not fire pointerleave on owner target"
        );

        mouse_msg(&mut host, WM_LBUTTONUP, 0, target_lp);
        assert_ne!(
            // 安全：只读查询测试线程当前捕获窗口。
            unsafe { GetCapture() },
            hwnd,
            "{label}: owner release must drop Win32 capture"
        );
        assert!(host.windows[MAIN].active_pointer.is_none());
    }
}

#[test]
fn stale_recycled_pointer_id_and_idle_non_primary_touch_preserve_mouse_hover_and_capture() {
    const POINTER_MSG_FLAG_CANCELED: usize = 0x8000 << 16;
    let leaves = Rc::new(Cell::new(0usize));
    let mut runtime = Runtime::new();
    runtime
        .declare_windows({
            let leaves = Rc::clone(&leaves);
            move |catalog| {
                let leaves = Rc::clone(&leaves);
                catalog.window(WindowSpec::new(MAIN).primary().sized(320, 200), move |_| {
                    let leaves = Rc::clone(&leaves);
                    view! {
                        <view style:padding={once(px(12.0))} style:gap={once(px(10.0))}>
                            <button
                                aria:label="hover-btn"
                                style="height: 36px; width: 160px; cursor: pointer;"
                                on:click={|| {}}
                                on:pointerleave={move |_event: &mut PointerEvent| {
                                    leaves.set(leaves.get() + 1);
                                }}
                            >"Hover"</button>
                            <view aria:label="other" style="height: 36px; width: 160px;">"Other"</view>
                        </view>
                    }
                })?;
                Ok(())
            }
        })
        .expect("declare");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open host");
    host.render().expect("render");
    let hwnd = host.hwnd(MAIN).expect("hwnd");
    let btn_lp = public_label_center(&host, MAIN, "hover-btn");
    let other_lp = public_label_center(&host, MAIN, "other");
    let other_phys = lparam_point(other_lp);

    // 1. Touch id=2 (primary=true) 按下并抬起释放捕获。
    set_test_pointer_full(
        &mut host,
        PointerType::Touch,
        true,
        other_phys,
        PointerButtons::NONE,
        None,
        0.8,
    );
    pointer_message(&mut host, WM_POINTERDOWN, 2);
    pointer_message(&mut host, WM_POINTERUP, 2);
    host.windows.get_mut(MAIN).expect("main").test_pointer = None;
    assert_ne!(unsafe { GetCapture() }, hwnd);
    assert!(host.windows[MAIN].active_pointer.is_none());

    // 2. 鼠标悬停到 hover-btn。
    mouse_msg(&mut host, WM_MOUSEMOVE, 0, btn_lp);
    let btn_id = host
        .presentation(MAIN)
        .expect("snapshot")
        .find_label("hover-btn")
        .expect("hover-btn")
        .id();
    assert_eq!(host.windows[MAIN].hovered, Some(btn_id));
    assert_eq!(host.windows[MAIN].cursor, zenui_render::Cursor::Pointer);
    leaves.set(0);

    // 3. 复用旧 id=2 的非主触点（primary=false）发送 Update/Down/Up/Leave/Leave(CANCELED)：
    //    不得建立或释放捕获，也不得破坏鼠标的 hover 与光标。
    set_test_pointer_full(
        &mut host,
        PointerType::Touch,
        false,
        other_phys,
        PointerButtons::NONE,
        None,
        0.5,
    );
    pointer_message(&mut host, WM_POINTERUPDATE, 2);
    pointer_message(&mut host, WM_POINTERDOWN, 2);
    assert_ne!(unsafe { GetCapture() }, hwnd);
    pointer_message(&mut host, WM_POINTERUP, 2);
    pointer_message(&mut host, WM_POINTERLEAVE, 2);
    pointer_msg_wparam(&mut host, WM_POINTERLEAVE, POINTER_MSG_FLAG_CANCELED | 2);
    host.windows.get_mut(MAIN).expect("main").test_pointer = None;

    assert_ne!(unsafe { GetCapture() }, hwnd);
    assert!(!host.windows[MAIN].release_capture);
    assert_eq!(host.windows[MAIN].hovered, Some(btn_id));
    assert_eq!(host.windows[MAIN].cursor, zenui_render::Cursor::Pointer);
    assert_eq!(
        leaves.get(),
        0,
        "idle non-primary touch must not fire pointerleave on mouse hover"
    );
}

#[test]
fn contactless_pen_hover_recovers_missed_up_without_locking_out_mouse() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(360, 260), |_| {
                view! {
                    <view style:padding={once(px(10.0))} style:gap={once(px(8.0))}>
                        <text-input
                            aria:label="edit"
                            value={once("alpha beta gamma".to_string())}
                            style="height: 32px; width: 280px;"
                        />
                        <text-input
                            aria:label="all-edit"
                            value={once("delta epsilon".to_string())}
                            style="user-select: all; height: 32px; width: 280px;"
                        />
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("declare");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open host");
    host.render().expect("render");
    let hwnd = host.hwnd(MAIN).expect("hwnd");
    let scale = host.scene(MAIN).expect("scene").viewport().scale();
    let edit_id = host
        .presentation(MAIN)
        .expect("snapshot")
        .find_label("edit")
        .expect("edit")
        .id();
    let edit_rect = host
        .scene(MAIN)
        .expect("scene")
        .node(edit_id)
        .expect("rect")
        .rect();
    let p_start = (
        ((edit_rect.x + 8.0) * scale).round() as i32,
        ((edit_rect.y + edit_rect.height * 0.5) * scale).round() as i32,
    );
    let p_mid = (
        ((edit_rect.x + 68.0) * scale).round() as i32,
        ((edit_rect.y + edit_rect.height * 0.5) * scale).round() as i32,
    );
    let p_end = (
        ((edit_rect.x + 150.0) * scale).round() as i32,
        ((edit_rect.y + edit_rect.height * 0.5) * scale).round() as i32,
    );
    let selection_of = |h: &Host| {
        h.presentation(MAIN)
            .expect("snapshot")
            .find_label("edit")
            .expect("edit")
            .edit()
            .expect("edit state")
            .selection()
    };

    // 1. Pen id=2 按下并拖选，随后漏收 WM_POINTERUP，收到无压悬停 WM_POINTERUPDATE(pressure=0.0)。
    set_test_pointer_full(
        &mut host,
        PointerType::Pen,
        true,
        p_start,
        PointerButtons::new(true, false, false),
        Some(MouseButton::Primary),
        0.8,
    );
    pointer_message(&mut host, WM_POINTERDOWN, 2);
    set_test_pointer_full(
        &mut host,
        PointerType::Pen,
        true,
        p_mid,
        PointerButtons::new(true, false, false),
        None,
        0.8,
    );
    pointer_message(&mut host, WM_POINTERUPDATE, 2);
    let pen_sel = selection_of(&host).expect("pen drag selection");
    assert!(pen_sel.1 > pen_sel.0);

    // 无接触悬停移动必须自愈结束 text_drag 与 active_pointer 并释放 OS 捕获。
    set_test_pointer_full(
        &mut host,
        PointerType::Pen,
        true,
        p_end,
        PointerButtons::NONE,
        None,
        0.0,
    );
    pointer_message(&mut host, WM_POINTERUPDATE, 2);
    pointer_message(&mut host, WM_POINTERLEAVE, 2);
    host.windows.get_mut(MAIN).expect("main").test_pointer = None;

    assert!(host.windows[MAIN].text_drag.is_none());
    assert!(host.windows[MAIN].active_pointer.is_none());
    assert_ne!(unsafe { GetCapture() }, hwnd);
    assert_eq!(
        selection_of(&host),
        Some(pen_sel),
        "contactless pen hover must not extend selection"
    );

    // 后续鼠标按下并拖选必须立刻生效，证明绝无跨设备永久锁死。
    let l_start = LPARAM(((p_start.1 as u16 as isize) << 16) | (p_start.0 as u16 as isize));
    let l_end = LPARAM(((p_end.1 as u16 as isize) << 16) | (p_end.0 as u16 as isize));
    mouse_msg(&mut host, WM_LBUTTONDOWN, 1, l_start);
    assert_eq!(unsafe { GetCapture() }, hwnd);
    mouse_msg(&mut host, WM_MOUSEMOVE, 1, l_end);
    let mouse_sel = selection_of(&host).expect("mouse drag selection");
    assert!(
        mouse_sel.1 > pen_sel.1,
        "mouse drag after pen contactless hover must work"
    );
    mouse_msg(&mut host, WM_LBUTTONUP, 0, l_end);

    // 2. 同样验证非 text_drag 的 `user-select: all` 按压在无接触 Pen 悬停后自愈。
    let all_phys = lparam_point(public_label_center(&host, MAIN, "all-edit"));
    set_test_pointer_full(
        &mut host,
        PointerType::Pen,
        true,
        all_phys,
        PointerButtons::new(true, false, false),
        Some(MouseButton::Primary),
        0.7,
    );
    pointer_message(&mut host, WM_POINTERDOWN, 3);
    assert_eq!(host.windows[MAIN].active_pointer_id(), Some(3));
    set_test_pointer_full(
        &mut host,
        PointerType::Pen,
        true,
        all_phys,
        PointerButtons::NONE,
        None,
        0.0,
    );
    pointer_message(&mut host, WM_POINTERUPDATE, 3);
    host.windows.get_mut(MAIN).expect("main").test_pointer = None;
    assert!(host.windows[MAIN].active_pointer.is_none());
    assert_ne!(unsafe { GetCapture() }, hwnd);
}

#[test]
fn same_pointer_secondary_down_during_text_drag_clears_text_drag_without_split_brain() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(360, 180), |_| {
                view! {
                    <view style:padding={once(px(10.0))}>
                        <text-input
                            aria:label="edit"
                            value={once("alpha beta gamma".to_string())}
                            style="height: 32px; width: 280px;"
                        />
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("declare");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open host");
    host.render().expect("render");
    let hwnd = host.hwnd(MAIN).expect("hwnd");
    let scale = host.scene(MAIN).expect("scene").viewport().scale();
    let edit_id = host
        .presentation(MAIN)
        .expect("snapshot")
        .find_label("edit")
        .expect("edit")
        .id();
    let rect = host
        .scene(MAIN)
        .expect("scene")
        .node(edit_id)
        .expect("rect")
        .rect();
    let l_at = |dx: f32| {
        let px = ((rect.x + dx) * scale).round() as i32;
        let py = ((rect.y + rect.height * 0.5) * scale).round() as i32;
        LPARAM(((py as u16 as isize) << 16) | (px as u16 as isize))
    };
    let selection_of = |h: &Host| {
        h.presentation(MAIN)
            .expect("snapshot")
            .find_label("edit")
            .expect("edit")
            .edit()
            .expect("edit state")
            .selection()
    };

    mouse_msg(&mut host, WM_LBUTTONDOWN, 1, l_at(8.0));
    mouse_msg(&mut host, WM_MOUSEMOVE, 1, l_at(64.0));
    let before = selection_of(&host).expect("drag sel");
    assert!(before.1 > before.0);
    assert!(host.windows[MAIN].text_drag.is_some());

    // 同指针右键按下：宿主 text_drag 必须与 Runtime text_press 同步清空。
    mouse_msg(&mut host, WM_RBUTTONDOWN, 3, l_at(64.0));
    assert!(
        host.windows[MAIN].text_drag.is_none(),
        "same-pointer WM_RBUTTONDOWN must clear host text_drag in lockstep with runtime"
    );
    mouse_msg(&mut host, WM_MOUSEMOVE, 1, l_at(150.0));
    assert_eq!(selection_of(&host), Some(before));
    mouse_msg(&mut host, WM_RBUTTONUP, 0, l_at(150.0));
    assert_ne!(unsafe { GetCapture() }, hwnd);
    assert!(host.windows[MAIN].active_pointer.is_none());
}

#[test]
fn canceled_pointer_leave_on_non_drag_owner_cancels_owner_and_drops_capture() {
    const POINTER_MSG_FLAG_CANCELED: usize = 0x8000 << 16;
    let cancels: Rc<RefCell<Vec<(u32, PointerType)>>> = Rc::new(RefCell::new(Vec::new()));
    let leaves = Rc::new(Cell::new(0usize));
    let mut runtime = Runtime::new();
    runtime
        .declare_windows({
            let cancels = Rc::clone(&cancels);
            let leaves = Rc::clone(&leaves);
            move |catalog| {
                let cancels = Rc::clone(&cancels);
                let leaves = Rc::clone(&leaves);
                catalog.window(WindowSpec::new(MAIN).primary().sized(320, 220), move |_| {
                    let cancels = Rc::clone(&cancels);
                    let leaves = Rc::clone(&leaves);
                    let cap_ref = element_ref();
                    let down_cap = cap_ref;
                    view! {
                        <view style:padding={once(px(12.0))}>
                            <view
                                ref={cap_ref}
                                aria:label="cap-btn"
                                style="height: 44px; width: 160px; cursor: pointer;"
                                on:click={|| {}}
                                on:pointerdown={move |_event: &mut PointerEvent| {
                                    let _ = down_cap.capture_pointer();
                                }}
                                on:pointercancel={move |event: &mut PointerEvent| {
                                    cancels.borrow_mut().push((event.pointer_id(), event.pointer_type()));
                                }}
                                on:pointerleave={move |_event: &mut PointerEvent| {
                                    leaves.set(leaves.get() + 1);
                                }}
                            >"Press"</view>
                        </view>
                    }
                })?;
                Ok(())
            }
        })
        .expect("declare");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open host");
    host.render().expect("render");
    let hwnd = host.hwnd(MAIN).expect("hwnd");
    let btn_phys = lparam_point(public_label_center(&host, MAIN, "cap-btn"));

    set_test_pointer_full(
        &mut host,
        PointerType::Touch,
        true,
        btn_phys,
        PointerButtons::NONE,
        None,
        0.9,
    );
    pointer_message(&mut host, WM_POINTERDOWN, 2);
    assert!(host.windows[MAIN].pressed.is_some());
    assert_eq!(host.windows[MAIN].active_pointer_id(), Some(2));
    assert_eq!(unsafe { GetCapture() }, hwnd);

    pointer_msg_wparam(&mut host, WM_POINTERLEAVE, POINTER_MSG_FLAG_CANCELED | 2);
    host.windows.get_mut(MAIN).expect("main").test_pointer = None;

    assert_eq!(
        cancels.borrow().as_slice(),
        [(2, PointerType::Touch)],
        "canceled WM_POINTERLEAVE on non-drag owner must route pointercancel with real id/type"
    );
    assert_eq!(
        leaves.get(),
        1,
        "canceled owner leave must also emit pointerleave once"
    );
    assert!(host.windows[MAIN].pressed.is_none());
    assert!(host.windows[MAIN].active_pointer.is_none());
    assert!(host.windows[MAIN].hovered.is_none());
    assert_ne!(unsafe { GetCapture() }, hwnd);
    assert!(!host.windows[MAIN].release_capture);
}

#[test]
fn non_owner_mouse_down_during_touch_text_drag_does_not_reset_caret_blink() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(360, 180), |_| {
                view! {
                    <view style:padding={once(px(10.0))}>
                        <text-input
                            aria:label="edit"
                            value={once("alpha beta gamma".to_string())}
                            style="height: 32px; width: 280px;"
                        />
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("declare");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open host");
    host.render().expect("render");
    let scale = host.scene(MAIN).expect("scene").viewport().scale();
    let edit_id = host
        .presentation(MAIN)
        .expect("snapshot")
        .find_label("edit")
        .expect("edit")
        .id();
    let rect = host
        .scene(MAIN)
        .expect("scene")
        .node(edit_id)
        .expect("rect")
        .rect();
    let p_start = (
        ((rect.x + 8.0) * scale).round() as i32,
        ((rect.y + rect.height * 0.5) * scale).round() as i32,
    );
    let p_end = (
        ((rect.x + 120.0) * scale).round() as i32,
        ((rect.y + rect.height * 0.5) * scale).round() as i32,
    );

    set_test_pointer_full(
        &mut host,
        PointerType::Touch,
        true,
        p_start,
        PointerButtons::NONE,
        None,
        0.9,
    );
    pointer_message(&mut host, WM_POINTERDOWN, 2);
    assert_eq!(host.windows[MAIN].text_drag.map(|d| d.pointer_id), Some(2));

    // 模拟光标闪烁到熄灭相位，再由异指针鼠标发 WM_LBUTTONDOWN：绝不得提前点亮光标或打断触控拖选。
    host.windows.get_mut(MAIN).expect("main").caret_visible = false;
    let l_start = LPARAM(((p_start.1 as u16 as isize) << 16) | (p_start.0 as u16 as isize));
    mouse_msg(&mut host, WM_LBUTTONDOWN, 1, l_start);
    assert!(
        !host.windows[MAIN].caret_visible,
        "non-owner WM_LBUTTONDOWN during touch text drag must not reset caret blink"
    );
    assert_eq!(host.windows[MAIN].text_drag.map(|d| d.pointer_id), Some(2));

    set_test_pointer_full(
        &mut host,
        PointerType::Touch,
        true,
        p_end,
        PointerButtons::NONE,
        None,
        0.9,
    );
    pointer_message(&mut host, WM_POINTERUPDATE, 2);
    pointer_message(&mut host, WM_POINTERUP, 2);
    host.windows.get_mut(MAIN).expect("main").test_pointer = None;
    let snap = host.presentation(MAIN).expect("snapshot");
    let sel = snap
        .find_label("edit")
        .expect("edit")
        .edit()
        .expect("edit state")
        .selection();
    assert!(
        sel.is_some_and(|(a, b)| b > a),
        "touch text drag must still complete selection after rejected foreign mouse down"
    );
}

#[test]
fn foreign_and_non_primary_pointers_on_capturing_element_cannot_hijack_or_release_capture() {
    let lost = Rc::new(Cell::new(0usize));
    let moves = Rc::new(Cell::new(0usize));
    let mut runtime = Runtime::new();
    runtime
        .declare_windows({
            let lost = Rc::clone(&lost);
            let moves = Rc::clone(&moves);
            move |catalog| {
                let lost = Rc::clone(&lost);
                let moves = Rc::clone(&moves);
                catalog.window(WindowSpec::new(MAIN).primary().sized(320, 200), move |_| {
                    let lost = Rc::clone(&lost);
                    let moves = Rc::clone(&moves);
                    let cap_ref = element_ref();
                    let down_cap = cap_ref;
                    let up_rel = cap_ref;
                    view! {
                        <view style:padding={once(px(12.0))} style:gap={once(px(8.0))}>
                            <view
                                ref={cap_ref}
                                aria:label="cap-target"
                                style="height: 44px; width: 180px;"
                                on:pointerdown={move |_event: &mut PointerEvent| {
                                    let _ = down_cap.capture_pointer();
                                }}
                                on:pointerup={move |_event: &mut PointerEvent| {
                                    let _ = up_rel.release_pointer();
                                }}
                                on:pointermove={move |_event: &mut PointerEvent| {
                                    moves.set(moves.get() + 1);
                                }}
                                on:lostpointercapture={move |_event: &mut PointerEvent| {
                                    lost.set(lost.get() + 1);
                                }}
                            >"Capture"</view>
                            <view aria:label="outside" style="height: 44px; width: 180px;">"Out"</view>
                        </view>
                    }
                })?;
                Ok(())
            }
        })
        .expect("declare");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open host");
    host.render().expect("render");
    let cap_lp = public_label_center(&host, MAIN, "cap-target");
    let out_lp = public_label_center(&host, MAIN, "outside");
    let cap_phys = lparam_point(cap_lp);
    let cap_id = host
        .presentation(MAIN)
        .expect("snapshot")
        .find_label("cap-target")
        .expect("cap-target")
        .id();

    // 1. 鼠标 id=1 按下并捕获 cap-target；异指针触控 id=2 直接命中 cap-target 按下/抬起，
    //    绝不得劫持、覆盖或释放指针 1 的 Runtime 捕获。
    mouse_msg(&mut host, WM_LBUTTONDOWN, 1, cap_lp);
    assert_eq!(
        host.runtime.pointer_capture_of(host.windows[MAIN].ctx),
        Some(cap_id)
    );
    set_test_pointer_full(
        &mut host,
        PointerType::Touch,
        true,
        cap_phys,
        PointerButtons::NONE,
        None,
        0.9,
    );
    pointer_message(&mut host, WM_POINTERDOWN, 2);
    pointer_message(&mut host, WM_POINTERUP, 2);
    host.windows.get_mut(MAIN).expect("main").test_pointer = None;
    assert_eq!(
        host.runtime.pointer_capture_of(host.windows[MAIN].ctx),
        Some(cap_id),
        "foreign pointer down/up on capturing element must not hijack or release owner capture"
    );
    assert_eq!(lost.get(), 0);

    // 指针 1 移到 outside 时仍路由到捕获目标 cap-target，抬起后正常释放。
    moves.set(0);
    mouse_msg(&mut host, WM_MOUSEMOVE, 1, out_lp);
    assert_eq!(moves.get(), 1);
    mouse_msg(&mut host, WM_LBUTTONUP, 0, out_lp);
    assert!(
        host.runtime
            .pointer_capture_of(host.windows[MAIN].ctx)
            .is_none()
    );

    // 2. 空闲态下非主触控（primary=false）直接命中 cap-target 按下，绝不得泄漏 Runtime 捕获并冻结鼠标 hover。
    set_test_pointer_full(
        &mut host,
        PointerType::Touch,
        false,
        cap_phys,
        PointerButtons::NONE,
        None,
        0.6,
    );
    pointer_message(&mut host, WM_POINTERDOWN, 2);
    host.windows.get_mut(MAIN).expect("main").test_pointer = None;
    assert!(
        host.runtime
            .pointer_capture_of(host.windows[MAIN].ctx)
            .is_none(),
        "idle non-primary touch must not establish Runtime capture without Host ownership"
    );
}

#[test]
fn wm_cancelmode_routes_pointercancel_and_pancancel_once_and_drops_capture() {
    let cancels = Rc::new(Cell::new(0usize));
    let pan_cancels = Rc::new(Cell::new(0usize));
    let mut runtime = Runtime::new();
    runtime
        .declare_windows({
            let cancels = Rc::clone(&cancels);
            let pan_cancels = Rc::clone(&pan_cancels);
            move |catalog| {
                let cancels = Rc::clone(&cancels);
                let pan_cancels = Rc::clone(&pan_cancels);
                catalog.window(WindowSpec::new(MAIN).primary().sized(320, 200), move |_| {
                    let cancels = Rc::clone(&cancels);
                    let pan_cancels = Rc::clone(&pan_cancels);
                    let drag_ref = element_ref();
                    let down_cap = drag_ref;
                    view! {
                        <view
                            ref={drag_ref}
                            aria:label="draggable"
                            style="height: 120px; width: 240px;"
                            on:click={|| {}}
                            on:pointerdown={move |_event: &mut PointerEvent| {
                                let _ = down_cap.capture_pointer();
                            }}
                            on:pointercancel={move |_event: &mut PointerEvent| {
                                cancels.set(cancels.get() + 1);
                            }}
                            on:pancancel={move |_event: &mut GestureEvent| {
                                pan_cancels.set(pan_cancels.get() + 1);
                            }}
                        >"Drag"</view>
                    }
                })?;
                Ok(())
            }
        })
        .expect("declare");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open host");
    host.render().expect("render");
    let hwnd = host.hwnd(MAIN).expect("hwnd");
    let center = public_label_center(&host, MAIN, "draggable");
    let (cx, cy) = lparam_point(center);
    let moved = LPARAM((((cy) as u16 as isize) << 16) | ((cx + 30) as u16 as isize));

    mouse_msg(&mut host, WM_LBUTTONDOWN, 1, center);
    mouse_msg(&mut host, WM_MOUSEMOVE, 1, moved);
    assert_eq!(unsafe { GetCapture() }, hwnd);

    send_msg(
        &mut host,
        MSG {
            message: WM_CANCELMODE,
            ..Default::default()
        },
    );
    assert_eq!(
        cancels.get(),
        1,
        "WM_CANCELMODE must deliver pointercancel exactly once"
    );
    assert_eq!(
        pan_cancels.get(),
        1,
        "WM_CANCELMODE must deliver pancancel exactly once"
    );
    assert!(host.windows[MAIN].active_pointer.is_none());
    assert!(host.windows[MAIN].pressed.is_none());
    assert_ne!(unsafe { GetCapture() }, hwnd);
}

#[test]
fn multi_window_press_clears_peer_runtime_state_scopes_capture_release_and_hide_drops_capture() {
    const AUX: &str = "aux";
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 180), |_| {
                view! {
                    <view style:padding={once(px(10.0))}>
                        <text-input
                            aria:label="main-edit"
                            value={once("alpha beta".to_string())}
                            style="height: 32px; width: 240px;"
                        />
                    </view>
                }
            })?;
            catalog.window(WindowSpec::new(AUX).sized(320, 180), |_| {
                view! {
                    <view style:padding={once(px(10.0))}>
                        <text-input
                            aria:label="aux-edit"
                            value={once("gamma delta".to_string())}
                            style="height: 32px; width: 240px;"
                        />
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("declare");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open host");
    host.show(AUX).expect("show aux");
    host.render().expect("render");
    let hwnd_main = host.hwnd(MAIN).expect("hwnd main");
    let hwnd_aux = host.hwnd(AUX).expect("hwnd aux");
    let main_phys = lparam_point(public_label_center(&host, MAIN, "main-edit"));
    let aux_scale = host.scene(AUX).expect("aux scene").viewport().scale();
    let aux_id = host
        .presentation(AUX)
        .expect("aux snap")
        .find_label("aux-edit")
        .expect("aux-edit")
        .id();
    let aux_rect = host
        .scene(AUX)
        .expect("aux scene")
        .node(aux_id)
        .expect("rect")
        .rect();
    let aux_at = |dx: f32| {
        let x = ((aux_rect.x + dx) * aux_scale).round() as i32;
        let y = ((aux_rect.y + aux_rect.height * 0.5) * aux_scale).round() as i32;
        LPARAM(((y as u16 as isize) << 16) | (x as u16 as isize))
    };

    // 1. Touch id=2 在 MAIN 的输入框建立 text_drag 与 OS 捕获。
    set_test_pointer_full(
        &mut host,
        PointerType::Touch,
        true,
        main_phys,
        PointerButtons::NONE,
        None,
        0.9,
    );
    pointer_message(&mut host, WM_POINTERDOWN, 2);
    host.windows.get_mut(MAIN).expect("main").test_pointer = None;
    assert_eq!(host.windows[MAIN].active_pointer_id(), Some(2));
    assert_eq!(unsafe { GetCapture() }, hwnd_main);

    // 2. 鼠标 id=1 直接在 AUX 的输入框按下并拖选：MAIN 的 Host/Runtime 状态必须同步收口，
    //    AUX 必须顺利获得焦点与选区，且绝不因跨窗残留锁死。
    send_msg_in(
        &mut host,
        AUX,
        MSG {
            message: WM_LBUTTONDOWN,
            wParam: WPARAM(1),
            lParam: aux_at(8.0),
            ..Default::default()
        },
    );
    assert!(host.windows[MAIN].active_pointer.is_none());
    assert!(host.windows[MAIN].text_drag.is_none());
    assert_eq!(host.windows[AUX].active_pointer_id(), Some(1));
    assert_eq!(unsafe { GetCapture() }, hwnd_aux);

    // 3. 即使 MAIN 带有延迟 release_capture 标志，其后续消息也绝不得误释 AUX 持有的 OS 捕获。
    host.windows.get_mut(MAIN).expect("main").release_capture = true;
    send_msg(
        &mut host,
        MSG {
            message: WM_TIMER,
            wParam: WPARAM(0),
            ..Default::default()
        },
    );
    assert!(
        !host.windows[MAIN].release_capture,
        "stale release_capture flag on MAIN must be drained"
    );
    assert_eq!(
        unsafe { GetCapture() },
        hwnd_aux,
        "draining stale release_capture on MAIN must never release AUX's active Win32 capture"
    );

    send_msg_in(
        &mut host,
        AUX,
        MSG {
            message: WM_MOUSEMOVE,
            wParam: WPARAM(1),
            lParam: aux_at(110.0),
            ..Default::default()
        },
    );
    let aux_sel = host
        .presentation(AUX)
        .expect("aux snap")
        .find_label("aux-edit")
        .expect("aux-edit")
        .edit()
        .expect("edit")
        .selection();
    assert!(
        aux_sel.is_some_and(|(a, b)| b > a),
        "AUX mouse drag must select text cleanly after taking over from MAIN touch drag"
    );

    // 4. 隐藏模式下调用 `Host::hide(AUX)` 必须同步释放 AUX 持有的 OS 捕获。
    host.hide(AUX).expect("hide aux");
    assert_ne!(
        unsafe { GetCapture() },
        hwnd_aux,
        "Host::hide in hidden mode must release Win32 capture held by the hidden window"
    );
}
