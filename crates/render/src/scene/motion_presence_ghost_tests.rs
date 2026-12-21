#![allow(unused_braces)]

use std::time::Duration;

use super::super::SceneCache;
use super::tests::{label_id, world_rect_of, world_rect_opt};
use super::*;
use zenui::prelude::*;

#[test]
fn overlay_exit_ghost_preserves_placement_caps_transform_origin_and_fixed_cb() {
    #[component]
    fn OverlayParityApp() -> MountResult<MountPlan> {
        let open_caps = signal(true);
        let open_scale = signal(true);
        let open_fixed = signal(true);
        css! {
            .clamp-pop {
                width: 100px; height: 150px; display: flex;
                align-items: center; justify-content: center;
                opacity: 1; transition: opacity 200ms linear;
                background-color: rgb(255, 0, 0);
            }
            .clamp-pop[data-ending-style] { opacity: 0; }
            .flip-pop {
                opacity: 1; transition: opacity 200ms linear;
                background-color: rgb(0, 255, 0);
            }
            .flip-pop[data-ending-style] { opacity: 0; }
            .wide-pop {
                opacity: 1; transition: opacity 200ms linear;
                background-color: rgb(0, 0, 255);
            }
            .wide-pop[data-ending-style] { opacity: 0; }
            .scale-pop {
                width: 100px; height: 40px; opacity: 1; transform: scale(1);
                transition: opacity 200ms linear, transform 200ms linear;
                background-color: rgb(120, 40, 200);
            }
            @starting-style { .scale-pop { opacity: 0; transform: scale(0.5); } }
            .scale-pop[data-ending-style] { opacity: 0; transform: scale(0.5); }
            .tr-win {
                transform: translateY(0px); opacity: 1;
                transition: transform 200ms linear, opacity 200ms linear;
            }
            .tr-win[data-ending-style] { transform: translateY(100px); opacity: 0; }
            .plain-anchored {
                width: 80px; height: 40px; opacity: 1;
                transition: opacity 200ms linear;
                background-color: rgb(40, 120, 40);
            }
            .plain-anchored[data-ending-style] { opacity: 0; }
        }
        view! {
            <view style="position: relative; width: 320px; height: 400px">
                <button aria:label="ToggleCaps" on:click={move || open_caps.set(!open_caps.get())}>"c"</button>
                <button aria:label="ToggleScale" on:click={move || open_scale.set(!open_scale.get())}>"s"</button>
                <button aria:label="ToggleFixed" on:click={move || open_fixed.set(!open_fixed.get())}>"f"</button>
                // 1. collision="clamp" 主轴余量截断（320x400 视口，anchor-y=300 => available_main=92px < 150px）
                <overlay aria:label="ClampOv" open={open_caps} anchor-x="160" anchor-y="300"
                         side="bottom" align="start" collision="clamp" class="clamp-pop">
                    <view aria:label="ClampChild" style="width: 40px; height: 20px; background-color: rgb(255, 255, 0)" />
                </overlay>
                // 2. collision="flip" 翻转至上侧后仍受上侧余量截断（anchor-y=250 => top available_main=242px < 300px）
                <overlay aria:label="FlipOv" open={open_caps} anchor-x="20" anchor-y="250"
                         side="bottom" align="start" collision="flip" class="flip-pop">
                    <view style="width: 120px; height: 300px" />
                </overlay>
                // 3. 无锚点静浮层：宽度受 viewport - 2 * collision_padding = 304px 截断
                <overlay aria:label="StaticWideOv" open={open_caps} class="wide-pop">
                    <view style="width: 400px; height: 20px" />
                </overlay>
                // 4. collision="none" 锚定浮层：不截断，保持 400px
                <overlay aria:label="IgnoreWideOv" open={open_caps} anchor-x="0" anchor-y="10"
                         side="bottom" align="start" collision="none" class="wide-pop">
                    <view style="width: 400px; height: 20px" />
                </overlay>
                // 5. 锚定缩放浮层：变换原点必须锁定在 (0, 0)（底边起点），退场与入场中途关闭均不瞬移
                <overlay aria:label="ScaleOv" open={open_scale} anchor-x="140" anchor-y="100"
                         side="bottom" align="start" class="scale-pop" />
                // 6a. 带 transform 的 window-frame 退出浮层：`position: fixed` 子元素必须跟随 translateY 移动
                <overlay aria:label="TrWinOv" frame="window" open={open_fixed} class="tr-win">
                    <view aria:label="TrFixedChild"
                          style="position: fixed; left: 10px; top: 20px; width: 30px; height: 30px; background-color: rgb(255, 0, 255)" />
                </overlay>
                // 6b. 无 transform 的锚定退出浮层：`position: fixed` 子元素必须仍锚定于视口 (10, 20)，不被浮层原点偏移
                <overlay aria:label="PlainAnchoredOv" open={open_fixed} anchor-x="100" anchor-y="120"
                         side="bottom" align="start" class="plain-anchored">
                    <view aria:label="PlainFixedChild"
                          style="position: fixed; left: 10px; top: 20px; width: 30px; height: 30px; background-color: rgb(0, 255, 255)" />
                </overlay>
            </view>
        }
    }

    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| view! { <OverlayParityApp /> })
        .expect("mount");
    let vp = Viewport::new(320.0, 400.0, 1.0).unwrap();
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();
    let mut cache = SceneCache::new();

    let snap0 = runtime.presentation().expect("snap0");
    let clamp_id = label_id(&snap0, "ClampOv");
    let clamp_child_id = label_id(&snap0, "ClampChild");
    let flip_id = label_id(&snap0, "FlipOv");
    let static_wide_id = label_id(&snap0, "StaticWideOv");
    let ignore_wide_id = label_id(&snap0, "IgnoreWideOv");
    let scale_id = label_id(&snap0, "ScaleOv");
    let tr_fixed_id = label_id(&snap0, "TrFixedChild");
    let plain_fixed_id = label_id(&snap0, "PlainFixedChild");

    let s_live0 = Scene::build_cached(&snap0, vp, &env, &paths, &mut cache).expect("live0");
    let live_clamp_r = s_live0.node(clamp_id).unwrap().rect();
    let live_clamp_child_y = world_rect_of(&s_live0, clamp_child_id).y;
    let live_flip_r = s_live0.node(flip_id).unwrap().rect();
    let live_static_w = s_live0.node(static_wide_id).unwrap().rect().width;
    let live_ignore_w = s_live0.node(ignore_wide_id).unwrap().rect().width;
    assert!((live_clamp_r.height - 92.0).abs() < 0.5, "{live_clamp_r:?}");
    assert!((live_flip_r.height - 242.0).abs() < 0.5, "{live_flip_r:?}");
    assert!((live_static_w - 304.0).abs() < 0.5, "{live_static_w}");
    assert!((live_ignore_w - 400.0).abs() < 0.5, "{live_ignore_w}");
    assert!((world_rect_of(&s_live0, tr_fixed_id).y - 20.0).abs() < 0.5);
    assert!((world_rect_of(&s_live0, plain_fixed_id).x - 10.0).abs() < 0.5);
    assert!((world_rect_of(&s_live0, plain_fixed_id).y - 20.0).abs() < 0.5);

    // A. ScaleOv 入场 t=100ms（50% -> scale(0.75)）：锚定左上角 (140, 100)，尺寸 75x30；
    //    此时中途关闭，首帧幽灵必须保持完全相同的 (140, 100, 75, 30) 绝不向中心瞬移 (+12.5, +5.0)。
    cache.advance(Duration::from_millis(100));
    let s_enter50 = Scene::build_cached(&snap0, vp, &env, &paths, &mut cache).expect("e50");
    let enter_scale_r = world_rect_of(&s_enter50, scale_id);
    assert!(
        (enter_scale_r.x - 140.0).abs() < 0.5
            && (enter_scale_r.y - 100.0).abs() < 0.5
            && (enter_scale_r.width - 75.0).abs() < 0.5
            && (enter_scale_r.height - 30.0).abs() < 0.5,
        "live scale enter at 50% must pivot at (0,0) -> (140,100,75,30), got {enter_scale_r:?}"
    );
    runtime.click_label("ToggleScale").expect("close scale");
    let snap_cs = runtime.presentation().expect("snap_cs");
    let s_cs0 = Scene::build_cached(&snap_cs, vp, &env, &paths, &mut cache).expect("cs0");
    let ghost_scale_r0 = world_rect_of(&s_cs0, scale_id);
    assert!(
        (ghost_scale_r0.x - 140.0).abs() < 0.5
            && (ghost_scale_r0.y - 100.0).abs() < 0.5
            && (ghost_scale_r0.width - 75.0).abs() < 0.5
            && (ghost_scale_r0.height - 30.0).abs() < 0.5,
        "mid-enter close must not teleport transform_origin away from (140,100), got {ghost_scale_r0:?}"
    );

    // 反转缩短后退场总时长 100ms，推进 150ms 至完全退场再重新完整打开，验证完整退场中段原点仍在 (140, 100)。
    cache.advance(Duration::from_millis(150));
    let _ = Scene::build_cached(&snap_cs, vp, &env, &paths, &mut cache).expect("cs_done");
    runtime.click_label("ToggleScale").expect("reopen scale");
    let snap_rs = runtime.presentation().expect("snap_rs");
    let _ = Scene::build_cached(&snap_rs, vp, &env, &paths, &mut cache).expect("rs0");
    cache.advance(Duration::from_millis(250));
    let _ = Scene::build_cached(&snap_rs, vp, &env, &paths, &mut cache).expect("rs_done");

    // B. 同时关闭 Caps / Scale / Fixed 全部浮层并在 t=100ms（50%）校验退出幽灵全部几何。
    runtime.click_label("ToggleCaps").expect("close caps");
    runtime.click_label("ToggleScale").expect("close scale2");
    runtime.click_label("ToggleFixed").expect("close fixed");
    let snap_all_off = runtime.presentation().expect("snap_all_off");
    let _ = Scene::build_cached(&snap_all_off, vp, &env, &paths, &mut cache).expect("off0");
    cache.advance(Duration::from_millis(100));
    let s_off50 = Scene::build_cached(&snap_all_off, vp, &env, &paths, &mut cache).expect("off50");

    let ghost_clamp_r = world_rect_of(&s_off50, clamp_id);
    let ghost_clamp_child_y = world_rect_of(&s_off50, clamp_child_id).y;
    assert!(
        (ghost_clamp_r.height - 92.0).abs() < 0.5,
        "clamped overlay ghost must keep 92px height (not 150px), got {ghost_clamp_r:?}"
    );
    assert!(
        (ghost_clamp_child_y - live_clamp_child_y).abs() < 0.5,
        "clamped overlay flex-centered child must not jump on exit (live={live_clamp_child_y}, ghost={ghost_clamp_child_y})"
    );
    let ghost_flip_r = world_rect_of(&s_off50, flip_id);
    assert!(
        (ghost_flip_r.height - 242.0).abs() < 0.5,
        "flipped tight overlay ghost must keep 242px height (not 300px), got {ghost_flip_r:?}"
    );
    let ghost_static_r = world_rect_of(&s_off50, static_wide_id);
    assert!(
        (ghost_static_r.width - 304.0).abs() < 0.5,
        "unanchored wide overlay ghost must keep 304px padded width, got {ghost_static_r:?}"
    );
    let ghost_ignore_r = world_rect_of(&s_off50, ignore_wide_id);
    assert!(
        (ghost_ignore_r.width - 400.0).abs() < 0.5,
        "collision=none anchored overlay ghost must keep uncapped 400px width, got {ghost_ignore_r:?}"
    );
    let ghost_scale_r50 = world_rect_of(&s_off50, scale_id);
    assert!(
        (ghost_scale_r50.x - 140.0).abs() < 0.5
            && (ghost_scale_r50.y - 100.0).abs() < 0.5
            && (ghost_scale_r50.width - 75.0).abs() < 0.5
            && (ghost_scale_r50.height - 30.0).abs() < 0.5,
        "exit scale at 50% must pivot at anchor edge (140,100), got {ghost_scale_r50:?}"
    );
    let ghost_tr_fixed_r = world_rect_of(&s_off50, tr_fixed_id);
    assert!(
        (ghost_tr_fixed_r.x - 10.0).abs() < 0.5 && (ghost_tr_fixed_r.y - 70.0).abs() < 0.5,
        "position:fixed child inside transforming exiting overlay must move with translateY(50) to y=70, got {ghost_tr_fixed_r:?}"
    );
    let ghost_plain_fixed_r = world_rect_of(&s_off50, plain_fixed_id);
    assert!(
        (ghost_plain_fixed_r.x - 10.0).abs() < 0.5 && (ghost_plain_fixed_r.y - 20.0).abs() < 0.5,
        "position:fixed child inside non-transforming anchored overlay must stay at viewport (10,20), got {ghost_plain_fixed_r:?}"
    );
}

#[test]
fn non_overlay_exit_ghost_uses_real_viewport_for_culling_fixed_descendants_and_media_vw() {
    #[component]
    fn NonOverlayViewportApp() -> MountResult<MountPlan> {
        let show = signal(true);
        css! {
            .slide-up {
                width: 100px; height: 40px; opacity: 1; transform: translateY(0px);
                transition: transform 200ms linear, opacity 200ms linear;
                background-color: rgb(255, 0, 0);
            }
            .slide-up[data-ending-style] { transform: translateY(-60px); opacity: 0; }
            .slide-over {
                width: 60px; height: 30px; opacity: 1; transform: translateX(0px);
                transition: transform 200ms linear, opacity 200ms linear;
                background-color: rgb(255, 128, 0);
            }
            .slide-over[data-ending-style] { transform: translateX(160px); opacity: 0; }
            .card-fixed {
                width: 80px; height: 40px; opacity: 1; transition: opacity 200ms linear;
                background-color: rgb(0, 180, 0);
            }
            .card-fixed[data-ending-style] { opacity: 0; }
            .tr-card {
                width: 80px; height: 40px; opacity: 1; transform: translateY(0px);
                transition: transform 200ms linear, opacity 200ms linear;
                background-color: rgb(0, 140, 180);
            }
            .tr-card[data-ending-style] { transform: translateY(80px); opacity: 0; }
            .vw-exit {
                width: 50vw; height: 30px; opacity: 1; transition: opacity 200ms linear;
                background-color: rgb(0, 0, 255);
            }
            @media (min-width: 300px) {
                .vw-exit[data-ending-style] { opacity: 0; }
            }
            .tr-host {
                position: absolute; left: 100px; top: 120px; width: 100px; height: 60px;
                transform: translateX(0px);
            }
            .tr-host-zero {
                position: absolute; left: 0px; top: 0px; width: 100px; height: 60px;
                transform: translateX(0px);
            }
            .fixed-inset {
                position: fixed; inset: 0px; opacity: 1; transition: opacity 200ms linear;
                background-color: rgb(200, 0, 200);
            }
            .fixed-inset[data-ending-style] { opacity: 0; }
            .fixed-pct {
                position: fixed; width: 50%; right: 10px; top: 20px; height: 30px;
                opacity: 1; transition: opacity 200ms linear;
                background-color: rgb(160, 80, 220);
            }
            .fixed-pct[data-ending-style] { opacity: 0; }
            .tr-panel {
                width: 80px; height: 30px; opacity: 1; transition: opacity 200ms linear;
                background-color: rgb(80, 160, 80);
            }
            .tr-panel[data-ending-style] { opacity: 0; }
            .toast-jump {
                position: fixed; left: 20px; top: 20px; width: 100px; height: 40px;
                opacity: 1; transition: opacity 200ms linear;
                background-color: rgb(220, 40, 40);
            }
            .toast-jump[data-ending-style] { left: 120px; opacity: 0; }
        }
        view! {
            <view style="position: relative; width: 320px; height: 400px">
                <button aria:label="HideAll" on:click={move || show.set(false)}>"h"</button>
                <view style="width: 320px; height: 180px" />
                <Show when={show}>
                    <view aria:label="SlideUp" class="slide-up" />
                    <view aria:label="CardFixed" class="card-fixed">
                        <view aria:label="CardFixedChild"
                              style="position: fixed; left: 10px; top: 20px; width: 30px; height: 30px; background-color: rgb(255, 0, 255)" />
                    </view>
                    <view aria:label="TrCard" class="tr-card">
                        <view aria:label="TrCardFixed"
                              style="position: fixed; left: 10px; top: 20px; width: 20px; height: 20px; background-color: rgb(255, 255, 0)" />
                    </view>
                    <view aria:label="ToastJump" class="toast-jump">
                        <view aria:label="ToastChild"
                              style="position: fixed; left: 10px; top: 10px; width: 20px; height: 20px; background-color: rgb(0, 255, 0)" />
                    </view>
                </Show>
                <view style="width: 100px; height: 60px">
                    <Show when={show}>
                        <view aria:label="VwExit" class="vw-exit">
                            <view aria:label="NarrowFixedRight"
                                  style="position: fixed; right: 10px; top: 20px; width: 30px; height: 30px; background-color: rgb(0, 255, 255)" />
                        </view>
                        <view aria:label="SlideOver" class="slide-over" />
                    </Show>
                </view>
                <view class="tr-host">
                    <view style="width: 100px; height: 15px" />
                    <Show when={show}>
                        <view aria:label="TrInset" class="fixed-inset" />
                        <view aria:label="TrPct" class="fixed-pct">
                            <view aria:label="TrPctChild"
                                  style="position: fixed; left: 5px; top: 5px; width: 10px; height: 10px; background-color: rgb(255, 200, 0)" />
                        </view>
                        <view aria:label="TrPanel" class="tr-panel">
                            <view aria:label="TrPanelFixed"
                                  style="position: fixed; left: 10px; top: 20px; width: 20px; height: 20px; background-color: rgb(0, 200, 255)" />
                        </view>
                    </Show>
                </view>
                <view class="tr-host-zero">
                    <Show when={show}>
                        <view aria:label="TrZeroInset" class="fixed-inset" />
                    </Show>
                </view>
            </view>
        }
    }

    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| view! { <NonOverlayViewportApp /> })
        .expect("mount");
    let vp = Viewport::new(320.0, 400.0, 1.0).unwrap();
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();
    let mut cache = SceneCache::new();
    let snap0 = runtime.presentation().expect("snap0");
    let slide_up_id = label_id(&snap0, "SlideUp");
    let card_fixed_child = label_id(&snap0, "CardFixedChild");
    let narrow_fixed_right = label_id(&snap0, "NarrowFixedRight");
    let tr_card_id = label_id(&snap0, "TrCard");
    let tr_card_fixed = label_id(&snap0, "TrCardFixed");
    let vw_exit_id = label_id(&snap0, "VwExit");
    let slide_over_id = label_id(&snap0, "SlideOver");
    let tr_inset_id = label_id(&snap0, "TrInset");
    let tr_pct_id = label_id(&snap0, "TrPct");
    let tr_pct_child = label_id(&snap0, "TrPctChild");
    let tr_panel_id = label_id(&snap0, "TrPanel");
    let tr_panel_fixed = label_id(&snap0, "TrPanelFixed");
    let tr_zero_inset = label_id(&snap0, "TrZeroInset");
    let toast_jump_id = label_id(&snap0, "ToastJump");
    let toast_child_id = label_id(&snap0, "ToastChild");

    let s0 = Scene::build_cached(&snap0, vp, &env, &paths, &mut cache).expect("s0");
    let live_slide_y = s0.node(slide_up_id).unwrap().rect().y;
    let live_tr_y = s0.node(tr_card_id).unwrap().rect().y;
    assert_eq!(
        world_rect_of(&s0, tr_inset_id),
        crate::layout::geometry::Rect::new(100.0, 120.0, 100.0, 60.0)
    );
    assert_eq!(
        world_rect_of(&s0, tr_pct_id),
        crate::layout::geometry::Rect::new(140.0, 140.0, 50.0, 30.0)
    );
    assert_eq!(
        world_rect_of(&s0, tr_panel_fixed),
        crate::layout::geometry::Rect::new(110.0, 140.0, 20.0, 20.0)
    );

    runtime.click_label("HideAll").expect("hide");
    let snap1 = runtime.presentation().expect("snap1");
    let _ = Scene::build_cached(&snap1, vp, &env, &paths, &mut cache).expect("hide0");
    cache.advance(Duration::from_millis(100)); // t=50%
    let s50 = Scene::build_cached(&snap1, vp, &env, &paths, &mut cache).expect("s50");

    // 1) 无变换退出容器的 position:fixed 后代留在真实视口坐标，且窄父容器 (100px) 内 right:10px 按 320px 视口计算
    let cf_r = world_rect_of(&s50, card_fixed_child);
    assert!(
        (cf_r.x - 10.0).abs() < 0.5 && (cf_r.y - 20.0).abs() < 0.5,
        "{cf_r:?}"
    );
    let nfr_r = world_rect_of(&s50, narrow_fixed_right);
    assert!(
        (nfr_r.x - 280.0).abs() < 0.5 && (nfr_r.y - 20.0).abs() < 0.5,
        "{nfr_r:?}"
    );
    // 2) 带 transform 的退出容器内 position:fixed 后代跟随容器平移 +40px
    let trf_r = world_rect_of(&s50, tr_card_fixed);
    assert!(
        (trf_r.y - (live_tr_y + 40.0 + 20.0)).abs() < 0.5,
        "{trf_r:?}"
    );
    // 3) 窄父容器 (100x60) 内的 50vw + @media(min-width: 300px) 保持 160px 且继续退场不提前中止
    let vw_r = world_rect_opt(&s50, vw_exit_id).expect("vw ghost alive at t=50%");
    assert!(
        (vw_r.width - 160.0).abs() < 0.5,
        "50vw must stay 160px, got {vw_r:?}"
    );
    // 4) 变换祖先 (.tr-host 100x60 @ (100,120) 及 @ (0,0)) 内的 fixed 根与普通流下 fixed 后代精确复现祖先包含块
    let ti_r = world_rect_of(&s50, tr_inset_id);
    assert!(
        (ti_r.x - 100.0).abs() < 0.5
            && (ti_r.y - 120.0).abs() < 0.5
            && (ti_r.width - 100.0).abs() < 0.5
            && (ti_r.height - 60.0).abs() < 0.5,
        "{ti_r:?}"
    );
    let tp_r = world_rect_of(&s50, tr_pct_id);
    assert!(
        (tp_r.x - 140.0).abs() < 0.5
            && (tp_r.y - 140.0).abs() < 0.5
            && (tp_r.width - 50.0).abs() < 0.5,
        "{tp_r:?}"
    );
    let tpc_r = world_rect_of(&s50, tr_pct_child);
    assert!(
        (tpc_r.x - 105.0).abs() < 0.5 && (tpc_r.y - 125.0).abs() < 0.5,
        "{tpc_r:?}"
    );
    let tpan_r = world_rect_of(&s50, tr_panel_id);
    assert!(
        (tpan_r.x - 100.0).abs() < 0.5 && (tpan_r.y - 135.0).abs() < 0.5,
        "{tpan_r:?}"
    );
    let tpf_r = world_rect_of(&s50, tr_panel_fixed);
    assert!(
        (tpf_r.x - 110.0).abs() < 0.5 && (tpf_r.y - 140.0).abs() < 0.5,
        "{tpf_r:?}"
    );
    let tz_r = world_rect_of(&s50, tr_zero_inset);
    assert!(
        tz_r.x.abs() < 0.5
            && tz_r.y.abs() < 0.5
            && (tz_r.width - 100.0).abs() < 0.5
            && (tz_r.height - 60.0).abs() < 0.5,
        "{tz_r:?}"
    );
    // 5) 纯视口 position:fixed 幽灵根在 [data-ending-style] 变更 left: 20px -> 120px 时不吞偏移，且子 fixed 留在 (10,10)
    let tj_r = world_rect_of(&s50, toast_jump_id);
    assert!(
        (tj_r.x - 120.0).abs() < 0.5 && (tj_r.y - 20.0).abs() < 0.5,
        "{tj_r:?}"
    );
    let tc_r = world_rect_of(&s50, toast_child_id);
    assert!(
        (tc_r.x - 10.0).abs() < 0.5 && (tc_r.y - 10.0).abs() < 0.5,
        "{tc_r:?}"
    );

    cache.advance(Duration::from_millis(50)); // t=75% (translateY=-45px, translateX=+120px)
    let s75 = Scene::build_cached(&snap1, vp, &env, &paths, &mut cache).expect("s75");
    // 6) 向上滑出（旧微场景原点 (0,0) 下 y=-45 会越出 ClipId::ROOT 顶边被误剔除）与向右滑出窄父容器均正常绘制
    let su_r = world_rect_opt(&s75, slide_up_id).expect("slide-up must not be culled at t=75%");
    assert!((su_r.y - (live_slide_y - 45.0)).abs() < 0.5, "{su_r:?}");
    let so_r = world_rect_opt(&s75, slide_over_id)
        .expect("slide-over past narrow parent must not be culled");
    assert!((so_r.x - 120.0).abs() < 0.5, "{so_r:?}");
}

#[test]
fn non_overlay_exit_ghost_preserves_non_identity_ancestor_transform_and_per_axis_static_shift() {
    #[component]
    fn TransformedAncestorAndDiscreteFixedApp() -> MountResult<MountPlan> {
        let show = signal(true);
        css! {
            .tr-shift {
                position: absolute; left: 100px; top: 120px; width: 100px; height: 60px;
                border-style: solid; border-width: 4px;
                transform: translateX(50px);
            }
            .tr-scale {
                position: absolute; left: 100px; top: 120px; width: 100px; height: 60px;
                transform: scale(2);
            }
            .fixed-auto {
                position: fixed; width: 40px; height: 20px; opacity: 1;
                transition: opacity 200ms linear;
                background-color: rgb(200, 0, 200);
            }
            .fixed-auto[data-ending-style] { opacity: 0; }
            .fixed-single {
                position: fixed; left: 10px; width: 30px; height: 20px; opacity: 1;
                transition: opacity 200ms linear;
                background-color: rgb(200, 120, 0);
            }
            .fixed-single[data-ending-style] { opacity: 0; }
            .tr-panel {
                width: 80px; height: 30px; opacity: 1; transition: opacity 200ms linear;
                background-color: rgb(80, 160, 80);
            }
            .tr-panel[data-ending-style] { opacity: 0; }
            .auto-to-explicit {
                position: fixed; left: auto; top: auto; width: 60px; height: 30px;
                opacity: 1;
                transition: left 200ms linear allow-discrete, opacity 200ms linear;
                background-color: rgb(220, 40, 40);
            }
            .auto-to-explicit[data-ending-style] { left: 120px; opacity: 0; }
            .rel-to-fixed {
                position: relative; left: 0px; top: 0px; width: 60px; height: 30px;
                opacity: 1;
                transition: position 200ms linear allow-discrete, left 200ms linear allow-discrete, top 200ms linear allow-discrete, opacity 200ms linear;
                background-color: rgb(40, 80, 220);
            }
            .rel-to-fixed[data-ending-style] { position: fixed; left: 20px; top: auto; opacity: 0; }
        }
        view! {
            <view style="position: relative; width: 320px; height: 400px">
                <button aria:label="HideTr" on:click={move || show.set(false)}>"h"</button>
                <view class="tr-shift">
                    <view style="width: 80px; height: 15px" />
                    <Show when={show}>
                        <view aria:label="FixedAutoShift" class="fixed-auto" />
                        <view aria:label="FixedSingleShift" class="fixed-single" />
                        <view aria:label="PanelShift" class="tr-panel">
                            <view aria:label="PanelShiftFixed"
                                  style="position: fixed; left: 10px; top: 20px; width: 20px; height: 20px; background-color: rgb(0, 200, 255)" />
                        </view>
                    </Show>
                </view>
                <view class="tr-scale">
                    <view style="width: 80px; height: 15px" />
                    <Show when={show}>
                        <view aria:label="FixedAutoScale" class="fixed-auto" />
                        <view aria:label="PanelScale" class="tr-panel">
                            <view aria:label="PanelScaleFixed"
                                  style="position: fixed; left: 10px; top: 20px; width: 20px; height: 20px; background-color: rgb(255, 220, 0)" />
                        </view>
                    </Show>
                </view>
                <view style="position: absolute; left: 40px; top: 180px; width: 200px; height: 80px">
                    <Show when={show}>
                        <view aria:label="AutoToExplicit" class="auto-to-explicit" />
                        <view aria:label="RelToFixed" class="rel-to-fixed" />
                    </Show>
                </view>
            </view>
        }
    }

    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| view! { <TransformedAncestorAndDiscreteFixedApp /> })
        .expect("mount");
    let vp = Viewport::new(320.0, 400.0, 1.0).unwrap();
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();
    let mut cache = SceneCache::new();
    let snap0 = runtime.presentation().expect("snap0");

    let fa_shift = label_id(&snap0, "FixedAutoShift");
    let fs_shift = label_id(&snap0, "FixedSingleShift");
    let p_shift = label_id(&snap0, "PanelShift");
    let pf_shift = label_id(&snap0, "PanelShiftFixed");
    let fa_scale = label_id(&snap0, "FixedAutoScale");
    let p_scale = label_id(&snap0, "PanelScale");
    let pf_scale = label_id(&snap0, "PanelScaleFixed");
    let a2e_id = label_id(&snap0, "AutoToExplicit");
    let r2f_id = label_id(&snap0, "RelToFixed");

    let s0 = Scene::build_cached(&snap0, vp, &env, &paths, &mut cache).expect("s0");
    let live_fa_shift = world_rect_of(&s0, fa_shift);
    let live_fs_shift = world_rect_of(&s0, fs_shift);
    let live_p_shift = world_rect_of(&s0, p_shift);
    let live_pf_shift = world_rect_of(&s0, pf_shift);
    let live_fa_scale = world_rect_of(&s0, fa_scale);
    let live_p_scale = world_rect_of(&s0, p_scale);
    let live_pf_scale = world_rect_of(&s0, pf_scale);
    let live_a2e = world_rect_of(&s0, a2e_id);
    let live_r2f = world_rect_of(&s0, r2f_id);

    // 校验存活态真实坐标（含 translateX(50) + border 4px 与 scale(2) 2x 放大）
    assert!(
        (live_fa_shift.x - 154.0).abs() < 0.5 && (live_fa_shift.y - 139.0).abs() < 0.5,
        "{live_fa_shift:?}"
    );
    assert!(
        (live_fs_shift.x - 164.0).abs() < 0.5 && (live_fs_shift.y - 139.0).abs() < 0.5,
        "{live_fs_shift:?}"
    );
    assert!(
        (live_p_shift.x - 154.0).abs() < 0.5 && (live_p_shift.y - 139.0).abs() < 0.5,
        "{live_p_shift:?}"
    );
    assert!(
        (live_pf_shift.x - 164.0).abs() < 0.5 && (live_pf_shift.y - 144.0).abs() < 0.5,
        "{live_pf_shift:?}"
    );
    assert!(
        (live_fa_scale.x - 50.0).abs() < 0.5
            && (live_fa_scale.y - 120.0).abs() < 0.5
            && (live_fa_scale.width - 80.0).abs() < 0.5,
        "{live_fa_scale:?}"
    );
    assert!(
        (live_p_scale.x - 50.0).abs() < 0.5
            && (live_p_scale.y - 120.0).abs() < 0.5
            && (live_p_scale.width - 160.0).abs() < 0.5,
        "{live_p_scale:?}"
    );
    assert!(
        (live_pf_scale.x - 70.0).abs() < 0.5
            && (live_pf_scale.y - 130.0).abs() < 0.5
            && (live_pf_scale.width - 40.0).abs() < 0.5,
        "{live_pf_scale:?}"
    );
    assert!(
        (live_a2e.x - 40.0).abs() < 0.5 && (live_a2e.y - 180.0).abs() < 0.5,
        "{live_a2e:?}"
    );
    assert!(
        (live_r2f.x - 40.0).abs() < 0.5 && (live_r2f.y - 180.0).abs() < 0.5,
        "{live_r2f:?}"
    );

    runtime.click_label("HideTr").expect("hide");
    let snap1 = runtime.presentation().expect("snap1");
    // t=0ms 首帧：锁存静态轴与流式原点
    let s_ex0 = Scene::build_cached(&snap1, vp, &env, &paths, &mut cache).expect("ex0");
    assert!((world_rect_of(&s_ex0, a2e_id).x - 40.0).abs() < 0.5);
    assert!((world_rect_of(&s_ex0, r2f_id).x - 40.0).abs() < 0.5);

    // t=120ms（60%，allow-discrete 属性已翻转）：验证全部非恒等变换祖先与逐轴静态隔离
    cache.advance(Duration::from_millis(120));
    let s120 = Scene::build_cached(&snap1, vp, &env, &paths, &mut cache).expect("s120");
    assert_eq!(
        world_rect_of(&s120, fa_shift),
        live_fa_shift,
        "auto fixed root must keep +50px transform + 4px border"
    );
    assert_eq!(
        world_rect_of(&s120, fs_shift),
        live_fs_shift,
        "single-axis auto fixed root must keep +50px transform"
    );
    assert_eq!(
        world_rect_of(&s120, p_shift),
        live_p_shift,
        "in-flow panel must keep +50px ancestor transform"
    );
    assert_eq!(
        world_rect_of(&s120, pf_shift),
        live_pf_shift,
        "fixed descendant of in-flow panel must stay aligned"
    );
    assert_eq!(
        world_rect_of(&s120, fa_scale),
        live_fa_scale,
        "auto fixed root must keep scale(2) ancestor transform"
    );
    assert_eq!(
        world_rect_of(&s120, p_scale),
        live_p_scale,
        "in-flow panel must keep scale(2) ancestor transform"
    );
    assert_eq!(
        world_rect_of(&s120, pf_scale),
        live_pf_scale,
        "fixed descendant must stay aligned under scale(2)"
    );

    let a2e120 = world_rect_of(&s120, a2e_id);
    assert!(
        (a2e120.x - 120.0).abs() < 0.5 && (a2e120.y - 180.0).abs() < 0.5,
        "left: auto -> 120px must not leak cached static_x (+40) onto explicit left=120, got {a2e120:?}"
    );
    let r2f120 = world_rect_of(&s120, r2f_id);
    assert!(
        (r2f120.x - 12.0).abs() < 0.5 && (r2f120.y - 180.0).abs() < 0.5,
        "position: relative -> fixed at 60% (left 0->20 = 12px) must not leak flow anchor_shift (+40px), got {r2f120:?}"
    );
}

fn rect_approx_eq(a: crate::layout::geometry::Rect, b: crate::layout::geometry::Rect, msg: &str) {
    assert!(
        (a.x - b.x).abs() < 0.5
            && (a.y - b.y).abs() < 0.5
            && (a.width - b.width).abs() < 0.5
            && (a.height - b.height).abs() < 0.5,
        "{msg}: got {a:?}, expected {b:?}"
    );
}

fn pseudo_world_rect_of(
    scene: &Scene,
    owner: NodeId,
    slot: super::super::PseudoSlot,
) -> crate::layout::geometry::Rect {
    let target_key = super::super::PaintKey::Pseudo(owner, slot);
    let (item, pe) = scene
        .display_list()
        .items
        .iter()
        .find_map(|it| match &it.payload {
            super::super::DisplayPayload::Element { element, .. }
                if element.paint_key == target_key =>
            {
                Some((it, element.as_ref()))
            }
            _ => None,
        })
        .expect("pseudo paint item");
    let mat = scene.property_trees.transforms.get(item.transform_id).world;
    mat.map_rect(crate::layout::geometry::Rect::new(
        pe.rect.x + item.local_offset.x,
        pe.rect.y + item.local_offset.y,
        pe.rect.width,
        pe.rect.height,
    ))
}

#[test]
fn non_overlay_exit_ghost_preserves_hoisted_fixed_descendant_static_shift_and_edge_ancestors() {
    #[component]
    fn FixedDescendantsAndEdgeAncestorsApp() -> MountResult<MountPlan> {
        let show = signal(true);
        css! {
            .plain-panel {
                width: 100px; height: 40px; opacity: 1;
                transition: opacity 200ms linear;
                background-color: rgb(60, 140, 80);
            }
            .plain-panel[data-ending-style] { opacity: 0; }
            .plain-panel::before {
                content: " ";
                position: fixed;
                width: 14px; height: 14px;
                background-color: rgb(255, 0, 128);
            }
            .desc-a2e {
                position: fixed; left: auto; top: auto; width: 20px; height: 20px;
                transition: left 200ms linear allow-discrete;
                background-color: rgb(220, 60, 60);
            }
            .plain-panel[data-ending-style] .desc-a2e { left: 120px; }
            .nested-mid-disc {
                position: fixed; left: 10px; top: auto; width: 30px; height: 20px;
                transition: left 200ms linear allow-discrete;
                background-color: rgb(40, 120, 220);
            }
            .plain-panel[data-ending-style] .nested-mid-disc { left: auto; }
            .tr-scale-pad {
                position: absolute; left: 100px; top: 120px; width: 100px; height: 60px;
                padding-left: 10px;
                transform: scale(2);
            }
            .tr-panel {
                width: 60px; height: 20px; opacity: 1;
                transition: opacity 200ms linear;
                background-color: rgb(80, 160, 80);
            }
            .tr-panel[data-ending-style] { opacity: 0; }
            .fixed-auto-root {
                position: fixed; width: 40px; height: 20px; opacity: 1;
                transition: opacity 200ms linear;
                background-color: rgb(180, 40, 200);
            }
            .fixed-auto-root[data-ending-style] { opacity: 0; }
            .self-tr-fixed {
                position: fixed; left: 10px; top: 15px; width: 40px; height: 20px;
                transform: translateX(5px); opacity: 1;
                transition: opacity 200ms linear;
                background-color: rgb(20, 180, 180);
            }
            .self-tr-fixed[data-ending-style] { opacity: 0; }
            .scroll-tr-outer {
                position: absolute; left: 20px; top: 260px; width: 120px; height: 60px;
                border-style: solid; border-width: 4px; padding: 6px;
                overflow: auto;
                transform: translateX(20px);
            }
            .mid-scroller {
                width: 90px; height: 40px;
                overflow: auto;
            }
            .tr-zero {
                position: absolute; left: 220px; top: 260px; width: 40px; height: 40px;
                transform: scale(0);
            }
        }
        view! {
            <view style="position: relative; width: 320px; height: 400px">
                <button aria:label="HideDesc" on:click={move || show.set(false)}>"h"</button>
                // 1) 无变换祖先：panel 位于 (40, 195)，验证双轴 auto / 单轴 auto / 嵌套 fixed 截断 / allow-discrete / ::before
                <view style="position: absolute; left: 40px; top: 180px; width: 200px; height: 80px">
                    <view style="width: 80px; height: 15px" />
                    <Show when={show}>
                        <view aria:label="PanelPlain" class="plain-panel">
                            <view aria:label="FixedAutoChild"
                                  style="position: fixed; width: 20px; height: 20px; background-color: rgb(255, 0, 0)" />
                            <view aria:label="FixedSingleAutoChild"
                                  style="position: fixed; left: 10px; width: 20px; height: 20px; background-color: rgb(0, 255, 0)" />
                            <view aria:label="NestedMidFixed"
                                  style="position: fixed; left: 10px; width: 30px; height: 20px; background-color: rgb(0, 0, 255)">
                                <view aria:label="NestedAutoGrandchild"
                                      style="position: fixed; width: 12px; height: 12px; background-color: rgb(255, 255, 0)" />
                            </view>
                            <view aria:label="DescAutoToExplicit" class="desc-a2e" />
                            <view aria:label="NestedMidDisc" class="nested-mid-disc">
                                <view aria:label="NestedGrandDisc"
                                      style="position: fixed; width: 10px; height: 10px; background-color: rgb(0, 255, 255)" />
                            </view>
                        </view>
                    </Show>
                </view>
                // 2) 非恒等 scale(2) 祖先（含非零 X padding-left 与 Y spacer）：普通流根、固定根、自变换固定根
                <view class="tr-scale-pad">
                    <view style="width: 60px; height: 15px" />
                    <Show when={show}>
                        <view aria:label="PanelScaleAuto" class="tr-panel">
                            <view aria:label="PanelScaleFixedAuto"
                                  style="position: fixed; width: 20px; height: 20px; background-color: rgb(255, 220, 0)" />
                        </view>
                        <view aria:label="FixedAutoRoot" class="fixed-auto-root">
                            <view aria:label="FixedAutoNested"
                                  style="position: fixed; width: 10px; height: 10px; background-color: rgb(0, 255, 128)" />
                        </view>
                        <view aria:label="SelfTrFixedRoot" class="self-tr-fixed">
                            <view aria:label="SelfTrFixedChild"
                                  style="position: fixed; left: 4px; top: 6px; width: 10px; height: 10px; background-color: rgb(255, 128, 0)" />
                        </view>
                    </Show>
                </view>
                // 3) 带 border + padding + 自身滚动的变换祖先 + 中间滚动容器
                <view aria:label="ScrollTrOuter" class="scroll-tr-outer">
                    <view style="width: 80px; height: 30px" />
                    <view aria:label="MidScroller" class="mid-scroller">
                        <view style="width: 70px; height: 20px" />
                        <Show when={show}>
                            <view aria:label="ScrolledPanel" class="tr-panel">
                                <view aria:label="ScrolledFixedAuto"
                                      style="position: fixed; width: 16px; height: 16px; background-color: rgb(160, 80, 255)" />
                            </view>
                        </Show>
                        <view style="width: 70px; height: 60px" />
                    </view>
                    <view style="width: 80px; height: 80px" />
                </view>
                // 4) 无变换中间滚动容器（验证 fixed_cb == None 路径同样分离 flow 与未滚动 fixed 静态原点）
                <view aria:label="PlainScroller"
                      style="position: absolute; left: 150px; top: 330px; width: 100px; height: 40px; overflow: auto">
                    <view style="width: 80px; height: 14px" />
                    <Show when={show}>
                        <view aria:label="PlainScrolledPanel" class="tr-panel">
                            <view aria:label="PlainScrolledFixedAuto"
                                  style="position: fixed; width: 12px; height: 12px; background-color: rgb(255, 180, 60)" />
                        </view>
                    </Show>
                    <view style="width: 80px; height: 60px" />
                </view>
                // 5) 奇异 scale(0) 变换祖先（无矩阵求逆、不产生 NaN/Inf）
                <view class="tr-zero">
                    <Show when={show}>
                        <view aria:label="SingularPanel" class="tr-panel" />
                    </Show>
                </view>
            </view>
        }
    }

    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| view! { <FixedDescendantsAndEdgeAncestorsApp /> })
        .expect("mount");
    let vp = Viewport::new(320.0, 400.0, 1.0).unwrap();
    let paths = InteractionPaths::default();
    let mut cache = SceneCache::new();
    let snap0 = runtime.presentation().expect("snap0");

    let panel_plain = label_id(&snap0, "PanelPlain");
    let fixed_auto = label_id(&snap0, "FixedAutoChild");
    let fixed_single = label_id(&snap0, "FixedSingleAutoChild");
    let nested_grand = label_id(&snap0, "NestedAutoGrandchild");
    let desc_a2e = label_id(&snap0, "DescAutoToExplicit");
    let nested_grand_disc = label_id(&snap0, "NestedGrandDisc");
    let panel_scale_fa = label_id(&snap0, "PanelScaleFixedAuto");
    let fixed_auto_root = label_id(&snap0, "FixedAutoRoot");
    let fixed_auto_nested = label_id(&snap0, "FixedAutoNested");
    let self_tr_child = label_id(&snap0, "SelfTrFixedChild");
    let scroll_outer = label_id(&snap0, "ScrollTrOuter");
    let mid_scroller = label_id(&snap0, "MidScroller");
    let scrolled_panel = label_id(&snap0, "ScrolledPanel");
    let scrolled_fa = label_id(&snap0, "ScrolledFixedAuto");
    let plain_scroller = label_id(&snap0, "PlainScroller");
    let plain_scrolled_panel = label_id(&snap0, "PlainScrolledPanel");
    let plain_scrolled_fa = label_id(&snap0, "PlainScrolledFixedAuto");
    let singular_panel = label_id(&snap0, "SingularPanel");

    let env = SceneEnv::default().with_scroll_offsets(vec![
        (scroll_outer, super::super::ScrollOffset::new(0, 12)),
        (mid_scroller, super::super::ScrollOffset::new(0, 8)),
        (plain_scroller, super::super::ScrollOffset::new(0, 6)),
    ]);

    let s0 = Scene::build_cached(&snap0, vp, &env, &paths, &mut cache).expect("s0");
    let live_fa = world_rect_of(&s0, fixed_auto);
    let live_fs = world_rect_of(&s0, fixed_single);
    let live_ng = world_rect_of(&s0, nested_grand);
    let live_da2e = world_rect_of(&s0, desc_a2e);
    let live_ngd = world_rect_of(&s0, nested_grand_disc);
    let live_pseudo = pseudo_world_rect_of(&s0, panel_plain, super::super::PseudoSlot::Before);
    let live_psfa = world_rect_of(&s0, panel_scale_fa);
    let live_far = world_rect_of(&s0, fixed_auto_root);
    let live_fan = world_rect_of(&s0, fixed_auto_nested);
    let live_stc = world_rect_of(&s0, self_tr_child);
    let live_sp = world_rect_of(&s0, scrolled_panel);
    let live_sfa = world_rect_of(&s0, scrolled_fa);
    let live_psp = world_rect_of(&s0, plain_scrolled_panel);
    let live_psfa_plain = world_rect_of(&s0, plain_scrolled_fa);
    let live_sing = world_rect_of(&s0, singular_panel);

    rect_approx_eq(
        live_fa,
        crate::layout::geometry::Rect::new(40.0, 195.0, 20.0, 20.0),
        "live FixedAutoChild",
    );
    rect_approx_eq(
        live_fs,
        crate::layout::geometry::Rect::new(10.0, 195.0, 20.0, 20.0),
        "live FixedSingleAutoChild",
    );
    rect_approx_eq(
        live_ng,
        crate::layout::geometry::Rect::new(10.0, 195.0, 12.0, 12.0),
        "live NestedAutoGrandchild",
    );
    rect_approx_eq(
        live_pseudo,
        crate::layout::geometry::Rect::new(40.0, 195.0, 14.0, 14.0),
        "live ::before fixed auto pseudo",
    );
    // `.tr-scale-pad` 中心 (150, 150) 放大 2x => 原点 (50, 90)；padding-left=10px + spacer=15px => (70, 120)
    rect_approx_eq(
        live_psfa,
        crate::layout::geometry::Rect::new(70.0, 120.0, 40.0, 40.0),
        "live PanelScaleFixedAuto (non-zero static X & Y under scale(2))",
    );
    rect_approx_eq(
        live_sing,
        crate::layout::geometry::Rect::new(240.0, 280.0, 0.0, 0.0),
        "live SingularPanel collapsed at scale(0) origin",
    );
    // 显式核实两处中间滚动容器未触发夹紧：提升的 `position: fixed` 自动轴不受中间滚动容器偏移影响。
    assert!(
        (live_sfa.y - live_sp.y - 8.0).abs() < 0.5,
        "live ScrolledFixedAuto must stay 8px below scrolled flow panel (unscrolled by MidScroller): sp={live_sp:?}, sfa={live_sfa:?}"
    );
    rect_approx_eq(
        live_psp,
        crate::layout::geometry::Rect::new(150.0, 338.0, 60.0, 20.0),
        "live PlainScrolledPanel (330 + 14 - 6 scroll)",
    );
    rect_approx_eq(
        live_psfa_plain,
        crate::layout::geometry::Rect::new(150.0, 344.0, 12.0, 12.0),
        "live PlainScrolledFixedAuto (330 + 14 unscrolled)",
    );
    assert!(
        (live_psfa_plain.y - live_psp.y - 6.0).abs() < 0.5,
        "live PlainScrolledFixedAuto must stay 6px below PlainScrolledPanel: psp={live_psp:?}, psfa={live_psfa_plain:?}"
    );

    runtime.click_label("HideDesc").expect("hide");
    let snap1 = runtime.presentation().expect("snap1");

    // t=0ms：首帧所有静态后代与 live 完全重合，allow-discrete 尚未翻转
    let s_ex0 = Scene::build_cached(&snap1, vp, &env, &paths, &mut cache).expect("ex0");
    rect_approx_eq(
        world_rect_of(&s_ex0, fixed_auto),
        live_fa,
        "ex0 FixedAutoChild",
    );
    rect_approx_eq(
        world_rect_of(&s_ex0, fixed_single),
        live_fs,
        "ex0 FixedSingleAutoChild",
    );
    rect_approx_eq(
        world_rect_of(&s_ex0, nested_grand),
        live_ng,
        "ex0 NestedAutoGrandchild",
    );
    rect_approx_eq(
        world_rect_of(&s_ex0, desc_a2e),
        live_da2e,
        "ex0 DescAutoToExplicit",
    );
    rect_approx_eq(
        world_rect_of(&s_ex0, nested_grand_disc),
        live_ngd,
        "ex0 NestedGrandDisc",
    );
    rect_approx_eq(
        pseudo_world_rect_of(&s_ex0, panel_plain, super::super::PseudoSlot::Before),
        live_pseudo,
        "ex0 ::before fixed auto pseudo",
    );
    rect_approx_eq(
        world_rect_of(&s_ex0, panel_scale_fa),
        live_psfa,
        "ex0 PanelScaleFixedAuto",
    );
    rect_approx_eq(
        world_rect_of(&s_ex0, fixed_auto_root),
        live_far,
        "ex0 FixedAutoRoot",
    );
    rect_approx_eq(
        world_rect_of(&s_ex0, fixed_auto_nested),
        live_fan,
        "ex0 FixedAutoNested",
    );
    rect_approx_eq(
        world_rect_of(&s_ex0, self_tr_child),
        live_stc,
        "ex0 SelfTrFixedChild",
    );
    rect_approx_eq(
        world_rect_of(&s_ex0, scrolled_panel),
        live_sp,
        "ex0 ScrolledPanel",
    );
    rect_approx_eq(
        world_rect_of(&s_ex0, scrolled_fa),
        live_sfa,
        "ex0 ScrolledFixedAuto",
    );
    rect_approx_eq(
        world_rect_of(&s_ex0, plain_scrolled_panel),
        live_psp,
        "ex0 PlainScrolledPanel",
    );
    rect_approx_eq(
        world_rect_of(&s_ex0, plain_scrolled_fa),
        live_psfa_plain,
        "ex0 PlainScrolledFixedAuto",
    );

    // t=120ms（60%，allow-discrete 翻转）：验证所有静态偏移持续保持、allow-discrete 精确切换且奇异矩阵有限
    cache.advance(Duration::from_millis(120));
    let s120 = Scene::build_cached(&snap1, vp, &env, &paths, &mut cache).expect("s120");
    rect_approx_eq(
        world_rect_of(&s120, fixed_auto),
        live_fa,
        "s120 FixedAutoChild",
    );
    rect_approx_eq(
        world_rect_of(&s120, fixed_single),
        live_fs,
        "s120 FixedSingleAutoChild",
    );
    rect_approx_eq(
        world_rect_of(&s120, nested_grand),
        live_ng,
        "s120 NestedAutoGrandchild",
    );
    rect_approx_eq(
        world_rect_of(&s120, desc_a2e),
        crate::layout::geometry::Rect::new(120.0, 195.0, 20.0, 20.0),
        "s120 DescAutoToExplicit flips X to explicit 120 without leaking +40 while keeping Y=195",
    );
    rect_approx_eq(
        world_rect_of(&s120, nested_grand_disc),
        crate::layout::geometry::Rect::new(40.0, 195.0, 10.0, 10.0),
        "s120 NestedGrandDisc inherits panel static X=40 once intermediate fixed ancestor flips left: 10px -> auto",
    );
    rect_approx_eq(
        pseudo_world_rect_of(&s120, panel_plain, super::super::PseudoSlot::Before),
        live_pseudo,
        "s120 ::before fixed auto pseudo",
    );
    rect_approx_eq(
        world_rect_of(&s120, panel_scale_fa),
        live_psfa,
        "s120 PanelScaleFixedAuto",
    );
    rect_approx_eq(
        world_rect_of(&s120, fixed_auto_root),
        live_far,
        "s120 FixedAutoRoot",
    );
    rect_approx_eq(
        world_rect_of(&s120, fixed_auto_nested),
        live_fan,
        "s120 FixedAutoNested",
    );
    rect_approx_eq(
        world_rect_of(&s120, self_tr_child),
        live_stc,
        "s120 SelfTrFixedChild",
    );
    rect_approx_eq(
        world_rect_of(&s120, scrolled_panel),
        live_sp,
        "s120 ScrolledPanel",
    );
    rect_approx_eq(
        world_rect_of(&s120, scrolled_fa),
        live_sfa,
        "s120 ScrolledFixedAuto",
    );
    rect_approx_eq(
        world_rect_of(&s120, plain_scrolled_panel),
        live_psp,
        "s120 PlainScrolledPanel",
    );
    rect_approx_eq(
        world_rect_of(&s120, plain_scrolled_fa),
        live_psfa_plain,
        "s120 PlainScrolledFixedAuto",
    );
    let sing120 = world_rect_of(&s120, singular_panel);
    assert!(
        sing120.x.is_finite()
            && sing120.y.is_finite()
            && sing120.width.is_finite()
            && sing120.height.is_finite(),
        "singular scale(0) ghost must stay finite: {sing120:?}"
    );
    rect_approx_eq(sing120, live_sing, "s120 SingularPanel");
}

#[test]
fn non_overlay_exit_ghost_inside_untransformed_overlay_and_scrolled_page_preserves_fixed_static_origin()
 {
    #[component]
    fn OverlayAndScrolledPageFixedGhostApp() -> MountResult<MountPlan> {
        let show = signal(true);
        css! {
            .panel {
                width: 80px;
                height: 30px;
                opacity: 1;
                transition: opacity 200ms linear;
                background-color: rgb(60, 140, 80);
            }
            .panel[data-ending-style] {
                opacity: 0;
            }
            .rel-to-fixed {
                position: relative;
                width: 60px;
                height: 24px;
                opacity: 1;
                transition: opacity 200ms linear, position 200ms linear allow-discrete;
                background-color: rgb(90, 130, 210);
            }
            .rel-to-fixed[data-ending-style] {
                position: fixed;
                opacity: 0;
            }
            .disc-left {
                position: fixed;
                width: 18px;
                height: 18px;
                left: auto;
                transition: left 200ms linear allow-discrete;
                background-color: rgb(220, 90, 60);
            }
            .panel[data-ending-style] .disc-left {
                left: 40px;
            }
        }
        view! {
            <view style="width: 320px; height: 1000px; padding-left: 20px; padding-top: 80px">
                <button aria:label="HideOv" on:click={move || show.set(false)}>"h"</button>
                // 1) 滚动页面普通流幽灵 + 视口 fixed auto 后代（流受 -50 页面滚动影响，fixed auto 保持未滚动静态位置）
                <Show when={show}>
                    <view aria:label="PageScrolledPanel" class="panel" style="margin-top: 30px">
                        <view aria:label="PageScrolledFixedAuto"
                              style="position: fixed; width: 16px; height: 16px; background-color: rgb(200, 120, 40)" />
                    </view>
                </Show>
                // 2) 未变换 frame="window" overlay 内的非 overlay 幽灵（含 fixed auto 后代与 relative -> fixed 根）
                <overlay open={true} frame="window">
                    <view style="padding-left: 10px; padding-top: 14px">
                        <Show when={show}>
                            <view aria:label="WinModalPanel" class="panel">
                                <view aria:label="WinModalFixedAuto"
                                      style="position: fixed; width: 20px; height: 20px; background-color: rgb(255, 60, 60)" />
                            </view>
                        </Show>
                        <Show when={show}>
                            <view aria:label="WinModalRelToFixed" class="rel-to-fixed" />
                        </Show>
                    </view>
                </overlay>
                // 3) 未变换锚点 overlay（anchor 100,120）内的非 overlay 幽灵（验证不混入 placement + page scroll）
                <overlay open={true} anchor-x="100" anchor-y="120" side="bottom"
                         align="start" collision="none" style="width: 120px; height: 80px">
                    <view style="padding-left: 12px; padding-top: 16px">
                        <Show when={show}>
                            <view aria:label="AnchoredPanel" class="panel">
                                <view aria:label="AnchoredFixedAuto"
                                      style="position: fixed; width: 20px; height: 20px; background-color: rgb(80, 220, 140)" />
                                <view aria:label="AnchoredDisc" class="disc-left" />
                            </view>
                        </Show>
                    </view>
                </overlay>
            </view>
        }
    }

    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| view! { <OverlayAndScrolledPageFixedGhostApp /> })
        .expect("mount");
    let vp = Viewport::new(320.0, 400.0, 1.0).unwrap();
    let paths = InteractionPaths::default();
    let mut cache = SceneCache::new();
    let snap0 = runtime.presentation().expect("snap0");

    let page_panel = label_id(&snap0, "PageScrolledPanel");
    let page_fa = label_id(&snap0, "PageScrolledFixedAuto");
    let win_panel = label_id(&snap0, "WinModalPanel");
    let win_fa = label_id(&snap0, "WinModalFixedAuto");
    let win_r2f = label_id(&snap0, "WinModalRelToFixed");
    let anchored_panel = label_id(&snap0, "AnchoredPanel");
    let anchored_fa = label_id(&snap0, "AnchoredFixedAuto");
    let anchored_disc = label_id(&snap0, "AnchoredDisc");

    // 显式注入 50px 页面垂直滚动，验证 overlay 内部幽灵绝不混入 page scroll 或 placement。
    let env = SceneEnv::default().with_scroll_offset(50);
    let s0 = Scene::build_cached(&snap0, vp, &env, &paths, &mut cache).expect("s0");
    assert_eq!(s0.scroll_offset(), 50);

    let live_page_panel = world_rect_of(&s0, page_panel);
    let live_page_fa = world_rect_of(&s0, page_fa);
    let live_win_panel = world_rect_of(&s0, win_panel);
    let live_win_fa = world_rect_of(&s0, win_fa);
    let live_win_r2f = world_rect_of(&s0, win_r2f);
    let live_anchored_panel = world_rect_of(&s0, anchored_panel);
    let live_anchored_fa = world_rect_of(&s0, anchored_fa);
    let live_anchored_disc = world_rect_of(&s0, anchored_disc);

    // 明确数值锚定，防止 live/ghost 同偏掩盖回归。
    assert!(
        (live_page_fa.y - live_page_panel.y - 50.0).abs() < 0.5,
        "page scrolled fixed auto must stay 50px below scrolled flow panel: panel={live_page_panel:?}, fa={live_page_fa:?}"
    );
    rect_approx_eq(
        live_win_panel,
        crate::layout::geometry::Rect::new(10.0, 14.0, 80.0, 30.0),
        "live WinModalPanel",
    );
    rect_approx_eq(
        live_win_fa,
        crate::layout::geometry::Rect::new(10.0, 14.0, 20.0, 20.0),
        "live WinModalFixedAuto (no +50 page scroll leak)",
    );
    rect_approx_eq(
        live_win_r2f,
        crate::layout::geometry::Rect::new(10.0, 44.0, 60.0, 24.0),
        "live WinModalRelToFixed",
    );
    rect_approx_eq(
        live_anchored_panel,
        crate::layout::geometry::Rect::new(112.0, 136.0, 80.0, 30.0),
        "live AnchoredPanel (100+12, 120+16)",
    );
    rect_approx_eq(
        live_anchored_fa,
        crate::layout::geometry::Rect::new(12.0, 16.0, 20.0, 20.0),
        "live AnchoredFixedAuto (overlay-root local Taffy coords, no placement/scroll)",
    );
    rect_approx_eq(
        live_anchored_disc,
        crate::layout::geometry::Rect::new(12.0, 16.0, 18.0, 18.0),
        "live AnchoredDisc",
    );

    runtime.click_label("HideOv").expect("hide");
    let snap1 = runtime.presentation().expect("snap1");

    // t=0ms：首帧全部幽灵根与 fixed auto 后代与 live 完全一致。
    let s_ex0 = Scene::build_cached(&snap1, vp, &env, &paths, &mut cache).expect("ex0");
    rect_approx_eq(
        world_rect_of(&s_ex0, page_panel),
        live_page_panel,
        "ex0 PageScrolledPanel",
    );
    rect_approx_eq(
        world_rect_of(&s_ex0, page_fa),
        live_page_fa,
        "ex0 PageScrolledFixedAuto",
    );
    rect_approx_eq(
        world_rect_of(&s_ex0, win_panel),
        live_win_panel,
        "ex0 WinModalPanel",
    );
    rect_approx_eq(
        world_rect_of(&s_ex0, win_fa),
        crate::layout::geometry::Rect::new(10.0, 14.0, 20.0, 20.0),
        "ex0 WinModalFixedAuto must not teleport by +(50, 50)",
    );
    rect_approx_eq(
        world_rect_of(&s_ex0, win_r2f),
        live_win_r2f,
        "ex0 WinModalRelToFixed",
    );
    rect_approx_eq(
        world_rect_of(&s_ex0, anchored_panel),
        live_anchored_panel,
        "ex0 AnchoredPanel",
    );
    rect_approx_eq(
        world_rect_of(&s_ex0, anchored_fa),
        crate::layout::geometry::Rect::new(12.0, 16.0, 20.0, 20.0),
        "ex0 AnchoredFixedAuto must not teleport by placement + page scroll",
    );
    rect_approx_eq(
        world_rect_of(&s_ex0, anchored_disc),
        live_anchored_disc,
        "ex0 AnchoredDisc",
    );

    // t=120ms：allow-discrete 翻转后，relative -> fixed 保持原位 (10, 44)，left: auto -> 40px 落到 (40, 16)。
    cache.advance(Duration::from_millis(120));
    let s120 = Scene::build_cached(&snap1, vp, &env, &paths, &mut cache).expect("s120");
    rect_approx_eq(
        world_rect_of(&s120, page_panel),
        live_page_panel,
        "s120 PageScrolledPanel",
    );
    rect_approx_eq(
        world_rect_of(&s120, page_fa),
        live_page_fa,
        "s120 PageScrolledFixedAuto",
    );
    rect_approx_eq(
        world_rect_of(&s120, win_fa),
        crate::layout::geometry::Rect::new(10.0, 14.0, 20.0, 20.0),
        "s120 WinModalFixedAuto",
    );
    rect_approx_eq(
        world_rect_of(&s120, win_r2f),
        crate::layout::geometry::Rect::new(10.0, 44.0, 60.0, 24.0),
        "s120 WinModalRelToFixed stays at (10, 44) after position: relative -> fixed flip",
    );
    rect_approx_eq(
        world_rect_of(&s120, anchored_panel),
        live_anchored_panel,
        "s120 AnchoredPanel",
    );
    rect_approx_eq(
        world_rect_of(&s120, anchored_fa),
        crate::layout::geometry::Rect::new(12.0, 16.0, 20.0, 20.0),
        "s120 AnchoredFixedAuto",
    );
    rect_approx_eq(
        world_rect_of(&s120, anchored_disc),
        crate::layout::geometry::Rect::new(40.0, 16.0, 18.0, 18.0),
        "s120 AnchoredDisc flips X to explicit 40 while preserving Y=16",
    );
}
