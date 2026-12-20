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
    let ping_id = snap0.find_label("TwPing").unwrap().id();
    let pulse_id = snap0.find_label("TwPulse").unwrap().id();
    let bounce_id = snap0.find_label("TwBounce").unwrap().id();

    let s0 = Scene::build_cached(&snap0, vp(300.0, 300.0), &env, &paths, &mut cache).expect("s0");
    assert!((s0.node(kf_id).unwrap().resolved_style().opacity() - 0.2).abs() < 0.02);
    assert_eq!(s0.node(step_id).unwrap().rect().width, 20.0);

    // t=100ms（50%）：var(--peak)=0.6，translateX=40px；steps(4, end) 在 0.5 跳至第 2 阶（20 + 80*0.5 = 60px）；
    // ::after 伪元素 opacity = 0.5；Tailwind animate-pulse / animate-ping / animate-bounce 全部运动中。
    cache.advance(Duration::from_millis(100));
    let s100 =
        Scene::build_cached(&snap0, vp(300.0, 300.0), &env, &paths, &mut cache).expect("s100");
    assert!((s100.node(kf_id).unwrap().resolved_style().opacity() - 0.6).abs() < 0.02);
    assert!((s100.node(kf_id).unwrap().visual_bounds().x - 40.0).abs() < 1.0);
    assert!((s100.node(step_id).unwrap().rect().width - 60.0).abs() < 0.5);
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
