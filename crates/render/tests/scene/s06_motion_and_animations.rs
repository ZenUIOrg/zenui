//! S06 场景级综合集成测试：四域（Paint / Text / Layout / Discrete）计算值过渡、Oklab 颜色与
//! `currentColor`/继承动画同步、布局动画当前帧命中/UIA 与 L2 目标布局焦点显露/浮层放置隔离、
//! `@keyframes`（多停点、`var()`、`::after`、`steps()`、`linear()`、方向/填充/暂停与 Tailwind 内置）、
//! `@starting-style`（顶层/嵌套/`starting:`）、统一 Presence（原子入场、活体 `inert` 折叠退出、
//! 无限子动画不阻塞退出、中途重入平滑反转）以及 `prefers-reduced-motion`/高对比度/确定性时钟可复现性。

use std::time::Duration;

use zenui::prelude::*;
use zenui::style::Color;
use zenui_render::{
    InteractionPaths, Point, PseudoSlot, Scene, SceneCache, SceneEnv, Viewport, accessibility,
};

fn vp(w: f32, h: f32) -> Viewport {
    Viewport::new(w, h, 1.0).expect("viewport")
}

fn literal_rgba(c: Option<Color>) -> [u8; 4] {
    match c {
        Some(Color::Literal(rgba)) => rgba,
        other => panic!("expected literal RGBA color, found {other:?}"),
    }
}

#[test]
fn s06_paint_text_layout_and_discrete_transitions_interpolate_and_follow_css_rules() {
    #[component]
    fn MotionApp() -> MountResult<MountPlan> {
        let active = signal(false);
        let vis_hidden = signal(false);
        let disp_none = signal(false);
        css! {
            .panel {
                width: 100px;
                height: 40px;
                padding-left: 10px;
                font-size: 16px;
                background-color: rgb(255, 0, 0);
                opacity: 1;
                transition:
                    width 200ms linear,
                    height 200ms linear,
                    padding-left 200ms linear,
                    font-size 200ms linear,
                    background-color 200ms linear,
                    opacity 100ms linear 100ms;
            }
            .panel[data-active="true"] {
                width: 200px;
                height: 120px;
                padding-left: 30px;
                font-size: 32px;
                background-color: rgb(0, 0, 255);
                opacity: 0.2;
            }
            .grid-acc {
                display: grid;
                grid-template-rows: 0fr;
                width: 120px;
                transition: grid-template-rows 200ms linear;
            }
            .grid-acc[data-active="true"] {
                grid-template-rows: 1fr;
            }
            .grid-acc-inner {
                overflow: hidden;
                min-height: 0px;
            }
            .grid-acc-content {
                height: 60px;
            }
            .vis-box {
                width: 40px;
                height: 40px;
                visibility: visible;
                transition: visibility 200ms linear;
            }
            .vis-box[data-hidden="true"] {
                visibility: hidden;
            }
            .disp-box {
                display: flex;
                width: 40px;
                height: 40px;
                opacity: 1;
                transition: display 200ms allow-discrete, opacity 200ms linear;
            }
            .disp-box[data-gone="true"] {
                display: none;
                opacity: 0;
            }
        }
        view! {
            <view style="width: 400px; height: 400px; display: flex; flex-direction: column">
                <button aria:label="ToggleActive" on:click={move || active.set(!active.get())}>"A"</button>
                <button aria:label="ToggleVis" on:click={move || vis_hidden.set(!vis_hidden.get())}>"V"</button>
                <button aria:label="ToggleDisp" on:click={move || disp_none.set(!disp_none.get())}>"D"</button>
                <view aria:label="Panel" class="panel" data:active={move || active.get().to_string()}>
                    <text>"Hi"</text>
                </view>
                <view aria:label="GridAcc" class="grid-acc" data:active={move || active.get().to_string()}>
                    <view aria:label="GridAccInner" class="grid-acc-inner">
                        <view class="grid-acc-content" />
                    </view>
                </view>
                <view aria:label="VisBox" class="vis-box" data:hidden={move || vis_hidden.get().to_string()} />
                <view aria:label="DispBox" class="disp-box" data:gone={move || disp_none.get().to_string()} />
            </view>
        }
    }

    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime.mount(|| view! { <MotionApp /> }).expect("mount");

    let mut cache = SceneCache::new();
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();

    let snap0 = runtime.presentation().expect("snap0");
    let panel_id = snap0.find_label("Panel").unwrap().id();
    let acc_id = snap0.find_label("GridAcc").unwrap().id();
    let vis_id = snap0.find_label("VisBox").unwrap().id();
    let disp_id = snap0.find_label("DispBox").unwrap().id();

    let s0 = Scene::build_cached(&snap0, vp(400.0, 400.0), &env, &paths, &mut cache).expect("s0");
    assert_eq!(s0.node(panel_id).unwrap().rect().width, 100.0);
    assert_eq!(s0.node(acc_id).unwrap().rect().height, 0.0);

    // 触发四域过渡：width/height/padding/font-size/background-color(Oklab)/opacity(delay=100ms)/grid 0fr->1fr。
    runtime.click_label("ToggleActive").expect("toggle active");
    runtime.click_label("ToggleVis").expect("toggle vis");
    runtime.click_label("ToggleDisp").expect("toggle disp");
    let snap1 = runtime.presentation().expect("snap1");
    let s_t0 = Scene::build_cached(&snap1, vp(400.0, 400.0), &env, &paths, &mut cache).expect("t0");
    assert!(s_t0.is_animating());
    // t=0ms 尚未跳跃，opacity 仍在 100ms delay 内保持 1.0。
    assert_eq!(s_t0.node(panel_id).unwrap().rect().width, 100.0);
    assert!((s_t0.node(panel_id).unwrap().resolved_style().opacity() - 1.0).abs() < 1e-3);

    // 推进 100ms（50% 处）：width=150, height=80, font-size=24, grid-acc 中间高度 >0 且 <60，
    // Oklab 红->蓝中点绝不等于 sRGB 线性中点 [128, 0, 128, 255]；opacity 刚结束 delay 仍接近 1.0；
    // visibility: visible->hidden 在 (0,1) 仍可见；display: flex->none (allow-discrete) 仍驻留场景。
    cache.advance(Duration::from_millis(100));
    let s_mid =
        Scene::build_cached(&snap1, vp(400.0, 400.0), &env, &paths, &mut cache).expect("mid");
    let panel_mid = s_mid.node(panel_id).unwrap();
    assert!(
        (panel_mid.rect().width - 150.0).abs() < 1.0,
        "{:?}",
        panel_mid.rect()
    );
    assert!(
        (panel_mid.rect().height - 80.0).abs() < 1.0,
        "{:?}",
        panel_mid.rect()
    );
    assert!((panel_mid.resolved_style().font_size() - 24.0).abs() < 0.5);
    let mid_bg = literal_rgba(panel_mid.resolved_style().background());
    let expected_oklab = zenui_style::cascade::animate::interpolate_color_oklab(
        zenui_style::cascade::ColorRgba([255, 0, 0, 255]),
        zenui_style::cascade::ColorRgba([0, 0, 255, 255]),
        0.5,
    )
    .to_array();
    assert_eq!(mid_bg, expected_oklab, "color transition must use Oklab");
    assert_ne!(
        mid_bg,
        [128, 0, 128, 255],
        "Oklab midpoint must differ from sRGB linear"
    );
    assert!(
        (panel_mid.resolved_style().opacity() - 1.0).abs() < 0.02,
        "opacity has 100ms delay so it stays 1.0 at t=100ms"
    );
    let acc_h = s_mid.node(acc_id).unwrap().rect().height;
    assert!(
        acc_h > 10.0 && acc_h < 50.0,
        "0fr -> 1fr mid height={acc_h}"
    );
    assert!(
        s_mid
            .node(vis_id)
            .unwrap()
            .resolved_style()
            .is_css_visible(),
        "CSS Transitions 1 visibility visible->hidden stays visible until t=1"
    );
    assert!(
        s_mid.node(disp_id).is_some(),
        "CSS Transitions 2 display: flex->none with allow-discrete keeps box in (0,1)"
    );

    // 推进 50ms（总 t=150ms）：opacity(delay=100, dur=100) 走过 50% -> ~0.6。
    cache.advance(Duration::from_millis(50));
    let s_150 =
        Scene::build_cached(&snap1, vp(400.0, 400.0), &env, &paths, &mut cache).expect("t150");
    let op_150 = s_150.node(panel_id).unwrap().resolved_style().opacity();
    assert!(
        (op_150 - 0.6).abs() < 0.05,
        "expected opacity ~0.6 at t=150ms, got {op_150}"
    );

    // 推进 50ms（总 t=200ms）：全部过渡落稳，visibility 变 hidden，display 变 none 从场景移除。
    cache.advance(Duration::from_millis(50));
    let s_end =
        Scene::build_cached(&snap1, vp(400.0, 400.0), &env, &paths, &mut cache).expect("end");
    assert!(!s_end.is_animating());
    assert_eq!(s_end.node(panel_id).unwrap().rect().width, 200.0);
    assert_eq!(s_end.node(acc_id).unwrap().rect().height, 60.0);
    assert!(
        !s_end
            .node(vis_id)
            .unwrap()
            .resolved_style()
            .is_css_visible()
    );
    assert!(
        s_end.node(disp_id).is_none(),
        "display: none completes after allow-discrete duration"
    );

    // 测试 CSS Transitions 1 反向缩短因子：从 200 -> 100 跑 50ms（width=175, 25% 进度）时立即反转回 200，
    // 新时长按 25% 缩短为 ~50ms（因此仅推进 50ms 就应落稳到 200px，而非完整 200ms）。
    runtime
        .click_label("ToggleActive")
        .expect("reverse to false");
    let snap2 = runtime.presentation().expect("snap2");
    Scene::build_cached(&snap2, vp(400.0, 400.0), &env, &paths, &mut cache).expect("rev start");
    cache.advance(Duration::from_millis(50));
    let s_rev_mid =
        Scene::build_cached(&snap2, vp(400.0, 400.0), &env, &paths, &mut cache).expect("rev mid");
    assert!((s_rev_mid.node(panel_id).unwrap().rect().width - 175.0).abs() < 1.0);

    runtime
        .click_label("ToggleActive")
        .expect("reverse back to true");
    let snap3 = runtime.presentation().expect("snap3");
    Scene::build_cached(&snap3, vp(400.0, 400.0), &env, &paths, &mut cache).expect("rev2 start");
    cache.advance(Duration::from_millis(55));
    let s_rev2 =
        Scene::build_cached(&snap3, vp(400.0, 400.0), &env, &paths, &mut cache).expect("rev2 end");
    assert!(
        (s_rev2.node(panel_id).unwrap().rect().width - 200.0).abs() < 0.5,
        "reversing shortening factor should finish shortened return within ~50ms, got {}",
        s_rev2.node(panel_id).unwrap().rect().width
    );
}

#[test]
fn s06_oklab_color_interpolation_inherited_color_and_current_color_resync() {
    #[component]
    fn ColorTree() -> MountResult<MountPlan> {
        let shifted = signal(false);
        css! {
            .parent {
                color: rgb(255, 0, 0);
                border: 2px solid currentColor;
                background-color: transparent;
                transition: color 200ms linear, background-color 200ms linear;
            }
            .parent[data-shifted="true"] {
                color: rgb(0, 0, 255);
                background-color: rgb(0, 0, 255);
            }
            .child-inherit {
                border: 2px solid currentColor;
            }
            .child-explicit {
                color: rgb(0, 128, 0);
            }
        }
        view! {
            <view style="width: 300px; height: 200px">
                <button aria:label="Shift" on:click={move || shifted.set(!shifted.get())}>"Go"</button>
                <view aria:label="Parent" class="parent" data:shifted={move || shifted.get().to_string()}>
                    <view aria:label="ChildInherit" class="child-inherit"><text>"A"</text></view>
                    <view aria:label="ChildExplicit" class="child-explicit"><text>"B"</text></view>
                </view>
            </view>
        }
    }

    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime.mount(|| view! { <ColorTree /> }).expect("mount");
    let mut cache = SceneCache::new();
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();

    let snap0 = runtime.presentation().expect("snap0");
    let parent_id = snap0.find_label("Parent").unwrap().id();
    let inherit_id = snap0.find_label("ChildInherit").unwrap().id();
    let explicit_id = snap0.find_label("ChildExplicit").unwrap().id();
    Scene::build_cached(&snap0, vp(300.0, 200.0), &env, &paths, &mut cache).expect("s0");

    runtime.click_label("Shift").expect("shift");
    let snap1 = runtime.presentation().expect("snap1");
    Scene::build_cached(&snap1, vp(300.0, 200.0), &env, &paths, &mut cache).expect("t0");
    cache.advance(Duration::from_millis(100));
    let mid = Scene::build_cached(&snap1, vp(300.0, 200.0), &env, &paths, &mut cache).expect("mid");

    let expected_mid = zenui_style::cascade::animate::interpolate_color_oklab(
        zenui_style::cascade::ColorRgba([255, 0, 0, 255]),
        zenui_style::cascade::ColorRgba([0, 0, 255, 255]),
        0.5,
    )
    .to_array();
    let parent_el = mid.node(parent_id).unwrap();
    let inherit_el = mid.node(inherit_id).unwrap();
    let explicit_el = mid.node(explicit_id).unwrap();

    assert_eq!(
        literal_rgba(parent_el.resolved_style().text_color()),
        expected_mid
    );
    assert_eq!(
        literal_rgba(parent_el.resolved_style().border_color()),
        expected_mid,
        "parent border-color: currentColor must resync to animated color"
    );
    assert_eq!(
        literal_rgba(inherit_el.resolved_style().text_color()),
        expected_mid,
        "unwritten child must receive parent's animated color via inherited delta"
    );
    assert_eq!(
        literal_rgba(inherit_el.resolved_style().border_color()),
        expected_mid,
        "child border-color: currentColor must resync to inherited animated color"
    );
    assert_eq!(
        literal_rgba(explicit_el.resolved_style().text_color()),
        [0, 128, 0, 255],
        "explicit child color must not be overwritten by parent animated color"
    );
    // `transparent -> rgb(0, 0, 255)` 的 powerless channel：纯蓝半透明（绝不变灰）。
    let bg_mid = literal_rgba(parent_el.resolved_style().background());
    assert_eq!((bg_mid[0], bg_mid[1], bg_mid[2]), (0, 0, 255));
    assert!(
        (i16::from(bg_mid[3]) - 128).abs() <= 1,
        "alpha={:?}",
        bg_mid
    );
}

#[test]
fn s06_layout_transition_current_frame_hit_uia_vs_l2_target_reveal_and_overlay() {
    #[component]
    fn TargetLayoutApp() -> MountResult<MountPlan> {
        let expanded = signal(false);
        let anchor_ref = element_ref();
        css! {
            .scroller {
                width: 240px;
                height: 160px;
                overflow-y: auto;
                display: flex;
                flex-direction: column;
            }
            .expander {
                width: 200px;
                height: 40px;
                flex-shrink: 0;
                transition: height 200ms linear;
            }
            .expander[data-expanded="true"] {
                height: 140px;
            }
            .anchor-btn {
                width: 120px;
                height: 30px;
                flex-shrink: 0;
            }
        }
        view! {
            <view style="width: 300px; height: 300px; display: flex; flex-direction: column">
                <button aria:label="Expand" on:click={move || expanded.set(true)}>"E"</button>
                <view aria:label="Scroller" class="scroller">
                    <view aria:label="Expander" class="expander" data:expanded={move || expanded.get().to_string()} />
                    <button ref={anchor_ref} aria:label="AnchorBtn" class="anchor-btn">"Anchor"</button>
                    <overlay
                        aria:label="AnchoredPop"
                        anchor={anchor_ref}
                        anchor-facts="none"
                        open={true}
                        side="bottom"
                        align="start"
                        style="width: 80px; height: 24px; background-color: rgb(20, 40, 60)"
                    />
                </view>
            </view>
        }
    }

    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| view! { <TargetLayoutApp /> })
        .expect("mount");
    let mut cache = SceneCache::new();
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();

    let snap0 = runtime.presentation().expect("snap0");
    let expander_id = snap0.find_label("Expander").unwrap().id();
    let anchor_id = snap0.find_label("AnchorBtn").unwrap().id();
    let pop_id = snap0.find_label("AnchoredPop").unwrap().id();
    let scroller_id = snap0.find_label("Scroller").unwrap().id();

    let s0 = Scene::build_cached(&snap0, vp(300.0, 300.0), &env, &paths, &mut cache).expect("s0");
    let base_y = s0.node(expander_id).unwrap().rect().y;

    // 展开 40 -> 140px，推进到 t=100ms（当前高度=90px，L2 目标高度=140px）。
    runtime.click_label("Expand").expect("expand");
    let snap1 = runtime.presentation().expect("snap1");
    Scene::build_cached(&snap1, vp(300.0, 300.0), &env, &paths, &mut cache).expect("t0");
    cache.advance(Duration::from_millis(100));
    let mid = Scene::build_cached(&snap1, vp(300.0, 300.0), &env, &paths, &mut cache).expect("mid");

    let anchor_mid = mid.node(anchor_id).unwrap();
    let cur_anchor_y = base_y + 90.0;
    let target_anchor_y = base_y + 140.0;
    assert!(
        (anchor_mid.rect().y - cur_anchor_y).abs() < 1.0,
        "current-frame anchor y expected ~{cur_anchor_y}, got {}",
        anchor_mid.rect().y
    );
    assert!(
        (anchor_mid.uia_bounds().y - cur_anchor_y).abs() < 1.0,
        "UIA bounds must follow current-frame layout: {:?}",
        anchor_mid.uia_bounds()
    );
    assert!(
        (anchor_mid.target_visual_bounds().y - target_anchor_y).abs() < 1.0,
        "L2 target_visual_bounds must reflect final target layout ~{target_anchor_y}, got {:?}",
        anchor_mid.target_visual_bounds()
    );

    // 命中测试严格使用当前帧几何。
    assert_eq!(
        mid.hit_test(Point::new(20.0, cur_anchor_y + 10.0)),
        Some(anchor_id),
        "hit_test must hit current-frame animated rect"
    );
    assert_ne!(
        mid.hit_test(Point::new(20.0, target_anchor_y + 10.0)),
        Some(anchor_id),
        "hit_test must not prematurely hit target rect"
    );

    // 焦点显露与 overlay 锚点放置均消费 L2 目标布局，不在中间帧抖动。
    let reveal = mid.scroll_offsets_to_reveal(anchor_id);
    let scroller_reveal = reveal
        .iter()
        .find(|(id, _)| *id == Some(scroller_id))
        .map(|(_, off)| off.y())
        .unwrap_or(0);
    // 目标锚点底边 = 140 + 30 = 170 > 滚动容器高度 160 -> 需要向下滚至少 10px。
    assert!(
        scroller_reveal >= 10,
        "focus reveal must target L2 final layout (170 > 160), got scroll_y={scroller_reveal}"
    );
    let pop_y_mid = mid.node(pop_id).unwrap().rect().y;
    assert!(
        pop_y_mid >= target_anchor_y + 29.0,
        "overlay placement must anchor to L2 target rect (>={}), got {pop_y_mid}",
        target_anchor_y + 29.0
    );
}

#[test]
fn s06_keyframes_multi_stop_vars_pseudo_easing_play_state_and_tailwind_builtins() {
    #[component]
    fn KeyframeApp() -> MountResult<MountPlan> {
        let paused = signal(false);
        css! {
            @keyframes slide-fade {
                0% { opacity: 0.2; transform: translateX(0px); }
                50% { opacity: var(--peak, 0.8); transform: translateX(40px); }
                100% { opacity: 1; transform: translateX(80px); }
            }
            @keyframes step-move {
                from { width: 20px; }
                to { width: 100px; }
            }
            @keyframes badge-pop {
                from { opacity: 0.1; }
                to { opacity: 0.9; }
            }
            .kf-box {
                --peak: 0.6;
                width: 40px;
                height: 40px;
                animation: slide-fade 200ms linear 0ms 2 alternate both;
            }
            .kf-box[data-paused="true"] {
                animation-play-state: paused;
            }
            .kf-step {
                height: 20px;
                animation: step-move 200ms steps(4, end) forwards;
            }
            .kf-pseudo {
                width: 60px;
                height: 30px;
            }
            .kf-pseudo::after {
                content: "!";
                display: block;
                width: 10px;
                height: 10px;
                animation: badge-pop 200ms linear forwards;
            }
        }
        view! {
            <view style="width: 300px; height: 300px">
                <button aria:label="TogglePause" on:click={move || paused.set(!paused.get())}>"P"</button>
                <view aria:label="KfBox" class="kf-box" data:paused={move || paused.get().to_string()} />
                <view aria:label="KfStep" class="kf-step" />
                <view aria:label="KfPseudo" class="kf-pseudo" />
                <view aria:label="TwSpin" class="w-10 h-10 animate-spin" />
                <view aria:label="TwPing" class="w-10 h-10 animate-ping" />
                <view aria:label="TwPulse" class="w-10 h-10 animate-pulse" />
                <view aria:label="TwBounce" class="w-10 h-10 animate-bounce" />
            </view>
        }
    }

    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime.mount(|| view! { <KeyframeApp /> }).expect("mount");
    let mut cache = SceneCache::new();
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();

    let snap0 = runtime.presentation().expect("snap0");
    let kf_id = snap0.find_label("KfBox").unwrap().id();
    let step_id = snap0.find_label("KfStep").unwrap().id();
    let pseudo_id = snap0.find_label("KfPseudo").unwrap().id();
    let spin_id = snap0.find_label("TwSpin").unwrap().id();
    let ping_id = snap0.find_label("TwPing").unwrap().id();
    let pulse_id = snap0.find_label("TwPulse").unwrap().id();
    let bounce_id = snap0.find_label("TwBounce").unwrap().id();

    let s0 = Scene::build_cached(&snap0, vp(300.0, 300.0), &env, &paths, &mut cache).expect("s0");
    assert!((s0.node(kf_id).unwrap().resolved_style().opacity() - 0.2).abs() < 0.02);
    assert_eq!(s0.node(step_id).unwrap().rect().width, 20.0);

    // t=100ms（50%）：var(--peak)=0.6，translateX=40px；steps(4, end) 在 0.5 跳至第 2 阶（20 + 80*0.5 = 60px）；
    // ::after 伪元素 opacity = 0.5；Tailwind animate-spin 实际旋转偏离单位矩阵。
    cache.advance(Duration::from_millis(100));
    let s100 =
        Scene::build_cached(&snap0, vp(300.0, 300.0), &env, &paths, &mut cache).expect("s100");
    assert!((s100.node(kf_id).unwrap().resolved_style().opacity() - 0.6).abs() < 0.02);
    assert!((s100.node(kf_id).unwrap().visual_bounds().x - 40.0).abs() < 1.0);
    assert!((s100.node(step_id).unwrap().rect().width - 60.0).abs() < 0.5);
    let spin_m = s100.node(spin_id).unwrap().world_transform_components();
    assert!(
        spin_m[1].abs() > 0.2 && spin_m[2].abs() > 0.2,
        "animate-spin must rotate transform at t=100ms (36deg), got matrix {spin_m:?}"
    );
    let after_el = s100
        .pseudo_elements()
        .iter()
        .find(|p| p.owner() == pseudo_id && p.slot() == PseudoSlot::After)
        .expect("::after pseudo element");
    assert!(
        (after_el.resolved_style().opacity() - 0.5).abs() < 0.05,
        "::after @keyframes opacity={}",
        after_el.resolved_style().opacity()
    );

    // 暂停 KfBox，再推进 500ms（Tailwind 1s 周期 ping/bounce 过半），KfBox 仍冻结在 0.6 / 40px！
    runtime.click_label("TogglePause").expect("pause");
    let snap_p = runtime.presentation().expect("snap_p");
    Scene::build_cached(&snap_p, vp(300.0, 300.0), &env, &paths, &mut cache).expect("p0");
    cache.advance(Duration::from_millis(500));
    let s600 =
        Scene::build_cached(&snap_p, vp(300.0, 300.0), &env, &paths, &mut cache).expect("s600");
    assert!(
        (s600.node(kf_id).unwrap().resolved_style().opacity() - 0.6).abs() < 0.02,
        "paused animation must freeze elapsed time"
    );
    // Tailwind `animate-ping` (1s) 在 t=600ms 已有明显透明与放大，`animate-pulse` (2s) 偏离 1.0，`animate-bounce` (1s) 在垂直位移动画中。
    assert!(s600.node(ping_id).unwrap().resolved_style().opacity() < 0.8);
    assert!(s600.node(pulse_id).unwrap().resolved_style().opacity() < 0.95);
    let b0 = s0.node(bounce_id).unwrap().visual_bounds().y;
    let b600 = s600.node(bounce_id).unwrap().visual_bounds().y;
    assert!(
        (b600 - b0).abs() > 0.5,
        "animate-bounce must animate Y transform: b0={b0}, b600={b600}"
    );

    // 恢复运行并推进 300ms（alternate 第 2 轮结束回落到 0% 起点 0.2，fill-mode: both 保持 0.2）。
    runtime.click_label("TogglePause").expect("resume");
    let snap_r = runtime.presentation().expect("snap_r");
    Scene::build_cached(&snap_r, vp(300.0, 300.0), &env, &paths, &mut cache).expect("r0");
    cache.advance(Duration::from_millis(320));
    let s_done =
        Scene::build_cached(&snap_r, vp(300.0, 300.0), &env, &paths, &mut cache).expect("done");
    assert!(
        (s_done.node(kf_id).unwrap().resolved_style().opacity() - 0.2).abs() < 0.03,
        "2 alternate iterations with fill: both must settle at 0% stop (0.2), got {}",
        s_done.node(kf_id).unwrap().resolved_style().opacity()
    );
}

#[test]
fn s06_starting_style_top_level_nested_and_tailwind_starting_variant() {
    #[component]
    fn StartingApp() -> MountResult<MountPlan> {
        let shown = signal(false);
        css! {
            .top-start {
                width: 40px;
                height: 40px;
                opacity: 1;
                transition: opacity 200ms linear;
            }
            @starting-style {
                .top-start {
                    opacity: 0;
                }
            }
            .nested-start {
                width: 40px;
                height: 40px;
                opacity: 1;
                transition: opacity 200ms linear;
                @starting-style {
                    opacity: 0;
                }
            }
            .disp-toggle {
                display: none;
                width: 40px;
                height: 40px;
                opacity: 1;
                transition: opacity 200ms linear;
                @starting-style {
                    opacity: 0;
                }
            }
            .disp-toggle[data-open="true"] {
                display: flex;
            }
        }
        view! {
            <view style="width: 300px; height: 300px">
                <button aria:label="ShowAll" on:click={move || shown.set(true)}>"Show"</button>
                <view aria:label="DispToggle" class="disp-toggle" data:open={move || shown.get().to_string()} />
                <Show when={move || shown.get()}>
                    <view aria:label="TopStart" class="top-start" />
                    <view aria:label="NestedStart" class="nested-start" />
                    <view aria:label="TwStart" class="w-10 h-10 opacity-100 starting:opacity-0 transition-opacity duration-200 ease-linear" />
                </Show>
            </view>
        }
    }

    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime.mount(|| view! { <StartingApp /> }).expect("mount");
    let mut cache = SceneCache::new();
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();

    let snap0 = runtime.presentation().expect("snap0");
    let disp_id = snap0.find_label("DispToggle").unwrap().id();
    let s0 = Scene::build_cached(&snap0, vp(300.0, 300.0), &env, &paths, &mut cache).expect("s0");
    assert!(s0.node(disp_id).is_none());

    runtime.click_label("ShowAll").expect("show");
    let snap1 = runtime.presentation().expect("snap1");
    let top_id = snap1.find_label("TopStart").unwrap().id();
    let nested_id = snap1.find_label("NestedStart").unwrap().id();
    let tw_id = snap1.find_label("TwStart").unwrap().id();

    // 1 帧原子入场：t=0ms 全员起点 opacity=0 且立即进入运行态（无闪烁）。
    let s_t0 = Scene::build_cached(&snap1, vp(300.0, 300.0), &env, &paths, &mut cache).expect("t0");
    assert!(s_t0.is_animating());
    for (name, id) in [
        ("TopStart", top_id),
        ("NestedStart", nested_id),
        ("TwStart", tw_id),
        ("DispToggle", disp_id),
    ] {
        let op = s_t0.node(id).unwrap().resolved_style().opacity();
        assert!(
            op < 0.05,
            "{name} must start at opacity 0 on mount frame, got {op}"
        );
    }

    // t=100ms 均处在 ~0.5。
    cache.advance(Duration::from_millis(100));
    let s_mid =
        Scene::build_cached(&snap1, vp(300.0, 300.0), &env, &paths, &mut cache).expect("mid");
    for (name, id) in [
        ("TopStart", top_id),
        ("NestedStart", nested_id),
        ("TwStart", tw_id),
        ("DispToggle", disp_id),
    ] {
        let op = s_mid.node(id).unwrap().resolved_style().opacity();
        assert!(
            (op - 0.5).abs() < 0.08,
            "{name} mid opacity expected ~0.5, got {op}"
        );
    }

    // t=200ms 落稳到 1.0。
    cache.advance(Duration::from_millis(100));
    let s_end =
        Scene::build_cached(&snap1, vp(300.0, 300.0), &env, &paths, &mut cache).expect("end");
    assert!(!s_end.is_animating());
    for (name, id) in [
        ("TopStart", top_id),
        ("NestedStart", nested_id),
        ("TwStart", tw_id),
        ("DispToggle", disp_id),
    ] {
        let op = s_end.node(id).unwrap().resolved_style().opacity();
        assert!(
            (op - 1.0).abs() < 1e-3,
            "{name} end opacity expected 1.0, got {op}"
        );
    }
}

#[test]
fn s06_unified_presence_enter_live_inert_exit_collapse_and_infinite_child() {
    #[component]
    fn PresenceApp() -> MountResult<MountPlan> {
        let open = signal(true);
        css! {
            .card {
                width: 160px;
                height: 80px;
                opacity: 1;
                background-color: rgb(30, 120, 220);
                transition: height 200ms linear, opacity 200ms linear;
            }
            .card[data-starting-style] {
                height: 0px;
                opacity: 0;
            }
            .card[data-ending-style] {
                height: 0px;
                opacity: 0;
            }
        }
        view! {
            <view style="width: 300px; height: 300px">
                <button aria:label="ToggleOpen" on:click={move || open.set(!open.get())}>"T"</button>
                <Show when={move || open.get()}>
                    <view aria:label="PresenceCard" class="card">
                        <view aria:label="InnerSpinner" class="w-6 h-6 animate-spin" />
                    </view>
                </Show>
            </view>
        }
    }

    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime.mount(|| view! { <PresenceApp /> }).expect("mount");
    let mut cache = SceneCache::new();
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();

    let snap0 = runtime.presentation().expect("snap0");
    let card_id = snap0.find_label("PresenceCard").unwrap().id();

    // 1. 原子入场：从 data-starting-style (0px, opacity 0) -> (80px, opacity 1)。
    let s0 = Scene::build_cached(&snap0, vp(300.0, 300.0), &env, &paths, &mut cache).expect("s0");
    assert_eq!(s0.node(card_id).unwrap().rect().height, 0.0);
    assert!(s0.entered_overlay_roots().is_empty());

    cache.advance(Duration::from_millis(200));
    let s_entered =
        Scene::build_cached(&snap0, vp(300.0, 300.0), &env, &paths, &mut cache).expect("entered");
    assert_eq!(s_entered.node(card_id).unwrap().rect().height, 80.0);
    assert!(
        s_entered.entered_overlay_roots().contains(&card_id),
        "enterfinished fact must fire once finite enter completes"
    );

    // 2. 卸载退场：节点立即退出 Scene::elements / hit_test / AccessibilitySnapshot（inert），
    //    同时作为活体布局退出幽灵继续执行 200ms 高度折叠 + 淡出，且内部无限 animate-spin 绝不阻塞退场完成！
    runtime.click_label("ToggleOpen").expect("close");
    let snap_closed = runtime.presentation().expect("snap_closed");
    let s_exit0 =
        Scene::build_cached(&snap_closed, vp(300.0, 300.0), &env, &paths, &mut cache).expect("ex0");
    assert!(
        s_exit0.node(card_id).is_none(),
        "exiting ghost must not appear in Scene::elements"
    );
    assert!(
        s_exit0.exiting_overlay_roots().contains(&card_id),
        "exiting presence root must be reported while exit animation runs"
    );
    let a11y_exit = accessibility::build(&snap_closed, &s_exit0, "Presence", true);
    assert!(
        a11y_exit.node(card_id).is_none(),
        "exiting ghost must be inert and excluded from UIA tree"
    );
    assert!(s_exit0.is_animating());

    // 推进 100ms（退出中点）：幽灵仍在运行，展示列表比活跃条目多出嫁接条目，命中测试返回非 card_id。
    cache.advance(Duration::from_millis(100));
    let s_exit_mid = Scene::build_cached(&snap_closed, vp(300.0, 300.0), &env, &paths, &mut cache)
        .expect("ex_mid");
    assert!(s_exit_mid.exiting_overlay_roots().contains(&card_id));
    assert_ne!(s_exit_mid.hit_test(Point::new(40.0, 45.0)), Some(card_id));

    // 再推进 120ms（超过有限退场 200ms）：尽管内部有无限 `animate-spin`，退场仍在 200ms 处按时完成并报告 exited！
    cache.advance(Duration::from_millis(120));
    let s_exit_done = Scene::build_cached(&snap_closed, vp(300.0, 300.0), &env, &paths, &mut cache)
        .expect("ex_done");
    assert!(s_exit_done.exiting_overlay_roots().is_empty());
    assert!(
        s_exit_done.exited_overlay_roots().contains(&card_id),
        "infinite child animate-spin must never block finite presence exit completion"
    );
    assert!(!s_exit_done.is_animating());
}

#[test]
fn s06_presence_overlay_mid_exit_smooth_reversal_preserves_continuity() {
    #[component]
    fn OverlayPresenceApp() -> MountResult<MountPlan> {
        let open = signal(true);
        css! {
            .pop {
                width: 100px;
                height: 60px;
                opacity: 1;
                background-color: rgb(40, 80, 180);
                transition: opacity 200ms linear, height 200ms linear;
            }
            .pop[data-starting-style] {
                opacity: 0;
                height: 20px;
            }
            .pop[data-ending-style] {
                opacity: 0;
                height: 20px;
            }
        }
        view! {
            <view style="width: 300px; height: 300px">
                <button aria:label="ToggleOverlay" on:click={move || open.set(!open.get())}>"O"</button>
                <overlay aria:label="PresenceOverlay" open={open} class="pop" />
            </view>
        }
    }

    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| view! { <OverlayPresenceApp /> })
        .expect("mount");
    let mut cache = SceneCache::new();
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();

    let snap_open = runtime.presentation().expect("open");
    let ov_id = snap_open.find_label("PresenceOverlay").unwrap().id();
    let _ =
        Scene::build_cached(&snap_open, vp(300.0, 300.0), &env, &paths, &mut cache).expect("s0");
    cache.advance(Duration::from_millis(220));
    let s_entered =
        Scene::build_cached(&snap_open, vp(300.0, 300.0), &env, &paths, &mut cache).expect("in");
    assert_eq!(s_entered.node(ov_id).unwrap().rect().height, 60.0);
    assert!((s_entered.node(ov_id).unwrap().resolved_style().opacity() - 1.0).abs() < 1e-3);

    // 关闭 overlay 进入退出幽灵，推进 100ms（中点 opacity≈0.5, height≈40）。
    runtime.click_label("ToggleOverlay").expect("close");
    let snap_closed = runtime.presentation().expect("closed");
    let s_ex0 =
        Scene::build_cached(&snap_closed, vp(300.0, 300.0), &env, &paths, &mut cache).expect("ex0");
    assert!(s_ex0.exiting_overlay_roots().contains(&ov_id));
    cache.advance(Duration::from_millis(100));
    let s_ex_mid = Scene::build_cached(&snap_closed, vp(300.0, 300.0), &env, &paths, &mut cache)
        .expect("ex_mid");
    assert!(s_ex_mid.exiting_overlay_roots().contains(&ov_id));

    // 中途重开同一 overlay：退出幽灵立即取消，绝不跳回 starting-style(0 / 20px) 也绝不瞬间跳至 1.0 / 60px，
    // 而是从当前中点 (~0.5 / ~40px) 平滑反转回到终态 (1.0 / 60px)！
    runtime.click_label("ToggleOverlay").expect("reopen");
    let snap_reopen = runtime.presentation().expect("reopen");
    let s_rev0 = Scene::build_cached(&snap_reopen, vp(300.0, 300.0), &env, &paths, &mut cache)
        .expect("rev0");
    assert!(s_rev0.exiting_overlay_roots().is_empty());
    let ov_rev0 = s_rev0.node(ov_id).expect("reopened overlay live");
    let rev_op0 = ov_rev0.resolved_style().opacity();
    let rev_h0 = ov_rev0.rect().height;
    assert!(
        (rev_op0 - 0.5).abs() < 0.08,
        "mid-exit reopen must reverse smoothly from ~0.5 opacity without jump, got {rev_op0}"
    );
    assert!(
        (rev_h0 - 40.0).abs() < 3.0,
        "mid-exit reopen must reverse smoothly from ~40px height without jump, got {rev_h0}"
    );

    // 反向缩短因子：返回终态只需 ~100ms 而非完整 200ms。
    cache.advance(Duration::from_millis(110));
    let s_rev_done = Scene::build_cached(&snap_reopen, vp(300.0, 300.0), &env, &paths, &mut cache)
        .expect("rev_done");
    assert!((s_rev_done.node(ov_id).unwrap().resolved_style().opacity() - 1.0).abs() < 0.02);
    assert!((s_rev_done.node(ov_id).unwrap().rect().height - 60.0).abs() < 1.0);
}

#[test]
fn s06_reduced_motion_high_contrast_and_deterministic_clock_reproducibility() {
    #[component]
    fn ReducedApp() -> MountResult<MountPlan> {
        let on = signal(false);
        css! {
            @keyframes fade-finish {
                from { opacity: 1; }
                to { opacity: 0.25; }
            }
            .trans {
                width: 80px;
                height: 30px;
                opacity: 1;
                transition: width 300ms linear, opacity 300ms linear;
            }
            .trans[data-on="true"] {
                width: 180px;
                opacity: 0.5;
            }
            .finite-kf {
                width: 40px;
                height: 40px;
                animation: fade-finish 400ms linear forwards;
            }
            .rm-target {
                background-color: rgb(200, 10, 10);
            }
            @media (prefers-reduced-motion: reduce) {
                .rm-target {
                    background-color: rgb(10, 200, 30);
                }
            }
        }
        view! {
            <view style="width: 300px; height: 300px">
                <button aria:label="Go" on:click={move || on.set(true)}>"Go"</button>
                <view aria:label="Trans" class="trans" data:on={move || on.get().to_string()} />
                <view aria:label="FiniteKf" class="finite-kf" />
                <view aria:label="InfiniteKf" class="w-8 h-8 animate-spin" />
                <view aria:label="RmTarget" class="rm-target w-8 h-8 motion-reduce:opacity-50" />
            </view>
        }
    }

    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime.mount(|| view! { <ReducedApp /> }).expect("mount");
    let snap0 = runtime.presentation().expect("snap0");
    let trans_id = snap0.find_label("Trans").unwrap().id();
    let finite_id = snap0.find_label("FiniteKf").unwrap().id();
    let rm_id = snap0.find_label("RmTarget").unwrap().id();
    let paths = InteractionPaths::default();

    // 1. `reduced_motion = true` 与 `high_contrast = true`：跳过过渡与无限循环，有限 `@keyframes` 直达终态且不调度动画帧。
    for env in [
        SceneEnv::default().with_reduced_motion(true),
        SceneEnv::default().with_high_contrast(true),
    ] {
        let mut cache = SceneCache::new();
        let s = Scene::build_cached(&snap0, vp(300.0, 300.0), &env, &paths, &mut cache).expect("s");
        assert!(
            !s.is_animating(),
            "reduced_motion/high_contrast must report is_animating == false"
        );
        assert!(
            (s.node(finite_id).unwrap().resolved_style().opacity() - 0.25).abs() < 0.01,
            "finite @keyframes must snap to end-state under reduced_motion/high_contrast"
        );
        if env.reduced_motion() {
            assert_eq!(
                literal_rgba(s.node(rm_id).unwrap().resolved_style().background()),
                [10, 200, 30, 255],
                "@media (prefers-reduced-motion: reduce) must match"
            );
            assert!(
                (s.node(rm_id).unwrap().resolved_style().opacity() - 0.5).abs() < 0.02,
                "Tailwind motion-reduce: variant must match"
            );
        }
    }

    // 2. 确定性时钟可复现性：两份独立缓存推进相同时钟步进产出逐位一致的布局与绘制结果。
    let env_norm = SceneEnv::default();
    let mut c1 = SceneCache::new();
    let mut c2 = SceneCache::new();
    Scene::build_cached(&snap0, vp(300.0, 300.0), &env_norm, &paths, &mut c1).expect("c1_0");
    Scene::build_cached(&snap0, vp(300.0, 300.0), &env_norm, &paths, &mut c2).expect("c2_0");
    runtime.click_label("Go").expect("go");
    let snap1 = runtime.presentation().expect("snap1");
    Scene::build_cached(&snap1, vp(300.0, 300.0), &env_norm, &paths, &mut c1).expect("c1_1");
    Scene::build_cached(&snap1, vp(300.0, 300.0), &env_norm, &paths, &mut c2).expect("c2_1");
    for step in [37, 63, 111] {
        c1.advance(Duration::from_millis(step));
        c2.advance(Duration::from_millis(step));
        let a =
            Scene::build_cached(&snap1, vp(300.0, 300.0), &env_norm, &paths, &mut c1).expect("a");
        let b =
            Scene::build_cached(&snap1, vp(300.0, 300.0), &env_norm, &paths, &mut c2).expect("b");
        assert_eq!(
            a.node(trans_id).unwrap().rect(),
            b.node(trans_id).unwrap().rect()
        );
        assert_eq!(
            a.node(trans_id).unwrap().resolved_style(),
            b.node(trans_id).unwrap().resolved_style()
        );
        assert_eq!(
            a.node(finite_id).unwrap().resolved_style(),
            b.node(finite_id).unwrap().resolved_style()
        );
    }
}

#[test]
fn s06_display_none_subtree_stops_restarts_and_preserves_starting_style() {
    #[component]
    fn DisplayNoneApp() -> MountResult<MountPlan> {
        let ancestor_shown = signal(false);
        let box_hidden = signal(false);
        css! {
            .ancestor-box {
                display: none;
                width: 200px;
                height: 100px;
            }
            .ancestor-box[data-shown="true"] {
                display: flex;
            }
            .plain-box {
                display: flex;
                width: 40px;
                height: 40px;
                opacity: 1;
                transition: opacity 200ms linear;
            }
            .plain-box[data-hidden="true"] {
                display: none;
                opacity: 0;
            }
        }
        view! {
            <view style="width: 300px; height: 200px">
                <button aria:label="ShowAncestor" on:click={move || ancestor_shown.set(!ancestor_shown.get())}>"A"</button>
                <button aria:label="HideBox" on:click={move || box_hidden.set(!box_hidden.get())}>"B"</button>
                <view aria:label="SelfHiddenSpin" style="display: none" class="w-8 h-8 animate-spin" />
                <view aria:label="HiddenAncestor" class="ancestor-box" data:shown={move || ancestor_shown.get().to_string()}>
                    <view aria:label="ChildSpin" class="w-8 h-8 animate-spin" />
                    <view aria:label="ChildStart" class="w-8 h-8 opacity-100 starting:opacity-0 transition-opacity duration-200 ease-linear" />
                </view>
                <view aria:label="PlainBox" class="plain-box" data:hidden={move || box_hidden.get().to_string()} />
            </view>
        }
    }

    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| view! { <DisplayNoneApp /> })
        .expect("mount");
    let mut cache = SceneCache::new();
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();

    // 1. 初始帧：`SelfHiddenSpin` 与 `HiddenAncestor` 及其后代 `ChildSpin`/`ChildStart` 均隐藏，
    //    `is_animating()` 必须为 false，且不得提前消费 `ChildStart` 的 `@starting-style`。
    let snap0 = runtime.presentation().expect("snap0");
    let child_start_id = snap0.find_label("ChildStart").unwrap().id();
    let child_spin_id = snap0.find_label("ChildSpin").unwrap().id();
    let plain_id = snap0.find_label("PlainBox").unwrap().id();
    let s0 = Scene::build_cached(&snap0, vp(300.0, 200.0), &env, &paths, &mut cache).expect("s0");
    assert!(
        !s0.is_animating(),
        "display: none elements and subtrees must not keep animating"
    );

    // 2. PlainBox 切到 `display: none; opacity: 0`（无 `allow-discrete`）：立刻取消过渡，不空转调度帧；
    //    再切回 `display: flex; opacity: 1`（无 `@starting-style`）：直接稳态 1.0，不伪造从隐藏态出发的过渡。
    runtime.click_label("HideBox").expect("hide");
    let snap_hide = runtime.presentation().expect("snap_hide");
    let s_hide =
        Scene::build_cached(&snap_hide, vp(300.0, 200.0), &env, &paths, &mut cache).expect("hide");
    assert!(
        !s_hide.is_animating(),
        "display: none without allow-discrete must cancel opacity transition immediately"
    );
    runtime.click_label("HideBox").expect("unhide");
    let snap_unhide = runtime.presentation().expect("snap_unhide");
    let s_unhide = Scene::build_cached(&snap_unhide, vp(300.0, 200.0), &env, &paths, &mut cache)
        .expect("unhide");
    assert!(
        !s_unhide.is_animating(),
        "returning from display: none without @starting-style must not start a spurious transition"
    );
    assert!((s_unhide.node(plain_id).unwrap().resolved_style().opacity() - 1.0).abs() < 1e-3);

    // 3. 展开 `HiddenAncestor`：`ChildStart` 首次获得盒时原子触发 `@starting-style` (opacity ~0 -> 1)，
    //    `ChildSpin` 重新开始旋转；再次隐藏祖先时立即停止所有后代动画。
    runtime.click_label("ShowAncestor").expect("show ancestor");
    let snap_show = runtime.presentation().expect("snap_show");
    let s_show0 =
        Scene::build_cached(&snap_show, vp(300.0, 200.0), &env, &paths, &mut cache).expect("show0");
    assert!(s_show0.is_animating());
    assert!(
        s_show0
            .node(child_start_id)
            .unwrap()
            .resolved_style()
            .opacity()
            < 0.05,
        "ChildStart must still trigger @starting-style when hidden ancestor becomes visible"
    );
    cache.advance(Duration::from_millis(100));
    let s_show100 = Scene::build_cached(&snap_show, vp(300.0, 200.0), &env, &paths, &mut cache)
        .expect("show100");
    assert!(
        (s_show100
            .node(child_start_id)
            .unwrap()
            .resolved_style()
            .opacity()
            - 0.5)
            .abs()
            < 0.08
    );
    let spin_m = s_show100
        .node(child_spin_id)
        .unwrap()
        .world_transform_components();
    assert!(spin_m[1].abs() > 0.2, "ChildSpin must run once visible");

    runtime
        .click_label("ShowAncestor")
        .expect("rehide ancestor");
    let snap_rehide = runtime.presentation().expect("snap_rehide");
    let s_rehide = Scene::build_cached(&snap_rehide, vp(300.0, 200.0), &env, &paths, &mut cache)
        .expect("rehide");
    assert!(
        !s_rehide.is_animating(),
        "re-hiding ancestor must cancel descendant animate-spin immediately"
    );
}

#[test]
fn s06_paint_visuals_reset_duration_zero_delay_reversal_and_keyframe_precedence() {
    #[component]
    fn EdgeApp() -> MountResult<MountPlan> {
        let phase = signal(0u32);
        let delay_on = signal(false);
        css! {
            @keyframes spin {
                from { opacity: 0.2; }
                to { opacity: 0.8; }
            }
            @keyframes media-kf {
                from { opacity: 0.2; }
                to { opacity: 0.2; }
            }
            @media (min-width: 500px) {
                @keyframes media-kf {
                    from { opacity: 0.9; }
                    to { opacity: 0.9; }
                }
            }
            .reset-box {
                width: 60px;
                height: 60px;
                background-color: rgb(30, 80, 200);
                border-radius: 16px;
                box-shadow: 0px 8px 16px rgb(0, 0, 0);
                filter: blur(4px);
                transition: border-radius 200ms linear, box-shadow 200ms linear, filter 200ms linear;
                @starting-style {
                    border-radius: 0px;
                    box-shadow: none;
                    filter: none;
                }
            }
            .dur-box {
                width: 40px;
                height: 40px;
                opacity: 0.2;
                transition: opacity 200ms linear;
            }
            .dur-box[data-phase="1"] {
                opacity: 1;
                transition: opacity 200ms linear;
            }
            .dur-box[data-phase="2"] {
                opacity: 1;
                transition: opacity 0ms linear;
            }
            .dur-box[data-phase="3"] {
                opacity: 1;
                transition-property: none;
            }
            .delay-box {
                width: 40px;
                height: 40px;
                opacity: 0.2;
                transition: opacity 200ms linear 500ms;
            }
            .delay-box[data-on="true"] {
                opacity: 1;
            }
            .media-box {
                width: 40px;
                height: 40px;
                animation: media-kf 400ms linear infinite;
            }
        }
        view! {
            <view style="width: 300px; height: 200px">
                <button aria:label="NextPhase" on:click={move || phase.set(phase.get() + 1)}>"P"</button>
                <button aria:label="ToggleDelay" on:click={move || delay_on.set(!delay_on.get())}>"D"</button>
                <view aria:label="ResetBox" class="reset-box" />
                <view aria:label="DurBox" class="dur-box" data:phase={move || phase.get().to_string()} />
                <view aria:label="DelayBox" class="delay-box" data:on={move || delay_on.get().to_string()} />
                <view aria:label="CustomSpin" class="w-10 h-10 animate-spin" />
                <view aria:label="MediaBox" class="media-box" />
            </view>
        }
    }

    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime.mount(|| view! { <EdgeApp /> }).expect("mount");
    let mut cache = SceneCache::new();
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();

    let snap0 = runtime.presentation().expect("snap0");
    let reset_id = snap0.find_label("ResetBox").unwrap().id();
    let dur_id = snap0.find_label("DurBox").unwrap().id();
    let delay_id = snap0.find_label("DelayBox").unwrap().id();
    let custom_spin_id = snap0.find_label("CustomSpin").unwrap().id();
    let media_id = snap0.find_label("MediaBox").unwrap().id();

    // 1. `@starting-style` 将阴影/圆角/滤镜归零，首帧不得泄露目标态 `PaintVisuals`（仅允许 ±1px 抗锯齿边界，不得被阴影/滤镜撑大，圆角=0）。
    let s0 = Scene::build_cached(&snap0, vp(300.0, 200.0), &env, &paths, &mut cache).expect("s0");
    let reset_el0 = s0.node(reset_id).unwrap();
    assert_eq!(reset_el0.resolved_style().radius(), 0.0);
    assert!(
        (reset_el0.paint_bounds().width - reset_el0.rect().width).abs() <= 2.5
            && (reset_el0.paint_bounds().height - reset_el0.rect().height).abs() <= 2.5,
        "starting-style `box-shadow: none; filter: none` must not leak target paint_bounds at t=0: rect={:?}, paint_bounds={:?}",
        reset_el0.rect(),
        reset_el0.paint_bounds()
    );

    // 2. 组件显式 `@keyframes spin`（opacity 0.2->0.8）必须高于 Tailwind 内置旋转定义！
    assert!(
        (s0.node(custom_spin_id).unwrap().resolved_style().opacity() - 0.2).abs() < 0.05,
        "component @keyframes spin must override Tailwind built-in spin"
    );

    // 3. `@media (min-width: 500px)` 切换 `@keyframes media-kf`：300px 时 0.2，拓宽到 600px 时立即切到 0.9（无缓存失真）。
    assert!((s0.node(media_id).unwrap().resolved_style().opacity() - 0.2).abs() < 0.03);
    let s_wide =
        Scene::build_cached(&snap0, vp(600.0, 200.0), &env, &paths, &mut cache).expect("wide");
    assert!(
        (s_wide.node(media_id).unwrap().resolved_style().opacity() - 0.9).abs() < 0.03,
        "viewport @media swap must invalidate compiled keyframe cache immediately"
    );

    // 4. 运行中仅把 `transition-duration` 改为 `0ms` 不取消运行中的过渡；改 `transition-property: none` 才取消！
    cache.advance(Duration::from_millis(250));
    let s_settled =
        Scene::build_cached(&snap0, vp(300.0, 200.0), &env, &paths, &mut cache).expect("settle");
    let reset_el_end = s_settled.node(reset_id).unwrap();
    assert!(
        reset_el_end.paint_bounds().width >= reset_el_end.rect().width + 20.0,
        "settled target box-shadow + filter blur must expand paint_bounds: rect={:?}, paint_bounds={:?}",
        reset_el_end.rect(),
        reset_el_end.paint_bounds()
    );
    runtime.click_label("NextPhase").expect("phase 1");
    let snap_p1 = runtime.presentation().expect("p1");
    let _ = Scene::build_cached(&snap_p1, vp(300.0, 200.0), &env, &paths, &mut cache).expect("p1s");
    cache.advance(Duration::from_millis(100));
    // Phase 2: opacity 目标仍为 1，仅将 transition-duration 改为 0ms -> 原过渡须保持在 ~0.6 继续推进。
    runtime.click_label("NextPhase").expect("phase 2");
    let snap_p2 = runtime.presentation().expect("p2");
    let s_p2 =
        Scene::build_cached(&snap_p2, vp(300.0, 200.0), &env, &paths, &mut cache).expect("p2s");
    let op_p2 = s_p2.node(dur_id).unwrap().resolved_style().opacity();
    assert!(
        (op_p2 - 0.6).abs() < 0.08,
        "changing transition-duration to 0ms must preserve running same-target transition, got {op_p2}"
    );
    // Phase 3: `transition-property: none` -> 立即取消并直达 1.0。
    runtime.click_label("NextPhase").expect("phase 3");
    let snap_p3 = runtime.presentation().expect("p3");
    let s_p3 =
        Scene::build_cached(&snap_p3, vp(300.0, 200.0), &env, &paths, &mut cache).expect("p3s");
    assert!(
        (s_p3.node(dur_id).unwrap().resolved_style().opacity() - 1.0).abs() < 1e-3,
        "transition-property: none must cancel running transition"
    );

    // 5. 正 `transition-delay`（500ms）期间反向退回原值：立即取消，不制造 `A -> A` 幽灵轨道。
    runtime.click_label("ToggleDelay").expect("delay on");
    let snap_d1 = runtime.presentation().expect("d1");
    let _ = Scene::build_cached(&snap_d1, vp(300.0, 200.0), &env, &paths, &mut cache).expect("d1s");
    cache.advance(Duration::from_millis(100));
    runtime.click_label("ToggleDelay").expect("delay off");
    let snap_d0 = runtime.presentation().expect("d0");
    let s_d0 =
        Scene::build_cached(&snap_d0, vp(300.0, 200.0), &env, &paths, &mut cache).expect("d0s");
    assert!((s_d0.node(delay_id).unwrap().resolved_style().opacity() - 0.2).abs() < 1e-3);
    // 再推进 300ms（仍在原 500ms delay 内）：DelayBox 保持稳态 0.2，无反弹变化。
    cache.advance(Duration::from_millis(300));
    let s_d0_later =
        Scene::build_cached(&snap_d0, vp(300.0, 200.0), &env, &paths, &mut cache).expect("d0l");
    assert!(
        (s_d0_later
            .node(delay_id)
            .unwrap()
            .resolved_style()
            .opacity()
            - 0.2)
            .abs()
            < 1e-3
    );
}

#[test]
fn s06_presence_nested_ghosts_inheritance_single_sided_overlay_reentry_and_entering_transition() {
    #[component]
    fn PresenceEdgeApp() -> MountResult<MountPlan> {
        let nested_open = signal(true);
        let enter_only_open = signal(true);
        let exit_only_open = signal(true);
        let reentry_open = signal(true);
        let entering_only_open = signal(true);
        css! {
            .parent-theme {
                color: rgb(12, 180, 90);
                font-size: 20px;
            }
            .outer-exit {
                width: 120px;
                height: 60px;
                opacity: 1;
                transition: opacity 200ms linear;
            }
            .outer-exit[data-ending-style] {
                opacity: 0;
            }
            .inner-exit {
                width: 60px;
                height: 30px;
                opacity: 1;
                transition: opacity 150ms linear;
            }
            .inner-exit[data-ending-style] {
                opacity: 0;
            }
            .enter-only {
                width: 80px;
                height: 30px;
                opacity: 1;
                transition: opacity 200ms linear;
            }
            .enter-only[data-starting-style] {
                opacity: 0;
            }
            .exit-only {
                width: 80px;
                height: 30px;
                opacity: 1;
                transition: opacity 200ms linear;
            }
            .exit-only[data-ending-style] {
                opacity: 0;
            }
            .reentry-ov {
                width: 80px;
                height: 30px;
                opacity: 1;
                transition: opacity 200ms linear;
            }
            .reentry-ov[data-starting-style],
            .reentry-ov[data-ending-style] {
                opacity: 0;
            }
            .entering-trans {
                width: 80px;
                height: 30px;
                opacity: 1;
                transition: opacity 200ms linear;
            }
            .entering-trans[data-entering] {
                opacity: 0;
            }
        }
        view! {
            <view style="width: 300px; height: 300px" class="parent-theme">
                <button aria:label="CloseNested" on:click={move || nested_open.set(false)}>"N"</button>
                <button aria:label="CloseSingle" on:click={move || {
                    enter_only_open.set(false);
                    exit_only_open.set(false);
                }}>"S"</button>
                <button aria:label="ToggleReentry" on:click={move || reentry_open.set(!reentry_open.get())}>"R"</button>
                <Show when={move || nested_open.get()}>
                    <view aria:label="OuterExit" class="outer-exit">
                        <view aria:label="InnerExit" class="inner-exit">
                            <text>"GhostText"</text>
                        </view>
                    </view>
                </Show>
                <overlay aria:label="EnterOnlyOv" open={enter_only_open} class="enter-only" />
                <overlay aria:label="ExitOnlyOv" open={exit_only_open} class="exit-only" />
                <overlay aria:label="ReentryOv" open={reentry_open} class="reentry-ov" />
                <Show when={move || entering_only_open.get()}>
                    <view aria:label="EnteringTrans" class="entering-trans" />
                </Show>
            </view>
        }
    }

    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| view! { <PresenceEdgeApp /> })
        .expect("mount");
    let mut cache = SceneCache::new();
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();

    let snap0 = runtime.presentation().expect("snap0");
    let outer_id = snap0.find_label("OuterExit").unwrap().id();
    let inner_id = snap0.find_label("InnerExit").unwrap().id();
    let enter_only_id = snap0.find_label("EnterOnlyOv").unwrap().id();
    let exit_only_id = snap0.find_label("ExitOnlyOv").unwrap().id();
    let reentry_id = snap0.find_label("ReentryOv").unwrap().id();
    let entering_trans_id = snap0.find_label("EnteringTrans").unwrap().id();

    // 1. 首帧：
    //    - 仅退场单侧 `ExitOnlyOv` 立刻报告 `entered_overlay_roots`；
    //    - 纯过渡 `[data-entering] { opacity: 0 }` 在 t=0 从 0 开始过渡。
    let s0 = Scene::build_cached(&snap0, vp(300.0, 300.0), &env, &paths, &mut cache).expect("s0");
    assert!(
        s0.entered_overlay_roots().contains(&exit_only_id),
        "exit-only Presence overlay must report enterfinished on open"
    );
    assert!(
        s0.node(entering_trans_id)
            .unwrap()
            .resolved_style()
            .opacity()
            < 0.05,
        "transition-only `[data-entering]` must start at opacity 0 on mount frame"
    );

    // t=200ms：入场全部完成，`EnterOnlyOv`/`ReentryOv`/`EnteringTrans` 报告 `entered`。
    cache.advance(Duration::from_millis(200));
    let s_entered =
        Scene::build_cached(&snap0, vp(300.0, 300.0), &env, &paths, &mut cache).expect("entered");
    assert!(s_entered.entered_overlay_roots().contains(&enter_only_id));
    assert!(s_entered.entered_overlay_roots().contains(&reentry_id));
    assert!(
        s_entered
            .entered_overlay_roots()
            .contains(&entering_trans_id)
    );
    assert!(
        (s_entered
            .node(entering_trans_id)
            .unwrap()
            .resolved_style()
            .opacity()
            - 1.0)
            .abs()
            < 1e-3
    );

    // 2. 嵌套 Presence 卸载：只创建一个合并幽灵（OuterExit），绝不为 InnerExit 创建重复子幽灵，
    //    且主场景与 UIA 中均不可见（inert）。
    runtime.click_label("CloseNested").expect("close nested");
    let snap_n = runtime.presentation().expect("snap_n");
    let s_n0 =
        Scene::build_cached(&snap_n, vp(300.0, 300.0), &env, &paths, &mut cache).expect("n0");
    assert!(s_n0.exiting_overlay_roots().contains(&outer_id));
    assert!(
        !s_n0.exiting_overlay_roots().contains(&inner_id),
        "nested exiting descendant must merge into outer ghost instead of spawning duplicate ghost"
    );
    assert!(s_n0.node(outer_id).is_none());
    assert!(s_n0.node(inner_id).is_none());

    // 3. 单侧入场 `EnterOnlyOv` 关闭时立刻报告 `exited`；单侧退场 `ExitOnlyOv` 跑完 200ms 后报告 `exited`。
    runtime.click_label("CloseSingle").expect("close single");
    let snap_s = runtime.presentation().expect("snap_s");
    let s_s0 =
        Scene::build_cached(&snap_s, vp(300.0, 300.0), &env, &paths, &mut cache).expect("s0");
    assert!(
        s_s0.exited_overlay_roots().contains(&enter_only_id),
        "enter-only Presence overlay must report exitfinished on close"
    );
    assert!(s_s0.exiting_overlay_roots().contains(&exit_only_id));
    cache.advance(Duration::from_millis(220));
    let s_s_done =
        Scene::build_cached(&snap_s, vp(300.0, 300.0), &env, &paths, &mut cache).expect("sdone");
    assert!(s_s_done.exited_overlay_roots().contains(&exit_only_id));
    assert!(s_s_done.exited_overlay_roots().contains(&outer_id));

    // 4. 退出中途重开 `ReentryOv`：从 ~0.5 平滑反转回 1.0（不闪回 `@starting-style` 0.0），反转完成后交付 `entered`！
    runtime.click_label("ToggleReentry").expect("close reentry");
    let snap_r_off = runtime.presentation().expect("r_off");
    let _ = Scene::build_cached(&snap_r_off, vp(300.0, 300.0), &env, &paths, &mut cache)
        .expect("r_off_0");
    cache.advance(Duration::from_millis(100));
    let _ = Scene::build_cached(&snap_r_off, vp(300.0, 300.0), &env, &paths, &mut cache)
        .expect("r_off_100");
    runtime
        .click_label("ToggleReentry")
        .expect("reopen reentry");
    let snap_r_on = runtime.presentation().expect("r_on");
    let s_reopen = Scene::build_cached(&snap_r_on, vp(300.0, 300.0), &env, &paths, &mut cache)
        .expect("reopen");
    let op_reopen = s_reopen
        .node(reentry_id)
        .unwrap()
        .resolved_style()
        .opacity();
    assert!(
        op_reopen > 0.3 && op_reopen < 0.7,
        "mid-exit reopen must smoothly reverse from ~0.5 instead of snapping to starting-style 0, got {op_reopen}"
    );
    cache.advance(Duration::from_millis(220));
    let s_reopen_done = Scene::build_cached(&snap_r_on, vp(300.0, 300.0), &env, &paths, &mut cache)
        .expect("reopen_done");
    assert!(
        s_reopen_done.entered_overlay_roots().contains(&reentry_id),
        "rescued mid-exit reopen must emit enterfinished when reversal completes"
    );

    // 5. `reduced_motion = true` 绕过 `[data-entering]` 直达稳态并立即交付 `entered`。
    let mut rm_cache = SceneCache::new();
    let rm_env = SceneEnv::default().with_reduced_motion(true);
    let s_rm =
        Scene::build_cached(&snap0, vp(300.0, 300.0), &rm_env, &paths, &mut rm_cache).expect("rm");
    assert!(
        (s_rm
            .node(entering_trans_id)
            .unwrap()
            .resolved_style()
            .opacity()
            - 1.0)
            .abs()
            < 1e-3,
        "reduced_motion must bypass `[data-entering]` and snap to base target"
    );
    assert!(s_rm.entered_overlay_roots().contains(&entering_trans_id));
}

#[test]
fn s06_l2_target_layout_font_size_text_reveal_and_dynamic_pseudo_dirtying() {
    #[component]
    fn TargetLayoutEdgeApp() -> MountResult<MountPlan> {
        let big = signal(false);
        let with_before = signal(false);
        css! {
            .scroller {
                width: 200px;
                height: 100px;
                overflow-y: auto;
                display: flex;
                flex-direction: column;
            }
            .expanding {
                width: 180px;
                height: 20px;
                flex-shrink: 0;
                transition: height 200ms linear;
            }
            .expanding[data-big="true"] {
                height: 160px;
            }
            .font-parent {
                font-size: 16px;
                transition: font-size 200ms linear;
            }
            .font-parent[data-big="true"] {
                font-size: 40px;
            }
            .pseudo-host {
                display: flex;
                flex-direction: column;
            }
            .pseudo-host[data-before="true"]::before {
                content: "H";
                display: block;
                height: 50px;
            }
        }
        view! {
            <view style="width: 300px; height: 300px">
                <button aria:label="GoBig" on:click={move || big.set(true)}>"Big"</button>
                <button aria:label="AddBefore" on:click={move || with_before.set(true)}>"Before"</button>
                <view aria:label="Scroller" class="scroller">
                    <view aria:label="Expanding" class="expanding" data:big={move || big.get().to_string()} />
                </view>
                <view aria:label="FontParent" class="font-parent" data:big={move || big.get().to_string()}>
                    "Hello"
                </view>
                <view aria:label="PseudoHost" class="pseudo-host" data:before={move || with_before.get().to_string()}>
                    <view aria:label="AfterPseudo" style="width: 40px; height: 20px" />
                </view>
            </view>
        }
    }

    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| view! { <TargetLayoutEdgeApp /> })
        .expect("mount");
    let mut cache = SceneCache::new();
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();

    let snap0 = runtime.presentation().expect("snap0");
    let scroller_id = snap0.find_label("Scroller").unwrap().id();
    let expanding_id = snap0.find_label("Expanding").unwrap().id();
    let font_parent_id = snap0.find_label("FontParent").unwrap().id();
    let after_pseudo_id = snap0.find_label("AfterPseudo").unwrap().id();
    let s0 = Scene::build_cached(&snap0, vp(300.0, 300.0), &env, &paths, &mut cache).expect("s0");
    let h_small = s0.node(font_parent_id).unwrap().rect().height;
    let y_after0 = s0.node(after_pseudo_id).unwrap().target_visual_bounds().y;

    // 1. 触发展开 + 字号放大：
    //    - `scroll_offsets_to_reveal(expanding_id)` 须按目标局部高度 160px（而非当前 20px）计算出 >= 55px 滚动；
    //    - `FontParent` 的 `target_visual_bounds().height` 须反映 40px 目标文本高度（严格大于初始 16px 高度）。
    runtime.click_label("GoBig").expect("go big");
    let snap1 = runtime.presentation().expect("snap1");
    let s1 = Scene::build_cached(&snap1, vp(300.0, 300.0), &env, &paths, &mut cache).expect("s1");
    let reveal = s1.scroll_offsets_to_reveal(expanding_id);
    let scroll_y = reveal
        .iter()
        .find(|(id, _)| *id == Some(scroller_id))
        .map(|(_, o)| o.y())
        .unwrap_or(0);
    assert!(
        scroll_y >= 55,
        "scroll_offsets_to_reveal on expanding element must use target_local_size (160 > 100), got {scroll_y}"
    );
    let h_target = s1
        .node(font_parent_id)
        .unwrap()
        .target_visual_bounds()
        .height;
    assert!(
        h_target > h_small * 1.8,
        "L2 target layout must refresh direct text child target_text (small={h_small}, target={h_target})"
    );

    // 2. 动画运行中途动态新增 `::before`（高度 50px）：必须标脏并刷新 L2 目标布局缓存。
    cache.advance(Duration::from_millis(50));
    runtime.click_label("AddBefore").expect("add before");
    let snap2 = runtime.presentation().expect("snap2");
    let s2 = Scene::build_cached(&snap2, vp(300.0, 300.0), &env, &paths, &mut cache).expect("s2");
    let y_after2 = s2.node(after_pseudo_id).unwrap().target_visual_bounds().y;
    assert!(
        y_after2 >= y_after0 + 49.0,
        "creating ::before during active layout animation must dirty L2 target cache (y0={y_after0}, y2={y_after2})"
    );
}

#[test]
fn s06_l2_target_root_scroll_fixed_cb_detached_overlay_and_overlay_edge_cases() {
    #[component]
    fn L2AndOverlayApp() -> MountResult<MountPlan> {
        let mode = signal(0u32);
        let fixed_a = signal(true);
        let fixed_b = signal(false);
        let ov_big = signal(false);
        let col_open = signal(true);
        let font_big = signal(false);
        let ov_anchor_ref = element_ref();
        css! {
            .page-grow {
                width: 100px;
                height: 100px;
                transition: height 200ms linear;
            }
            .page-grow[data-mode="1"] { height: 600px; }
            .page-grow[data-mode="2"] { height: 300px; }
            .fixed-host-a {
                position: relative;
                width: 120px;
                height: 60px;
                filter: blur(4px);
                transition: filter 200ms linear;
            }
            .fixed-host-a[data-on="false"] {
                filter: none;
            }
            .fixed-host-b {
                position: relative;
                width: 120px;
                height: 60px;
                filter: none;
                transition: filter 200ms linear 100ms;
            }
            .fixed-host-b[data-on="true"] {
                filter: blur(4px);
            }
            .fixed-child {
                position: fixed;
                top: 10px;
                left: 10px;
                width: 20px;
                height: 20px;
            }
            .ov-box {
                width: 180px;
                height: 120px;
                overflow-y: auto;
                display: flex;
                flex-direction: column;
            }
            .ov-grow {
                width: 100px;
                height: 20px;
                flex-shrink: 0;
                transition: height 200ms linear;
            }
            .ov-grow[data-big="true"] { height: 200px; }
            .ov-static {
                width: 80px;
                height: 40px;
            }
            .col-disc {
                display: flex;
                flex-direction: column;
                transition: display 200ms linear allow-discrete;
            }
            .col-disc[data-open="false"] {
                display: none;
            }
            .fixed-typo {
                font-size: 16px;
                line-height: 24px;
                letter-spacing: 2px;
                transition: font-size 200ms linear;
            }
            .fixed-typo[data-big="true"] {
                font-size: 32px;
            }
        }
        view! {
            <view style="width: 300px; display: flex; flex-direction: column">
                <view style="display: flex; height: 20px">
                    <button aria:label="Mode1" on:click={move || mode.set(1)}>"1"</button>
                    <button aria:label="Mode2" on:click={move || mode.set(2)}>"2"</button>
                    <button aria:label="FlipA" on:click={move || fixed_a.set(false)}>"A"</button>
                    <button aria:label="FlipB" on:click={move || fixed_b.set(true)}>"B"</button>
                    <button aria:label="OvBig" on:click={move || ov_big.set(true)}>"O"</button>
                    <button aria:label="CloseCol" on:click={move || col_open.set(false)}>"C"</button>
                    <button aria:label="BigFont" on:click={move || font_big.set(true)}>"F"</button>
                </view>
                <view aria:label="PageGrow" class="page-grow" data:mode={move || mode.get().to_string()} />
                <view aria:label="FixedHostA" class="fixed-host-a" data:on={move || fixed_a.get().to_string()}>
                    <view aria:label="FixedChildA" class="fixed-child" />
                </view>
                <view aria:label="FixedHostB" class="fixed-host-b" data:on={move || fixed_b.get().to_string()}>
                    <view aria:label="FixedChildB" class="fixed-child" />
                </view>
                <view aria:label="ColDisc" class="col-disc" data:open={move || col_open.get().to_string()}>
                    <view aria:label="ColC1" style="width: 30px; height: 20px" />
                    <view aria:label="ColC2" style="width: 30px; height: 20px" />
                </view>
                <view aria:label="FixedTypo" class="fixed-typo" data:big={move || font_big.get().to_string()}>"Aa"</view>
                <view aria:label="BottomItem" style="width: 40px; height: 20px" />
                <overlay aria:label="AnimOv" open={true} class="ov-box">
                    <view aria:label="OvGrow" class="ov-grow" data:big={move || ov_big.get().to_string()} />
                    <view ref={ov_anchor_ref} aria:label="OvAnchor" style="width: 40px; height: 20px; flex-shrink: 0" />
                    <view aria:label="OvBottom" style="width: 40px; height: 20px; flex-shrink: 0" />
                    <overlay aria:label="NestedOv" open={true} anchor={ov_anchor_ref} anchor-facts="none" side="bottom" align="start" style="width: 40px; height: 20px" />
                </overlay>
                <overlay aria:label="StaticOv" open={true} class="ov-static">
                    <view aria:label="StaticOvInner" style="width: 40px; height: 20px" />
                </overlay>
            </view>
        }
    }

    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| view! { <L2AndOverlayApp /> })
        .expect("mount");
    let mut cache = SceneCache::new();
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();

    let snap0 = runtime.presentation().expect("snap0");
    let bottom_id = snap0.find_label("BottomItem").unwrap().id();
    let fixed_a_id = snap0.find_label("FixedChildA").unwrap().id();
    let fixed_b_id = snap0.find_label("FixedChildB").unwrap().id();
    let host_a_id = snap0.find_label("FixedHostA").unwrap().id();
    let host_b_id = snap0.find_label("FixedHostB").unwrap().id();
    let anim_ov_id = snap0.find_label("AnimOv").unwrap().id();
    let ov_bottom_id = snap0.find_label("OvBottom").unwrap().id();
    let nested_ov_id = snap0.find_label("NestedOv").unwrap().id();
    let static_ov_inner_id = snap0.find_label("StaticOvInner").unwrap().id();
    let col_c1_id = snap0.find_label("ColC1").unwrap().id();
    let col_c2_id = snap0.find_label("ColC2").unwrap().id();
    let typo_id = snap0.find_label("FixedTypo").unwrap().id();
    let s0 = Scene::build_cached(&snap0, vp(300.0, 200.0), &env, &paths, &mut cache).expect("s0");
    let host_a_y0 = s0.node(host_a_id).unwrap().rect().y;
    let host_b_y0 = s0.node(host_b_id).unwrap().rect().y;
    let nested_y0 = s0.node(nested_ov_id).unwrap().rect().y;

    // 1. 双向 `fixed` 包含块过渡 + 页面滚动 40px：`filter: blur(4px) -> none` 与 `none -> blur(4px)`（delay 中）均精确计算 `target_visual_bounds`。
    runtime.click_label("FlipA").expect("flip a");
    runtime.click_label("FlipB").expect("flip b");
    let snap_f = runtime.presentation().expect("snap_f");
    let env_scrolled = SceneEnv::default().with_scroll_offset(40);
    let _ = Scene::build_cached(&snap_f, vp(300.0, 200.0), &env_scrolled, &paths, &mut cache)
        .expect("f0");
    cache.advance(Duration::from_millis(50));
    let s_f50 = Scene::build_cached(&snap_f, vp(300.0, 200.0), &env_scrolled, &paths, &mut cache)
        .expect("f50");
    let fa = s_f50.node(fixed_a_id).unwrap();
    assert!(
        (fa.visual_bounds().y - (host_a_y0 - 40.0 + 10.0)).abs() < 1.5,
        "blur->none current y must stay hosted in scrolled parent, got {}",
        fa.visual_bounds().y
    );
    assert!(
        (fa.target_visual_bounds().y - 10.0).abs() < 1.5,
        "blur->none target y must escape to viewport ICB (10.0), got {}",
        fa.target_visual_bounds().y
    );
    let fb = s_f50.node(fixed_b_id).unwrap();
    assert!(
        (fb.visual_bounds().y - 10.0).abs() < 1.5,
        "none->blur during delay current y must stay in viewport ICB (10.0), got {}",
        fb.visual_bounds().y
    );
    assert!(
        (fb.target_visual_bounds().y - (host_b_y0 - 40.0 + 10.0)).abs() < 1.5,
        "none->blur during delay target y must resolve into parent CB, got {}",
        fb.target_visual_bounds().y
    );

    // 2. 页面根目标高度扩展 + 静态 overlay 隔离：页面展开至 600px，首帧即产出根滚动显露且不破坏静态 overlay。
    cache.advance(Duration::from_millis(350));
    let _ = Scene::build_cached(&snap_f, vp(300.0, 200.0), &env, &paths, &mut cache).expect("fset");
    runtime.click_label("Mode1").expect("mode1");
    let snap_m1 = runtime.presentation().expect("snap_m1");
    let s_m1 =
        Scene::build_cached(&snap_m1, vp(300.0, 200.0), &env, &paths, &mut cache).expect("m1");
    let root_reveal = s_m1
        .scroll_offsets_to_reveal(bottom_id)
        .into_iter()
        .find(|(id, _)| id.is_none())
        .map(|(_, o)| o.y())
        .unwrap_or(0);
    assert!(
        root_reveal >= 500,
        "root page target scroll height must reveal bottom item at t=0, got {root_reveal}"
    );
    let st_ov = s_m1.node(static_ov_inner_id).unwrap();
    assert_eq!(
        st_ov.target_visual_bounds(),
        st_ov.visual_bounds(),
        "unrelated page layout animation must never zero out static overlay target_visual_bounds"
    );

    // 根高度收缩夹取：当前高度 600px、滚动偏移 500 -> 目标高度 300px 时，目标根最大滚动偏移必须同步下调。
    cache.advance(Duration::from_millis(250));
    let _ =
        Scene::build_cached(&snap_m1, vp(300.0, 200.0), &env, &paths, &mut cache).expect("m1set");
    runtime.click_label("Mode2").expect("mode2");
    let snap_m2 = runtime.presentation().expect("snap_m2");
    let env_far = SceneEnv::default().with_scroll_offset(500);
    let s_m2 =
        Scene::build_cached(&snap_m2, vp(300.0, 200.0), &env_far, &paths, &mut cache).expect("m2");
    let clamped_root_y = s_m2
        .scroll_offsets_to_reveal(bottom_id)
        .into_iter()
        .find(|(id, _)| id.is_none())
        .map(|(_, o)| o.y())
        .unwrap_or(500);
    assert!(
        clamped_root_y < 420,
        "shrinking root page must clamp target max scroll to target height, got {clamped_root_y}"
    );

    // 3. 独立测量 `<overlay>` 内展开项首帧即刷新内部滚动目标显露与嵌套 `<overlay>` 锚点位置。
    cache.advance(Duration::from_millis(250));
    let _ = Scene::build_cached(&snap_m2, vp(300.0, 200.0), &env, &paths, &mut cache).expect("m2s");
    runtime.click_label("OvBig").expect("ov big");
    let snap_ov = runtime.presentation().expect("snap_ov");
    let s_ov =
        Scene::build_cached(&snap_ov, vp(300.0, 200.0), &env, &paths, &mut cache).expect("ov0");
    let ov_scroll_y = s_ov
        .scroll_offsets_to_reveal(ov_bottom_id)
        .into_iter()
        .find(|(id, _)| *id == Some(anim_ov_id))
        .map(|(_, o)| o.y())
        .unwrap_or(0);
    assert!(
        ov_scroll_y >= 100,
        "detached animated overlay must solve L2 target scroll reveal at t=0, got {ov_scroll_y}"
    );
    let nested_y1 = s_ov.node(nested_ov_id).unwrap().rect().y;
    assert!(
        nested_y1 > nested_y0 + 10.0,
        "nested overlay anchored inside animated overlay must track target anchor y (y0={nested_y0}, y1={nested_y1})"
    );

    // 4. `display: flex -> none`（t=25% 期间目标为 `none`、动画保活 `flex`）保留 `flex-direction: column`；
    //    `font-size` 动画保持固定像素 `line-height`/`letter-spacing`。
    runtime.click_label("CloseCol").expect("close col");
    runtime.click_label("BigFont").expect("big font");
    let snap_ft = runtime.presentation().expect("snap_ft");
    let _ = Scene::build_cached(&snap_ft, vp(300.0, 200.0), &env, &paths, &mut cache).expect("ft0");
    cache.advance(Duration::from_millis(50));
    let s_ft50 =
        Scene::build_cached(&snap_ft, vp(300.0, 200.0), &env, &paths, &mut cache).expect("ft50");
    let c1 = s_ft50.node(col_c1_id).unwrap().rect();
    let c2 = s_ft50.node(col_c2_id).unwrap().rect();
    assert!(
        c2.y >= c1.y + 19.0 && (c2.x - c1.x).abs() < 1.0,
        "allow-discrete display: flex -> none mid-transition must preserve flex-direction: column (c1={c1:?}, c2={c2:?})"
    );
    cache.advance(Duration::from_millis(50));
    let s_ft =
        Scene::build_cached(&snap_ft, vp(300.0, 200.0), &env, &paths, &mut cache).expect("ft100");
    let rs = s_ft.node(typo_id).unwrap().resolved_style();
    assert!(
        (rs.font_size() - 24.0).abs() < 1.5,
        "font-size at 50% should be ~24px, got {}",
        rs.font_size()
    );
    assert!(
        (rs.line_height() * rs.font_size() - 24.0).abs() < 0.8,
        "fixed px line-height: 24px must not scale with animated font-size (got {})",
        rs.line_height() * rs.font_size()
    );
    assert!(
        (rs.letter_spacing() - 2.0).abs() < 0.2,
        "fixed px letter-spacing: 2px must not scale with animated font-size (got {})",
        rs.letter_spacing()
    );
}

#[test]
fn s06_presence_exit_only_reopen_nested_covered_strict_keyframes_and_isolated_delay_reversal() {
    #[component]
    fn PresenceAndDelayApp() -> MountResult<MountPlan> {
        let exit_only_open = signal(true);
        let nested_open = signal(true);
        let nested_parent_hide = signal(false);
        let nested_enter_open = signal(true);
        let delay_on = signal(false);
        css! {
            .exit-only {
                width: 80px;
                height: 30px;
                opacity: 1;
                transition: opacity 200ms linear;
            }
            .exit-only[data-ending-style] { opacity: 0; }
            .outer-exit {
                width: 100px;
                height: 60px;
                opacity: 1;
                transition: opacity 200ms linear;
            }
            .outer-exit[data-ending-style] { opacity: 0; }
            .inner-exit {
                width: 50px;
                height: 30px;
                opacity: 1;
                transition: opacity 200ms linear;
            }
            .inner-exit[data-ending-style] { opacity: 0; }
            .inner-enter-only {
                width: 50px;
                height: 30px;
                opacity: 1;
                transition: opacity 200ms linear;
                @starting-style { opacity: 0; }
            }
            .hide-wrap[data-hide="true"] { display: none; }
            .delay-box {
                width: 40px;
                height: 20px;
                opacity: 0.2;
                transition: opacity 200ms linear 500ms;
            }
            .delay-box[data-on="true"] { opacity: 0.9; }
        }
        view! {
            <view style="width: 300px; height: 200px">
                <button aria:label="ToggleExitOnly" on:click={move || exit_only_open.set(!exit_only_open.get())}>"E"</button>
                <button aria:label="ToggleNested" on:click={move || nested_open.set(!nested_open.get())}>"N"</button>
                <button aria:label="HideWrap" on:click={move || nested_parent_hide.set(!nested_parent_hide.get())}>"H"</button>
                <button aria:label="ToggleNestedEnter" on:click={move || nested_enter_open.set(!nested_enter_open.get())}>"NE"</button>
                <button aria:label="ToggleDelay" on:click={move || delay_on.set(!delay_on.get())}>"D"</button>
                <overlay aria:label="ExitOnlyOv" open={exit_only_open} class="exit-only" />
                <view class="hide-wrap" data:hide={move || nested_parent_hide.get().to_string()}>
                    <overlay aria:label="OuterOv" open={nested_open} class="outer-exit">
                        <view aria:label="InnerExit" class="inner-exit" />
                    </overlay>
                </view>
                <overlay aria:label="OuterEnterOv" open={nested_enter_open} class="outer-exit">
                    <view aria:label="InnerEnterOnly" class="inner-enter-only" />
                </overlay>
                <view aria:label="DelayBox" class="delay-box" data:on={move || delay_on.get().to_string()} />
            </view>
        }
    }

    // 独立隔离验证未声明 `@keyframes ping` / `bounce` 时在 t=0 与 t=100ms 均零动画、零计时器。
    {
        let mut iso_rt = Runtime::with_clock(FakeClock::new());
        iso_rt
            .mount(|| {
                view! {
                    <view style="width: 120px; height: 80px">
                        <view aria:label="StrictPing" style="width: 20px; height: 20px; animation: ping 200ms linear" />
                        <view aria:label="StrictBounce" style="width: 20px; height: 20px; animation: bounce 200ms linear" />
                    </view>
                }
            })
            .expect("mount strict");
        let mut iso_cache = SceneCache::new();
        let iso_env = SceneEnv::default();
        let iso_paths = InteractionPaths::default();
        let iso_snap = iso_rt.presentation().expect("iso snap");
        let ping_id = iso_snap.find_label("StrictPing").unwrap().id();
        let bounce_id = iso_snap.find_label("StrictBounce").unwrap().id();
        let iso_s0 = Scene::build_cached(
            &iso_snap,
            vp(120.0, 80.0),
            &iso_env,
            &iso_paths,
            &mut iso_cache,
        )
        .expect("iso s0");
        assert!(
            !iso_s0.is_animating() && iso_s0.frame_delay().is_none(),
            "undeclared ping/bounce without @keyframes must not start animating at t=0"
        );
        let ping_b0 = iso_s0.node(ping_id).unwrap().visual_bounds();
        let bounce_b0 = iso_s0.node(bounce_id).unwrap().visual_bounds();
        iso_cache.advance(Duration::from_millis(100));
        let iso_s100 = Scene::build_cached(
            &iso_snap,
            vp(120.0, 80.0),
            &iso_env,
            &iso_paths,
            &mut iso_cache,
        )
        .expect("iso s100");
        assert!(!iso_s100.is_animating());
        assert!((iso_s100.node(ping_id).unwrap().resolved_style().opacity() - 1.0).abs() < 1e-4);
        assert_eq!(iso_s100.node(ping_id).unwrap().visual_bounds(), ping_b0);
        assert_eq!(iso_s100.node(bounce_id).unwrap().visual_bounds(), bounce_b0);
    }

    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| view! { <PresenceAndDelayApp /> })
        .expect("mount");
    let mut cache = SceneCache::new();
    let env = SceneEnv::default();
    let env_reduced = SceneEnv::default().with_reduced_motion(true);
    let paths = InteractionPaths::default();

    let snap0 = runtime.presentation().expect("snap0");
    let exit_only_id = snap0.find_label("ExitOnlyOv").unwrap().id();
    let outer_id = snap0.find_label("OuterOv").unwrap().id();
    let inner_id = snap0.find_label("InnerExit").unwrap().id();
    let inner_enter_id = snap0.find_label("InnerEnterOnly").unwrap().id();
    let _ = Scene::build_cached(&snap0, vp(300.0, 200.0), &env, &paths, &mut cache).expect("s0");
    cache.advance(Duration::from_millis(250));
    let _ =
        Scene::build_cached(&snap0, vp(300.0, 200.0), &env, &paths, &mut cache).expect("settled");

    // 独立隔离验证正 delay 反向取消：`is_animating()` 与 `frame_delay()` 立即归零。
    runtime.click_label("ToggleDelay").expect("d on");
    let snap_d1 = runtime.presentation().expect("d1");
    let s_d1 =
        Scene::build_cached(&snap_d1, vp(300.0, 200.0), &env, &paths, &mut cache).expect("sd1");
    assert!(s_d1.is_animating() && s_d1.frame_delay().is_some());
    cache.advance(Duration::from_millis(100));
    runtime.click_label("ToggleDelay").expect("d off");
    let snap_d0 = runtime.presentation().expect("d0");
    let s_d0 =
        Scene::build_cached(&snap_d0, vp(300.0, 200.0), &env, &paths, &mut cache).expect("sd0");
    assert!(
        !s_d0.is_animating() && s_d0.frame_delay().is_none(),
        "reversing transition during positive delay must cancel immediately with zero ghost timer"
    );

    // 单侧退场 `<overlay>` 退场中途重开 -> 平滑反转 -> 完成后交付 `entered_overlay_roots`（以及 `reduced_motion` 立即交付）。
    runtime.click_label("ToggleExitOnly").expect("close eo");
    let snap_eo_close = runtime.presentation().expect("eo_c");
    let _ = Scene::build_cached(&snap_eo_close, vp(300.0, 200.0), &env, &paths, &mut cache)
        .expect("eoc0");
    cache.advance(Duration::from_millis(100));
    let _ = Scene::build_cached(&snap_eo_close, vp(300.0, 200.0), &env, &paths, &mut cache)
        .expect("eoc100");
    runtime.click_label("ToggleExitOnly").expect("reopen eo");
    let snap_eo_open = runtime.presentation().expect("eo_o");
    let s_eo_reopen =
        Scene::build_cached(&snap_eo_open, vp(300.0, 200.0), &env, &paths, &mut cache)
            .expect("eoo");
    let eo_op = s_eo_reopen
        .node(exit_only_id)
        .unwrap()
        .resolved_style()
        .opacity();
    assert!(
        (0.3..=0.7).contains(&eo_op),
        "exit-only overlay mid-exit reopen must smoothly reverse from mid opacity, got {eo_op}"
    );
    cache.advance(Duration::from_millis(220));
    let s_eo_done = Scene::build_cached(&snap_eo_open, vp(300.0, 200.0), &env, &paths, &mut cache)
        .expect("eodone");
    assert!(
        s_eo_done.entered_overlay_roots().contains(&exit_only_id),
        "exit-only overlay must deliver enterfinished after mid-exit reversal completes"
    );

    // 再测反转中途切换 `reduced_motion = true` 立即交付 `enterfinished`。
    runtime.click_label("ToggleExitOnly").expect("close eo2");
    let snap_eo_c2 = runtime.presentation().expect("eoc2");
    let _ = Scene::build_cached(&snap_eo_c2, vp(300.0, 200.0), &env, &paths, &mut cache)
        .expect("eoc2_0");
    cache.advance(Duration::from_millis(100));
    let _ = Scene::build_cached(&snap_eo_c2, vp(300.0, 200.0), &env, &paths, &mut cache)
        .expect("eoc2_100");
    runtime.click_label("ToggleExitOnly").expect("reopen eo2");
    let snap_eo_o2 = runtime.presentation().expect("eoo2");
    let _ = Scene::build_cached(&snap_eo_o2, vp(300.0, 200.0), &env, &paths, &mut cache)
        .expect("eoo2_0");
    let s_eo_rm = Scene::build_cached(
        &snap_eo_o2,
        vp(300.0, 200.0),
        &env_reduced,
        &paths,
        &mut cache,
    )
    .expect("eo_rm");
    assert!(
        s_eo_rm.entered_overlay_roots().contains(&exit_only_id),
        "toggling reduced_motion mid-reversal must immediately deliver enterfinished"
    );
    let _ = Scene::build_cached(&snap_eo_o2, vp(300.0, 200.0), &env, &paths, &mut cache)
        .expect("restore env");

    // 嵌套退出（完整退场 / `reduced_motion` 中止 / 祖先 `display: none` 中止 / 中途重开）均同时交付 `outer_id` 与 `inner_id`。
    runtime.click_label("ToggleNested").expect("close nested");
    let snap_nc = runtime.presentation().expect("nc");
    let _ = Scene::build_cached(&snap_nc, vp(300.0, 200.0), &env, &paths, &mut cache).expect("nc0");
    cache.advance(Duration::from_millis(250));
    let s_nc_done =
        Scene::build_cached(&snap_nc, vp(300.0, 200.0), &env, &paths, &mut cache).expect("ncd");
    assert!(
        s_nc_done.exited_overlay_roots().contains(&outer_id)
            && s_nc_done.exited_overlay_roots().contains(&inner_id),
        "merged nested exit completion must notify both outer and covered inner nodes"
    );

    // 重开后再次关闭，中途用 `reduced_motion` 中止 -> 两者均交付 `exited`。
    runtime.click_label("ToggleNested").expect("open nested2");
    let snap_no = runtime.presentation().expect("no");
    let _ = Scene::build_cached(&snap_no, vp(300.0, 200.0), &env, &paths, &mut cache).expect("no0");
    runtime.click_label("ToggleNested").expect("close nested2");
    let snap_nc2 = runtime.presentation().expect("nc2");
    let _ =
        Scene::build_cached(&snap_nc2, vp(300.0, 200.0), &env, &paths, &mut cache).expect("nc2_0");
    let s_nc_rm = Scene::build_cached(
        &snap_nc2,
        vp(300.0, 200.0),
        &env_reduced,
        &paths,
        &mut cache,
    )
    .expect("nc_rm");
    assert!(
        s_nc_rm.exited_overlay_roots().contains(&outer_id)
            && s_nc_rm.exited_overlay_roots().contains(&inner_id),
        "reduced_motion abort must notify both outer and covered inner nodes"
    );

    // 重开后再次关闭，中途祖先变为 `display: none` -> 两者均交付 `exited`。
    runtime.click_label("ToggleNested").expect("open nested3");
    let snap_no3 = runtime.presentation().expect("no3");
    let _ =
        Scene::build_cached(&snap_no3, vp(300.0, 200.0), &env, &paths, &mut cache).expect("no3");
    runtime.click_label("ToggleNested").expect("close nested3");
    let snap_nc3 = runtime.presentation().expect("nc3");
    let _ =
        Scene::build_cached(&snap_nc3, vp(300.0, 200.0), &env, &paths, &mut cache).expect("nc3");
    runtime.click_label("HideWrap").expect("hide wrap");
    let snap_nh = runtime.presentation().expect("nh");
    let s_nh =
        Scene::build_cached(&snap_nh, vp(300.0, 200.0), &env, &paths, &mut cache).expect("nh0");
    assert!(
        s_nh.exited_overlay_roots().contains(&outer_id)
            && s_nh.exited_overlay_roots().contains(&inner_id),
        "ancestor display: none abort must notify both outer and covered inner nodes"
    );
    runtime.click_label("HideWrap").expect("unhide wrap");

    // 嵌套退场中途重开 -> 两者平滑反转并在完成后均交付 `entered_overlay_roots`。
    runtime.click_label("ToggleNested").expect("open nested4");
    let snap_no4 = runtime.presentation().expect("no4");
    let _ =
        Scene::build_cached(&snap_no4, vp(300.0, 200.0), &env, &paths, &mut cache).expect("no4");
    runtime.click_label("ToggleNested").expect("close nested4");
    let snap_nc4 = runtime.presentation().expect("nc4");
    let _ =
        Scene::build_cached(&snap_nc4, vp(300.0, 200.0), &env, &paths, &mut cache).expect("nc4");
    cache.advance(Duration::from_millis(100));
    let _ =
        Scene::build_cached(&snap_nc4, vp(300.0, 200.0), &env, &paths, &mut cache).expect("nc4m");
    runtime.click_label("ToggleNested").expect("reopen nested4");
    let snap_nr4 = runtime.presentation().expect("nr4");
    let s_nr4 =
        Scene::build_cached(&snap_nr4, vp(300.0, 200.0), &env, &paths, &mut cache).expect("nr4");
    let inner_reopen_op = s_nr4.node(inner_id).unwrap().resolved_style().opacity();
    assert!(
        (0.3..=0.7).contains(&inner_reopen_op),
        "covered inner node must reverse smoothly on mid-exit reopen, got {inner_reopen_op}"
    );
    cache.advance(Duration::from_millis(250));
    let s_nr4_done =
        Scene::build_cached(&snap_nr4, vp(300.0, 200.0), &env, &paths, &mut cache).expect("nr4d");
    assert!(
        s_nr4_done.entered_overlay_roots().contains(&outer_id)
            && s_nr4_done.entered_overlay_roots().contains(&inner_id),
        "mid-exit reopen must deliver enterfinished to both outer and covered inner nodes"
    );

    // 非退场纯入场后代随父退场幽灵中途重开：须重新触发 `@starting-style` 并在完成后交付 `entered_overlay_roots`。
    runtime.click_label("ToggleNestedEnter").expect("close ne");
    let snap_nec = runtime.presentation().expect("nec");
    let _ =
        Scene::build_cached(&snap_nec, vp(300.0, 200.0), &env, &paths, &mut cache).expect("nec0");
    cache.advance(Duration::from_millis(100));
    let _ =
        Scene::build_cached(&snap_nec, vp(300.0, 200.0), &env, &paths, &mut cache).expect("nec1");
    runtime.click_label("ToggleNestedEnter").expect("reopen ne");
    let snap_neo = runtime.presentation().expect("neo");
    let s_neo =
        Scene::build_cached(&snap_neo, vp(300.0, 200.0), &env, &paths, &mut cache).expect("neo0");
    assert!(
        s_neo
            .node(inner_enter_id)
            .unwrap()
            .resolved_style()
            .opacity()
            < 0.1,
        "non-exiting enter-only descendant must re-trigger @starting-style upon parent ghost reopen"
    );
    cache.advance(Duration::from_millis(250));
    let s_neo_done =
        Scene::build_cached(&snap_neo, vp(300.0, 200.0), &env, &paths, &mut cache).expect("neod");
    assert!(
        s_neo_done.entered_overlay_roots().contains(&inner_enter_id),
        "non-exiting enter-only descendant must deliver enterfinished after parent ghost reopen"
    );
}

#[test]
fn s06_overlay_placement_key_closed_nested_ghost_legacy_color_and_border_style_zeroing() {
    #[component]
    fn EdgeRegressionApp() -> MountResult<MountPlan> {
        let side = signal("bottom".to_owned());
        let ov_big = signal(false);
        let outer_open = signal(true);
        let inner_open = signal(true);
        let border_off = signal(false);
        let border_on = signal(false);
        let anchor_ref = element_ref();
        css! {
            .ov-grow {
                width: 80px;
                height: 20px;
                transition: height 200ms linear;
            }
            .ov-grow[data-big="true"] { height: 60px; }
            .outer-ov {
                width: 100px;
                height: 60px;
                opacity: 1;
                transition: opacity 100ms linear;
            }
            .outer-ov[data-ending-style] { opacity: 0; }
            .inner-ov {
                width: 50px;
                height: 30px;
                opacity: 1;
                transition: opacity 300ms linear;
            }
            .inner-ov[data-ending-style] { opacity: 0; }
            .bs-fwd {
                width: 80px;
                height: 20px;
                border-style: none;
                border-top-width: 4px;
                border-top-style: solid;
                outline-width: 4px;
                outline-style: solid;
                outline-color: rgb(255, 0, 0);
                transition: border-top-style 200ms linear allow-discrete,
                            outline-style 200ms linear allow-discrete;
            }
            .bs-fwd[data-off="true"] {
                border-top-style: none;
                outline-style: none;
            }
            .bs-rev {
                width: 80px;
                height: 20px;
                border-style: none;
                border-top-width: 4px;
                transition: border-top-style 200ms linear allow-discrete;
            }
            .bs-rev[data-on="true"] {
                border-top-style: solid;
            }
        }
        view! {
            <view style="width: 300px; height: 300px">
                <button aria:label="FlipSide" on:click={move || side.set("top".to_owned())}>"S"</button>
                <button aria:label="GrowOv" on:click={move || ov_big.set(true)}>"G"</button>
                <button aria:label="ToggleOuter" on:click={move || outer_open.set(!outer_open.get())}>"TO"</button>
                <button aria:label="CloseInner" on:click={move || inner_open.set(false)}>"CI"</button>
                <button aria:label="ToggleBorders" on:click={move || {
                    border_off.set(true);
                    border_on.set(true);
                }}>"B"</button>
                <view ref={anchor_ref} aria:label="AnchorMid" style="position: absolute; left: 100px; top: 140px; width: 40px; height: 20px" />
                <overlay aria:label="SideOv" open={true} anchor={anchor_ref} anchor-facts="none" side={side} align="start" style="width: 80px">
                    <view aria:label="SideOvGrow" class="ov-grow" data:big={move || ov_big.get().to_string()} />
                </overlay>
                <overlay aria:label="OuterShortOv" open={outer_open} class="outer-ov">
                    <overlay aria:label="InnerLongOv" open={inner_open} class="inner-ov" />
                </overlay>
                <view aria:label="BsFwd" class="bs-fwd" data:off={move || border_off.get().to_string()}>
                    <view aria:label="BsFwdChild" style="width: 10px; height: 10px" />
                </view>
                <view aria:label="BsRev" class="bs-rev" data:on={move || border_on.get().to_string()}>
                    <view aria:label="BsRevChild" style="width: 10px; height: 10px" />
                </view>
            </view>
        }
    }

    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| view! { <EdgeRegressionApp /> })
        .expect("mount");
    let mut cache = SceneCache::new();
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();

    let u0 = runtime.presentation_update().expect("u0");
    let snap0 = u0.snapshot();
    let anchor_id = snap0.find_label("AnchorMid").unwrap().id();
    let side_ov_id = snap0.find_label("SideOv").unwrap().id();
    let outer_id = snap0.find_label("OuterShortOv").unwrap().id();
    let inner_id = snap0.find_label("InnerLongOv").unwrap().id();
    let bs_fwd_id = snap0.find_label("BsFwd").unwrap().id();
    let bs_fwd_child_id = snap0.find_label("BsFwdChild").unwrap().id();
    let bs_rev_id = snap0.find_label("BsRev").unwrap().id();
    let bs_rev_child_id = snap0.find_label("BsRevChild").unwrap().id();
    let s0 = Scene::build_cached_with_delta(
        snap0,
        u0.delta(),
        vp(300.0, 300.0),
        &env,
        &paths,
        &mut cache,
    )
    .expect("s0");
    let anchor_y = s0.node(anchor_id).unwrap().rect().y;

    // 1. 增量 delta 下动画运行中途修改 `<overlay side>`：`target_visual_bounds` 必须立即刷新到锚点上方。
    runtime.click_label("GrowOv").expect("grow ov");
    let u1 = runtime.presentation_update().expect("u1");
    let s1 = Scene::build_cached_with_delta(
        u1.snapshot(),
        u1.delta(),
        vp(300.0, 300.0),
        &env,
        &paths,
        &mut cache,
    )
    .expect("s1");
    assert!(
        s1.node(side_ov_id).unwrap().target_visual_bounds().y >= anchor_y + 19.0,
        "initial side=bottom target_visual_bounds must be below anchor"
    );
    cache.advance(Duration::from_millis(50));
    runtime.click_label("FlipSide").expect("flip side");
    let u2 = runtime.presentation_update().expect("u2");
    let s2 = Scene::build_cached_with_delta(
        u2.snapshot(),
        u2.delta(),
        vp(300.0, 300.0),
        &env,
        &paths,
        &mut cache,
    )
    .expect("s2");
    assert_eq!(
        s2.layout_stats().full_rebuilds(),
        0,
        "flipping overlay side must stay on the incremental delta path"
    );
    assert!(
        s2.node(side_ov_id).unwrap().target_visual_bounds().y < anchor_y,
        "changing overlay side to top mid-animation must invalidate target_overlay_rects (target_y={}, anchor_y={})",
        s2.node(side_ov_id).unwrap().target_visual_bounds().y,
        anchor_y
    );

    // 2. 纯旧 `StyleList` 通道（无 `StyleSet`/级联表）过渡文本 `color` 时，
    //    显式 `border-accent` 与 `outline-accent` 绝不被默认 `currentColor` 掩码覆盖。
    {
        use zenui_presentation::{
            Appearance, NodeId as PresNodeId, NodeRef, PresentationSnapshot, SnapshotElement,
            SnapshotNode, SnapshotSemantics,
        };
        let leg_id = PresNodeId::mint(1, NodeRef::new(901, 1).expect("nonzero gen"));
        let styles = zenui_style::parse_class_literal(
            "transition-fast text-muted hover:text-default border-2 border-accent outline-2 outline-accent",
        )
        .expect("parse legacy styles");
        let el = SnapshotElement::new(
            leg_id,
            "view",
            Vec::new(),
            zenui_style::StyleList::from(styles),
            None,
            SnapshotSemantics::default(),
            Vec::new(),
        );
        let leg_snap = PresentationSnapshot::new(
            vec![SnapshotNode::Element(el)],
            None,
            Appearance::Light,
            Vec::new(),
            1,
        );
        let mut leg_cache = SceneCache::new();
        let leg_s0 = Scene::build_cached(&leg_snap, vp(200.0, 100.0), &env, &paths, &mut leg_cache)
            .expect("leg0");
        let leg_rs0 = leg_s0.node(leg_id).unwrap().resolved_style();
        let leg_border0 = leg_rs0.border_color();
        let leg_outline0 = leg_rs0.outline_color();
        let leg_text0 = leg_rs0.text_color();
        assert!(leg_border0.is_some() && leg_outline0.is_some());

        leg_cache.advance(Duration::from_millis(30));
        let leg_env_hov = SceneEnv::default().with_hovered(Some(leg_id));
        let leg_paths_hov = InteractionPaths::new(vec![leg_id], Vec::new(), Vec::new(), 1);
        let _ = Scene::build_cached(
            &leg_snap,
            vp(200.0, 100.0),
            &leg_env_hov,
            &leg_paths_hov,
            &mut leg_cache,
        )
        .expect("leg_hov0");
        leg_cache.advance(Duration::from_millis(50));
        let leg_s_mid = Scene::build_cached(
            &leg_snap,
            vp(200.0, 100.0),
            &leg_env_hov,
            &leg_paths_hov,
            &mut leg_cache,
        )
        .expect("leg_hov50");
        let leg_rs_mid = leg_s_mid.node(leg_id).unwrap().resolved_style();
        assert_ne!(
            leg_rs_mid.text_color(),
            leg_text0,
            "legacy text color must be mid-transition"
        );
        assert_eq!(
            leg_rs_mid.border_color(),
            leg_border0,
            "pure legacy text color transition must not corrupt explicit border_color"
        );
        assert_eq!(
            leg_rs_mid.outline_color(),
            leg_outline0,
            "pure legacy text color transition must not corrupt explicit outline_color"
        );
    }

    // 3. 离散 `border-top-style` / `outline-style` 跨越 `none` 双向在 t=25% 保持准确的 used width 与内容盒布局。
    runtime
        .click_label("ToggleBorders")
        .expect("toggle borders");
    let snap3 = runtime.presentation().expect("snap3");
    let _ = Scene::build_cached(&snap3, vp(300.0, 300.0), &env, &paths, &mut cache).expect("b0");
    cache.advance(Duration::from_millis(50));
    let s_b50 =
        Scene::build_cached(&snap3, vp(300.0, 300.0), &env, &paths, &mut cache).expect("b50");
    let fwd = s_b50.node(bs_fwd_id).unwrap();
    let fwd_inset = s_b50.node(bs_fwd_child_id).unwrap().rect().y - fwd.rect().y;
    assert_eq!(
        fwd.resolved_style().border_style(),
        zenui_style::BorderStyle::Solid,
        "solid -> none at t=25% must hold solid border style"
    );
    assert!(
        (fwd_inset - 4.0).abs() < 0.5,
        "solid -> none at t=25% must preserve 4px Taffy border inset (got {fwd_inset})"
    );
    assert!(
        (fwd.resolved_style().outline_width() - 4.0).abs() < 0.1,
        "outline-style solid -> none at t=25% must retain 4px outline width"
    );
    let rev = s_b50.node(bs_rev_id).unwrap();
    let rev_inset = s_b50.node(bs_rev_child_id).unwrap().rect().y - rev.rect().y;
    assert_eq!(
        rev.resolved_style().border_style(),
        zenui_style::BorderStyle::None,
        "none -> solid at t=25% must hold none border style"
    );
    assert!(
        rev_inset.abs() < 0.5,
        "none -> solid at t=25% must not reserve 4px Taffy border inset while style holds none (got {rev_inset})"
    );
    // 再推进 100ms（t=75%）：两侧均已翻过离散中点，Taffy 边框内缩同步翻转。
    cache.advance(Duration::from_millis(100));
    let s_b150 =
        Scene::build_cached(&snap3, vp(300.0, 300.0), &env, &paths, &mut cache).expect("b150");
    let fwd_inset_75 =
        s_b150.node(bs_fwd_child_id).unwrap().rect().y - s_b150.node(bs_fwd_id).unwrap().rect().y;
    let rev_inset_75 =
        s_b150.node(bs_rev_child_id).unwrap().rect().y - s_b150.node(bs_rev_id).unwrap().rect().y;
    assert!(
        fwd_inset_75.abs() < 0.5,
        "solid -> none at t=75% must collapse border inset to 0px (got {fwd_inset_75})"
    );
    assert!(
        (rev_inset_75 - 4.0).abs() < 0.5,
        "none -> solid at t=75% must restore 4px border inset (got {rev_inset_75})"
    );

    // 4. 外层 Presence `<overlay>` 退出/完成/重开绝不得清掉内部已独立退场的关闭嵌套 `<overlay>` 轨道。
    cache.advance(Duration::from_millis(250));
    let _ = Scene::build_cached(&snap3, vp(300.0, 300.0), &env, &paths, &mut cache).expect("bset");
    runtime.click_label("CloseInner").expect("close inner");
    let snap_ci = runtime.presentation().expect("snap_ci");
    let _ = Scene::build_cached(&snap_ci, vp(300.0, 300.0), &env, &paths, &mut cache).expect("ci0");
    cache.advance(Duration::from_millis(50));
    runtime.click_label("ToggleOuter").expect("close outer");
    let snap_co = runtime.presentation().expect("snap_co");
    let _ = Scene::build_cached(&snap_co, vp(300.0, 300.0), &env, &paths, &mut cache).expect("co0");
    // 推进 110ms（总 t=160ms）：100ms 的外层已完成退场，300ms 的内层仍应存活且未提前报 `exited`。
    cache.advance(Duration::from_millis(110));
    let s_outer_done =
        Scene::build_cached(&snap_co, vp(300.0, 300.0), &env, &paths, &mut cache).expect("co110");
    assert!(
        s_outer_done.exited_overlay_roots().contains(&outer_id),
        "outer 100ms ghost should finish by t=160ms"
    );
    assert!(
        !s_outer_done.exited_overlay_roots().contains(&inner_id),
        "outer ghost retirement must not prematurely abort independent 300ms inner overlay ghost"
    );
    assert!(
        s_outer_done.exiting_overlay_roots().contains(&inner_id),
        "independent 300ms inner overlay ghost must remain active after outer ghost finishes"
    );
    // 推进至 t=200ms（严格位于外层退场 160ms 与内层自然截止 300ms 之间），确认内层轨道未被外层清理。
    cache.advance(Duration::from_millis(40));
    let s_inner_mid =
        Scene::build_cached(&snap_co, vp(300.0, 300.0), &env, &paths, &mut cache).expect("co150");
    assert!(
        s_inner_mid.exiting_overlay_roots().contains(&inner_id),
        "inner 300ms ghost must stay active at t=200ms after outer retirement"
    );
    assert!(
        !s_inner_mid.exited_overlay_roots().contains(&inner_id),
        "inner 300ms ghost must not deliver early exited at t=200ms"
    );
    // 再推进 140ms（总 t=340ms）：内层自然完成退场并交付一次 `exited`。
    cache.advance(Duration::from_millis(140));
    let s_inner_done =
        Scene::build_cached(&snap_co, vp(300.0, 300.0), &env, &paths, &mut cache).expect("co290");
    assert!(
        s_inner_done.exited_overlay_roots().contains(&inner_id),
        "inner overlay ghost must deliver exited upon its own 300ms completion"
    );
}

#[test]
fn s06_border_width_zeroing_default_current_color_and_live_placeholder_text_runs() {
    #[component]
    fn BorderAndPlaceholderApp() -> MountResult<MountPlan> {
        let off = signal(false);
        css! {
            .all-disc {
                width: 80px; height: 24px; color: rgb(255, 0, 0);
                border-style: none; border-top-width: 4px; border-top-style: solid;
                outline-width: 4px; outline-style: solid;
                transition: all 200ms linear allow-discrete;
            }
            .all-disc[data-off="true"] { border-top-style: none; outline-style: none; }
            .w-only-off {
                width: 80px; height: 24px; border-style: none; border-top-width: 4px;
                border-top-style: solid; transition: border-top-width 200ms linear;
            }
            .w-only-off[data-off="true"] { border-top-style: none; }
            .w-only-on {
                width: 80px; height: 24px; border-style: none; border-top-width: 4px;
                border-top-style: none; transition: border-top-width 200ms linear;
            }
            .w-only-on[data-off="true"] { border-top-style: solid; }
            @keyframes hold-none {
                from { border-top-style: none; }
                to { border-top-style: none; }
            }
            .stack-ov {
                width: 80px; height: 24px; border-style: none; border-top-width: 4px;
                border-top-style: none; transition: border-top-style 200ms linear allow-discrete;
            }
            .stack-ov[data-off="true"] {
                border-top-style: solid; animation: hold-none 200ms linear forwards;
            }
            .parent-col { color: rgb(255, 0, 0); transition: color 200ms linear; }
            .parent-col[data-off="true"] { color: rgb(0, 0, 255); }
            .btn-fade { opacity: 1; transition: opacity 200ms linear; }
            .btn-fade[data-off="true"] { opacity: 0.4; }
            @keyframes widen-bw {
                from { border-top-width: 12px; }
                to { border-top-width: 20px; }
            }
            @keyframes fade-op {
                from { opacity: 0.2; }
                to { opacity: 1; }
            }
            @keyframes show-solid {
                from { border-top-style: solid; }
                to { border-top-style: solid; }
            }
            .multi-kf {
                width: 80px; height: 32px; border-style: none; border-top-style: solid;
                border-top-width: 4px;
            }
            .multi-kf[data-off="true"] {
                animation: widen-bw 200ms linear forwards, fade-op 200ms linear forwards;
            }
            .multi-kf-cross {
                width: 80px; height: 32px; border-style: none; border-top-style: none;
                border-top-width: 4px;
            }
            .multi-kf-cross[data-off="true"] {
                animation: widen-bw 200ms linear forwards, show-solid 200ms linear forwards;
            }
            @keyframes btn-col-pulse {
                from { color: rgb(255, 0, 0); }
                to { color: rgb(0, 0, 255); }
            }
            .btn-kf-col {
                outline-style: solid; outline-width: 2px;
            }
            .btn-kf-col[data-off="true"] {
                animation: btn-col-pulse 200ms linear forwards;
            }
            .ph-rel-live {
                width: 160px; height: 40px; font-size: 16px; transition: font-size 200ms linear;
            }
            .ph-rel-live[data-off="true"] { font-size: 32px; }
            .ph-rel-live::placeholder { font-size: 120%; }
        }
        view! {
            <view style="width: 300px; height: 300px">
                <button aria:label="Flip" on:click={move || off.set(!off.get())}>"f"</button>
                <view aria:label="AllDisc" class="all-disc" data:off={move || off.get().to_string()}>
                    <view aria:label="AllDiscChild" style="width: 10px; height: 4px" />
                </view>
                <view aria:label="WOnlyOff" class="w-only-off" data:off={move || off.get().to_string()}>
                    <view aria:label="WOnlyOffChild" style="width: 10px; height: 4px" />
                </view>
                <view aria:label="WOnlyOn" class="w-only-on" data:off={move || off.get().to_string()}>
                    <view aria:label="WOnlyOnChild" style="width: 10px; height: 4px" />
                </view>
                <view aria:label="StackOv" class="stack-ov" data:off={move || off.get().to_string()}>
                    <view aria:label="StackOvChild" style="width: 10px; height: 4px" />
                </view>
                <view class="parent-col" data:off={move || off.get().to_string()}>
                    <button aria:label="ThemeBtn">"btn"</button>
                </view>
                <button aria:label="PlainThemeBtn" class="btn-fade" data:off={move || off.get().to_string()}>"pbtn"</button>
                <button aria:label="KfColBtn" class="btn-kf-col" data:off={move || off.get().to_string()}>"kbtn"</button>
                <view aria:label="MultiKf" class="multi-kf" data:off={move || off.get().to_string()}>
                    <view aria:label="MultiKfChild" style="width: 10px; height: 4px" />
                </view>
                <view aria:label="MultiKfCross" class="multi-kf-cross" data:off={move || off.get().to_string()}>
                    <view aria:label="MultiKfCrossChild" style="width: 10px; height: 4px" />
                </view>
                <text-input aria:label="PhRelLive" class="ph-rel-live" data:off={move || off.get().to_string()} placeholder="hello" value="" />
            </view>
        }
    }

    #[component]
    fn ReducedMotionBorderApp() -> MountResult<MountPlan> {
        css! {
            @keyframes rm-hide-b {
                from { border-top-style: solid; border-top-width: 4px; }
                to { border-top-style: none; border-top-width: 4px; }
            }
            @keyframes rm-show-b {
                from { border-top-style: none; }
                to { border-top-style: solid; }
            }
            @keyframes rm-widen {
                from { border-top-width: 12px; }
                to { border-top-width: 20px; }
            }
            @keyframes rm-fade {
                from { opacity: 0.2; }
                to { opacity: 1; }
            }
            .rm-hide {
                width: 80px; height: 24px; border-style: none; border-top-width: 4px;
                border-top-style: solid; animation: rm-hide-b 200ms linear forwards;
            }
            .rm-show {
                width: 80px; height: 24px; border-style: none; border-top-width: 6px;
                border-top-style: none; animation: rm-show-b 200ms linear forwards;
            }
            .rm-multi {
                width: 80px; height: 32px; border-style: none; border-top-width: 4px;
                border-top-style: solid;
                animation: rm-widen 200ms linear forwards, rm-fade 200ms linear forwards;
            }
        }
        view! {
            <view style="width: 200px; height: 140px">
                <view aria:label="RmHide" class="rm-hide">
                    <view aria:label="RmHideChild" style="width: 10px; height: 4px" />
                </view>
                <view aria:label="RmShow" class="rm-show">
                    <view aria:label="RmShowChild" style="width: 10px; height: 4px" />
                </view>
                <view aria:label="RmMulti" class="rm-multi">
                    <view aria:label="RmMultiChild" style="width: 10px; height: 4px" />
                </view>
            </view>
        }
    }

    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| view! { <BorderAndPlaceholderApp /> })
        .expect("mount");
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();
    let mut cache = SceneCache::new();
    let snap0 = runtime.presentation().expect("snap0");
    let all_id = snap0.find_label("AllDisc").unwrap().id();
    let all_ch = snap0.find_label("AllDiscChild").unwrap().id();
    let woff_id = snap0.find_label("WOnlyOff").unwrap().id();
    let woff_ch = snap0.find_label("WOnlyOffChild").unwrap().id();
    let won_id = snap0.find_label("WOnlyOn").unwrap().id();
    let won_ch = snap0.find_label("WOnlyOnChild").unwrap().id();
    let stk_id = snap0.find_label("StackOv").unwrap().id();
    let stk_ch = snap0.find_label("StackOvChild").unwrap().id();
    let btn_id = snap0.find_label("ThemeBtn").unwrap().id();
    let plain_btn_id = snap0.find_label("PlainThemeBtn").unwrap().id();
    let kf_btn_id = snap0.find_label("KfColBtn").unwrap().id();
    let multi_kf_id = snap0.find_label("MultiKf").unwrap().id();
    let multi_kf_ch = snap0.find_label("MultiKfChild").unwrap().id();
    let multi_cross_id = snap0.find_label("MultiKfCross").unwrap().id();
    let multi_cross_ch = snap0.find_label("MultiKfCrossChild").unwrap().id();
    let ph_id = snap0.find_label("PhRelLive").unwrap().id();
    let _ = Scene::build_cached(&snap0, vp(300.0, 300.0), &env, &paths, &mut cache).expect("b0");

    runtime.click_label("Flip").expect("flip on");
    let snap1 = runtime.presentation().expect("snap1");
    let _ = Scene::build_cached(&snap1, vp(300.0, 300.0), &env, &paths, &mut cache).expect("t0");

    // t=25% (50ms):
    cache.advance(Duration::from_millis(50));
    let s25 = Scene::build_cached(&snap1, vp(300.0, 300.0), &env, &paths, &mut cache).expect("t25");
    let red = zenui_style::Color::Literal([255, 0, 0, 255]);
    let all25 = s25.node(all_id).unwrap();
    let all_inset25 = s25.node(all_ch).unwrap().rect().y - all25.rect().y;
    assert_eq!(
        all25.resolved_style().border_style(),
        zenui_style::BorderStyle::Solid
    );
    assert!(
        (all_inset25 - 3.0).abs() < 0.4,
        "transition: all allow-discrete solid->none at t=25% must interpolate width to 3px, got {all_inset25}"
    );
    assert_eq!(
        all25.resolved_style().border_color(),
        Some(red),
        "default currentColor border_color must not flash None at t=25%"
    );
    assert!((all25.resolved_style().outline_width() - 4.0).abs() < 0.1);
    assert_eq!(
        all25.resolved_style().outline_color(),
        Some(red),
        "default currentColor outline_color must not flash None at t=25%"
    );
    let woff_inset25 = s25.node(woff_ch).unwrap().rect().y - s25.node(woff_id).unwrap().rect().y;
    assert!(
        woff_inset25.abs() < 0.1,
        "width-only solid->none transition must keep 0px Taffy inset under none style, got {woff_inset25}"
    );
    let theme_btn25 = s25.node(btn_id).unwrap().resolved_style();
    assert_eq!(
        theme_btn25.border_color(),
        theme_btn25.text_color(),
        "button inheriting animated author color must keep border_color synced with live currentColor"
    );
    assert_eq!(
        s25.node(plain_btn_id)
            .unwrap()
            .resolved_style()
            .border_color(),
        None,
        "intrinsic button without author color/border-color must keep theme palette.border (None)"
    );

    // t=50% (100ms):
    cache.advance(Duration::from_millis(50));
    let s50 = Scene::build_cached(&snap1, vp(300.0, 300.0), &env, &paths, &mut cache).expect("t50");
    let won_inset50 = s50.node(won_ch).unwrap().rect().y - s50.node(won_id).unwrap().rect().y;
    assert!(
        (won_inset50 - 2.0).abs() < 0.4,
        "width-only none->solid transition must grow Taffy inset to ~2px at t=50%, got {won_inset50}"
    );
    let ph_run_fs = s50.node(ph_id).unwrap().text()[0].font_size();
    assert!(
        (ph_run_fs - 28.8).abs() < 1.0,
        "emitted placeholder TextRun must track live 120% font-size (~28.8px), got {ph_run_fs}"
    );
    let multi_inset50 =
        s50.node(multi_kf_ch).unwrap().rect().y - s50.node(multi_kf_id).unwrap().rect().y;
    assert!(
        (multi_inset50 - 16.0).abs() < 0.5,
        "trailing opacity @keyframes layer must not erase earlier border-top-width 16px inset, got {multi_inset50}"
    );
    let multi_cross_inset50 =
        s50.node(multi_cross_ch).unwrap().rect().y - s50.node(multi_cross_id).unwrap().rect().y;
    assert!(
        (multi_cross_inset50 - 16.0).abs() < 0.5,
        "cross-layer solid @keyframes must reveal earlier width-only 16px inset, got {multi_cross_inset50}"
    );
    let kf_btn50 = s50.node(kf_btn_id).unwrap().resolved_style();
    assert!(
        kf_btn50.text_color().is_some()
            && kf_btn50.border_color() == kf_btn50.text_color()
            && kf_btn50.outline_color() == kf_btn50.text_color(),
        "intrinsic button with keyframe-only color animation must sync border_color & outline_color to live currentColor (text={:?}, border={:?}, outline={:?})",
        kf_btn50.text_color(),
        kf_btn50.border_color(),
        kf_btn50.outline_color()
    );

    // t=75% (150ms):
    cache.advance(Duration::from_millis(50));
    let s75 = Scene::build_cached(&snap1, vp(300.0, 300.0), &env, &paths, &mut cache).expect("t75");
    let all75 = s75.node(all_id).unwrap();
    let all_inset75 = s75.node(all_ch).unwrap().rect().y - all75.rect().y;
    assert_eq!(
        all75.resolved_style().border_style(),
        zenui_style::BorderStyle::None
    );
    assert!(
        all_inset75.abs() < 0.1,
        "transition: all allow-discrete solid->none at t=75% must collapse Taffy inset to 0px (not 1px), got {all_inset75}"
    );
    assert!(all75.resolved_style().outline_width().abs() < 0.1);
    // 高优先级 transition（t=75% 已翻至 solid）覆盖低优先级 `@keyframes`（hold-none），宽度须恢复 4px。
    let stk_inset75 = s75.node(stk_ch).unwrap().rect().y - s75.node(stk_id).unwrap().rect().y;
    assert!(
        (stk_inset75 - 4.0).abs() < 0.4,
        "transition overriding @keyframes none back to solid must restore 4px Taffy inset, got {stk_inset75}"
    );

    // t=75% 中途反向切回 solid（rsf=0.75，反向总时长 150ms）：
    // 起点快照必须按 0px 起步，t_rev=50%（+75ms，样式刚翻回 solid）时宽度须精确为 0->4px 中点 2.0px（非残留 1->4px 的 2.5px）。
    runtime.click_label("Flip").expect("flip back");
    let snap2 = runtime.presentation().expect("snap2");
    let s_rev0 =
        Scene::build_cached(&snap2, vp(300.0, 300.0), &env, &paths, &mut cache).expect("rev0");
    let rev_inset0 = s_rev0.node(all_ch).unwrap().rect().y - s_rev0.node(all_id).unwrap().rect().y;
    assert!(
        rev_inset0.abs() < 0.1,
        "mid-transition reversal from none at t=75% must start at 0px inset, got {rev_inset0}"
    );
    cache.advance(Duration::from_millis(75));
    let s_rev_mid =
        Scene::build_cached(&snap2, vp(300.0, 300.0), &env, &paths, &mut cache).expect("rev_mid");
    let rev_mid_node = s_rev_mid.node(all_id).unwrap();
    let rev_inset_mid = s_rev_mid.node(all_ch).unwrap().rect().y - rev_mid_node.rect().y;
    assert_eq!(
        rev_mid_node.resolved_style().border_style(),
        zenui_style::BorderStyle::Solid
    );
    assert!(
        (rev_inset_mid - 2.0).abs() < 0.15,
        "mid-transition reversal at t_rev=50% must interpolate 0->4px = 2.0px (not un-resynced 2.5px), got {rev_inset_mid}"
    );
    cache.advance(Duration::from_millis(175));
    let s_rev_end =
        Scene::build_cached(&snap2, vp(300.0, 300.0), &env, &paths, &mut cache).expect("rev_end");
    let rev_inset_end =
        s_rev_end.node(all_ch).unwrap().rect().y - s_rev_end.node(all_id).unwrap().rect().y;
    assert!((rev_inset_end - 4.0).abs() < 0.2);

    // reduced_motion=true 下有限 `forwards` `@keyframes` 终态定格同样遵守 border-style 宽度归零/恢复。
    let mut rm_runtime = Runtime::with_clock(FakeClock::new());
    rm_runtime
        .mount(|| view! { <ReducedMotionBorderApp /> })
        .expect("mount rm");
    let rm_snap = rm_runtime.presentation().expect("rm_snap");
    let rm_env = SceneEnv::default().with_reduced_motion(true);
    let mut rm_cache = SceneCache::new();
    let s_rm = Scene::build_cached(&rm_snap, vp(200.0, 140.0), &rm_env, &paths, &mut rm_cache)
        .expect("rm");
    let rm_hide_inset = s_rm
        .node(rm_snap.find_label("RmHideChild").unwrap().id())
        .unwrap()
        .rect()
        .y
        - s_rm
            .node(rm_snap.find_label("RmHide").unwrap().id())
            .unwrap()
            .rect()
            .y;
    let rm_show_inset = s_rm
        .node(rm_snap.find_label("RmShowChild").unwrap().id())
        .unwrap()
        .rect()
        .y
        - s_rm
            .node(rm_snap.find_label("RmShow").unwrap().id())
            .unwrap()
            .rect()
            .y;
    let rm_multi_inset = s_rm
        .node(rm_snap.find_label("RmMultiChild").unwrap().id())
        .unwrap()
        .rect()
        .y
        - s_rm
            .node(rm_snap.find_label("RmMulti").unwrap().id())
            .unwrap()
            .rect()
            .y;
    assert!(
        rm_hide_inset.abs() < 0.1,
        "reduced-motion forwards @keyframes to none must zero Taffy inset, got {rm_hide_inset}"
    );
    assert!(
        (rm_show_inset - 6.0).abs() < 0.2,
        "reduced-motion forwards @keyframes to solid must restore 6px Taffy inset, got {rm_show_inset}"
    );
    assert!(
        (rm_multi_inset - 20.0).abs() < 0.2,
        "reduced-motion stacked @keyframes must preserve 20px width from earlier layer, got {rm_multi_inset}"
    );
}
