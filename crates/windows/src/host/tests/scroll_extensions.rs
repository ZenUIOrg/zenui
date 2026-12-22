//! Windows 宿主滚动扩展回归测试：
//! 逐轴 `overscroll-behavior` 滚轮链阻断、`scroll-snap-{type,align,stop}` 滚轮/键盘/拖动松手吸附，
//! 以及 `scroll-behavior: smooth` 与 `motion_timer` / `reduced_motion` 联动。

use super::support::*;
use super::*;

fn labelled(host: &Host, label: &str) -> NodeId {
    host.runtime
        .presentation()
        .expect("snapshot")
        .find_label(label)
        .unwrap_or_else(|| panic!("no element labelled {label:?}"))
        .id()
}

fn container_offset(host: &Host, node: NodeId) -> ScrollOffset {
    host.windows[MAIN]
        .container_offsets
        .get(&node)
        .copied()
        .unwrap_or(ScrollOffset::ZERO)
}

fn tick_motion_timer(host: &mut Host, timer: usize) {
    send_msg_in(
        host,
        MAIN,
        MSG {
            message: WM_TIMER,
            wParam: WPARAM(timer),
            ..Default::default()
        },
    );
}

#[component]
fn OverscrollHost() -> MountResult<MountPlan> {
    view! {
        <view
            aria:label="outer"
            style="position: relative; width: 240px; height: 200px; overflow: auto"
        >
            <view style="width: 600px; height: 600px" />
            <view
                aria:label="inner"
                style="position: absolute; left: 0px; top: 0px; width: 160px; height: 120px; overflow: auto; overscroll-behavior-y: contain"
            >
                <view style="width: 400px; height: 400px" />
            </view>
        </view>
    }
}

#[test]
fn overscroll_behavior_blocks_vertical_wheel_chain_while_preserving_horizontal_chain() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 240), |_| {
                view! { <OverscrollHost /> }
            })?;
            Ok(())
        })
        .expect("declare");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open");
    host.render().expect("first render");

    let outer = labelled(&host, "outer");
    let inner = labelled(&host, "inner");
    let point = Point::new(40.0, 40.0);

    // Move inner to its bottom & right boundaries.
    let inner_max = host
        .scene(MAIN)
        .expect("scene")
        .scroll_container(Some(inner))
        .expect("inner")
        .max_offset();
    with_main(&mut host, |_, window| {
        window.container_offsets.insert(inner, inner_max);
        window.wheel = wheel(WheelLines::Lines(3));
        Ok(())
    });
    host.render().expect("render at max");

    // Vertical wheel at bottom boundary MUST NOT chain to outer because `overscroll-behavior-y: contain`.
    with_main(&mut host, |host, window| {
        host.apply_wheel_delta(window, point, -120)
    });
    host.render().expect("after vertical wheel");
    assert_eq!(container_offset(&host, inner).y(), inner_max.y());
    assert_eq!(
        container_offset(&host, outer).y(),
        0,
        "overscroll-behavior-y: contain blocks vertical chaining to outer"
    );
    assert_eq!(host.windows[MAIN].scroll_offset, 0);

    // Horizontal wheel at right boundary MUST still chain to outer (`overscroll-behavior-x` is `auto`).
    with_main(&mut host, |host, window| {
        window.wheel = wheel(WheelLines::Lines(3));
        host.apply_horizontal_wheel_delta(window, point, 120)
    });
    host.render().expect("after horizontal wheel");
    assert!(
        container_offset(&host, outer).x() > 0,
        "horizontal chaining remains active when only overscroll-behavior-y is contain"
    );
}

#[component]
fn SnapHost() -> MountResult<MountPlan> {
    view! {
        <view
            aria:label="outer"
            style="width: 260px; height: 220px; overflow-y: auto"
        >
            <view
                aria:label="snapper"
                style="width: 200px; height: 200px; overflow-y: auto; scroll-snap-type: y mandatory"
            >
                <view style="width: 180px; height: 200px; scroll-snap-align: start" />
                <view style="width: 180px; height: 200px; scroll-snap-align: start; scroll-snap-stop: always">
                    <button aria:label="focus-btn" on:click={move || {}}>"Slide 1"</button>
                </view>
                <view style="width: 180px; height: 200px; scroll-snap-align: start" />
            </view>
            <view style="width: 200px; height: 400px" />
        </view>
    }
}

#[test]
fn scroll_snap_wheel_stop_always_keys_and_drag_release() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 260), |_| {
                view! { <SnapHost /> }
            })?;
            Ok(())
        })
        .expect("declare");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open");
    host.render().expect("first render");

    let outer = labelled(&host, "outer");
    let snapper = labelled(&host, "snapper");
    let point = Point::new(40.0, 40.0);

    // 1. Single wheel notch (+72px) advances to slide 1 (y=200) without leaking negative remainder to outer.
    with_main(&mut host, |host, window| {
        window.wheel = wheel(WheelLines::Lines(3));
        host.apply_wheel_delta(window, point, -120)
    });
    host.render().expect("after notch 1");
    assert_eq!(container_offset(&host, snapper), ScrollOffset::new(0, 200));
    assert_eq!(container_offset(&host, outer), ScrollOffset::ZERO);

    // 2. Scroll back to 0, then large wheel delta (-1200 = +720px) MUST stop at 200 (`scroll-snap-stop: always`).
    with_main(&mut host, |host, window| {
        host.scroll_container_to(window, Some(snapper), ScrollOffset::ZERO);
        Ok(())
    });
    host.render().expect("back at 0");
    with_main(&mut host, |host, window| {
        window.wheel = wheel(WheelLines::Lines(3));
        host.apply_wheel_delta(window, point, -1200)
    });
    host.render().expect("after big wheel");
    assert_eq!(
        container_offset(&host, snapper),
        ScrollOffset::new(0, 200),
        "scroll-snap-stop: always prevents skipping over slide 1"
    );

    // 3. Focus button inside slide 1 (visible at y=200): VK_END jumps to 400 (Endpoint), VK_HOME returns to 0.
    let focus_btn = labelled(&host, "focus-btn");
    click_label_in(&mut host, MAIN, "focus-btn");
    host.render().expect("focused");
    assert_eq!(
        host.runtime.presentation().expect("snap").focus(),
        Some(focus_btn),
        "focus button inside snapper must hold focus before VK_END/VK_HOME"
    );
    with_main(&mut host, |host, window| host.scroll_by_key(window, VK_END));
    host.render().expect("after VK_END");
    assert_eq!(container_offset(&host, snapper), ScrollOffset::new(0, 400));
    with_main(&mut host, |host, window| {
        host.scroll_by_key(window, VK_HOME)
    });
    host.render().expect("after VK_HOME");
    assert_eq!(container_offset(&host, snapper), ScrollOffset::ZERO);

    // 4. Drag scrollbar thumb to ~150 stays free while dragging, then snaps to 200 on release!
    let bar = host
        .scene(MAIN)
        .expect("scene")
        .scrollbars()
        .iter()
        .copied()
        .find(|b| b.container() == Some(snapper) && b.axis() == ScrollAxis::Vertical)
        .expect("vertical scrollbar");
    let thumb_start = Point::new(bar.thumb().x + 2.0, bar.thumb().y + 2.0);
    let drag_travel = bar.track().height - bar.thumb().height;
    let mid_y = thumb_start.y + drag_travel * (150.0 / 400.0);
    with_main(&mut host, |host, window| {
        host.scrollbar_pressed(window, bar, thumb_start)?;
        host.drag_scrollbar(window, Point::new(thumb_start.x, mid_y))
    });
    host.render().expect("during drag");
    let during = container_offset(&host, snapper).y();
    assert!(
        (during - 150).abs() <= 4,
        "thumb drag tracks pointer directly before release: {during}"
    );
    with_main(&mut host, |host, window| {
        assert!(host.end_scrollbar_drag(window));
        Ok(())
    });
    host.render().expect("after drag release");
    assert_eq!(
        container_offset(&host, snapper),
        ScrollOffset::new(0, 200),
        "releasing scrollbar thumb snaps to nearest mandatory snap point"
    );
}

#[component]
fn SmoothScrollHost() -> MountResult<MountPlan> {
    let scroller = element_ref();
    view! {
        <view>
            <button
                aria:label="go-smooth"
                on:click={move || {
                    let _ = scroller.scroll_to(0, 1200);
                }}
            >"Go"</button>
            <view
                ref={scroller}
                aria:label="smooth-box"
                style="width: 180px; height: 120px; overflow-y: auto; scroll-behavior: smooth"
            >
                <view style="width: 160px; height: 1600px" />
            </view>
        </view>
    }
}

fn open_smooth_host(reduced_motion: bool) -> Host {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(260, 220), |_| {
                view! { <SmoothScrollHost /> }
            })?;
            Ok(())
        })
        .expect("declare");
    let prefs = SystemPreferences::default().with_reduced_motion(reduced_motion);
    let mut host =
        Host::open(runtime, HostConfig::hidden().with_system_preferences(prefs)).expect("open");
    host.render().expect("initial render");
    host
}

#[test]
fn scroll_behavior_smooth_schedules_motion_timer_and_settles_cleanly() {
    let mut host = open_smooth_host(false);
    let box_id = labelled(&host, "smooth-box");
    assert!(host.windows[MAIN].motion_timer.is_none());

    click_label_in(&mut host, MAIN, "go-smooth");
    host.render().expect("frame after scroll_to");
    let timer = host.windows[MAIN]
        .motion_timer
        .expect("smooth scroll must schedule MOTION_TIMER");
    let before = container_offset(&host, box_id).y();
    assert!(
        before < 1200,
        "smooth scroll must not jump directly to target: {before}"
    );

    std::thread::sleep(Duration::from_millis(25));
    tick_motion_timer(&mut host, timer);
    let mid = container_offset(&host, box_id).y();
    assert!(
        mid > before && mid < 1200,
        "smooth scroll must advance monotonically through intermediate offsets: {before} -> {mid}"
    );
    let timer = host.windows[MAIN]
        .motion_timer
        .expect("smooth scroll still animating");

    std::thread::sleep(Duration::from_millis(450));
    tick_motion_timer(&mut host, timer);
    assert_eq!(container_offset(&host, box_id), ScrollOffset::new(0, 1200));
    assert!(
        host.windows[MAIN].motion_timer.is_none(),
        "settled smooth scroll must stop MOTION_TIMER"
    );
}

#[test]
fn scroll_behavior_smooth_snaps_instantly_under_reduced_motion() {
    let mut host = open_smooth_host(true);
    let box_id = labelled(&host, "smooth-box");

    click_label_in(&mut host, MAIN, "go-smooth");
    host.render().expect("render with reduced_motion");
    assert_eq!(
        container_offset(&host, box_id),
        ScrollOffset::new(0, 1200),
        "reduced_motion must bypass smooth scroll animation and land immediately"
    );
    assert!(
        host.windows[MAIN].motion_timer.is_none(),
        "reduced_motion must not schedule MOTION_TIMER"
    );
}
