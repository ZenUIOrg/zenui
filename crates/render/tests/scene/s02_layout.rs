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
            button.custom { padding: 8px 16px; border: 1px solid currentColor; }
            button.reverted { padding: revert-layer; }
        }
        view! {
            <view>
                <button aria:label="DefaultBtn">"A"</button>
                <button aria:label="CustomBtn" class="custom">"A"</button>
                <button aria:label="UtilityBtn" class="custom p-0 border-none">"A"</button>
                <button aria:label="RevertBtn" class="custom reverted">"A"</button>
                <button aria:label="RevertInlineBtn" class="custom" style="padding: 20px; padding: revert-layer">"A"</button>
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

    // ADR-0075：裸 `<button>` 无默认内边距与边框，也不注入固定最小高度。
    assert_eq!(
        def_btn.computed_style().layout.padding.top,
        zenui_style::cascade::LengthPercentage::Px(zenui_style::cascade::FixedPx::ZERO)
    );
    assert_eq!(def_btn.resolved_style().border_width(), Some(0.0));
    assert!(
        custom_btn.rect().height > def_btn.rect().height,
        "author css! adds padding/border above unstyled button"
    );
    assert_eq!(
        util_btn.rect().height,
        def_btn.rect().height,
        "utility p-0 border-none restores unstyled button box height"
    );
    assert_eq!(util_btn.resolved_style().border_style(), BorderStyle::None);
    assert!(
        rev_btn.rect().height < custom_btn.rect().height,
        "revert-layer in Components falls back to Base (padding: 0)"
    );
    assert_eq!(
        rev_inline.rect().height,
        custom_btn.rect().height,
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
    let update1 = rt.presentation_update().expect("update1");
    let snap = update1.snapshot();
    let mut cache = SceneCache::new();
    let scene = Scene::build_cached_with_delta(
        snap,
        update1.delta(),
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
    let a11y = accessibility::build(snap, &scene, "order", true);
    let names: Vec<&str> = a11y
        .iter()
        .filter(|n| matches!(n.name(), "First" | "Second" | "Third"))
        .map(|n| n.name())
        .collect();
    assert_eq!(names, vec!["First", "Second", "Third"]);

    // Dynamically changing `order` relayouts incrementally via published delta and matches fresh build.
    rt.click_label("FlipOrder").expect("flip");
    let update2 = rt.presentation_update().expect("update2");
    assert!(
        update2.delta().is_some(),
        "dynamic order class update must yield an incremental delta"
    );
    let scene2 = Scene::build_cached_with_delta(
        update2.snapshot(),
        update2.delta(),
        vp(400.0, 200.0),
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("scene2");
    assert_eq!(
        scene2.layout_stats().full_rebuilds(),
        0,
        "incremental order change must keep retained tree"
    );
    let fresh2 = Scene::build(update2.snapshot(), vp(400.0, 200.0)).expect("fresh2");
    assert_eq!(
        scene2.node(id1).unwrap().rect(),
        fresh2.node(id1).unwrap().rect()
    );
    assert_eq!(
        scene2.node(id2).unwrap().rect(),
        fresh2.node(id2).unwrap().rect()
    );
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
fn s02_intrinsic_defaults_override_revert_layer_and_container_checkbox() {
    #[component]
    fn DefaultsProbe() -> MountResult<MountPlan> {
        css! {
            button {
                padding: 10px 20px;
            }
        }
        view! {
            <view>
                <checkbox aria:label="CascadeCheckbox" checked={true} class="border border-primary bg-primary text-primary-foreground">
                    <icon aria:label="CheckIcon" name="check" class="size-3" />
                </checkbox>
                <checkbox aria:label="BareCheckbox" />
                <button aria:label="OverriddenBtn">"A"</button>
                <button aria:label="RevertedBtn" style="padding: 0; padding: revert-layer">"B"</button>
            </view>
        }
    }

    let mut rt = Runtime::new();
    rt.mount(|| view! { <DefaultsProbe /> }).expect("mount");
    let snap = rt.presentation().expect("snap");
    let scene = Scene::build(&snap, vp(400.0, 200.0)).expect("scene");

    // ADR-0075：裸 `<checkbox>` 为 16x16 无边框 flex 容器，支持挂载自定义指示器子节点（如 `<icon>`）。
    let bare_cb = scene
        .node(snap.find_label("BareCheckbox").unwrap().id())
        .unwrap();
    assert_eq!(bare_cb.rect().width, 16.0);
    assert_eq!(bare_cb.rect().height, 16.0);
    assert_eq!(bare_cb.resolved_style().border_width(), Some(0.0));
    assert_eq!(
        bare_cb.computed_style().layout.border_width.top.to_f32_px(),
        0.0
    );

    let styled_cb = scene
        .node(snap.find_label("CascadeCheckbox").unwrap().id())
        .unwrap();
    let check_icon = scene
        .node(snap.find_label("CheckIcon").unwrap().id())
        .unwrap();
    assert_eq!(styled_cb.resolved_style().border_width(), Some(1.0));
    assert_eq!(check_icon.rect().width, 12.0);
    assert_eq!(check_icon.rect().height, 12.0);
    assert!(
        check_icon.rect().x >= styled_cb.rect().x
            && check_icon.rect().right() <= styled_cb.rect().right(),
        "child icon centers inside the container checkbox: icon={:?} cb={:?}",
        check_icon.rect(),
        styled_cb.rect()
    );

    // Author `css!` (`Origin::Components`, sheet_idx > 0) overrides unstyled button defaults,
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
        "author button padding (10px*2 + 24px line) must apply cleanly: {:?}",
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
    assert_eq!(
        scene.cursor_for(scroller_id, false),
        None,
        "cursor_for must return None for visibility: hidden elements"
    );
    assert!(
        scene.cursor_for(inner_id, false).is_some(),
        "cursor_for must remain Some for visibility: visible descendants"
    );
}

#[test]
fn s02_fixed_inside_anchored_overlay_pins_to_viewport_icb() {
    let mut rt = Runtime::new();
    rt.mount(|| {
        view! {
            <view style="width: 400px; height: 300px">
                <button aria:label="Trigger" style="margin-left: 60px; margin-top: 40px; width: 80px; height: 30px">"Open"</button>
                <overlay open={true} anchor-x={60} anchor-y={40} side="bottom" align="start" style="width: 100px; height: 50px">
                    <view aria:label="OverlayBody" style="width: 100px; height: 50px">
                        <view aria:label="OverlayFixed" style="position: fixed; right: 10px; bottom: 15px; width: 30px; height: 20px" />
                    </view>
                </overlay>
            </view>
        }
    })
    .expect("mount");
    let snap = rt.presentation().expect("snap");
    let fixed_id = snap.find_label("OverlayFixed").unwrap().id();
    let scene = Scene::build(&snap, vp(400.0, 300.0)).expect("scene");
    let rect = scene.node(fixed_id).unwrap().rect();
    assert_eq!(
        (rect.x, rect.y, rect.width, rect.height),
        (360.0, 265.0, 30.0, 20.0),
        "position: fixed inside anchored overlay must pin to viewport (400x300), not overlay box"
    );
    assert_eq!(
        scene.hit_test(Point::new(375.0, 275.0)),
        Some(fixed_id),
        "fixed descendant outside overlay bounds must remain unclipped and hit-testable"
    );
}

#[test]
fn s02_grid_named_lines_only_inside_repeat_place_items() {
    let mut rt = Runtime::new();
    rt.mount(|| {
        view! {
            <view style="display: grid; grid-template-columns: repeat(2, [col] 100px); grid-template-rows: repeat(2, [row] 30px); width: 200px">
                <view aria:label="Placed" style="grid-column: col 2; grid-row: row 2; height: 30px" />
            </view>
        }
    })
    .expect("mount");
    let snap = rt.presentation().expect("snap");
    let placed_id = snap.find_label("Placed").unwrap().id();
    let scene = Scene::build(&snap, vp(300.0, 200.0)).expect("scene");
    let rect = scene.node(placed_id).unwrap().rect();
    assert_eq!(
        (rect.x, rect.y, rect.width, rect.height),
        (100.0, 30.0, 100.0, 30.0),
        "named lines declared solely inside repeat() must resolve in Taffy grid layout"
    );
}

#[test]
fn s02_physical_left_right_alignment_respects_rtl_and_vertical_flex() {
    let mut rt = Runtime::new();
    rt.mount(|| {
        view! {
            <view>
                <view style="direction: rtl; display: grid; grid-template-columns: 200px; width: 200px; justify-items: left">
                    <view aria:label="GridLeft" style="width: 40px; height: 20px" />
                    <view aria:label="GridRight" style="width: 40px; height: 20px; justify-self: right" />
                    <view aria:label="GridMixedLtrLeft" style="direction: ltr; width: 40px; height: 20px; justify-self: left" />
                </view>
                <view style="direction: rtl; display: flex; flex-direction: row; width: 200px; justify-content: left">
                    <view aria:label="FlexRtlLeft" style="width: 40px; height: 20px" />
                </view>
                <view aria:label="ColLtr" style="display: flex; flex-direction: column; width: 100px; height: 120px; justify-content: right">
                    <view aria:label="ColRight" style="width: 40px; height: 20px" />
                </view>
                <view aria:label="ColRtl" style="direction: rtl; display: flex; flex-direction: column; width: 100px; height: 120px; justify-content: left">
                    <view aria:label="ColRtlLeft" style="width: 40px; height: 20px" />
                </view>
                <view aria:label="ColRev" style="display: flex; flex-direction: column-reverse; width: 100px; height: 120px; justify-content: right">
                    <view aria:label="ColRevRight" style="width: 40px; height: 20px" />
                </view>
            </view>
        }
    })
    .expect("mount");
    let snap = rt.presentation().expect("snap");
    let scene = Scene::build(&snap, vp(300.0, 500.0)).expect("scene");
    let grid_left = scene
        .node(snap.find_label("GridLeft").unwrap().id())
        .unwrap()
        .rect();
    let grid_right = scene
        .node(snap.find_label("GridRight").unwrap().id())
        .unwrap()
        .rect();
    let grid_mixed = scene
        .node(snap.find_label("GridMixedLtrLeft").unwrap().id())
        .unwrap()
        .rect();
    let flex_left = scene
        .node(snap.find_label("FlexRtlLeft").unwrap().id())
        .unwrap()
        .rect();
    let col_ltr = scene
        .node(snap.find_label("ColLtr").unwrap().id())
        .unwrap()
        .rect();
    let col_right = scene
        .node(snap.find_label("ColRight").unwrap().id())
        .unwrap()
        .rect();
    let col_rtl = scene
        .node(snap.find_label("ColRtl").unwrap().id())
        .unwrap()
        .rect();
    let col_rtl_left = scene
        .node(snap.find_label("ColRtlLeft").unwrap().id())
        .unwrap()
        .rect();
    let col_rev = scene
        .node(snap.find_label("ColRev").unwrap().id())
        .unwrap()
        .rect();
    let col_rev_right = scene
        .node(snap.find_label("ColRevRight").unwrap().id())
        .unwrap()
        .rect();
    assert_eq!(
        grid_left.x, 0.0,
        "justify-items: left in RTL must stay physical left"
    );
    assert_eq!(
        grid_right.x, 160.0,
        "justify-self: right in RTL must stay physical right"
    );
    assert_eq!(
        grid_mixed.x, 0.0,
        "justify-self: left in RTL parent with LTR child must stay physical left"
    );
    assert_eq!(
        flex_left.x, 0.0,
        "justify-content: left in RTL row flex must stay physical left"
    );
    assert_eq!(
        col_right.y, col_ltr.y,
        "justify-content: right on vertical column flex must fall back to start (top of column)"
    );
    assert_eq!(
        col_rtl_left.y, col_rtl.y,
        "justify-content: left on RTL vertical column flex must fall back to start (top of column)"
    );
    assert_eq!(
        col_rev_right.y, col_rev.y,
        "justify-content: right on column-reverse flex must fall back to physical start (top of column)"
    );
}

#[test]
fn s02_components_revert_layer_and_revert_clear_intrinsic_defaults() {
    #[component]
    fn RevertIntrinsicProbe() -> MountResult<MountPlan> {
        css! {
            button.reset-comp {
                min-height: revert-layer;
                flex-shrink: revert-layer;
                display: revert-layer;
            }
            button.rev-all {
                padding: revert;
                min-height: revert;
            }
            checkbox.reset-cb {
                width: revert-layer;
                height: revert-layer;
            }
            text-input.reset-inp {
                min-width: revert-layer;
                flex-grow: revert-layer;
            }
            button.shrink-btn {
                flex-shrink: revert-layer;
            }
            image.shrink-img-layer {
                flex-shrink: revert-layer;
            }
            image.shrink-img-rev {
                flex-shrink: revert;
            }
        }
        view! {
            <view>
                <button aria:label="DefaultBtn">"A"</button>
                <button aria:label="ResetCompBtn" class="reset-comp" style="line-height: 10px; font-size: 10px">"A"</button>
                <button aria:label="RevAllBtn" class="rev-all" style="line-height: 10px; font-size: 10px">"A"</button>
                <checkbox aria:label="ResetCb" class="reset-cb" />
                <view class="flex flex-row" style="width: 200px">
                    <text-input aria:label="ResetInp" class="reset-inp" />
                </view>
                <view class="flex flex-row" style="width: 40px">
                    <button aria:label="ShrinkBtnA" class="shrink-btn" style="width: 30px; min-width: 0; padding: 0; border-width: 0" />
                    <button aria:label="ShrinkBtnB" class="shrink-btn" style="width: 30px; min-width: 0; padding: 0; border-width: 0" />
                </view>
                <view class="flex flex-row" style="width: 40px">
                    <image aria:label="DefaultImg" style="width: 30px; height: 10px" />
                    <image aria:label="DefaultImg2" style="width: 30px; height: 10px" />
                </view>
                <view class="flex flex-row" style="width: 40px">
                    <image aria:label="ShrinkImgLayer" class="shrink-img-layer" style="width: 30px; height: 10px" />
                    <image aria:label="ShrinkImgRev" class="shrink-img-rev" style="width: 30px; height: 10px" />
                </view>
            </view>
        }
    }

    let mut rt = Runtime::new();
    rt.mount(|| view! { <RevertIntrinsicProbe /> })
        .expect("mount");
    let snap = rt.presentation().expect("snap");
    let scene = Scene::build(&snap, vp(300.0, 300.0)).expect("scene");

    let reset_comp = scene
        .node(snap.find_label("ResetCompBtn").unwrap().id())
        .unwrap()
        .rect();
    let rev_all = scene
        .node(snap.find_label("RevAllBtn").unwrap().id())
        .unwrap()
        .rect();
    let reset_cb = scene
        .node(snap.find_label("ResetCb").unwrap().id())
        .unwrap()
        .rect();
    let reset_inp = scene
        .node(snap.find_label("ResetInp").unwrap().id())
        .unwrap()
        .rect();
    let shrink_btn_a = scene
        .node(snap.find_label("ShrinkBtnA").unwrap().id())
        .unwrap()
        .rect();
    let default_img = scene
        .node(snap.find_label("DefaultImg").unwrap().id())
        .unwrap()
        .rect();
    let shrink_img_layer = scene
        .node(snap.find_label("ShrinkImgLayer").unwrap().id())
        .unwrap()
        .rect();
    let shrink_img_rev = scene
        .node(snap.find_label("ShrinkImgRev").unwrap().id())
        .unwrap()
        .rect();

    // `button { display: revert-layer }` reverts to `Origin::Base` `block` (full 300px width) and clears 24px min-height.
    assert_eq!(
        reset_comp.width, 300.0,
        "reverted button display must be block"
    );
    assert!(
        reset_comp.height < 24.0,
        "min-height: revert-layer must clear intrinsic 24px min-height: {reset_comp:?}"
    );
    // `button { padding: revert; min-height: revert }` clears intrinsic 4px 12px padding and 24px min-height.
    assert!(
        rev_all.height < 16.0,
        "padding: revert + min-height: revert must clear intrinsic padding & min-height: {rev_all:?}"
    );
    // `checkbox { width: revert-layer; height: revert-layer }` clears intrinsic 16x16 size.
    assert_ne!(
        reset_cb.height, 16.0,
        "checkbox height: revert-layer must clear 16px"
    );
    // `text-input { min-width: revert-layer; flex-grow: revert-layer }` clears intrinsic 80px min-width & flex-grow: 1.
    assert!(
        reset_inp.width < 80.0,
        "text-input min-width/flex-grow revert-layer must clear 80px & flex-grow: {reset_inp:?}"
    );
    // `button { flex-shrink: revert-layer }` & `image { flex-shrink: revert-layer | revert }` clear `flex-shrink: 0` to `1`.
    assert_eq!(
        shrink_btn_a.width, 20.0,
        "button flex-shrink: revert-layer must shrink two 30px buttons to 20px inside 40px flex row"
    );
    assert_eq!(
        default_img.width, 30.0,
        "default image must keep intrinsic flex-shrink: 0 (30px)"
    );
    assert_eq!(
        shrink_img_layer.width, 20.0,
        "image flex-shrink: revert-layer must clear intrinsic flex-shrink: 0 to 1"
    );
    assert_eq!(
        shrink_img_rev.width, 20.0,
        "image flex-shrink: revert must clear intrinsic flex-shrink: 0 to 1"
    );
}

#[test]
fn s02_order_ignores_oof_children_and_orders_promoted_overlay_siblings() {
    let mut rt = Runtime::new();
    rt.mount(|| {
        view! {
            <view>
                <view class="relative flex flex-row" style="width: 100px; height: 40px">
                    <view aria:label="AbsA" style="position: absolute; left: 0; top: 0; width: 40px; height: 40px; order: 2" />
                    <view aria:label="AbsB" style="position: absolute; left: 0; top: 0; width: 40px; height: 40px; order: 1" />
                </view>
                <view class="flex flex-row" style="width: 100px; height: 40px">
                    <view aria:label="PromoA" style="width: 50px; height: 40px; order: 2" />
                    <view aria:label="PromoB" style="width: 50px; height: 40px; order: 1; margin-left: -25px" />
                </view>
            </view>
        }
    })
    .expect("mount");
    let snap = rt.presentation().expect("snap");
    let abs_a = snap.find_label("AbsA").unwrap().id();
    let abs_b = snap.find_label("AbsB").unwrap().id();
    let promo_a = snap.find_label("PromoA").unwrap().id();
    let promo_b = snap.find_label("PromoB").unwrap().id();

    let env = SceneEnv::default().with_overlay_roots([promo_a, promo_b]);
    let scene = Scene::build_with(&snap, vp(200.0, 200.0), &env, &InteractionPaths::default())
        .expect("scene");

    // Out-of-flow absolute children ignore `order`: AbsB (later in DOM) paints on top of AbsA.
    let pos_abs_a = scene
        .elements()
        .iter()
        .position(|e| e.id() == abs_a)
        .unwrap();
    let pos_abs_b = scene
        .elements()
        .iter()
        .position(|e| e.id() == abs_b)
        .unwrap();
    assert!(
        pos_abs_b > pos_abs_a,
        "OOF absolute siblings must preserve DOM paint order regardless of `order`"
    );

    // Promoted in-flow flex siblings honor CSS `order`: PromoA (order: 2) paints after PromoB (order: 1).
    let pos_promo_a = scene
        .elements()
        .iter()
        .position(|e| e.id() == promo_a)
        .unwrap();
    let pos_promo_b = scene
        .elements()
        .iter()
        .position(|e| e.id() == promo_b)
        .unwrap();
    assert!(
        pos_promo_a > pos_promo_b,
        "promoted overlay siblings in flex container must respect CSS `order`"
    );
}

#[component]
fn PerElementDirProbe() -> MountResult<MountPlan> {
    css! {
        .flip-rtl:dir(rtl) {
            scale: -1 1;
        }
    }
    view! {
        <view>
            <view dir="rtl">
                <icon aria:label="InheritedRtlIcon" name="chevron-right" class="flip-rtl" />
                <icon aria:label="TwRtlIcon" name="chevron-right" class="rtl:-scale-x-100" />
                <view dir="ltr">
                    <icon aria:label="OverrideLtrIcon" name="chevron-right" class="flip-rtl" />
                </view>
            </view>
            <view dir="ltr">
                <icon aria:label="TwLtrIcon" name="chevron-right" class="rtl:-scale-x-100" />
            </view>
        </view>
    }
}

#[test]
fn s02_per_element_direction_drives_rtl_flipped_icons() {
    let mut rt = Runtime::new();
    rt.mount(|| view! { <PerElementDirProbe /> })
        .expect("mount");
    let snap = rt.presentation().expect("snap");
    let rtl_id = snap.find_label("InheritedRtlIcon").unwrap().id();
    let tw_rtl_id = snap.find_label("TwRtlIcon").unwrap().id();
    let ltr_id = snap.find_label("OverrideLtrIcon").unwrap().id();
    let tw_ltr_id = snap.find_label("TwLtrIcon").unwrap().id();

    let scene_ltr = Scene::build(&snap, vp(200.0, 100.0)).expect("ltr env");
    assert!(
        scene_ltr.node(rtl_id).unwrap().world_transform_components()[0] < 0.0,
        ":dir(rtl) under dir=\"rtl\" must flip horizontally even when SceneEnv is LTR"
    );
    assert!(
        scene_ltr
            .node(tw_rtl_id)
            .unwrap()
            .world_transform_components()[0]
            < 0.0,
        "rtl:-scale-x-100 under dir=\"rtl\" must flip horizontally even when SceneEnv is LTR"
    );
    assert!(
        scene_ltr.node(ltr_id).unwrap().world_transform_components()[0] > 0.0,
        ":dir(rtl) overridden back to nested dir=\"ltr\" must not flip"
    );
    assert!(
        scene_ltr
            .node(tw_ltr_id)
            .unwrap()
            .world_transform_components()[0]
            > 0.0,
        "rtl:-scale-x-100 under dir=\"ltr\" must not flip"
    );

    let scene_rtl = Scene::build_with(
        &snap,
        vp(200.0, 100.0),
        &SceneEnv::default().with_direction(Direction::Rtl),
        &InteractionPaths::default(),
    )
    .expect("rtl env");
    assert!(scene_rtl.node(rtl_id).unwrap().world_transform_components()[0] < 0.0);
    assert!(
        scene_rtl
            .node(tw_rtl_id)
            .unwrap()
            .world_transform_components()[0]
            < 0.0
    );
    assert!(
        scene_rtl.node(ltr_id).unwrap().world_transform_components()[0] > 0.0,
        "nested dir=\"ltr\" must disable :dir(rtl) even when SceneEnv is RTL"
    );
    assert!(
        scene_rtl
            .node(tw_ltr_id)
            .unwrap()
            .world_transform_components()[0]
            > 0.0,
        "dir=\"ltr\" must disable rtl:-scale-x-100 even when SceneEnv is RTL"
    );
}

#[test]
fn s02_container_query_cycle_and_overlay_reject_through_ancestor_utilities() {
    // 1. Cycle through `@[100px]:*:w-10` on ancestor inside `@container w-fit` must fail with SizeConditionCycle.
    let mut rt_cycle = Runtime::new();
    rt_cycle
        .mount(|| {
            view! {
                <view class="@container w-fit @[100px]:*:w-10">
                    <view aria:label="Child">
                        <view style="width: 150px; height: 20px" />
                    </view>
                </view>
            }
        })
        .expect("mount cycle");
    let snap_cycle = rt_cycle.presentation().expect("snap cycle");
    let err = Scene::build(&snap_cycle, vp(300.0, 200.0))
        .expect_err("ancestor descendant-utility @container cycle must fail");
    assert!(
        matches!(err, SceneError::SizeConditionCycle { .. }),
        "expected SizeConditionCycle, got {err:?}"
    );

    // 2. `@md:**:w-10` on ancestor outside `<overlay>` targeting overlay descendants must fail with UnsupportedSizeCondition.
    let mut rt_ov = Runtime::new();
    rt_ov
        .mount(|| {
            view! {
                <view class="@container @md:**:w-10">
                    <overlay open={true} anchor-x={10} anchor-y={10}>
                        <view style="width: 50px; height: 20px" />
                    </overlay>
                </view>
            }
        })
        .expect("mount ov");
    let snap_ov = rt_ov.presentation().expect("snap ov");
    let err_ov = Scene::build(&snap_ov, vp(400.0, 300.0))
        .expect_err("ancestor descendant-utility @container into overlay must be rejected");
    assert!(
        matches!(err_ov, SceneError::UnsupportedSizeCondition { .. }),
        "expected UnsupportedSizeCondition, got {err_ov:?}"
    );
}

#[test]
fn s02_overflow_x_clip_does_not_bind_windowed_for_and_keeps_clip_scroll_parity() {
    let mut rt = Runtime::new();
    rt.mount(|| {
        let store = Store::new();
        let rows = memo(move || store.rows(Filter::All));
        view! {
            <view class="overflow-x-clip" style="width: 200px; height: 40px">
                <button
                    aria:label="seed"
                    on:click={move || {
                        let mut tx = Transaction::new();
                        for i in 0..5 {
                            tx = tx.write(store.insert(format!("Row {i}")));
                        }
                        let _ = tx.finish();
                    }}
                >"Seed"</button>
                <For each={rows} store={store} key={|row: &TodoRow| row.id} row-height={px(30.0)}>
                    {move |row: RowView<TodoRow>| {
                        let title = row.get().title.clone();
                        view! {
                            <text>{once(title)}</text>
                        }
                    }}
                </For>
                <view aria:label="ClipScroll" style="overflow-x: clip; overflow-y: scroll; width: 100px; height: 40px" />
            </view>
        }
    })
    .expect("mount");
    rt.click_label("seed").expect("seed rows");
    let snap = rt.presentation().expect("snap");
    assert_eq!(snap.row_bands().len(), 1);
    assert_eq!(
        snap.row_bands()[0].container(),
        None,
        "overflow-x: clip must not vertically clip or capture windowed For row band in runtime"
    );
    let scene = Scene::build(&snap, vp(300.0, 200.0)).expect("scene");
    assert_eq!(
        scene.row_bands()[0].container(),
        None,
        "Scene::band_viewport must agree with runtime row band container"
    );
    assert!(
        (scene.row_bands()[0].viewport_height() - 200.0).abs() < 0.5,
        "non-clipping overflow-x-clip ancestor must fall through to window viewport (200px), got {}",
        scene.row_bands()[0].viewport_height()
    );
    let cs = scene
        .node(snap.find_label("ClipScroll").unwrap().id())
        .unwrap()
        .resolved_style();
    assert_eq!(cs.effective_overflow_x(), zenui_style::Overflow::Clip);
    assert_eq!(cs.effective_overflow_y(), zenui_style::Overflow::Scroll);
}

#[test]
fn s02_r2_overlay_cq_precision_and_no_false_rejections() {
    // 1. Disjoint `space-y-4 @md:flex-row` parent above `<overlay>` must NOT reject.
    let mut rt_disjoint = Runtime::new();
    rt_disjoint
        .mount(|| {
            view! {
                <view class="@container" style="width: 500px">
                    <view class="space-y-4 @md:flex-row">
                        <text>"Card"</text>
                        <overlay open={true} anchor-x={10} anchor-y={10}>
                            <view style="width: 20px; height: 20px" />
                        </overlay>
                    </view>
                </view>
            }
        })
        .expect("mount disjoint");
    Scene::build(&rt_disjoint.presentation().unwrap(), vp(500.0, 300.0))
        .expect("disjoint space-y-4 + @md:flex-row must not reject overlay");

    // 2. `@md:group-hover:rtl:w-10` parent above `<overlay>` must NOT reject.
    let mut rt_group = Runtime::new();
    rt_group
        .mount(|| {
            view! {
                <view class="group @container" style="width: 500px">
                    <view class="@md:group-hover:rtl:w-10">
                        <overlay open={true} anchor-x={10} anchor-y={10}>
                            <view style="width: 20px; height: 20px" />
                        </overlay>
                    </view>
                </view>
            }
        })
        .expect("mount group-rtl");
    Scene::build(&rt_group.presentation().unwrap(), vp(500.0, 300.0))
        .expect("@md:group-hover:rtl:w-10 must not reject child overlay");

    // 3. `@md:[&>:not(overlay)]:w-10` excludes `<overlay>` and does not reach its children.
    let mut rt_not_ov = Runtime::new();
    rt_not_ov
        .mount(|| {
            view! {
                <view class="@container @md:[&>:not(overlay)]:w-10" style="width: 500px">
                    <overlay open={true} anchor-x={10} anchor-y={10}>
                        <view style="width: 20px; height: 20px" />
                    </overlay>
                </view>
            }
        })
        .expect("mount not-overlay");
    Scene::build(&rt_not_ov.presentation().unwrap(), vp(500.0, 300.0))
        .expect("@md:[&>:not(overlay)]:w-10 must not reject overlay subtree");

    // 4. Grandparent child-only `@md:*:w-10` above `<view><overlay/></view>` does not match overlay.
    let mut rt_grandparent = Runtime::new();
    rt_grandparent
        .mount(|| {
            view! {
                <view class="@container @md:*:w-10" style="width: 500px">
                    <view>
                        <overlay open={true} anchor-x={10} anchor-y={10}>
                            <view style="width: 20px; height: 20px" />
                        </overlay>
                    </view>
                </view>
            }
        })
        .expect("mount grandparent");
    Scene::build(&rt_grandparent.presentation().unwrap(), vp(500.0, 300.0))
        .expect("child-only @md:*:w-10 on grandparent must not reject grandchild overlay");

    // 5. `@md:space-x-4`: `<overlay>` as `:last-child` is unaffected, while non-last-child `<overlay>` IS rejected.
    let mut rt_last = Runtime::new();
    rt_last
        .mount(|| {
            view! {
                <view class="@container @md:space-x-4" style="width: 500px">
                    <view style="width: 10px; height: 10px" />
                    <overlay open={true} anchor-x={10} anchor-y={10}>
                        <view style="width: 20px; height: 20px" />
                    </overlay>
                </view>
            }
        })
        .expect("mount last");
    Scene::build(&rt_last.presentation().unwrap(), vp(500.0, 300.0))
        .expect("@md:space-x-4 must not reject last-child overlay");

    let mut rt_non_last = Runtime::new();
    rt_non_last
        .mount(|| {
            view! {
                <view class="@container @md:space-x-4" style="width: 500px">
                    <overlay open={true} anchor-x={10} anchor-y={10}>
                        <view style="width: 20px; height: 20px" />
                    </overlay>
                    <view style="width: 10px; height: 10px" />
                </view>
            }
        })
        .expect("mount non-last");
    let err = Scene::build(&rt_non_last.presentation().unwrap(), vp(500.0, 300.0))
        .expect_err("non-last-child overlay matched by @md:space-x-4 must reject");
    assert!(matches!(err, SceneError::UnsupportedSizeCondition { .. }));
}

#[test]
fn s02_r2_fixed_in_grid_rtl_overflow_overlay_and_hoisted_delta_safety() {
    // 1. `position: fixed` inside a `display: grid; direction: rtl; overflow: auto` `<overlay>` must still
    //    pin against the LTR viewport ICB (400x300), ignoring the overlay's grid tracks, RTL direction, and overflow.
    let mut rt = Runtime::new();
    rt.mount(|| {
        view! {
            <view style="width: 400px; height: 300px">
                <overlay
                    open={true}
                    anchor-x={60}
                    anchor-y={40}
                    style="display: grid; grid-template-columns: 50px 50px; grid-template-rows: 25px 25px; direction: rtl; overflow: auto; width: 100px; height: 50px"
                >
                    <view
                        aria:label="FixedGrid"
                        style="position: fixed; grid-column: 2 / 3; grid-row: 2 / 3; right: 10px; bottom: 10px; width: 30px; height: 20px"
                    />
                    <view
                        aria:label="FixedDir"
                        style="position: fixed; left: 0; right: 0; top: 0; width: 40px; height: 20px; justify-self: start"
                    />
                </overlay>
            </view>
        }
    })
    .expect("mount grid overlay");
    let snap = rt.presentation().expect("snap");
    let scene = Scene::build(&snap, vp(400.0, 300.0)).expect("scene");
    let fixed_grid = scene
        .node(snap.find_label("FixedGrid").unwrap().id())
        .unwrap()
        .rect();
    let fixed_dir = scene
        .node(snap.find_label("FixedDir").unwrap().id())
        .unwrap()
        .rect();
    assert_eq!(
        (
            fixed_grid.x,
            fixed_grid.y,
            fixed_grid.width,
            fixed_grid.height
        ),
        (360.0, 270.0, 30.0, 20.0),
        "fixed inside grid overlay must ignore overlay grid tracks and pin to 400x300 viewport ICB"
    );
    assert_eq!(
        fixed_dir.x, 0.0,
        "fixed justify-self: start inside RTL overlay must follow LTR viewport ICB direction"
    );

    // 2. Incremental delta: `display: none` on CB + removing its hoisted OOF child in one delta must not panic.
    let mut rt_delta = Runtime::new();
    rt_delta
        .mount(|| {
            let open = signal(true);
            let show_child = memo(move || open.get());
            let cls =
                memo(move || if open.get() { "relative" } else { "relative hidden" }.to_owned());
            view! {
                <view>
                    <button aria:label="collapse" on:click={move || open.set(false)}>"Collapse"</button>
                    <view class={cls} style="width: 100px; height: 100px">
                        <Show when={show_child}>
                            <view aria:label="AbsChild" style="position: absolute; top: 0; left: 0; width: 20px; height: 20px" />
                        </Show>
                    </view>
                </view>
            }
        })
        .expect("mount delta");
    let mut cache = SceneCache::new();
    let u1 = rt_delta.presentation_update().expect("u1");
    let abs_id = u1.snapshot().find_label("AbsChild").unwrap().id();
    Scene::build_cached_with_delta(
        u1.snapshot(),
        u1.delta(),
        vp(300.0, 300.0),
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("frame 1");
    rt_delta.click_label("collapse").expect("collapse");
    let u2 = rt_delta.presentation_update().expect("u2");
    assert!(u2.delta().is_some());
    let scene2 = Scene::build_cached_with_delta(
        u2.snapshot(),
        u2.delta(),
        vp(300.0, 300.0),
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("frame 2 must not panic on removed hoisted OOF child under display: none");
    assert_eq!(scene2.layout_stats().full_rebuilds(), 0);
    assert!(scene2.node(abs_id).is_none());
}

#[test]
fn s02_r2_order_pins_oof_slots_and_avoids_spurious_layout_dirtying() {
    // 1. `[Flow(order: 1), Abs]` keeps paint/hit order `[Flow, Abs]`, and
    //    `[FlowA(order: 2), Abs1, FlowB(order: 1), Abs2]` becomes `[FlowB, Abs1, FlowA, Abs2]`.
    let mut rt = Runtime::new();
    rt.mount(|| {
        view! {
            <view>
                <view class="relative flex flex-row" style="width: 100px; height: 40px">
                    <view aria:label="FlowOnly" style="width: 50px; height: 40px; order: 1" />
                    <view aria:label="AbsAfter" style="position: absolute; left: 0; top: 0; width: 50px; height: 40px" />
                </view>
                <view class="relative flex flex-row" style="width: 100px; height: 40px">
                    <view aria:label="FlowA" style="width: 40px; height: 40px; order: 2" />
                    <view aria:label="Abs1" style="position: absolute; left: 0; top: 0; width: 20px; height: 40px" />
                    <view aria:label="FlowB" style="width: 40px; height: 40px; order: 1" />
                    <view aria:label="Abs2" style="position: absolute; left: 0; top: 0; width: 20px; height: 40px" />
                </view>
            </view>
        }
    })
    .expect("mount order oof");
    let snap = rt.presentation().expect("snap");
    let scene = Scene::build(&snap, vp(200.0, 120.0)).expect("scene");
    let abs_after = snap.find_label("AbsAfter").unwrap().id();
    assert_eq!(
        scene.hit_test(Point::new(10.0, 10.0)),
        Some(abs_after),
        "AbsAfter (DOM index 1) must stay painted and hittable above FlowOnly (order: 1)"
    );
    let flow_a = snap.find_label("FlowA").unwrap().id();
    let abs1 = snap.find_label("Abs1").unwrap().id();
    let flow_b = snap.find_label("FlowB").unwrap().id();
    let abs2 = snap.find_label("Abs2").unwrap().id();
    let painted: Vec<_> = scene
        .visible_elements()
        .map(|el| el.id())
        .filter(|id| {
            [*id == flow_a, *id == abs1, *id == flow_b, *id == abs2]
                .iter()
                .any(|&b| b)
        })
        .collect();
    assert_eq!(
        painted,
        vec![flow_b, flow_a, abs1, abs2],
        "CSS 2.2 Appendix E paints in-flow flex items ordered by CSS `order` ([FlowB, FlowA]) before positioned OOF items ([Abs1, Abs2])"
    );

    // 2. Incremental `order` updates on non-Flex/Grid block parent, OOF child, and monotonic flex child
    //    must NOT dirty layout (`nodes_recomputed() == 0`), while real reordering MUST recompute.
    let mut rt_inc = Runtime::new();
    rt_inc
        .mount(|| {
            let step = signal(0u8);
            let block_cls = memo(move || if step.get() >= 1 { "order-2" } else { "order-1" }.to_owned());
            let oof_cls = memo(move || if step.get() >= 2 { "order-3" } else { "order-1" }.to_owned());
            let flex_b_cls = memo(move || match step.get() {
                0..=2 => "order-1".to_owned(),
                3 => "order-5".to_owned(),
                _ => "-order-1".to_owned(),
            });
            view! {
                <view>
                    <button aria:label="next" on:click={move || step.set(step.get() + 1)}>"Next"</button>
                    <view style="width: 100px">
                        <view class={block_cls} style="width: 40px; height: 20px" />
                    </view>
                    <view class="relative flex flex-row" style="width: 100px; height: 20px">
                        <view aria:label="FlexFirst" style="width: 40px; height: 20px" />
                        <view aria:label="FlexSecond" class={flex_b_cls} style="width: 40px; height: 20px" />
                        <view class={oof_cls} style="position: absolute; left: 0; top: 0; width: 10px; height: 10px" />
                    </view>
                </view>
            }
        })
        .expect("mount inc");
    let mut cache = SceneCache::new();
    let u0 = rt_inc.presentation_update().expect("u0");
    Scene::build_cached_with_delta(
        u0.snapshot(),
        u0.delta(),
        vp(200.0, 200.0),
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("f0");
    for label in [
        "block child order",
        "OOF child order",
        "monotonic flex order",
    ] {
        rt_inc.click_label("next").expect(label);
        let un = rt_inc.presentation_update().expect(label);
        assert!(un.delta().is_some(), "{label} must yield incremental delta");
        let sc = Scene::build_cached_with_delta(
            un.snapshot(),
            un.delta(),
            vp(200.0, 200.0),
            &SceneEnv::default(),
            &InteractionPaths::default(),
            &mut cache,
        )
        .expect(label);
        assert_eq!(sc.layout_stats().full_rebuilds(), 0);
        assert_eq!(
            sc.layout_stats().nodes_recomputed(),
            0,
            "{label} must not dirty layout"
        );
    }
    // Step 4: FlexSecond flips to `-order-1` (< FlexFirst's 0) -> MUST recompute and swap X coordinates.
    rt_inc.click_label("next").expect("real reorder");
    let u4 = rt_inc.presentation_update().expect("u4");
    assert!(u4.delta().is_some());
    let sc4 = Scene::build_cached_with_delta(
        u4.snapshot(),
        u4.delta(),
        vp(200.0, 200.0),
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("f4");
    assert_eq!(sc4.layout_stats().full_rebuilds(), 0);
    assert!(sc4.layout_stats().nodes_recomputed() > 0);
    assert_eq!(
        sc4.node(u4.snapshot().find_label("FlexSecond").unwrap().id())
            .unwrap()
            .rect()
            .x,
        0.0
    );
    assert_eq!(
        sc4.node(u4.snapshot().find_label("FlexFirst").unwrap().id())
            .unwrap()
            .rect()
            .x,
        40.0
    );
}

#[test]
fn s02_r2_legacy_text_start_and_logical_float_clear_follow_cascade_direction() {
    #[component]
    fn DirectionCoexistenceProbe() -> MountResult<MountPlan> {
        css! {
            .dir-rtl { direction: rtl; }
            .dir-ltr { direction: ltr; }
        }
        let rtl = signal(false);
        let dir_cls = memo(move || if rtl.get() { "dir-rtl" } else { "dir-ltr" }.to_owned());
        view! {
            <view>
                <button aria:label="flip_dir" on:click={move || rtl.set(true)}>"Flip"</button>
                <view class={dir_cls} style="width: 200px">
                    <text aria:label="LegacyStart" class="text-start" style="width: 200px">"hello"</text>
                    <text aria:label="LegacyEnd" class="text-end" style="width: 200px">"hello"</text>
                    <text aria:label="LegacyLeft" class="text-left" style="width: 200px">"hello"</text>
                    <view style="display: flow-root; width: 200px">
                        <view aria:label="FloatStart" style="direction: ltr; float: inline-start; width: 40px; height: 20px" />
                        <view aria:label="ClearedStart" style="direction: ltr; clear: inline-start; height: 20px" />
                    </view>
                </view>
            </view>
        }
    }

    let mut rt = Runtime::new();
    rt.mount(|| view! { <DirectionCoexistenceProbe /> })
        .expect("mount dir");

    let mut cache = SceneCache::new();
    let u1 = rt.presentation_update().expect("u1");
    let sc1 = Scene::build_cached_with_delta(
        u1.snapshot(),
        u1.delta(),
        vp(300.0, 300.0),
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("ltr frame");
    assert_eq!(
        sc1.node(u1.snapshot().find_label("LegacyStart").unwrap().id())
            .unwrap()
            .resolved_style()
            .text_align(),
        zenui_style::TextAlign::Left
    );
    assert_eq!(
        sc1.node(u1.snapshot().find_label("FloatStart").unwrap().id())
            .unwrap()
            .rect()
            .x,
        0.0
    );

    // Flip ancestor to `direction: rtl` incrementally under LTR SceneEnv:
    // - legacy `text-start` -> Right, `text-end` -> Left, `text-left` stays Left;
    // - `direction: ltr; float: inline-start` resolves against parent RTL -> physical right (x = 160);
    // - `direction: ltr; clear: inline-start` clears right float -> y = float.y + 20.
    rt.click_label("flip_dir").expect("flip dir");
    let u2 = rt.presentation_update().expect("u2");
    assert!(u2.delta().is_some());
    let sc2 = Scene::build_cached_with_delta(
        u2.snapshot(),
        u2.delta(),
        vp(300.0, 300.0),
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("rtl frame");
    assert_eq!(sc2.layout_stats().full_rebuilds(), 0);
    assert_eq!(
        sc2.node(u2.snapshot().find_label("LegacyStart").unwrap().id())
            .unwrap()
            .resolved_style()
            .text_align(),
        zenui_style::TextAlign::Right
    );
    assert_eq!(
        sc2.node(u2.snapshot().find_label("LegacyEnd").unwrap().id())
            .unwrap()
            .resolved_style()
            .text_align(),
        zenui_style::TextAlign::Left
    );
    assert_eq!(
        sc2.node(u2.snapshot().find_label("LegacyLeft").unwrap().id())
            .unwrap()
            .resolved_style()
            .text_align(),
        zenui_style::TextAlign::Left
    );
    let fl = sc2
        .node(u2.snapshot().find_label("FloatStart").unwrap().id())
        .unwrap()
        .rect();
    let cl = sc2
        .node(u2.snapshot().find_label("ClearedStart").unwrap().id())
        .unwrap()
        .rect();
    assert_eq!(
        fl.x, 160.0,
        "float: inline-start must resolve against parent RTL direction (x=160), not own direction: ltr"
    );
    assert_eq!(
        cl.y,
        fl.y + 20.0,
        "clear: inline-start must resolve against parent RTL direction and clear the right float"
    );
}

#[test]
fn s02_r3_sibling_of_descendant_and_mixed_ancestor_utility_overlay_isolation() {
    // 1. Pure `view!` + Tailwind `*:[&+view]:w-10` propagates from parent to the second child.
    let mut rt_sib = Runtime::new();
    rt_sib
        .mount(|| {
            view! {
                <view class="*:[&+view]:w-10" style="width: 300px">
                    <view aria:label="First" style="width: 20px; height: 20px" />
                    <view aria:label="Second" style="height: 20px" />
                </view>
            }
        })
        .expect("mount sibling-of-descendant");
    let snap_sib = rt_sib.presentation().expect("snap_sib");
    let scene_sib = Scene::build(&snap_sib, vp(300.0, 200.0)).expect("scene_sib");
    assert_eq!(
        scene_sib
            .node(snap_sib.find_label("First").unwrap().id())
            .unwrap()
            .rect()
            .width,
        20.0
    );
    assert_eq!(
        scene_sib
            .node(snap_sib.find_label("Second").unwrap().id())
            .unwrap()
            .rect()
            .width,
        40.0,
        "*:[&+view]:w-10 must propagate as descendant utility and size the following sibling child"
    );

    // 2. `@md:*:[&+overlay]:w-10` targeting `<overlay>` must be rejected with UnsupportedSizeCondition.
    let mut rt_sib_ov = Runtime::new();
    rt_sib_ov
        .mount(|| {
            view! {
                <view class="@container space-y-4 @md:*:[&+overlay]:w-10" style="width: 500px">
                    <view style="width: 10px; height: 10px" />
                    <overlay open={true} anchor-x={10} anchor-y={10}>
                        <view style="width: 20px; height: 20px" />
                    </overlay>
                </view>
            }
        })
        .expect("mount sib overlay");
    let err = Scene::build(&rt_sib_ov.presentation().unwrap(), vp(500.0, 300.0))
        .expect_err("@md:*:[&+overlay]:w-10 must reject matched overlay");
    assert!(matches!(err, SceneError::UnsupportedSizeCondition { .. }));

    // 3. `sm:@md:space-y-4` above `<overlay>`: inactive `sm:` (400px < 640px) must NOT falsely reject;
    //    active `sm:` (800px >= 640px) MUST reject with UnsupportedSizeCondition.
    let mut rt_media = Runtime::new();
    rt_media
        .mount(|| {
            view! {
                <view class="@container sm:@md:space-y-4" style="width: 500px">
                    <overlay open={true} anchor-x={10} anchor-y={10}>
                        <view style="width: 20px; height: 20px" />
                    </overlay>
                    <view style="width: 10px; height: 10px" />
                </view>
            }
        })
        .expect("mount media+container");
    let snap_media = rt_media.presentation().expect("snap_media");
    Scene::build(&snap_media, vp(400.0, 300.0))
        .expect("inactive sm: media gate must not falsely reject overlay under sm:@md:space-y-4");
    let err_wide = Scene::build(&snap_media, vp(800.0, 300.0))
        .expect_err("active sm: media gate must reject matched overlay under sm:@md:space-y-4");
    assert!(matches!(
        err_wide,
        SceneError::UnsupportedSizeCondition { .. }
    ));

    // 4. Mixed caller CompiledSheet (`.host > view` + `@container { view { width: 50px } }`) on a parent
    //    above `<overlay><view/></overlay>` inside a 300px `@container`: must succeed AND not leak `width: 50px`
    //    into the overlay child.
    let compiled = zenui_style::cascade::CompiledSheet::parse_css(
        ".host > view { margin-top: 8px; } @container (width >= 200px) { view { width: 50px; } }",
        zenui_style::cascade::CapabilityMatrix::CURRENT,
    )
    .expect("parse mixed caller sheet");
    let sheet = zenui_style::cascade::Sheet::try_intern_compiled(compiled).expect("intern");
    let parent_set = zenui_style::cascade::Compose::run(
        zenui_style::cascade::ComposeInput::new().with_caller(sheet),
    )
    .expect("compose");
    let container_compiled = zenui_style::cascade::CompiledSheet::parse_css(
        "view { container-type: inline-size; width: 300px; }",
        zenui_style::cascade::CapabilityMatrix::CURRENT,
    )
    .expect("parse container sheet");
    let container_sheet =
        zenui_style::cascade::Sheet::try_intern_compiled(container_compiled).expect("intern cq");
    let container_set = zenui_style::cascade::Compose::run(
        zenui_style::cascade::ComposeInput::new().with_caller(container_sheet),
    )
    .expect("compose cq");

    let n = |slot| {
        zenui_presentation::NodeId::mint(
            1,
            zenui_presentation::NodeRef::new(slot, 1).expect("nonzero gen"),
        )
    };
    let ov_child =
        zenui_presentation::SnapshotNode::Element(zenui_presentation::SnapshotElement::new(
            n(4),
            "view",
            Vec::new(),
            None,
            zenui_presentation::SnapshotSemantics::default(),
            Vec::new(),
        ));
    let overlay =
        zenui_presentation::SnapshotNode::Element(zenui_presentation::SnapshotElement::new(
            n(3),
            "overlay",
            vec![
                zenui_presentation::SnapshotAttr::new(
                    "open",
                    zenui_presentation::SnapshotValue::Bool(true),
                ),
                zenui_presentation::SnapshotAttr::new(
                    "anchor-x",
                    zenui_presentation::SnapshotValue::Text(String::from("10")),
                ),
                zenui_presentation::SnapshotAttr::new(
                    "anchor-y",
                    zenui_presentation::SnapshotValue::Text(String::from("10")),
                ),
            ],
            None,
            zenui_presentation::SnapshotSemantics::default(),
            vec![ov_child],
        ));
    let host = zenui_presentation::SnapshotNode::Element(
        zenui_presentation::SnapshotElement::new(
            n(2),
            "view",
            Vec::new(),
            None,
            zenui_presentation::SnapshotSemantics::default(),
            vec![overlay],
        )
        .with_style_set(parent_set),
    );
    let root = zenui_presentation::SnapshotNode::Element(
        zenui_presentation::SnapshotElement::new(
            n(1),
            "view",
            Vec::new(),
            None,
            zenui_presentation::SnapshotSemantics::default(),
            vec![host],
        )
        .with_style_set(container_set),
    );
    let snap_mixed = zenui_presentation::PresentationSnapshot::new(
        vec![root],
        None,
        zenui_presentation::Appearance::Light,
        Vec::new(),
        1,
    );
    let scene_mixed = Scene::build(&snap_mixed, vp(400.0, 300.0)).expect(
        "non-descendant @container rule in ancestor sheet must not reject or leak into overlay",
    );
    assert_eq!(
        scene_mixed.node(n(4)).unwrap().rect().width,
        0.0,
        "non-descendant `@container` width rule must NOT leak into overlay descendant"
    );
    assert_eq!(
        scene_mixed.node(n(2)).unwrap().rect().width,
        50.0,
        "host itself owning the sheet must still match its own `@container` width rule"
    );
}

#[test]
fn s02_r4_comma_mixed_branch_isolation_and_text_slot_paint_order() {
    // 1. Comma-separated mixed `@container (width >= 200px) { view, .host > text { width: 50px; } }`
    //    on `host` above `<overlay><view/></overlay>`: must NOT falsely reject `<overlay><view/></overlay>`
    //    or leak `width: 50px` onto the overlay's `<view>`, while `host` itself gets `width: 50px`.
    let comma_compiled = zenui_style::cascade::CompiledSheet::parse_css(
        "@container (width >= 200px) { view, .host > text { width: 50px; } }",
        zenui_style::cascade::CapabilityMatrix::CURRENT,
    )
    .expect("parse comma mixed");
    let comma_sheet =
        zenui_style::cascade::Sheet::try_intern_compiled(comma_compiled).expect("intern comma");
    let host_set = zenui_style::cascade::Compose::run(
        zenui_style::cascade::ComposeInput::new().with_caller(comma_sheet),
    )
    .expect("compose host");
    let cq_compiled = zenui_style::cascade::CompiledSheet::parse_css(
        "view { container-type: inline-size; width: 300px; }",
        zenui_style::cascade::CapabilityMatrix::CURRENT,
    )
    .expect("parse cq");
    let cq_sheet =
        zenui_style::cascade::Sheet::try_intern_compiled(cq_compiled).expect("intern cq");
    let cq_set = zenui_style::cascade::Compose::run(
        zenui_style::cascade::ComposeInput::new().with_caller(cq_sheet),
    )
    .expect("compose cq");

    let n = |slot| {
        zenui_presentation::NodeId::mint(
            2,
            zenui_presentation::NodeRef::new(slot, 1).expect("nonzero gen"),
        )
    };
    let ov_view =
        zenui_presentation::SnapshotNode::Element(zenui_presentation::SnapshotElement::new(
            n(4),
            "view",
            Vec::new(),
            None,
            zenui_presentation::SnapshotSemantics::default(),
            Vec::new(),
        ));
    let overlay =
        zenui_presentation::SnapshotNode::Element(zenui_presentation::SnapshotElement::new(
            n(3),
            "overlay",
            vec![
                zenui_presentation::SnapshotAttr::new(
                    "open",
                    zenui_presentation::SnapshotValue::Bool(true),
                ),
                zenui_presentation::SnapshotAttr::new(
                    "anchor-x",
                    zenui_presentation::SnapshotValue::Text(String::from("10")),
                ),
                zenui_presentation::SnapshotAttr::new(
                    "anchor-y",
                    zenui_presentation::SnapshotValue::Text(String::from("10")),
                ),
            ],
            None,
            zenui_presentation::SnapshotSemantics::default(),
            vec![ov_view],
        ));
    let host = zenui_presentation::SnapshotNode::Element(
        zenui_presentation::SnapshotElement::new(
            n(2),
            "view",
            Vec::new(),
            None,
            zenui_presentation::SnapshotSemantics::default(),
            vec![overlay],
        )
        .with_style_set(host_set),
    );
    let root = zenui_presentation::SnapshotNode::Element(
        zenui_presentation::SnapshotElement::new(
            n(1),
            "view",
            Vec::new(),
            None,
            zenui_presentation::SnapshotSemantics::default(),
            vec![host],
        )
        .with_style_set(cq_set),
    );
    let snap = zenui_presentation::PresentationSnapshot::new(
        vec![root],
        None,
        zenui_presentation::Appearance::Light,
        Vec::new(),
        1,
    );
    let scene = Scene::build(&snap, vp(400.0, 300.0)).expect(
        "comma-separated self branch `view` must not falsely reject or leak into overlay view",
    );
    assert_eq!(scene.node(n(4)).unwrap().rect().width, 0.0);
    assert_eq!(scene.node(n(2)).unwrap().rect().width, 50.0);

    // 2. Same comma-separated rule with a matching descendant `<text>` inside `<overlay>` (matched by `view text`)
    //    MUST reject with UnsupportedSizeCondition.
    let comma_desc = zenui_style::cascade::CompiledSheet::parse_css(
        "@container (width >= 200px) { view, view text { width: 50px; } }",
        zenui_style::cascade::CapabilityMatrix::CURRENT,
    )
    .expect("parse comma desc");
    let comma_desc_sheet =
        zenui_style::cascade::Sheet::try_intern_compiled(comma_desc).expect("intern comma desc");
    let host_desc_set = zenui_style::cascade::Compose::run(
        zenui_style::cascade::ComposeInput::new().with_caller(comma_desc_sheet),
    )
    .expect("compose host desc");
    let ov_text =
        zenui_presentation::SnapshotNode::Element(zenui_presentation::SnapshotElement::new(
            n(14),
            "text",
            Vec::new(),
            None,
            zenui_presentation::SnapshotSemantics::default(),
            Vec::new(),
        ));
    let overlay2 =
        zenui_presentation::SnapshotNode::Element(zenui_presentation::SnapshotElement::new(
            n(13),
            "overlay",
            vec![
                zenui_presentation::SnapshotAttr::new(
                    "open",
                    zenui_presentation::SnapshotValue::Bool(true),
                ),
                zenui_presentation::SnapshotAttr::new(
                    "anchor-x",
                    zenui_presentation::SnapshotValue::Text(String::from("10")),
                ),
                zenui_presentation::SnapshotAttr::new(
                    "anchor-y",
                    zenui_presentation::SnapshotValue::Text(String::from("10")),
                ),
            ],
            None,
            zenui_presentation::SnapshotSemantics::default(),
            vec![ov_text],
        ));
    let host2 = zenui_presentation::SnapshotNode::Element(
        zenui_presentation::SnapshotElement::new(
            n(12),
            "view",
            Vec::new(),
            None,
            zenui_presentation::SnapshotSemantics::default(),
            vec![overlay2],
        )
        .with_style_set(host_desc_set),
    );
    let root2 = zenui_presentation::SnapshotNode::Element(
        zenui_presentation::SnapshotElement::new(
            n(11),
            "view",
            Vec::new(),
            None,
            zenui_presentation::SnapshotSemantics::default(),
            vec![host2],
        )
        .with_style_set(cq_set),
    );
    let snap2 = zenui_presentation::PresentationSnapshot::new(
        vec![root2],
        None,
        zenui_presentation::Appearance::Light,
        Vec::new(),
        1,
    );
    let err = Scene::build(&snap2, vp(400.0, 300.0))
        .expect_err("matching descendant branch `view text` inside overlay must reject");
    assert!(matches!(err, SceneError::UnsupportedSizeCondition { .. }));

    // 3. Interleaved bare Text + pinned OOF (`position: absolute`) + `order: 1` promoted overlay roots:
    //    `build_paint_order` must keep `Abs` pinned at slot 1 while `Flow(order: 1)` moves past `Text(order: 0)` to slot 2.
    let mut rt = Runtime::new();
    rt.mount(|| {
        view! {
            <view class="relative flex flex-row" style="width: 200px; height: 40px">
                <view aria:label="Flow" style="width: 40px; height: 40px; order: 1" />
                <view aria:label="Abs" style="position: absolute; left: 0; top: 0; width: 40px; height: 40px" />
                "hi"
            </view>
        }
    })
    .expect("mount text-slot order");
    let snap_ord = rt.presentation().expect("snap_ord");
    let flow_id = snap_ord.find_label("Flow").unwrap().id();
    let abs_id = snap_ord.find_label("Abs").unwrap().id();
    let env_ord = SceneEnv::default().with_overlay_roots([flow_id, abs_id]);
    let scene_ord = Scene::build_with(
        &snap_ord,
        vp(200.0, 40.0),
        &env_ord,
        &InteractionPaths::default(),
    )
    .expect("scene_ord");
    let ids: Vec<NodeId> = scene_ord.elements().iter().map(|e| e.id()).collect();
    let abs_pos = ids.iter().position(|&id| id == abs_id).unwrap();
    let flow_pos = ids.iter().position(|&id| id == flow_id).unwrap();
    assert!(
        abs_pos < flow_pos,
        "pinned Abs at slot 1 must paint before Flow(order: 1) reordered past Text(order: 0) to slot 2 (got abs={abs_pos}, flow={flow_pos})"
    );
}

#[test]
fn s02_nb_own_sheet_container_query_gates_media_selector_and_hover_incrementally() {
    // 1. Own-sheet `sm:@md:w-10` inside `<overlay>`: inactive `sm:` (400px < 640px) must NOT
    //    falsely reject `<overlay>`; active `sm:` (800px >= 640px) MUST reject with UnsupportedSizeCondition.
    let mut rt_ov = Runtime::new();
    rt_ov
        .mount(|| {
            view! {
                <view class="@container" style="width: 500px">
                    <overlay open={true} anchor-x={10} anchor-y={10}>
                        <view class="sm:@md:w-10" style="width: 20px; height: 20px" />
                    </overlay>
                </view>
            }
        })
        .expect("mount own media+cq overlay");
    let snap_ov = rt_ov.presentation().expect("snap_ov");
    Scene::build(&snap_ov, vp(400.0, 300.0))
        .expect("inactive own sm: gate must not falsely reject overlay under sm:@md:w-10");
    let err_ov = Scene::build(&snap_ov, vp(800.0, 300.0))
        .expect_err("active own sm: gate must reject overlay under sm:@md:w-10");
    assert!(matches!(
        err_ov,
        SceneError::UnsupportedSizeCondition { .. }
    ));

    // 2. Own-sheet `sm:@md:w-10` outside `<overlay>`: zero spurious Pass 1/2 refresh when `sm:` is inactive,
    //    and applies `w-10` (40px) when `sm:` becomes active.
    let mut rt_page = Runtime::new();
    rt_page
        .mount(|| {
            view! {
                <view class="@container" style="width: 500px">
                    <view aria:label="Target" class="sm:@md:w-10" style="height: 20px" />
                </view>
            }
        })
        .expect("mount own media+cq page");
    let snap_page = rt_page.presentation().expect("snap_page");
    let target_id = snap_page.find_label("Target").unwrap().id();
    let narrow_scene = Scene::build(&snap_page, vp(400.0, 300.0)).expect("narrow scene");
    assert_eq!(
        narrow_scene.node(target_id).unwrap().rect().width,
        500.0,
        "inactive sm:@md:w-10 must leave block child at full container width"
    );
    assert_eq!(
        narrow_scene.layout_stats().styles_resolved(),
        2,
        "inactive sm:@md:w-10 must skip Pass 1/2 container refresh (only Pass 0 for 2 nodes)"
    );
    let wide_scene = Scene::build(&snap_page, vp(800.0, 300.0)).expect("wide scene");
    assert_eq!(
        wide_scene.node(target_id).unwrap().rect().width,
        40.0,
        "active sm:@md:w-10 must resolve w-10 (40px) on second pass"
    );
    assert_eq!(
        wide_scene.layout_stats().styles_resolved(),
        4,
        "active sm:@md:w-10 must run Pass 0 (2) + Pass 1 refresh (1) + Pass 2 verify (1)"
    );

    // 3. Own scoped `css!` with `@container (width >= 200px) { .card { width: 50px; } }` inside `<overlay>`:
    //    non-matching `<view>` succeeds, while matching `<view class="card">` rejects.
    #[component]
    fn OverlayScopedPlain() -> MountResult<MountPlan> {
        css! {
            @container (width >= 200px) {
                .card { width: 50px; }
            }
        }
        view! {
            <view class="@container" style="width: 500px">
                <overlay open={true} anchor-x={10} anchor-y={10}>
                    <view style="width: 20px; height: 20px" />
                </overlay>
            </view>
        }
    }
    #[component]
    fn OverlayScopedCard() -> MountResult<MountPlan> {
        css! {
            @container (width >= 200px) {
                .card { width: 50px; }
            }
        }
        view! {
            <view class="@container" style="width: 500px">
                <overlay open={true} anchor-x={10} anchor-y={10}>
                    <view class="card" style="width: 20px; height: 20px" />
                </overlay>
            </view>
        }
    }
    let mut rt_plain = Runtime::new();
    rt_plain
        .mount(|| view! { <OverlayScopedPlain /> })
        .expect("mount scoped plain");
    Scene::build(&rt_plain.presentation().unwrap(), vp(400.0, 300.0))
        .expect("unmatched `.card` @container rule in overlay child's own css! must not reject");
    let mut rt_card = Runtime::new();
    rt_card
        .mount(|| view! { <OverlayScopedCard /> })
        .expect("mount scoped card");
    let err_card = Scene::build(&rt_card.presentation().unwrap(), vp(400.0, 300.0))
        .expect_err("matched `.card` @container rule in overlay child's own css! must reject");
    assert!(matches!(
        err_card,
        SceneError::UnsupportedSizeCondition { .. }
    ));

    // 4. Incremental hover toggle on own `hover:@md:w-10` inside `@container` (500px):
    //    not hovered -> 500px, hovered -> 40px, unhovered -> 500px (zero full rebuilds).
    let mut rt_hov = Runtime::new();
    rt_hov
        .mount(|| {
            view! {
                <view class="@container" style="width: 500px">
                    <view aria:label="HovBox" class="hover:@md:w-10" style="height: 20px" />
                </view>
            }
        })
        .expect("mount hover cq");
    let snap_hov = rt_hov.presentation().expect("snap_hov");
    let hov_id = snap_hov.find_label("HovBox").unwrap().id();
    let mut cache = SceneCache::new();
    let s1 = Scene::build_cached(
        &snap_hov,
        vp(500.0, 300.0),
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("s1");
    assert_eq!(s1.node(hov_id).unwrap().rect().width, 500.0);

    let hover_paths = InteractionPaths::new(vec![hov_id], Vec::new(), Vec::new(), 1);
    let s2 = Scene::build_cached(
        &snap_hov,
        vp(500.0, 300.0),
        &SceneEnv::default(),
        &hover_paths,
        &mut cache,
    )
    .expect("s2");
    assert_eq!(s2.layout_stats().full_rebuilds(), 0);
    assert_eq!(
        s2.node(hov_id).unwrap().rect().width,
        40.0,
        "hovering hover:@md:w-10 must resolve w-10 against cached 500px container measure"
    );

    let unhover_paths = InteractionPaths::default().with_generation(2);
    let s3 = Scene::build_cached(
        &snap_hov,
        vp(500.0, 300.0),
        &SceneEnv::default(),
        &unhover_paths,
        &mut cache,
    )
    .expect("s3");
    assert_eq!(s3.layout_stats().full_rebuilds(), 0);
    assert_eq!(
        s3.node(hov_id).unwrap().rect().width,
        500.0,
        "unhovering hover:@md:w-10 must restore 500px width"
    );
}
