//! 宿主光标：系统映射、命中转移、禁用/只读、捕获与生命周期。

use super::support::*;
use super::*;

use crate::host::cursor::{CursorResources, SystemCursor};
use crate::host::input::lparam_point;

fn cursor_of(host: &Host) -> Cursor {
    host.windows[MAIN].cursor
}

fn move_to(host: &mut Host, label: &str) {
    let lparam = public_label_center(host, MAIN, label);
    send_msg(
        host,
        MSG {
            message: WM_MOUSEMOVE,
            lParam: lparam,
            ..Default::default()
        },
    );
}

#[test]
fn every_semantic_cursor_maps_to_a_loaded_system_cursor() {
    let resources = CursorResources::load();
    for (cursor, system) in [
        (Cursor::Default, SystemCursor::Arrow),
        (Cursor::Text, SystemCursor::IBeam),
        (Cursor::Pointer, SystemCursor::Hand),
        (Cursor::Grab, SystemCursor::SizeAll),
        (Cursor::Grabbing, SystemCursor::SizeAll),
        (Cursor::ResizeHorizontal, SystemCursor::SizeWe),
        (Cursor::ResizeVertical, SystemCursor::SizeNs),
        (Cursor::NotAllowed, SystemCursor::No),
    ] {
        assert_eq!(SystemCursor::for_cursor(cursor), system);
        assert!(
            !resources.handle(cursor).0.is_null(),
            "{cursor:?} resolves to a loaded standard cursor"
        );
    }
}

#[test]
fn hover_transfers_between_nested_elements_and_leave_restores_default() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 240), |_| {
                view! {
                    <view>
                        <view aria:label="outer" class="cursor-pointer">
                            <view aria:label="inner" style:height={once(px(40.0))} />
                        </view>
                        <text-input aria:label="editor" style:height={once(px(40.0))} />
                        <view aria:label="blank" style:height={once(px(40.0))} />
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("declare the cursor window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open host");
    host.render().expect("render");

    move_to(&mut host, "inner");
    assert_eq!(cursor_of(&host), Cursor::Pointer, "nested views inherit");
    move_to(&mut host, "editor");
    assert_eq!(cursor_of(&host), Cursor::Text);
    move_to(&mut host, "blank");
    assert_eq!(cursor_of(&host), Cursor::Default);

    send_msg(
        &mut host,
        MSG {
            message: WM_MOUSELEAVE,
            ..Default::default()
        },
    );
    assert_eq!(
        cursor_of(&host),
        Cursor::Default,
        "leaving the client restores the default cursor"
    );
}

#[test]
fn disabled_controls_show_not_allowed_and_read_only_editors_stay_text() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 240), |_| {
                view! {
                    <view>
                        <button aria:label="disabled-button" disabled={true}>"Disabled"</button>
                        <text-input aria:label="readonly-editor" read-only={true} />
                        <view
                            aria:label="grab"
                            class="cursor-grab"
                            style:height={once(px(40.0))}
                        />
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("declare the cursor window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open host");
    host.render().expect("render");

    move_to(&mut host, "disabled-button");
    assert_eq!(cursor_of(&host), Cursor::NotAllowed);
    move_to(&mut host, "readonly-editor");
    assert_eq!(cursor_of(&host), Cursor::Text);
    move_to(&mut host, "grab");
    assert_eq!(cursor_of(&host), Cursor::Grab);
}

fn set_test_pointer(
    host: &mut Host,
    physical: (i32, i32),
    buttons: PointerButtons,
    button: Option<MouseButton>,
) {
    host.windows
        .get_mut(MAIN)
        .expect("main window")
        .test_pointer = Some(TestPointer {
        pointer_type: PointerType::Mouse,
        primary: true,
        physical_x: physical.0,
        physical_y: physical.1,
        buttons,
        button,
        pressure: 1.0,
    });
}

fn pointer_message(host: &mut Host, message: u32) {
    send_msg(
        host,
        MSG {
            message,
            wParam: WPARAM(1),
            ..Default::default()
        },
    );
}

#[test]
fn capture_keeps_grabbing_outside_the_target_and_release_follows_the_hit_path() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 240), |_| {
                let target = element_ref();
                let down_capture = target;
                view! {
                    <view>
                        <view
                            ref={target}
                            aria:label="grab"
                            class="cursor-grab"
                            style:height={once(px(60.0))}
                            on:pointerdown={move |_event: &mut PointerEvent| {
                                let _ = down_capture.capture_pointer();
                            }}
                        />
                        <view aria:label="other" style:height={once(px(60.0))} />
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("declare the capture window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open host");
    host.render().expect("render");

    let grab = lparam_point(public_label_center(&host, MAIN, "grab"));
    let other = lparam_point(public_label_center(&host, MAIN, "other"));
    set_test_pointer(
        &mut host,
        grab,
        PointerButtons::new(true, false, false),
        Some(MouseButton::Primary),
    );
    pointer_message(&mut host, WM_POINTERDOWN);
    assert_eq!(cursor_of(&host), Cursor::Grabbing);

    set_test_pointer(
        &mut host,
        other,
        PointerButtons::new(true, false, false),
        None,
    );
    pointer_message(&mut host, WM_POINTERUPDATE);
    assert_eq!(
        cursor_of(&host),
        Cursor::Grabbing,
        "the captured target keeps its pressed cursor outside its rect"
    );

    pointer_message(&mut host, WM_POINTERCAPTURECHANGED);
    assert_eq!(
        cursor_of(&host),
        Cursor::Default,
        "capture loss returns to the element under the pointer"
    );
}

#[test]
fn wm_set_cursor_claims_the_client_area_and_hidden_windows_reset() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 240), |_| {
                view! { <text-input aria:label="editor" style:height={once(px(40.0))} /> }
            })?;
            Ok(())
        })
        .expect("declare the cursor window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open host");
    host.render().expect("render");
    host.windows.get_mut(MAIN).expect("main window").pointer = Some(Point::new(10.0, 10.0));

    let hwnd = host.hwnd(MAIN).expect("a live window");
    let result = {
        let _pointer = HostPointer::install(&mut host as *mut Host);
        // 安全：SendMessageW 在调用线程同步调用窗口过程；调用期间不使用 host。
        unsafe {
            SendMessageW(
                hwnd,
                WM_SETCURSOR,
                Some(WPARAM(0)),
                Some(LPARAM(HTCLIENT as isize)),
            )
        }
    };
    assert_eq!(result.0, 1, "WM_SETCURSOR is claimed for the client area");
    assert_eq!(cursor_of(&host), Cursor::Text);

    host.hide(MAIN).expect("hide");
    assert_eq!(
        cursor_of(&host),
        Cursor::Default,
        "a hidden window drops its cursor semantics"
    );
}
