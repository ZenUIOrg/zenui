//! S02（ADR-0075）端到端集成验收：盒模型、布局词表、`visibility`、`position: fixed`、
//! `float`/`clear`、`order`、命名网格区域/网格线、`font-family` 文本资产校验、CSS 默认值与 preflight。

use zenui::prelude::*;
use zenui_render::{
    AnchorVisibility, Cursor, FontAsset, InteractionPaths, Point, Scene, SceneCache, SceneEnv,
    SceneError, ScrollOffset, TextAssets, Viewport, accessibility,
};
use zenui_style::{BorderStyle, Color};

const TUFFY: &[u8] = zenui_test_support::TUFFY;

fn vp(w: f32, h: f32) -> Viewport {
    Viewport::new(w, h, 1.0).expect("viewport")
}

#[test]
fn s02_css_defaults_preflight_rem_root_override_and_text_scale() {
    let mut rt = Runtime::new();
    rt.mount(|| {
        view! {
            <view style="--font-size-root: 20px">
                <view role="main" aria:label="Main">
                    <view aria:label="A" style="width: 40px; height: 20px" />
                    <view aria:label="B" style="width: 40px; height: 20px" />
                </view>
                <view aria:label="RemBox" style="width: 2rem; height: 10px" />
                <view aria:label="EmBox" style="width: 2em; height: 10px" />
                <view aria:label="PxBox" style="width: 50px; height: 10px" />
                <button aria:label="PlainBtn">"OK"</button>
                <view class="text-red-500">
                    <view aria:label="ChildBorder" class="border" style="width: 40px; height: 20px" />
                </view>
            </view>
        }
    })
    .expect("mount");
    let snap = rt.presentation().expect("snap");
    let scene = Scene::build(&snap, vp(400.0, 400.0)).expect("scene");

    // 1. `<view role="main">` is standard `display: block` with zero padding & zero gap.
    let main_rect = scene
        .node(snap.find_label("Main").unwrap().id())
        .unwrap()
        .rect();
    let a = scene
        .node(snap.find_label("A").unwrap().id())
        .unwrap()
        .rect();
    let b = scene
        .node(snap.find_label("B").unwrap().id())
        .unwrap()
        .rect();
    assert_eq!(main_rect.x, 0.0);
    assert_eq!(main_rect.y, 0.0);
    assert_eq!(
        main_rect.height, 40.0,
        "no implicit padding or gap on role=main"
    );
    assert_eq!(a.y, 0.0);
    assert_eq!(b.y, 20.0, "adjacent block children have 0 gap");

    // 2. `--font-size-root: 20px` overrides root `font-size` and `rem`.
    let rem_box = scene
        .node(snap.find_label("RemBox").unwrap().id())
        .unwrap()
        .rect();
    let em_box = scene
        .node(snap.find_label("EmBox").unwrap().id())
        .unwrap()
        .rect();
    assert!(
        (rem_box.width - 40.0).abs() < 0.01,
        "2rem == 40px, got {}",
        rem_box.width
    );
    assert!(
        (em_box.width - 40.0).abs() < 0.01,
        "2em == 40px, got {}",
        em_box.width
    );

    // 3. `text_scale = 200%` scales font-size, rem & em, while leaving fixed px unchanged.
    let scaled_env = SceneEnv::default().with_text_scale_percent(200);
    let scaled = Scene::build_with(
        &snap,
        vp(400.0, 400.0),
        &scaled_env,
        &InteractionPaths::default(),
    )
    .expect("scaled");
    assert!(
        (scaled
            .node(snap.find_label("RemBox").unwrap().id())
            .unwrap()
            .rect()
            .width
            - 80.0)
            .abs()
            < 0.01
    );
    assert!(
        (scaled
            .node(snap.find_label("EmBox").unwrap().id())
            .unwrap()
            .rect()
            .width
            - 80.0)
            .abs()
            < 0.01
    );
    assert!(
        (scaled
            .node(snap.find_label("PxBox").unwrap().id())
            .unwrap()
            .rect()
            .width
            - 50.0)
            .abs()
            < 0.01
    );

    // 4. Bare button keeps theme-aware `border_color == None` (dark-mode safe);
    //    child bare `border` under `text-red-500` picks up `currentColor = red`.
    let plain_btn = scene
        .node(snap.find_label("PlainBtn").unwrap().id())
        .unwrap()
        .resolved_style();
    assert_eq!(plain_btn.border_color(), None);
    let child_border = scene
        .node(snap.find_label("ChildBorder").unwrap().id())
        .unwrap()
        .resolved_style();
    assert!(
        matches!(child_border.border_color(), Some(Color::Literal([r, g, b, 255])) if r > 200 && g < 80 && b < 80),
        "child bare border must inherit parent text-red-500 as currentColor, got {:?}",
        child_border.border_color()
    );
}

#[test]
fn s02_default_root_font_is_16pt_and_media_container_rem_ignores_text_scale() {
    #[component]
    fn QueryRemProbe() -> MountResult<MountPlan> {
        css! {
            .mq { width: 100px; height: 20px; }
            @media (min-width: 40rem) { .mq { width: 200px; } }
            .cq-wrap { container-type: inline-size; width: 640px; }
            .cq { width: 100px; height: 20px; }
            @container (min-width: 40rem) { .cq { width: 220px; } }
        }
        view! {
            <view>
                <text aria:label="DefaultText">"Hello"</text>
                <view aria:label="OneRem" style="width: 1rem; height: 10px" />
                <view aria:label="MqBox" class="mq" />
                <view class="cq-wrap">
                    <view aria:label="CqBox" class="cq" />
                </view>
            </view>
        }
    }

    let mut rt = Runtime::new();
    rt.mount(|| view! { <QueryRemProbe /> }).expect("mount");
    let snap = rt.presentation().expect("snap");

    // 640px viewport == 40 * 16px; even at 200% text_scale, media & container 40rem stays 640px!
    let env_scaled = SceneEnv::default().with_text_scale_percent(200);
    let scene = Scene::build_with(
        &snap,
        vp(640.0, 400.0),
        &env_scaled,
        &InteractionPaths::default(),
    )
    .expect("scene");
    let default_text = scene
        .node(snap.find_label("DefaultText").unwrap().id())
        .unwrap()
        .resolved_style();
    assert!(
        (default_text.font_size() - 32.0).abs() < 0.01,
        "16pt * 200% == 32px"
    );
    assert!(
        (default_text.line_height() - 1.5).abs() < 0.01,
        "root line-height == 1.5"
    );
    let one_rem = scene
        .node(snap.find_label("OneRem").unwrap().id())
        .unwrap()
        .rect();
    assert!((one_rem.width - 32.0).abs() < 0.01, "1rem * 200% == 32px");
    assert_eq!(
        scene
            .node(snap.find_label("MqBox").unwrap().id())
            .unwrap()
            .rect()
            .width,
        200.0,
        "@media (min-width: 40rem) must use unscaled 16px initial root font (640px)"
    );
    assert_eq!(
        scene
            .node(snap.find_label("CqBox").unwrap().id())
            .unwrap()
            .rect()
            .width,
        220.0,
        "@container (min-width: 40rem) must use unscaled 16px initial root font (640px)"
    );
}

#[test]
fn s02_intrinsic_components_defaults_are_overridable_and_revertable() {
    #[component]
    fn OverrideProbe() -> MountResult<MountPlan> {
        css! {
            button.custom { padding: 2px 6px; border-width: 0; min-height: 10px; }
            button.reverted { padding: revert-layer; }
        }
        view! {
            <view>
                <button aria:label="DefaultBtn">"A"</button>
                <button aria:label="CustomBtn" class="custom">"A"</button>
                <button aria:label="UtilityBtn" class="p-0 border-none" style="min-height: 10px">"A"</button>
                <button aria:label="RevertBtn" class="reverted">"A"</button>
                <button aria:label="RevertInlineBtn" style="padding: revert-layer">"A"</button>
            </view>
        }
    }

    let mut rt = Runtime::new();
    rt.mount(|| view! { <OverrideProbe /> }).expect("mount");
    let snap = rt.presentation().expect("snap");
    let scene = Scene::build(&snap, vp(400.0, 400.0)).expect("scene");

    let def_btn = scene
        .node(snap.find_label("DefaultBtn").unwrap().id())
        .unwrap();
    let custom_btn = scene
        .node(snap.find_label("CustomBtn").unwrap().id())
        .unwrap();
    let util_btn = scene
        .node(snap.find_label("UtilityBtn").unwrap().id())
        .unwrap();
    let rev_btn = scene
        .node(snap.find_label("RevertBtn").unwrap().id())
        .unwrap();
    let rev_inline = scene
        .node(snap.find_label("RevertInlineBtn").unwrap().id())
        .unwrap();

    assert!(
        def_btn.rect().height > custom_btn.rect().height,
        "author css! overrides Origin::Components button padding/border"
    );
    assert!(
        custom_btn.rect().height > util_btn.rect().height,
        "utility p-0 border-none shrinks further"
    );
    assert_eq!(util_btn.resolved_style().border_style(), BorderStyle::None);
    assert!(
        rev_btn.rect().height < def_btn.rect().height,
        "revert-layer in Components falls back to Base (padding: 0)"
    );
    assert_eq!(
        rev_inline.rect().height,
        def_btn.rect().height,
        "revert-layer in Inline falls back to Origin::Components padding"
    );
}

#[test]
fn s02_box_sizing_border_in_layout_margin_and_logical_rtl() {
    let mut rt = Runtime::new();
    rt.mount(|| {
        view! {
            <view style="width: 300px">
                <view aria:label="BorderBox" class="w-20 border-4">
                    <view aria:label="BorderBoxInner" style="height: 10px" />
                </view>
                <view aria:label="ContentBox" class="w-20 border-4 box-content">
                    <view aria:label="ContentBoxInner" style="height: 10px" />
                </view>
                <view aria:label="BorderNone" class="w-20 border-4 border-none">
                    <view aria:label="BorderNoneInner" style="height: 10px" />
                </view>
                <view aria:label="BorderHidden" style="width: 80px; border-width: 4px; border-style: hidden">
                    <view aria:label="BorderHiddenInner" style="height: 10px" />
                </view>
                <view aria:label="Centered" class="w-20 mx-auto" style="height: 10px" />
                <view style="direction: rtl; width: 200px">
                    <view aria:label="RtlMargin" style="width: 50px; height: 10px; margin-inline-start: 20px" />
                </view>
            </view>
        }
    })
    .expect("mount");
    let snap = rt.presentation().expect("snap");
    let scene = Scene::build(&snap, vp(400.0, 400.0)).expect("scene");

    let bb = scene
        .node(snap.find_label("BorderBox").unwrap().id())
        .unwrap()
        .rect();
    let bb_in = scene
        .node(snap.find_label("BorderBoxInner").unwrap().id())
        .unwrap()
        .rect();
    assert_eq!(bb.width, 80.0);
    assert_eq!(bb_in.width, 72.0);

    let cb = scene
        .node(snap.find_label("ContentBox").unwrap().id())
        .unwrap()
        .rect();
    let cb_in = scene
        .node(snap.find_label("ContentBoxInner").unwrap().id())
        .unwrap()
        .rect();
    assert_eq!(cb.width, 88.0);
    assert_eq!(cb_in.width, 80.0);

    let bn_in = scene
        .node(snap.find_label("BorderNoneInner").unwrap().id())
        .unwrap()
        .rect();
    let bh_in = scene
        .node(snap.find_label("BorderHiddenInner").unwrap().id())
        .unwrap()
        .rect();
    assert_eq!(bn_in.width, 80.0, "border-none zeroes layout width");
    assert_eq!(bh_in.width, 80.0, "border-hidden zeroes layout width");

    let centered = scene
        .node(snap.find_label("Centered").unwrap().id())
        .unwrap()
        .rect();
    assert!(
        (centered.x - 110.0).abs() < 0.01,
        "mx-auto centers 80px box in 300px block"
    );

    let rtl_m = scene
        .node(snap.find_label("RtlMargin").unwrap().id())
        .unwrap()
        .rect();
    assert!(
        (rtl_m.x - 130.0).abs() < 0.01,
        "margin-inline-start: 20px in RTL pushes 20px from right edge (200 - 20 - 50 = 130), got {}",
        rtl_m.x
    );
}

#[test]
fn s02_position_fixed_pins_to_viewport_across_scroll_and_ancestor_clips() {
    let mut rt = Runtime::new();
    rt.mount(|| {
        view! {
            <view>
                <view style="width: 400px; height: 1500px" />
                <view aria:label="Scroller" class="overflow-y-auto" style="width: 200px; height: 100px">
                    <view style="width: 200px; height: 600px" />
                    <view aria:label="FixedBar" style="position: fixed; right: 12px; bottom: 16px; width: 100px; height: 30px" />
                </view>
            </view>
        }
    })
    .expect("mount");
    let snap = rt.presentation().expect("snap");
    let scroller = snap.find_label("Scroller").unwrap().id();
    let fixed_id = snap.find_label("FixedBar").unwrap().id();

    let env = SceneEnv::default()
        .with_scroll_offset(500)
        .with_scroll_offsets(vec![(scroller, ScrollOffset::new(0, 200))]);
    let scene = Scene::build_with(&snap, vp(400.0, 300.0), &env, &InteractionPaths::default())
        .expect("scene");

    let fixed = scene.node(fixed_id).unwrap();
    assert_eq!(fixed.rect().x, 288.0, "400 - 12 - 100");
    assert_eq!(
        fixed.rect().y,
        254.0,
        "300 - 16 - 30 (viewport bottom, ignoring 1500px page & 500px scroll)"
    );
    assert_eq!(fixed.clip().width, 400.0);
    assert_eq!(fixed.clip().height, 300.0);
    assert_eq!(scene.hit_test(Point::new(300.0, 260.0)), Some(fixed_id));
}

#[test]
fn s02_float_clear_flow_root_and_overflow_clip_vs_scroll() {
    let mut rt = Runtime::new();
    rt.mount(|| {
        view! {
            <view style="width: 300px">
                <view aria:label="FlowRoot" style="display: flow-root">
                    <view aria:label="FloatL" style="float: left; width: 60px; height: 50px" />
                    <view aria:label="FloatR" style="float: right; width: 70px; height: 80px" />
                    <view aria:label="Cleared" style="clear: both; height: 20px" />
                </view>
                <view aria:label="ClipBox" style="overflow-x: visible; overflow-y: clip; width: 100px; height: 40px">
                    <view style="width: 200px; height: 100px" />
                </view>
                <view aria:label="AutoBox" style="overflow-y: auto; width: 100px; height: 40px">
                    <view style="width: 100px; height: 100px" />
                </view>
            </view>
        }
    })
    .expect("mount");
    let snap = rt.presentation().expect("snap");
    let scene = Scene::build(&snap, vp(400.0, 400.0)).expect("scene");

    let flow_root = scene
        .node(snap.find_label("FlowRoot").unwrap().id())
        .unwrap()
        .rect();
    let float_l = scene
        .node(snap.find_label("FloatL").unwrap().id())
        .unwrap()
        .rect();
    let float_r = scene
        .node(snap.find_label("FloatR").unwrap().id())
        .unwrap()
        .rect();
    let cleared = scene
        .node(snap.find_label("Cleared").unwrap().id())
        .unwrap()
        .rect();

    assert_eq!(float_l.x, 0.0);
    assert_eq!(float_r.x, 230.0);
    assert_eq!(
        cleared.y, 80.0,
        "clear: both clears the taller 80px right float"
    );
    assert_eq!(
        flow_root.height, 100.0,
        "display: flow-root encloses floated & cleared children"
    );

    let clip_id = snap.find_label("ClipBox").unwrap().id();
    let auto_id = snap.find_label("AutoBox").unwrap().id();
    assert!(
        scene.scroll_container(Some(clip_id)).is_none(),
        "overflow: clip does NOT create a scroll container"
    );
    assert!(
        scene.scroll_container(Some(auto_id)).is_some(),
        "overflow: auto creates a scroll container"
    );
    let clip_style = scene.node(clip_id).unwrap().resolved_style();
    assert_eq!(
        clip_style.effective_overflow_x(),
        zenui_style::Overflow::Visible
    );
    assert_eq!(
        clip_style.effective_overflow_y(),
        zenui_style::Overflow::Clip
    );
}

#[test]
fn s02_order_reorders_layout_and_paint_while_preserving_dom_a11y_order() {
    let mut rt = Runtime::new();
    rt.mount(|| {
        let first_order = signal("w-16 order-3".to_owned());
        view! {
            <view>
                <button aria:label="FlipOrder" on:click={move || first_order.set("w-16 -order-1".to_owned())}>"Flip"</button>
                <view class="flex flex-row" style="width: 300px">
                    <button aria:label="First" class={first_order} style:height={once(px(24.0))}>"1"</button>
                    <button aria:label="Second" style="order: 1; height: 24px" class="w-16">"2"</button>
                    <button aria:label="Third" style="order: 2; height: 24px" class="w-16">"3"</button>
                </view>
            </view>
        }
    })
    .expect("mount");
    let snap = rt.presentation().expect("snap");
    let mut cache = SceneCache::new();
    let scene = Scene::build_cached(
        &snap,
        vp(400.0, 200.0),
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("scene");

    let id1 = snap.find_label("First").unwrap().id();
    let id2 = snap.find_label("Second").unwrap().id();
    let id3 = snap.find_label("Third").unwrap().id();

    // Layout order: Second (1) -> Third (2) -> First (3)
    assert!(scene.node(id2).unwrap().rect().x < scene.node(id3).unwrap().rect().x);
    assert!(scene.node(id3).unwrap().rect().x < scene.node(id1).unwrap().rect().x);

    // Accessibility tree preserves DOM order: First -> Second -> Third
    let a11y = accessibility::build(&snap, &scene, "order", true);
    let names: Vec<&str> = a11y
        .iter()
        .filter(|n| matches!(n.name(), "First" | "Second" | "Third"))
        .map(|n| n.name())
        .collect();
    assert_eq!(names, vec!["First", "Second", "Third"]);

    // Dynamically changing `order` relayouts cleanly via SceneCache.
    rt.click_label("FlipOrder").expect("flip");
    let snap2 = rt.presentation().expect("snap2");
    let scene2 = Scene::build_cached(
        &snap2,
        vp(400.0, 200.0),
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("scene2");
    assert!(scene2.node(id1).unwrap().rect().x < scene2.node(id2).unwrap().rect().x);
}

#[test]
fn s02_grid_template_areas_named_lines_and_space_utilities() {
    #[component]
    fn GridAndSpaceProbe() -> MountResult<MountPlan> {
        css! {
            .layout {
                display: grid;
                width: 300px;
                grid-template-areas: "hdr hdr" "nav main";
                grid-template-columns: [side-start] 100px [side-end main-start] 1fr [main-end];
                grid-template-rows: 40px 80px;
            }
            .hdr { grid-area: hdr; }
            .nav { grid-area: nav; }
            .main { grid-column: main-start / main-end; grid-row: 2; }
        }
        view! {
            <view>
                <view class="layout">
                    <view aria:label="Hdr" class="hdr" />
                    <view aria:label="Nav" class="nav" />
                    <view aria:label="Main" class="main" />
                </view>
                <view class="flex flex-row space-x-4">
                    <view aria:label="S1" style="width: 30px; height: 20px" />
                    <view aria:label="S2" style="width: 30px; height: 20px" />
                    <view aria:label="S3" style="width: 30px; height: 20px" />
                </view>
            </view>
        }
    }

    let mut rt = Runtime::new();
    rt.mount(|| view! { <GridAndSpaceProbe /> }).expect("mount");
    let snap = rt.presentation().expect("snap");
    let scene = Scene::build(&snap, vp(400.0, 400.0)).expect("scene");

    let hdr = scene
        .node(snap.find_label("Hdr").unwrap().id())
        .unwrap()
        .rect();
    let nav = scene
        .node(snap.find_label("Nav").unwrap().id())
        .unwrap()
        .rect();
    let main = scene
        .node(snap.find_label("Main").unwrap().id())
        .unwrap()
        .rect();
    assert_eq!(
        (hdr.x, hdr.y, hdr.width, hdr.height),
        (0.0, 0.0, 300.0, 40.0)
    );
    assert_eq!(
        (nav.x, nav.y, nav.width, nav.height),
        (0.0, 40.0, 100.0, 80.0)
    );
    assert_eq!(
        (main.x, main.y, main.width, main.height),
        (100.0, 40.0, 200.0, 80.0)
    );

    let s1 = scene
        .node(snap.find_label("S1").unwrap().id())
        .unwrap()
        .rect();
    let s2 = scene
        .node(snap.find_label("S2").unwrap().id())
        .unwrap()
        .rect();
    let s3 = scene
        .node(snap.find_label("S3").unwrap().id())
        .unwrap()
        .rect();
    assert_eq!(s1.x, 0.0);
    assert_eq!(s2.x, 46.0, "30px + 16px (space-x-4)");
    assert_eq!(s3.x, 92.0, "46px + 30px + 16px");
}

#[test]
fn s02_visibility_hidden_and_collapse_preserve_box_restore_descendant_and_zero_relayout() {
    let mut rt = Runtime::new();
    rt.mount(|| {
        let vis_class = signal("invisible".to_owned());
        view! {
            <view aria:label="RootBg">
                <view aria:label="HiddenParent" class={vis_class} style="width: 120px; height: 60px; cursor: pointer">
                    <button aria:label="VisibleChild" style="visibility: visible; width: 50px; height: 24px" on:click={move || vis_class.set("visible".to_owned())}>"OK"</button>
                </view>
                <view aria:label="AfterSibling" style="width: 100px; height: 20px" />
                <view aria:label="CollapsedBox" class="collapse" style="width: 80px; height: 30px" />
            </view>
        }
    })
    .expect("mount");
    let update1 = rt.presentation_update().expect("update1");
    let snap = update1.snapshot();
    let root_id = snap.find_label("RootBg").unwrap().id();
    let parent_id = snap.find_label("HiddenParent").unwrap().id();
    let child_id = snap.find_label("VisibleChild").unwrap().id();
    let sibling_id = snap.find_label("AfterSibling").unwrap().id();
    let collapsed_id = snap.find_label("CollapsedBox").unwrap().id();

    let mut cache = SceneCache::new();
    let scene = Scene::build_cached_with_delta(
        snap,
        update1.delta(),
        vp(300.0, 300.0),
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("scene");

    // Box is preserved so AfterSibling stays at y=60.
    assert_eq!(scene.node(parent_id).unwrap().rect().height, 60.0);
    assert_eq!(scene.node(sibling_id).unwrap().rect().y, 60.0);
    assert_eq!(scene.node(collapsed_id).unwrap().rect().height, 30.0);

    // HiddenParent & CollapsedBox are omitted from visible/paint/hit_test/cursor_at/UIA, and report AnchorVisibility::Hidden.
    assert_eq!(scene.anchor_visibility(parent_id), AnchorVisibility::Hidden);
    assert_eq!(
        scene.anchor_visibility(collapsed_id),
        AnchorVisibility::Hidden
    );
    assert_eq!(
        scene.hit_test(Point::new(100.0, 40.0)),
        Some(root_id),
        "hit passes through hidden parent to root behind it"
    );
    assert_eq!(
        scene.cursor_at(Point::new(100.0, 40.0), false),
        Cursor::Default,
        "hidden parent cursor does not leak"
    );

    // VisibleChild inside HiddenParent IS painted, hit-testable, and in UIA!
    assert_eq!(scene.anchor_visibility(child_id), AnchorVisibility::Visible);
    assert_eq!(scene.hit_test(Point::new(20.0, 10.0)), Some(child_id));
    let a11y = accessibility::build(snap, &scene, "vis", true);
    assert!(
        a11y.node(parent_id).is_none(),
        "hidden parent omitted from UIA"
    );
    assert!(
        a11y.node(collapsed_id).is_none(),
        "collapsed element omitted from UIA"
    );
    assert!(
        a11y.node(child_id).is_some(),
        "visible descendant restored in UIA"
    );

    // Toggling visibility -> visible via incremental delta performs ZERO relayout!
    rt.click_label("VisibleChild").expect("toggle vis");
    let update2 = rt.presentation_update().expect("update2");
    assert!(
        update2.delta().is_some(),
        "visibility class toggle must yield an incremental delta"
    );
    let scene2 = Scene::build_cached_with_delta(
        update2.snapshot(),
        update2.delta(),
        vp(300.0, 300.0),
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("scene2");
    assert_eq!(
        scene2.layout_stats().full_rebuilds(),
        0,
        "pure visibility change must keep retained tree"
    );
    assert_eq!(
        scene2.layout_stats().nodes_recomputed(),
        0,
        "pure visibility change must do zero relayout"
    );
    assert_eq!(scene2.hit_test(Point::new(100.0, 40.0)), Some(parent_id));
    assert_eq!(
        scene2.cursor_at(Point::new(100.0, 40.0), false),
        Cursor::Pointer
    );
}

#[test]
fn s02_font_family_validates_against_text_assets_and_color_scheme_flips_light_dark() {
    let assets = TextAssets::new("Tuffy").with_font(FontAsset::new(TUFFY));
    let mut cache = SceneCache::with_text_assets(assets).expect("cache");

    // 1. Registered family succeeds and selects exact Tuffy font; per-element `color-scheme: dark` flips `light-dark()`.
    let mut rt = Runtime::new();
    rt.mount(|| {
        view! {
            <view style="color-scheme: dark">
                <text aria:label="TuffyText" style="font-family: Tuffy; color: light-dark(#111111, #eeeeee)">"Hello"</text>
            </view>
        }
    })
    .expect("mount");
    let snap = rt.presentation().expect("snap");
    let scene = Scene::build_cached(
        &snap,
        vp(300.0, 200.0),
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("registered font succeeds");
    let text_el = scene
        .node(snap.find_label("TuffyText").unwrap().id())
        .unwrap();
    assert!(!text_el.text().is_empty());
    assert_eq!(text_el.text()[0].font().data.as_ref(), TUFFY);
    assert_eq!(
        text_el.resolved_style().text_color(),
        Some(Color::Literal([0xee, 0xee, 0xee, 255]))
    );

    // 2. Unregistered family fails explicitly with `SceneError::UnknownFontFamily`.
    let mut rt_bad = Runtime::new();
    rt_bad
        .mount(|| {
            view! {
                <text aria:label="BadFont" style="font-family: \"NoSuchRegisteredFont\"">"Nope"</text>
            }
        })
        .expect("mount bad");
    let snap_bad = rt_bad.presentation().expect("snap bad");
    let err = Scene::build_cached(
        &snap_bad,
        vp(300.0, 200.0),
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect_err("unregistered font must error");
    assert!(
        matches!(err, SceneError::UnknownFontFamily { ref family, .. } if family == "NoSuchRegisteredFont"),
        "expected UnknownFontFamily, got {err:?}"
    );
}

#[test]
fn s02_intrinsic_defaults_override_revert_layer_and_preserve_checkbox_border() {
    #[component]
    fn DefaultsProbe() -> MountResult<MountPlan> {
        css! {
            button {
                padding: 10px 20px;
            }
        }
        view! {
            <view>
                <checkbox aria:label="CascadeCheckbox" />
                <button aria:label="OverriddenBtn">"A"</button>
                <button aria:label="RevertedBtn" style="padding: 0; padding: revert-layer">"B"</button>
            </view>
        }
    }

    let mut rt = Runtime::new();
    rt.mount(|| view! { <DefaultsProbe /> }).expect("mount");
    let snap = rt.presentation().expect("snap");
    let scene = Scene::build(&snap, vp(400.0, 200.0)).expect("scene");

    // Checkbox on a cascade-active page keeps its 1px intrinsic border (not wiped by `* { border-width: 0 }`).
    let cb = scene
        .node(snap.find_label("CascadeCheckbox").unwrap().id())
        .unwrap();
    assert_eq!(cb.rect().width, 16.0);
    assert_eq!(cb.rect().height, 16.0);
    assert_eq!(cb.resolved_style().border_width(), Some(1.0));

    // Author `css!` (`Origin::Components`, sheet_idx > 0) beats built-in intrinsic defaults (`padding: 4px 12px`),
    // and inline `revert-layer` rolls back to `Origin::Components` (`padding: 10px 20px`).
    let overridden = scene
        .node(snap.find_label("OverriddenBtn").unwrap().id())
        .unwrap();
    let reverted = scene
        .node(snap.find_label("RevertedBtn").unwrap().id())
        .unwrap();
    assert_eq!(
        overridden.rect().height,
        reverted.rect().height,
        "inline revert-layer must roll back to Origin::Components button padding"
    );
    assert!(
        overridden.rect().height >= 40.0,
        "author button padding (10px*2 + 24px line + 2px border) must override built-in 4px*2: {:?}",
        overridden.rect()
    );
}

#[test]
fn s02_fixed_escapes_scrolled_clip_container_and_anchors_nested_absolute_child() {
    let mut rt = Runtime::new();
    rt.mount(|| {
        view! {
            <view style="width: 300px; height: 240px">
                <view aria:label="Scroller" style="width: 150px; height: 80px; overflow-y: auto">
                    <view style="width: 150px; height: 400px" />
                    <view aria:label="FixedBar" style="position: fixed; right: 10px; bottom: 15px; width: 100px; height: 40px">
                        <view aria:label="FixedAbsChild" style="position: absolute; left: 6px; top: 8px; width: 20px; height: 12px" />
                    </view>
                </view>
            </view>
        }
    })
    .expect("mount");
    let snap = rt.presentation().expect("snap");
    let scroller_id = snap.find_label("Scroller").unwrap().id();
    let fixed_id = snap.find_label("FixedBar").unwrap().id();
    let child_id = snap.find_label("FixedAbsChild").unwrap().id();

    let env = SceneEnv::default().with_scroll_offsets([(scroller_id, ScrollOffset::new(0, 120))]);
    let scene = Scene::build_with(&snap, vp(300.0, 240.0), &env, &InteractionPaths::default())
        .expect("scene");

    let fixed_rect = scene.node(fixed_id).unwrap().rect();
    let child_rect = scene.node(child_id).unwrap().rect();
    assert_eq!(
        (
            fixed_rect.x,
            fixed_rect.y,
            fixed_rect.width,
            fixed_rect.height
        ),
        (190.0, 185.0, 100.0, 40.0),
        "fixed element must escape scroller clip/scroll and anchor to viewport (300x240)"
    );
    assert_eq!(
        (
            child_rect.x,
            child_rect.y,
            child_rect.width,
            child_rect.height
        ),
        (196.0, 193.0, 20.0, 12.0),
        "absolute child inside fixed element must anchor to fixed element viewport coords"
    );
    assert_eq!(
        scene.hit_test(Point::new(205.0, 198.0)),
        Some(child_id),
        "fixed element and its absolute child outside scroller clip must remain hit-testable"
    );
}

#[test]
fn s02_hidden_scroll_container_suppresses_scrollbar_while_visible_child_stays_hittable() {
    let mut rt = Runtime::new();
    rt.mount(|| {
        view! {
            <view aria:label="Backdrop" style="width: 240px; height: 200px">
                <view aria:label="HiddenScroller" style="visibility: hidden; width: 200px; height: 80px; overflow-y: scroll">
                    <view aria:label="VisibleInner" style="visibility: visible; width: 100px; height: 200px" />
                </view>
            </view>
        }
    })
    .expect("mount");
    let snap = rt.presentation().expect("snap");
    let backdrop_id = snap.find_label("Backdrop").unwrap().id();
    let scroller_id = snap.find_label("HiddenScroller").unwrap().id();
    let inner_id = snap.find_label("VisibleInner").unwrap().id();
    let scene = Scene::build(&snap, vp(240.0, 200.0)).expect("scene");

    assert!(
        scene
            .scrollbars()
            .iter()
            .all(|bar| bar.container() != Some(scroller_id)),
        "visibility: hidden scroll container must not emit visible scrollbars"
    );
    assert_eq!(
        scene.hit_test(Point::new(150.0, 40.0)),
        Some(backdrop_id),
        "hidden scroll container passes pointer hit through to backdrop"
    );
    assert_eq!(
        scene.hit_test(Point::new(50.0, 40.0)),
        Some(inner_id),
        "visibility: visible child inside hidden scroll container remains hittable"
    );
}
