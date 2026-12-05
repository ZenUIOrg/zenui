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

#[test]
fn a_touch_long_press_fires_from_the_timer_and_suppresses_click() {
    thread_local! {
        static PRESSES: Cell<u32> = const { Cell::new(0) };
        static TAPS: Cell<u32> = const { Cell::new(0) };
        static CLICKS: Cell<u32> = const { Cell::new(0) };
    }
    // 生产宿主不再注入指针时间；用 headless 假时钟驱动同一套 runtime 采样。
    let clock = zenui_runtime::FakeClock::new();
    let mut runtime = Runtime::with_clock(clock.clone());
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
    clock.set(Duration::from_millis(1_000));

    let revision = host.runtime.schedule_revision();
    pointer_message(&mut host, WM_POINTERDOWN, 9);
    assert!(
        host.runtime.schedule_revision() > revision,
        "touch down must advance the schedule revision so the host re-arms"
    );
    assert_eq!(
        host.runtime.next_timeout().next_timeout(),
        Some(Duration::from_millis(500)),
        "the runtime publishes the long-press remainder"
    );
    assert_eq!(PRESSES.with(Cell::get), 0);
    host.sync_deadline_timer()
        .expect("arm the unique deadline timer");
    assert_eq!(
        host.deadline_target,
        host.hwnd(MAIN),
        "the single deadline timer rides on the live window"
    );
    assert_eq!(host.deadline_revision, host.runtime.schedule_revision());

    clock.set(Duration::from_millis(1_600));
    send_msg(
        &mut host,
        MSG {
            message: WM_TIMER,
            wParam: WPARAM(crate::host::window::DEADLINE_TIMER),
            ..Default::default()
        },
    );
    assert_eq!(PRESSES.with(Cell::get), 1, "the timer fires the long press");
    assert_eq!(TAPS.with(Cell::get), 0);

    // 迟到的重复 WM_TIMER 只触发重新核对，不重放已消费的到期项。
    send_msg(
        &mut host,
        MSG {
            message: WM_TIMER,
            wParam: WPARAM(crate::host::window::DEADLINE_TIMER),
            ..Default::default()
        },
    );
    assert_eq!(PRESSES.with(Cell::get), 1, "a duplicate wake is inert");

    pointer_message(&mut host, WM_POINTERUP, 9);
    assert_eq!(CLICKS.with(Cell::get), 0, "long press owns the interaction");
    assert_eq!(TAPS.with(Cell::get), 0);
    assert!(host.runtime.next_timeout().next_timeout().is_none());
}

#[test]
fn releasing_before_the_deadline_retires_the_armed_timer() {
    thread_local! {
        static PRESSES: Cell<u32> = const { Cell::new(0) };
    }
    let clock = zenui_runtime::FakeClock::new();
    let mut runtime = Runtime::with_clock(clock.clone());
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
    clock.set(Duration::from_millis(1_000));
    pointer_message(&mut host, WM_POINTERDOWN, 9);
    host.sync_deadline_timer().expect("arm the deadline");
    assert_eq!(host.deadline_target, host.hwnd(MAIN));

    clock.set(Duration::from_millis(1_100));
    pointer_message(&mut host, WM_POINTERUP, 9);
    host.sync_deadline_timer()
        .expect("retire the cancelled deadline");
    assert!(
        host.runtime.next_timeout().next_timeout().is_none(),
        "releasing before the deadline removes it"
    );
    send_msg(
        &mut host,
        MSG {
            message: WM_TIMER,
            wParam: WPARAM(crate::host::window::DEADLINE_TIMER),
            ..Default::default()
        },
    );
    assert_eq!(PRESSES.with(Cell::get), 0, "the stale wake is inert");
}

#[test]
fn the_deadline_timer_target_migrates_to_a_living_window() {
    let clock = zenui_runtime::FakeClock::new();
    let mut runtime = Runtime::with_clock(clock.clone());
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 240), |_| {
                view! { <text>"main"</text> }
            })?;
            catalog.window(WindowSpec::new("second").sized(200, 120), |_| {
                view! { <text>"second"</text> }
            })?;
            Ok(())
        })
        .expect("declare two windows");
    let scope = runtime.task_scope();
    let task = runtime
        .spawn_task_after(scope, Duration::from_secs(30), |_| ())
        .expect("schedule an application task");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open host");
    host.show("second").expect("show the second window");
    host.render().expect("render both windows");
    host.sync_deadline_timer().expect("arm the deadline");
    assert_eq!(
        host.deadline_target,
        host.hwnd(MAIN),
        "the timer starts on the primary window"
    );
    assert_eq!(
        host.runtime.next_timeout().next_timeout(),
        Some(Duration::from_secs(30))
    );

    host.close(MAIN).expect("close the timer target");
    host.sync_deadline_timer()
        .expect("migrate the deadline timer");
    assert_eq!(
        host.deadline_target,
        host.hwnd("second"),
        "the single timer moves to the surviving window"
    );
    assert_eq!(
        host.runtime.next_timeout().next_timeout(),
        Some(Duration::from_secs(30)),
        "the application deadline survives the window close"
    );

    clock.set(Duration::from_secs(30));
    host.deadline_timer_fired();
    assert_ne!(
        host.runtime.task_status(task),
        Some(TaskStatus::Scheduled),
        "the migrated wake starts the scheduled task"
    );
    host.runtime.settle_tasks().expect("deliver the task");
}

#[test]
fn a_deadline_query_fault_becomes_a_typed_host_diagnostic() {
    struct Failing;
    impl DeadlineSource for Failing {
        fn next_timeout(&mut self) -> Result<Option<Duration>, DeadlineSourceError> {
            Err(DeadlineSourceError::failed("probe query", "synthetic"))
        }
        fn prepare(&mut self) -> Result<Option<PreparedDeadlines>, DeadlineSourceError> {
            Err(DeadlineSourceError::failed("probe prepare", "synthetic"))
        }
        fn execute_next(&mut self) -> Result<bool, DeadlineSourceError> {
            Err(DeadlineSourceError::failed("probe execute", "synthetic"))
        }
    }

    let mut runtime = Runtime::with_clock(zenui_runtime::FakeClock::new());
    let owner = runtime.app_owner();
    runtime
        .register_deadline_source(owner, Failing)
        .expect("register the failing source");
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 240), |_| {
                view! { <text>"main"</text> }
            })?;
            Ok(())
        })
        .expect("declare the window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open host");
    let diagnostics = host.take_diagnostics();
    assert!(
        diagnostics.iter().any(|diagnostic| matches!(
            diagnostic.runtime(),
            Some(RuntimeDiagnostic::DeadlineFault(fault))
                if fault.phase() == DeadlinePhase::Query
                    && matches!(fault.source(), DeadlineSourceId::Registered { .. })
        )),
        "the query fault is attributed and typed: {diagnostics:?}"
    );
    assert!(host.runtime.next_timeout().next_timeout().is_none());
}

#[test]
fn a_resident_session_moves_the_deadline_timer_to_the_tray() {
    let clock = zenui_runtime::FakeClock::new();
    let mut runtime = Runtime::with_clock(clock.clone());
    runtime
        .declare_session(SessionPolicy::StayResident)
        .expect("declare the resident session");
    runtime
        .declare_tray(TraySpec::new("ZenUI tray"))
        .expect("declare the tray");
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 240), |_| {
                view! { <text>"main"</text> }
            })?;
            Ok(())
        })
        .expect("declare the window");
    let scope = runtime.task_scope();
    let task = runtime
        .spawn_task_after(scope, Duration::from_secs(30), |_| ())
        .expect("schedule an application task");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the resident host");
    host.render().expect("render the window");
    host.sync_deadline_timer().expect("arm the deadline");
    assert_eq!(host.deadline_target, host.hwnd(MAIN));
    let tray = host
        .tray
        .as_ref()
        .expect("a declared tray has a message window")
        .window
        .hwnd;

    host.close(MAIN).expect("close the last window");
    assert!(
        host.session_running(),
        "a resident session outlives its last window"
    );
    host.sync_deadline_timer()
        .expect("migrate the deadline timer to the tray");
    assert_eq!(
        host.deadline_target,
        Some(tray),
        "zero windows still have the tray message target"
    );
    assert_eq!(
        host.runtime.next_timeout().next_timeout(),
        Some(Duration::from_secs(30))
    );

    clock.set(Duration::from_secs(30));
    host.deadline_timer_fired();
    assert_ne!(
        host.runtime.task_status(task),
        Some(TaskStatus::Scheduled),
        "the tray-hosted wake starts the scheduled task"
    );
    host.runtime.settle_tasks().expect("deliver the task");
}
