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
fn disabled_and_closing_windows_cancel_vblank_and_motion_scheduling() {
    let mut host = open_motion_host();
    host.render().expect("initial frame");
    click_label_in(&mut host, MAIN, "Flip");
    host.render().expect("transition frame");
    assert!(
        motion_timer(&host).is_some(),
        "running transition arms motion timer"
    );

    // 1. 窗口禁用（例如待决关闭或模态对话框禁用父窗口）：立即撤销 motion_timer 与 vblank_active。
    with_main(&mut host, |_host, window| {
        window.vblank_active = true;
        window.motion_clock = Some(Instant::now());
        Ok(())
    });
    host.set_native_enabled(MAIN, false)
        .expect("disable window");
    assert!(
        !host.windows[MAIN].vblank_active,
        "disabling window must clear vblank_active"
    );
    assert!(
        host.windows[MAIN].motion_timer.is_none(),
        "disabling window must cancel motion_timer"
    );
    assert!(
        host.windows[MAIN].motion_clock.is_none(),
        "disabling window must clear motion_clock"
    );

    // 禁用期间即便再触发 VBLANK 也不得重排动画或重新激活 vblank_active。
    with_main(&mut host, |_host, window| {
        window.vblank_active = true;
        Ok(())
    });
    host.handle_vblank_tick();
    assert!(
        !host.windows[MAIN].vblank_active,
        "handle_vblank_tick must clear vblank_active for disabled window"
    );
    assert!(
        host.windows[MAIN].motion_timer.is_none(),
        "handle_vblank_tick must not re-arm motion_timer for disabled window"
    );

    // 2. 重新启用后若进入 close_requested，VBLANK 同样必须立即撤回且不重排。
    host.set_native_enabled(MAIN, true).expect("enable window");
    with_main(&mut host, |_host, window| {
        window.close_requested = true;
        window.vblank_active = true;
        window.motion_clock = Some(Instant::now());
        Ok(())
    });
    host.handle_vblank_tick();
    assert!(
        !host.windows[MAIN].vblank_active,
        "handle_vblank_tick must clear vblank_active when close_requested"
    );
    assert!(
        host.windows[MAIN].motion_clock.is_none(),
        "handle_vblank_tick must clear motion_clock when close_requested"
    );
}

#[test]
fn pointer_update_coalescing_preserves_flags_and_canceled_transitions() {
    use crate::host::window::try_coalesce_message;

    let hwnd = HWND(0x1234 as *mut c_void);
    let make_msg = |wparam: usize, x: i16, y: i16| MSG {
        hwnd,
        message: WM_POINTERUPDATE,
        wParam: WPARAM(wparam),
        lParam: LPARAM(((y as u16 as isize) << 16) | (x as u16 as isize)),
        time: 100,
        pt: POINT { x: 1, y: 2 },
    };

    // 1. 相同 pointer_id 与 HIWORD 标志且未置位 CANCELED：允许合并到最新坐标。
    let mut a = make_msg((0x0010 << 16) | 7, 10, 20);
    let b = make_msg((0x0010 << 16) | 7, 30, 40);
    assert!(try_coalesce_message(&mut a, &b));
    assert_eq!(a.lParam, b.lParam);

    // 2. 同 pointer_id 但 HIWORD 接触/按键标志变化：禁止合并。
    let mut c = make_msg((0x0010 << 16) | 7, 10, 20);
    let d = make_msg((0x0014 << 16) | 7, 30, 40);
    assert!(!try_coalesce_message(&mut c, &d));

    // 3. 置位 POINTER_MESSAGE_FLAG_CANCELED（0x8000）：禁止合并。
    let mut e = make_msg((0x8010 << 16) | 7, 10, 20);
    let f = make_msg((0x8010 << 16) | 7, 30, 40);
    assert!(!try_coalesce_message(&mut e, &f));
}

#[test]
fn deferred_vblank_guard_releases_pacer_pending_on_early_exit() {
    use crate::host::window::DeferredVBlankGuard;

    let mut host = open_motion_host();
    host.render().expect("initial frame");
    let hwnd = host.windows[MAIN].hwnd();
    host.vblank.set_pending_for_test(true);
    assert!(host.vblank.is_pending_for_test());

    // 模拟 run_loop 停放 VBLANK 后因 after_dispatch 早退（Err 或会话结束）丢弃守卫：
    // 析构必须释放 VBlankPacer.pending，避免后续 run() 永久挂死节拍器。
    {
        let mut guard = DeferredVBlankGuard::new(&raw mut host);
        guard.park(MSG {
            hwnd,
            message: host_message::VBLANK,
            ..Default::default()
        });
    }
    assert!(
        !host.vblank.is_pending_for_test(),
        "dropping parked DeferredVBlankGuard on early return must clear VBlankPacer.pending"
    );

    // 正常 take() 后析构不得提前清除 pending（留给 handle_vblank_tick 末尾 observed()）。
    host.vblank.set_pending_for_test(true);
    {
        let mut guard = DeferredVBlankGuard::new(&raw mut host);
        guard.park(MSG {
            hwnd,
            message: host_message::VBLANK,
            ..Default::default()
        });
        assert!(guard.take().is_some());
    }
    assert!(
        host.vblank.is_pending_for_test(),
        "taken DeferredVBlankGuard must leave pending intact until handle_vblank_tick finishes"
    );
    host.vblank.observed();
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

#[test]
fn on_demand_caret_blink_timer_only_arms_for_focused_text_input() {
    let mut host = open_motion_host();
    host.render().expect("initial button frame");
    assert!(
        host.windows[MAIN].blink_timer.is_none(),
        "non-editable focused page must keep caret blink timer disarmed (0 Hz idle)"
    );

    let mut rt = Runtime::new();
    rt.declare_windows(|catalog| {
        catalog.window(WindowSpec::new(MAIN).primary().sized(240, 120), |_| {
            let value = signal(String::from("abc"));
            view! {
                <view class="p-4 bg-background">
                    <text-input
                        aria:label="Edit box"
                        value={value}
                    />
                </view>
            }
        })?;
        Ok(())
    })
    .expect("declare edit window");
    let mut edit_host = Host::open(rt, HostConfig::hidden()).expect("open edit host");
    edit_host.render().expect("unfocused frame");
    assert!(
        edit_host.windows[MAIN].blink_timer.is_none(),
        "unfocused text-input must not arm caret blink timer"
    );

    let input_id = edit_host
        .scene(MAIN)
        .expect("scene")
        .elements()
        .iter()
        .find(|el| el.visual() == zenui_render::Visual::TextInput)
        .expect("text input element")
        .id();
    edit_host
        .runtime
        .focus_node(input_id)
        .expect("focus text input");
    edit_host.render().expect("focused frame");
    assert!(
        edit_host.windows[MAIN].blink_timer.is_some(),
        "focused editable text-input must arm caret blink timer"
    );

    edit_host.runtime.blur().expect("blur");
    edit_host.render().expect("blurred frame");
    assert!(
        edit_host.windows[MAIN].blink_timer.is_none(),
        "blurring text-input must disarm caret blink timer"
    );
}

#[test]
fn compositor_offload_stage_and_clear_lifecycle_preserves_readback() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(200, 140), |_| {
                view! {
                    <view class="w-full h-full flex items-center justify-center bg-background">
                        <icon name="loader-2" class="size-6 animate-spin text-foreground" />
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("declare spin window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open spin host");
    host.render().expect("initial frame");

    // 隐藏宿主默认不启用 DComp 离载，因此自动回退常规动画路径。
    assert_eq!(host.windows[MAIN].offload.active_count(), 0);
    let scene = host.scene(MAIN).expect("scene").clone();
    assert_eq!(scene.compositor_plan().layers().len(), 1);

    // 硬件 DX12 环境下显式驱动一次离载挂载、纯移动保持、非模态缩放原子卸载与清理生命周期。
    if !host.adapter_is_warp {
        let hwnd = host.windows[MAIN].hwnd();
        with_main(&mut host, |host, window| {
            let stage = window.offload.sync_stage(
                &host._instance,
                &host.adapter,
                &host.device,
                &host.queue,
                window.dcomp.as_ref(),
                &scene,
                true,
            );
            assert_eq!(window.offload.active_count(), 1);
            assert_eq!(stage.omitted_items.len(), 1);
            assert_eq!(scene.cpu_frame_delay(window.offload.realized_ids()), None);
            if let Some(dcomp) = window.dcomp.as_ref() {
                dcomp.commit()?;
                window.offload.mark_committed();
            }
            Ok(())
        });

        // 1. 纯标题栏移动（`WM_ENTERSIZEMOVE` 不伴随 `WM_NCCALCSIZE`）：不得提前卸载 DComp 图层导致闪烁空白。
        host.set_in_size_move(hwnd, true);
        assert_eq!(
            host.windows[MAIN].offload.active_count(),
            1,
            "entering size-move for pure window move must keep DComp offload attached"
        );
        host.set_in_size_move(hwnd, false);

        // 2. 非模态尺寸变化（最大化/贴靠/程序化缩放的 `stage_resize_frame`）：
        //    Phase 1 必须原子暂存清空离载图层并恢复主交换链绘制，避免旧视觉残留与静帧双绘。
        with_main(&mut host, |host, window| {
            host.stage_resize_frame(window, 240, 160, 96)?;
            assert_eq!(window.offload.active_count(), 0);
            assert!(window.offload.realized_ids().is_empty());
            let staged = window
                .staged_resize_frame
                .as_ref()
                .expect("staged resize frame");
            assert!(staged.dcomp_force_commit);
            assert!(
                staged
                    .scene
                    .cpu_frame_delay(window.offload.realized_ids())
                    .is_some()
            );
            window.staged_resize_frame = None;
            window.offload.clear(window.dcomp.as_ref());
            Ok(())
        });
    }

    // 离屏读回始终渲染完整场景，不受 DComp 省略影响。
    let frame = host.read_frame(MAIN).expect("readback frame");
    assert!(frame.width() > 0 && frame.height() > 0);
}
