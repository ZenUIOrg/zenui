//! 动画帧调度：宿主按场景报告推进时钟并安排下一帧。
//!
//! 场景自己报告 `is_animating` 与 `frame_delay`；宿主只在有活动动画时安排
//! 定时器，空闲窗口因此不产生持续重绘。

use super::support::*;
use super::*;

#[component]
fn FlipProbe() -> MountResult<MountPlan> {
    let on = signal(false);
    view! {
        <button
            class="px-2 py-1 bg-muted aria-pressed:bg-primary transition duration-150"
            label="Flip"
            pressed={memo(move || on.get())}
            on:click={move || on.set(!on.get())}
        >"Flip"</button>
    }
}

fn open_motion_host() -> Host {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(120, 120), |_| {
                view! { <FlipProbe /> }
            })?;
            Ok(())
        })
        .expect("declare the motion window");
    Host::open(runtime, HostConfig::hidden()).expect("open the motion host")
}

fn motion_timer(host: &Host) -> Option<usize> {
    host.windows[MAIN].motion_timer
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

#[test]
fn a_transition_schedules_frames_until_it_settles() {
    let mut host = open_motion_host();
    host.render().expect("the first frame");
    assert!(
        motion_timer(&host).is_none(),
        "the first build has no transition to schedule"
    );

    click_label_in(&mut host, MAIN, "Flip");
    host.render().expect("the frame after the flip");
    let timer = motion_timer(&host).expect("a running transition schedules the next frame");
    let before = host.windows[MAIN].scene_cache.ticker().now_millis();

    // 时钟按真实经过时间推进；等待一帧间隔，确保这次 tick 有可观察的增量。
    std::thread::sleep(Duration::from_millis(20));
    tick_motion_timer(&mut host, timer);
    let after = host.windows[MAIN].scene_cache.ticker().now_millis();
    assert!(after > before, "a motion frame advances the scene clock");
    assert!(
        motion_timer(&host).is_some(),
        "the transition still runs after one frame"
    );

    std::thread::sleep(Duration::from_millis(400));
    let timer = motion_timer(&host).expect("the transition is still scheduled");
    tick_motion_timer(&mut host, timer);
    assert!(
        motion_timer(&host).is_none(),
        "a settled scene schedules no further frames"
    );
}

#[test]
fn an_idle_window_keeps_no_motion_timer() {
    let mut host = open_motion_host();
    host.render().expect("the first frame");
    assert!(motion_timer(&host).is_none());

    // 没有样式变化时反复重绘不会留下动画定时器，窗口不产生持续重绘。
    for _ in 0..3 {
        host.render().expect("an idle frame");
    }
    assert!(
        motion_timer(&host).is_none(),
        "idle frames never schedule animation frames"
    );
}
