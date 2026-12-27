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

#[component]
fn MultiSpinnerOffloadProbe() -> MountResult<MountPlan> {
    use zenui_shadcn::Spinner;

    let shifted = signal(false);
    let eccentric = signal(false);

    css! {
        .pivot-host[data-eccentric="true"] .pivot-target {
            transform-origin: 25% 75%;
        }
    }

    // 按钮行置于旋转图标之前且留足间距，避免偏心 `transform-origin` 保守扫掠盒被后绘展示项遮挡；
    // 图标按非单调尺寸（`size-6, size-4, size-8, size-3`）排列，确保共享图集同时覆盖横向（`padded_x > 0`）
    // 与纵向多架（`padded_y > 0`）分槽。
    view! {
        <view
            class="pivot-host flex flex-col gap-6 bg-background"
            style="width: 640px; height: 360px; padding-left: 140px; padding-top: 12px;"
            data:eccentric={memo(move || if eccentric.get() { "true".to_owned() } else { "false".to_owned() })}
        >
            <view class="flex flex-row gap-2 bg-transparent">
                <button
                    class="px-2 py-1 bg-muted"
                    label="Shift"
                    on:click={move || shifted.set(!shifted.get())}
                >"Shift"</button>
                <button
                    class="px-2 py-1 bg-muted"
                    label="Pivot"
                    on:click={move || eccentric.set(!eccentric.get())}
                >"Pivot"</button>
            </view>
            <view
                class="bg-transparent"
                style:height={memo(move || px(if shifted.get() { 24.0 } else { 104.0 }))}
            />
            <view class="flex flex-row items-center gap-8 bg-transparent">
                <Spinner class="pivot-target size-6 text-primary" aria:label="Primary" />
                <Spinner class="size-4 text-foreground" aria:label="Default" />
                <Spinner class="size-8 text-destructive" aria:label="Destructive" />
                <Spinner class="size-3 text-foreground" aria:label="Small" />
            </view>
        </view>
    }
}

#[test]
fn compositor_offload_multi_spinner_local_pivots_and_in_place_updates() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(640, 360), |_| {
                view! { <MultiSpinnerOffloadProbe /> }
            })?;
            Ok(())
        })
        .expect("declare multi spinner window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open multi spinner host");

    // 预先通过隐藏宿主采样全部三帧场景（初始 / 平移 `-80px` / 偏心 `transform-origin: 25% 75%`）：
    // 1. 即使在无硬件 DX12 的 WARP CI 环境下也能完整验证三帧的离载规划（均保持 4 枚合格，无遮挡退回）；
    // 2. 避免在连续 `sync_stage(..., true)` 之间插入 `host.render()`（隐藏宿主默认 `allow_offload = false`
    //    会清空活跃离载树），确保后续步骤真实命中 `matches_current_exact` 与 `try_update_in_place`。
    host.render().expect("initial frame");
    let s0 = host.scene(MAIN).expect("scene 0").clone();
    let layers0 = s0.compositor_plan().layers();
    assert_eq!(layers0.len(), 4, "all 4 spinners must qualify in s0");

    click_label_in(&mut host, MAIN, "Shift");
    host.render().expect("shifted frame");
    let s1 = host.scene(MAIN).expect("scene 1").clone();
    let layers1 = s1.compositor_plan().layers();
    assert_eq!(layers1.len(), 4, "all 4 spinners must qualify in s1");

    click_label_in(&mut host, MAIN, "Pivot");
    host.render().expect("eccentric pivot frame");
    let s2 = host.scene(MAIN).expect("scene 2").clone();
    let layers2 = s2.compositor_plan().layers();
    assert_eq!(layers2.len(), 4, "all 4 spinners must qualify in s2");

    if host.adapter_is_warp {
        return;
    }

    // 1. 首次挂载（`s0`）：4 枚非单调尺寸图标同时产生横向（`padded_x > 0`）与纵向（`padded_y > 0`）槽位；
    //    每枚局部旋转中心必须满足 `offset_px + local_pivot_px == pivot_phys` 且严格落在自身瓦片矩形内。
    let mut geoms0 = Vec::new();
    with_main(&mut host, |host, window| {
        assert_eq!(window.offload.active_count(), 0);
        let stage = window.offload.sync_stage(
            &host._instance,
            &host.adapter,
            &host.device,
            &host.queue,
            window.dcomp.as_ref(),
            &s0,
            true,
        );
        assert_eq!(window.offload.active_count(), 4);
        assert_eq!(window.offload.in_place_update_count(), 0);
        assert_eq!(stage.omitted_items.len(), 4);
        assert!(stage.dcomp_dirty);
        assert!(stage.needs_fence_sync);
        geoms0 = window.offload.active_layer_geometries();
        if let Some(dcomp) = window.dcomp.as_ref() {
            dcomp.commit()?;
            window.offload.mark_committed();
        }
        Ok(())
    });
    assert_eq!(geoms0.len(), 4);
    assert!(
        geoms0.iter().any(|g| g.tile_rect_px.0 > 0.0),
        "non-monotonic spinner sizes must exercise non-zero horizontal atlas shelf offset (padded_x > 0)"
    );
    assert!(
        geoms0.iter().any(|g| g.tile_rect_px.1 > 0.0),
        "multi-size spinners must exercise non-zero vertical atlas shelf offset (padded_y > 0)"
    );
    for (layer, geom) in layers0.iter().zip(geoms0.iter()) {
        assert_eq!(geom.id, layer.id);
        let offset_px = geom.offset_px;
        let local_pivot_px = geom.local_pivot_px;
        let (tx0, ty0, tx1, ty1) = geom.tile_rect_px;
        let pivot_phys = (
            layer.pivot_world.x * layer.dpi_scale,
            layer.pivot_world.y * layer.dpi_scale,
        );
        assert!(
            (offset_px.0 + local_pivot_px.0 - pivot_phys.0).abs() < 1e-3
                && (offset_px.1 + local_pivot_px.1 - pivot_phys.1).abs() < 1e-3,
            "offset {offset_px:?} + local_pivot {local_pivot_px:?} must equal pivot_phys {pivot_phys:?}"
        );
        assert!(
            offset_px.0.abs() > 80.0 && offset_px.1.abs() > 80.0,
            "test fixture must place spinners far from origin to catch world-vs-local pivot regressions: {offset_px:?}"
        );
        assert!(
            local_pivot_px.0 > tx0
                && local_pivot_px.0 < tx1
                && local_pivot_px.1 > ty0
                && local_pivot_px.1 < ty1,
            "centered local_pivot {local_pivot_px:?} must lie strictly inside its atlas tile rect ({tx0}..{tx1}, {ty0}..{ty1})"
        );
    }

    // 2. 相同场景重复同步（`s0 -> s0`）：`matches_current_exact` 零 COM 写入快路径不得标脏，
    //    且不得递增 `in_place_update_count`。
    with_main(&mut host, |host, window| {
        assert_eq!(window.offload.active_count(), 4);
        let stage = window.offload.sync_stage(
            &host._instance,
            &host.adapter,
            &host.device,
            &host.queue,
            window.dcomp.as_ref(),
            &s0,
            true,
        );
        assert!(!stage.dcomp_dirty);
        assert!(!stage.needs_fence_sync);
        assert_eq!(window.offload.in_place_update_count(), 0);
        assert_eq!(stage.omitted_items.len(), 4);
        Ok(())
    });

    // 3. 连续纯平移同步（`s0 -> s1`，顶部占位 `104px -> 24px`）：命中 `try_update_in_place` 原位更新，
    //    复用全部 COM 视觉与旋转变换对象、`offset_px.1` 偏移 `-80 * dpi_scale`、`local_pivot_px` 严格不变。
    let mut geoms1 = Vec::new();
    with_main(&mut host, |host, window| {
        assert_eq!(window.offload.active_count(), 4);
        let stage = window.offload.sync_stage(
            &host._instance,
            &host.adapter,
            &host.device,
            &host.queue,
            window.dcomp.as_ref(),
            &s1,
            true,
        );
        assert_eq!(window.offload.active_count(), 4);
        assert_eq!(
            window.offload.in_place_update_count(),
            1,
            "pure translation must execute try_update_in_place instead of rebuilding visuals"
        );
        assert!(stage.dcomp_dirty);
        assert!(!stage.needs_fence_sync);
        geoms1 = window.offload.active_layer_geometries();
        if let Some(dcomp) = window.dcomp.as_ref() {
            dcomp.commit()?;
            window.offload.mark_committed();
        }
        Ok(())
    });
    for (i, ((layer, g0), g1)) in layers1
        .iter()
        .zip(geoms0.iter())
        .zip(geoms1.iter())
        .enumerate()
    {
        assert_eq!(
            g1.visual_ptr, g0.visual_ptr,
            "layer {i} must reuse visual COM object"
        );
        assert_eq!(
            g1.transform_ptr, g0.transform_ptr,
            "layer {i} must reuse rotate_transform COM object"
        );
        let (off0, piv0) = (g0.offset_px, g0.local_pivot_px);
        let (off1, piv1) = (g1.offset_px, g1.local_pivot_px);
        let dy_phys = -80.0 * layer.dpi_scale;
        assert!(
            (off1.0 - off0.0).abs() < 1e-3 && (off1.1 - (off0.1 + dy_phys)).abs() < 1e-2,
            "layer {i} offset_px did not shift by {dy_phys}: before={off0:?} after={off1:?}"
        );
        assert!(
            (piv1.0 - piv0.0).abs() < 1e-3 && (piv1.1 - piv0.1).abs() < 1e-3,
            "layer {i} local_pivot_px must remain invariant under pure translation: before={piv0:?} after={piv1:?}"
        );
    }

    // 4. 连续纯枢轴变更同步（`s1 -> s2`，第 1 枚 `size-6` 图标 `transform-origin: 50% 50% -> 25% 75%`）：
    //    `matches_current_exact` 必须感知纯 `local_pivot_px` 变化并命中 `try_update_in_place` 原位更新，
    //    复用 COM 视觉与变换对象、`offset_px` 保持不变、`local_pivot_px` 偏移 `(-6 * dpi, +6 * dpi)`。
    let mut geoms2 = Vec::new();
    with_main(&mut host, |host, window| {
        assert_eq!(window.offload.active_count(), 4);
        let stage = window.offload.sync_stage(
            &host._instance,
            &host.adapter,
            &host.device,
            &host.queue,
            window.dcomp.as_ref(),
            &s2,
            true,
        );
        assert_eq!(window.offload.active_count(), 4);
        assert_eq!(
            window.offload.in_place_update_count(),
            2,
            "pure transform-origin change must pass matches_current_exact check and execute try_update_in_place"
        );
        assert!(stage.dcomp_dirty);
        assert!(!stage.needs_fence_sync);
        geoms2 = window.offload.active_layer_geometries();
        window.offload.clear(window.dcomp.as_ref());
        Ok(())
    });
    for (i, (g1, g2)) in geoms1.iter().zip(geoms2.iter()).enumerate() {
        assert_eq!(
            g2.visual_ptr, g1.visual_ptr,
            "layer {i} must reuse visual COM object"
        );
        assert_eq!(
            g2.transform_ptr, g1.transform_ptr,
            "layer {i} must reuse rotate_transform COM object"
        );
    }
    let dpi = layers2[0].dpi_scale;
    let (off_before, piv_before) = (geoms1[0].offset_px, geoms1[0].local_pivot_px);
    let (off_after, piv_after) = (geoms2[0].offset_px, geoms2[0].local_pivot_px);
    assert!(
        (off_after.0 - off_before.0).abs() < 1e-3 && (off_after.1 - off_before.1).abs() < 1e-3,
        "changing transform-origin must keep offset_px unchanged: before={off_before:?} after={off_after:?}"
    );
    // `size-6` = 24px；`50% -> 25%` 对应 `-6 * dpi`，`50% -> 75%` 对应 `+6 * dpi`。
    assert!(
        (piv_after.0 - (piv_before.0 - 6.0 * dpi)).abs() < 1e-2
            && (piv_after.1 - (piv_before.1 + 6.0 * dpi)).abs() < 1e-2,
        "local_pivot_px must track transform-origin shift: before={piv_before:?} after={piv_after:?} dpi={dpi}"
    );
}
