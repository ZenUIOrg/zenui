//! long-press 定时器与手势 click 抑制的宿主覆盖。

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

fn set_test_pointer(host: &mut Host, pointer_type: PointerType, physical: (i32, i32)) {
    host.windows
        .get_mut(MAIN)
        .expect("main window")
        .test_pointer = Some(TestPointer {
        pointer_type,
        primary: true,
        physical_x: physical.0,
        physical_y: physical.1,
        buttons: PointerButtons::NONE,
        button: None,
        pressure: 1.0,
    });
}

fn set_pointer_time(host: &mut Host, millis: u64) {
    host.windows
        .get_mut(MAIN)
        .expect("main window")
        .test_pointer_time = Some(Duration::from_millis(millis));
}

#[test]
fn a_touch_long_press_fires_from_the_timer_and_suppresses_click() {
    thread_local! {
        static PRESSES: Cell<u32> = const { Cell::new(0) };
        static TAPS: Cell<u32> = const { Cell::new(0) };
        static CLICKS: Cell<u32> = const { Cell::new(0) };
    }
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 240), |_| {
                view! {
                    <view
                        aria:label="probe"
                        style:height={once(px(120.0))}
                        on:longpress={move |_event: &mut GestureEvent| {
                            PRESSES.with(|presses| presses.set(presses.get() + 1));
                        }}
                        on:tap={move |_event: &mut GestureEvent| {
                            TAPS.with(|taps| taps.set(taps.get() + 1));
                        }}
                        on:click={move || CLICKS.with(|clicks| clicks.set(clicks.get() + 1))}
                    >"Probe"</view>
                }
            })?;
            Ok(())
        })
        .expect("declare the probe window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open host");
    host.render().expect("render the probe");

    let lparam = public_label_center(&host, MAIN, "probe");
    let physical = lparam_point(lparam);
    set_test_pointer(&mut host, PointerType::Touch, physical);
    set_pointer_time(&mut host, 1_000);

    pointer_message(&mut host, WM_POINTERDOWN, 9);
    let timer = host
        .windows
        .get(MAIN)
        .and_then(|window| window.pointer_timer)
        .expect("the long-press deadline is scheduled");
    assert_eq!(PRESSES.with(Cell::get), 0);

    set_pointer_time(&mut host, 1_600);
    send_msg(
        &mut host,
        MSG {
            message: WM_TIMER,
            wParam: WPARAM(timer),
            ..Default::default()
        },
    );
    assert_eq!(PRESSES.with(Cell::get), 1, "the timer fires the long press");
    assert_eq!(TAPS.with(Cell::get), 0);

    pointer_message(&mut host, WM_POINTERUP, 9);
    assert_eq!(CLICKS.with(Cell::get), 0, "long press owns the interaction");
    assert_eq!(TAPS.with(Cell::get), 0);
    assert!(host.runtime.next_pointer_deadline().is_none());
}
