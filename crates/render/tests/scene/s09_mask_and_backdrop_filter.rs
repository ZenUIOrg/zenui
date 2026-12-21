//! S09 场景层集成测试：`backdrop-filter` / `mask` 固定定位包含块、视觉非命中蒙版、
//! 动效期间 `AFFECTS_FIXED_CB` 保活、S07 增量发射边界、传递性 backdrop damage 扩散与
//! `planned_encode_ops` 局部编码分流。

use std::time::Duration;

use zenui::prelude::*;
use zenui_render::{
    Damage, InteractionPaths, PaintCache, Point, Rect, Scene, SceneCache, SceneEnv, Viewport,
    planned_encode_ops,
};

fn build_scene_delta(
    rt: &mut Runtime,
    cache: &mut SceneCache,
    vp: Viewport,
    env: &SceneEnv,
    paths: &InteractionPaths,
) -> Scene {
    let update = rt.presentation_update().expect("presentation_update");
    Scene::build_cached_with_delta(update.snapshot(), update.delta(), vp, env, paths, cache)
        .expect("scene")
}

fn damage_intersects(damage: &Damage, rect: Rect) -> bool {
    if damage.is_empty() {
        return false;
    }
    if damage.is_full() {
        return true;
    }
    damage.rects().iter().any(|r| {
        r.x < rect.right() && r.right() > rect.x && r.y < rect.bottom() && r.bottom() > rect.y
    })
}

#[test]
fn s09_backdrop_filter_establishes_fixed_cb_while_mask_does_not_and_mask_is_visual_only() {
    #[component]
    fn FixedCbAndMaskHitScene() -> MountResult<MountPlan> {
        view! {
            <view style="width: 400px; height: 300px">
                <view
                    aria:label="BackdropHost"
                    style="position: absolute; left: 50px; top: 40px; width: 120px; height: 100px; backdrop-filter: blur(0px)"
                >
                    <view
                        aria:label="FixedInsideBackdrop"
                        style="position: fixed; left: 10px; top: 15px; width: 20px; height: 20px; background: #ff0000"
                    />
                </view>
                <view
                    aria:label="MaskHost"
                    style="position: absolute; left: 200px; top: 40px; width: 120px; height: 100px; background: #00ff00; mask-image: linear-gradient(to right, black 0%, black 20%, transparent 20%, transparent 100%)"
                >
                    <view
                        aria:label="FixedInsideMask"
                        style="position: fixed; left: 10px; top: 15px; width: 20px; height: 20px; background: #0000ff"
                    />
                </view>
            </view>
        }
    }

    let mut rt = Runtime::new();
    rt.mount(|| view! { <FixedCbAndMaskHitScene /> })
        .expect("mount");
    let snap = rt.presentation().expect("snap");
    let mut cache = SceneCache::new();
    let vp = Viewport::new(400.0, 300.0, 1.0).expect("vp");
    let scene = Scene::build_cached(
        &snap,
        vp,
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("scene");

    let fixed_in_bd = scene
        .node(snap.find_label("FixedInsideBackdrop").unwrap().id())
        .expect("fixed in backdrop");
    // 即使 `backdrop-filter: blur(0px)` 为恒等滤波，仍须建立 `position: fixed` 包含块 -> `(50+10, 40+15)`.
    assert_eq!(fixed_in_bd.rect().x, 60.0);
    assert_eq!(fixed_in_bd.rect().y, 55.0);

    let fixed_in_mask = scene
        .node(snap.find_label("FixedInsideMask").unwrap().id())
        .expect("fixed in mask");
    // CSS Masking 1：`mask` 不建立 `position: fixed` 包含块 -> 相对视口 `(10, 15)`.
    assert_eq!(fixed_in_mask.rect().x, 10.0);
    assert_eq!(fixed_in_mask.rect().y, 15.0);

    // CSS Masking 1：`mask` 纯视觉，不裁剪命中测试或 UIA 边界（右半透明区 x=290 仍命中 MaskHost）。
    let mask_host_id = snap.find_label("MaskHost").unwrap().id();
    let mask_host = scene.node(mask_host_id).expect("mask host");
    assert_eq!(mask_host.uia_bounds().width, 120.0);
    assert_eq!(
        scene.hit_test(Point::new(290.0, 80.0)),
        Some(mask_host_id),
        "transparent region of CSS mask must still pass hit testing"
    );
}

#[test]
fn s09_backdrop_filter_animation_retains_fixed_cb_throughout_transition() {
    #[component]
    fn AnimatedBackdropCb() -> MountResult<MountPlan> {
        let active = signal(false);
        css! {
            .anim-host {
                position: absolute;
                left: 80px;
                top: 60px;
                width: 100px;
                height: 100px;
                backdrop-filter: none;
                transition: backdrop-filter 200ms linear;
            }
            .anim-host[data-active="true"] {
                backdrop-filter: blur(8px);
            }
        }
        view! {
            <view style="width: 300px; height: 240px">
                <button
                    aria:label="ToggleBackdrop"
                    style="position: absolute; left: 0px; top: 0px; width: 0px; height: 0px; min-height: 0px; padding: 0px; border: 0px; visibility: hidden"
                    on:click={move || active.set(!active.get())}
                />
                <view
                    aria:label="AnimHost"
                    class="anim-host"
                    data:active={move || active.get().to_string()}
                >
                    <view
                        aria:label="FixedChild"
                        style="position: fixed; left: 5px; top: 7px; width: 16px; height: 16px"
                    />
                </view>
            </view>
        }
    }

    let mut rt = Runtime::new();
    rt.mount(|| view! { <AnimatedBackdropCb /> })
        .expect("mount");
    let mut cache = SceneCache::new();
    let vp = Viewport::new(300.0, 240.0, 1.0).expect("vp");
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();

    // 1. 初始 `backdrop-filter: none` -> fixed 子元素相对视口 `(5, 7)`。
    let s0 = build_scene_delta(&mut rt, &mut cache, vp, &env, &paths);
    let child_id = rt
        .presentation()
        .unwrap()
        .find_label("FixedChild")
        .unwrap()
        .id();
    assert_eq!(s0.node(child_id).unwrap().rect().x, 5.0);
    assert_eq!(s0.node(child_id).unwrap().rect().y, 7.0);

    // 2. 启动过渡 `none -> blur(8px)`：
    //    t=0 时当前值仍为 `none`（当前帧在视口 `(5, 7)`，L2 目标已落入宿主 CB `(85, 67)`）；
    //    t=100ms 中段为 `blur(4px)`，当前帧与目标帧均在宿主 CB `(85, 67)`。
    rt.click_label("ToggleBackdrop").expect("enable backdrop");
    let s1 = build_scene_delta(&mut rt, &mut cache, vp, &env, &paths);
    let n1 = s1.node(child_id).unwrap();
    assert_eq!(n1.rect().x, 5.0);
    assert_eq!(n1.rect().y, 7.0);
    assert_eq!(n1.target_visual_bounds().x, 85.0);
    assert_eq!(n1.target_visual_bounds().y, 67.0);

    cache.advance(Duration::from_millis(100));
    let s2 = build_scene_delta(&mut rt, &mut cache, vp, &env, &paths);
    assert_eq!(s2.node(child_id).unwrap().rect().x, 85.0);
    assert_eq!(s2.node(child_id).unwrap().rect().y, 67.0);

    // 推进至正向过渡完成（t=250ms），稳态停在 `blur(8px)`。
    cache.advance(Duration::from_millis(150));
    let s_settled = build_scene_delta(&mut rt, &mut cache, vp, &env, &paths);
    assert_eq!(s_settled.node(child_id).unwrap().rect().x, 85.0);
    assert!(!s_settled.is_animating());

    // 3. 反向过渡 `blur(8px) -> none`：t=0 与中段 t=100ms 当前帧仍保活 fixed CB `(85, 67)`（L2 目标已回到 `(5, 7)`），结束后回到 `(5, 7)`。
    rt.click_label("ToggleBackdrop").expect("disable backdrop");
    let s_back_t0 = build_scene_delta(&mut rt, &mut cache, vp, &env, &paths);
    assert_eq!(s_back_t0.node(child_id).unwrap().rect().x, 85.0);
    assert_eq!(
        s_back_t0.node(child_id).unwrap().target_visual_bounds().x,
        5.0
    );

    cache.advance(Duration::from_millis(100));
    let s_mid_back = build_scene_delta(&mut rt, &mut cache, vp, &env, &paths);
    assert_eq!(s_mid_back.node(child_id).unwrap().rect().x, 85.0);
    assert_eq!(s_mid_back.node(child_id).unwrap().rect().y, 67.0);
    assert_eq!(
        s_mid_back.node(child_id).unwrap().target_visual_bounds().x,
        5.0
    );

    cache.advance(Duration::from_millis(150));
    let s_done = build_scene_delta(&mut rt, &mut cache, vp, &env, &paths);
    assert_eq!(s_done.node(child_id).unwrap().rect().x, 5.0);
    assert_eq!(s_done.node(child_id).unwrap().rect().y, 7.0);
}

#[test]
fn s09_backdrop_transitive_damage_and_partial_encode_disjoint_vs_intersecting() {
    #[component]
    fn DamageScene() -> MountResult<MountPlan> {
        let behind_red = signal(true);
        let side_red = signal(true);
        css! {
            .behind {
                position: absolute;
                left: 40px;
                top: 40px;
                width: 20px;
                height: 20px;
                background: #ff0000;
            }
            .behind[data-alt="true"] {
                background: #00ff00;
            }
            .side {
                position: absolute;
                left: 320px;
                top: 20px;
                width: 40px;
                height: 40px;
                background: #ff0000;
            }
            .side[data-alt="true"] {
                background: #0000ff;
            }
        }
        view! {
            <view style="width: 400px; height: 300px">
                <button
                    aria:label="FlipBehind"
                    style="position: absolute; left: 0px; top: 0px; width: 0px; height: 0px; min-height: 0px; padding: 0px; border: 0px; visibility: hidden"
                    on:click={move || behind_red.set(!behind_red.get())}
                />
                <button
                    aria:label="FlipSide"
                    style="position: absolute; left: 0px; top: 0px; width: 0px; height: 0px; min-height: 0px; padding: 0px; border: 0px; visibility: hidden"
                    on:click={move || side_red.set(!side_red.get())}
                />
                <view
                    aria:label="Behind"
                    class="behind"
                    data:alt={move || (!behind_red.get()).to_string()}
                />
                <view
                    aria:label="Side"
                    class="side"
                    data:alt={move || (!side_red.get()).to_string()}
                />
                <view
                    aria:label="Glass1"
                    style="position: absolute; left: 30px; top: 30px; width: 100px; height: 100px; backdrop-filter: blur(8px)"
                />
                <view
                    aria:label="Glass2"
                    style="position: absolute; left: 100px; top: 100px; width: 100px; height: 100px; backdrop-filter: blur(8px)"
                />
            </view>
        }
    }

    let mut rt = Runtime::new();
    rt.mount(|| view! { <DamageScene /> }).expect("mount");
    let mut cache = SceneCache::new();
    let mut paint = PaintCache::new();
    let vp = Viewport::new(400.0, 300.0, 1.0).expect("vp");
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();

    // 帧 0：全量提交基线。
    let s0 = build_scene_delta(&mut rt, &mut cache, vp, &env, &paths);
    let _ = paint.prepare(&s0);
    paint.commit();

    // 帧 1：修改严格不相交的 `Side`（x=320..360）-> 不扩散至 Glass1/Glass2，且允许局部编码！
    rt.click_label("FlipSide").expect("flip side");
    let s1 = build_scene_delta(&mut rt, &mut cache, vp, &env, &paths);
    let stats1 = paint.prepare(&s1);
    assert!(
        !damage_intersects(stats1.damage(), Rect::new(30.0, 30.0, 100.0, 100.0)),
        "disjoint sibling change must not dirty Glass1: {:?}",
        stats1.damage()
    );
    let (_, partial1) = planned_encode_ops(&s1, &paint, 1.0);
    assert!(
        partial1,
        "disjoint damage on page with static backdrop-filter must keep partial encode fast path"
    );
    paint.commit();

    // 帧 2：修改位于 `Glass1` 后方的 `Behind`（x=40..60）-> damage 传递扩散至 Glass1 与重叠的 Glass2，并回退全帧波次。
    rt.click_label("FlipBehind").expect("flip behind");
    let s2 = build_scene_delta(&mut rt, &mut cache, vp, &env, &paths);
    let stats2 = paint.prepare(&s2);
    assert!(
        damage_intersects(stats2.damage(), Rect::new(170.0, 170.0, 20.0, 20.0)),
        "damage behind Glass1 must transitively expand to overlapping Glass2: {:?}",
        stats2.damage()
    );
    let (_, partial2) = planned_encode_ops(&s2, &paint, 1.0);
    assert!(
        !partial2,
        "damage hitting backdrop-filter input must fall back from partial encode to full-frame wave render"
    );
}

#[test]
fn s09_incremental_emit_invalidates_border_radius_changes_on_backdrop_and_mask() {
    #[component]
    fn RadiusBackdropScene() -> MountResult<MountPlan> {
        let rounded = signal(false);
        css! {
            .glass-box {
                width: 100px;
                height: 100px;
                border-radius: 0px;
                backdrop-filter: blur(6px);
                background: rgba(255, 255, 255, 0.2);
            }
            .glass-box[data-rounded="true"] {
                border-radius: 40px;
            }
        }
        view! {
            <view style="width: 200px; height: 200px">
                <button
                    aria:label="ToggleRound"
                    style="position: absolute; left: 0px; top: 0px; width: 0px; height: 0px; min-height: 0px; padding: 0px; border: 0px; visibility: hidden"
                    on:click={move || rounded.set(!rounded.get())}
                />
                <view
                    aria:label="GlassBox"
                    class="glass-box"
                    data:rounded={move || rounded.get().to_string()}
                />
            </view>
        }
    }

    let mut rt = Runtime::new();
    rt.mount(|| view! { <RadiusBackdropScene /> })
        .expect("mount");
    let mut cache = SceneCache::new();
    let mut paint = PaintCache::new();
    let vp = Viewport::new(200.0, 200.0, 1.0).expect("vp");
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();

    let s0 = build_scene_delta(&mut rt, &mut cache, vp, &env, &paths);
    let _ = paint.prepare(&s0);
    paint.commit();

    rt.click_label("ToggleRound").expect("toggle round");
    let s1 = build_scene_delta(&mut rt, &mut cache, vp, &env, &paths);
    let stats = paint.prepare(&s1);
    assert!(
        !stats.damage().is_empty(),
        "border-radius change on backdrop-filter element must fall back from Tier 1A and emit damage"
    );
    let glass_id = rt
        .presentation()
        .unwrap()
        .find_label("GlassBox")
        .unwrap()
        .id();
    assert_eq!(s1.node(glass_id).unwrap().resolved_style().radius(), 40.0);
}
