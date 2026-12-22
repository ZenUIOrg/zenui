//! CSS 滚动扩展场景级回归测试：
//! `scroll-margin-*`、`scroll-padding-*`、`scroll-snap-{type,align,stop}`、
//! `scrollbar-gutter`、`scrollbar-color`、`overscroll-behavior-*` 与 `SmoothScrollTracker`。

use std::time::Duration;

use zenui::prelude::*;
use zenui_presentation::PresentationSnapshot;
use zenui_render::{
    Direction, InteractionPaths, PaintCache, Point, Rect, Scene, SceneCache, SceneEnv, ScrollAxis,
    ScrollOffset, SmoothScrollTracker, SnapScrollKind, Viewport,
};

fn build_scene(snapshot: &PresentationSnapshot, width: f32, height: f32) -> Scene {
    build_scene_env(snapshot, width, height, &SceneEnv::default())
}

fn build_scene_env(
    snapshot: &PresentationSnapshot,
    width: f32,
    height: f32,
    env: &SceneEnv,
) -> Scene {
    Scene::build_with(
        snapshot,
        Viewport::new(width, height, 1.0).expect("viewport"),
        env,
        &InteractionPaths::default(),
    )
    .expect("scene")
}

fn id_of(snapshot: &PresentationSnapshot, label: &str) -> NodeId {
    snapshot
        .find_label(label)
        .unwrap_or_else(|| panic!("no element labelled {label:?}"))
        .id()
}

#[test]
fn scroll_margin_and_scroll_padding_affect_snapport_and_reveal() {
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view
                aria:label="scroller"
                style="width: 200px; height: 200px; overflow-y: auto; scroll-padding-top: 20px; scroll-padding-bottom: 10%"
            >
                <view style="width: 180px; height: 300px" />
                <view
                    aria:label="target"
                    style="width: 180px; height: 40px; scroll-margin-top: 15px; scroll-margin-bottom: 10px"
                />
                <view style="width: 180px; height: 300px" />
            </view>
        }
    })
    .expect("mount");
    let snap = app.presentation().expect("snapshot");
    let scroller = id_of(&snap, "scroller");
    let target = id_of(&snap, "target");

    let scene = build_scene(&snap, 300.0, 300.0);
    let container = scene.scroll_container(Some(scroller)).expect("scroller");
    // scroll-padding-top = 20px, scroll-padding-bottom = 10% of 200px = 20px -> snapport y=20..180 (h=160)
    assert_eq!(container.snapport(), Rect::new(0.0, 20.0, 200.0, 160.0));

    // target at y=300..340, expanded by scroll-margin (top 15, bottom 10) -> 285..350.
    // To bring bottom=350 inside snapport bottom=180 -> scroll_y = 350 - 180 = 170.
    let changes = scene.scroll_offsets_to_reveal_within(target, None);
    assert_eq!(changes, vec![(Some(scroller), ScrollOffset::new(0, 170))]);

    // When scrolled past target (y=400), revealing pulls target top (285) to snapport top (20) -> 265.
    let scrolled_env =
        SceneEnv::default().with_scroll_offsets([(scroller, ScrollOffset::new(0, 400))]);
    let scrolled_scene = build_scene_env(&snap, 300.0, 300.0, &scrolled_env);
    let changes_up = scrolled_scene.scroll_offsets_to_reveal_within(target, None);
    assert_eq!(
        changes_up,
        vec![(Some(scroller), ScrollOffset::new(0, 265))]
    );
}

#[test]
fn scroll_padding_overconstrained_and_negative_scroll_margin_clamp_safely() {
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view
                aria:label="scroller"
                style="width: 100px; height: 100px; overflow: auto; scroll-padding-top: 80%; scroll-padding-bottom: 80%; scroll-padding-left: 60px; scroll-padding-right: 60px"
            >
                <view
                    aria:label="neg-target"
                    style="width: 40px; height: 40px; scroll-margin: -30px"
                />
                <view style="width: 200px; height: 200px" />
            </view>
        }
    })
    .expect("mount");
    let snap = app.presentation().expect("snapshot");
    let scroller = id_of(&snap, "scroller");
    let scene = build_scene(&snap, 200.0, 200.0);
    let snapport = scene
        .scroll_container(Some(scroller))
        .expect("scroller")
        .snapport();
    assert!(snapport.width >= 0.0 && snapport.height >= 0.0);
    assert!((snapport.x - 50.0).abs() < 0.01);
    assert!((snapport.y - 50.0).abs() < 0.01);
    assert_eq!(snapport.width, 0.0);
    assert_eq!(snapport.height, 0.0);
}

#[test]
fn scroll_snap_mandatory_proximity_directional_endpoint_and_stop_always() {
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view
                aria:label="mandatory"
                style="width: 200px; height: 200px; overflow-y: auto; scroll-snap-type: y mandatory"
            >
                <view aria:label="s0" style="width: 180px; height: 200px; scroll-snap-align: start" />
                <view aria:label="s1" style="width: 180px; height: 200px; scroll-snap-align: start; scroll-snap-stop: always" />
                <view aria:label="s2" style="width: 180px; height: 200px; scroll-snap-align: start" />
            </view>
            <view
                aria:label="proximity"
                style="width: 200px; height: 200px; overflow-y: auto; scroll-snap-type: y proximity"
            >
                <view style="width: 180px; height: 200px; scroll-snap-align: start" />
                <view style="width: 180px; height: 200px; scroll-snap-align: start" />
                <view style="width: 180px; height: 200px; scroll-snap-align: start" />
            </view>
        }
    })
    .expect("mount");
    let snap = app.presentation().expect("snapshot");
    let mand = id_of(&snap, "mandatory");
    let prox = id_of(&snap, "proximity");
    let s1 = id_of(&snap, "s1");

    let scene = build_scene(&snap, 300.0, 500.0);
    assert_eq!(scene.scroll_snap_targets(Some(mand)).len(), 3);

    // 1. Directional small notch (+72px from 0 on 200px slides): advances to 200 (never stuck at 0).
    assert_eq!(
        scene.snap_offset_for(
            Some(mand),
            ScrollOffset::ZERO,
            ScrollOffset::new(0, 72),
            SnapScrollKind::Directional,
        ),
        ScrollOffset::new(0, 200)
    );
    // 2. Endpoint jump to 72 snaps to closest candidate (0); 130 snaps to 200.
    assert_eq!(
        scene.snap_offset_for(
            Some(mand),
            ScrollOffset::ZERO,
            ScrollOffset::new(0, 72),
            SnapScrollKind::Endpoint,
        ),
        ScrollOffset::ZERO
    );
    assert_eq!(
        scene.snap_offset_for(
            Some(mand),
            ScrollOffset::ZERO,
            ScrollOffset::new(0, 130),
            SnapScrollKind::Endpoint,
        ),
        ScrollOffset::new(0, 200)
    );
    // 3. scroll-snap-stop: always blocks directional jump from 0 -> 390 at 200, while Endpoint reaches 400.
    assert_eq!(
        scene.snap_offset_for(
            Some(mand),
            ScrollOffset::ZERO,
            ScrollOffset::new(0, 390),
            SnapScrollKind::Directional,
        ),
        ScrollOffset::new(0, 200)
    );
    assert_eq!(
        scene.snap_offset_for(
            Some(mand),
            ScrollOffset::ZERO,
            ScrollOffset::new(0, 390),
            SnapScrollKind::Endpoint,
        ),
        ScrollOffset::new(0, 400)
    );
    // 4. Proximity threshold on 200px viewport is 60px: 180 snaps to 200, 100 stays at 100.
    assert_eq!(
        scene.snap_offset_for(
            Some(prox),
            ScrollOffset::ZERO,
            ScrollOffset::new(0, 180),
            SnapScrollKind::Directional,
        ),
        ScrollOffset::new(0, 200)
    );
    assert_eq!(
        scene.snap_offset_for(
            Some(prox),
            ScrollOffset::ZERO,
            ScrollOffset::new(0, 100),
            SnapScrollKind::Directional,
        ),
        ScrollOffset::new(0, 100)
    );
    // 5. Revealing a mandatory snap target aligns it by scroll-snap-align (start -> 200, not 0).
    let reveal_s1 = scene.scroll_offsets_to_reveal_within(s1, None);
    assert_eq!(reveal_s1, vec![(Some(mand), ScrollOffset::new(0, 200))]);
}

#[test]
fn scroll_snap_horizontal_rtl_and_2d_both() {
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view
                aria:label="rtl-snap"
                style="position: relative; direction: rtl; width: 200px; height: 60px; overflow-x: auto; scroll-snap-type: x mandatory"
            >
                <view style="position: absolute; left: 0px; top: 0px; width: 100px; height: 60px; scroll-snap-align: start" />
                <view style="position: absolute; left: 100px; top: 0px; width: 100px; height: 60px; scroll-snap-align: center" />
                <view style="position: absolute; left: 200px; top: 0px; width: 100px; height: 60px; scroll-snap-align: end" />
            </view>
            <view
                aria:label="grid-snap"
                style="width: 100px; height: 100px; overflow: auto; scroll-snap-type: both mandatory"
            >
                <view style="position: relative; width: 300px; height: 300px">
                    <view style="position: absolute; left: 0px; top: 0px; width: 100px; height: 100px; scroll-snap-align: start start" />
                    <view style="position: absolute; left: 200px; top: 0px; width: 100px; height: 100px; scroll-snap-align: start start" />
                    <view style="position: absolute; left: 200px; top: 200px; width: 100px; height: 100px; scroll-snap-align: start start" />
                </view>
            </view>
        }
    })
    .expect("mount");
    let snap = app.presentation().expect("snapshot");
    let rtl_id = id_of(&snap, "rtl-snap");
    let grid_id = id_of(&snap, "grid-snap");

    let scene = build_scene(&snap, 320.0, 260.0);
    // RTL inline axis mirrors `start` -> `end` and `end` -> `start`:
    // item 0 (0..100, start -> align right=100 to port right=200 -> clamped 0),
    // item 1 (100..200, center -> center=150 to port center=100 -> 50),
    // item 2 (200..300, end -> align left=200 to port left=0 -> clamped max=100).
    let rtl_targets = scene.scroll_snap_targets(Some(rtl_id));
    assert_eq!(rtl_targets.len(), 3);
    assert_eq!(
        scene.snap_offset_for(
            Some(rtl_id),
            ScrollOffset::ZERO,
            ScrollOffset::new(40, 0),
            SnapScrollKind::Endpoint,
        ),
        ScrollOffset::new(50, 0)
    );
    let rtl_end = scene.snap_offset_for(
        Some(rtl_id),
        ScrollOffset::ZERO,
        ScrollOffset::new(90, 0),
        SnapScrollKind::Endpoint,
    );
    assert_eq!(rtl_end, ScrollOffset::new(100, 0));

    // 2D both: (190, 180) is closest in Euclidean distance to (200, 200).
    assert_eq!(
        scene.snap_offset_for(
            Some(grid_id),
            ScrollOffset::ZERO,
            ScrollOffset::new(190, 180),
            SnapScrollKind::Endpoint,
        ),
        ScrollOffset::new(200, 200)
    );
    // 2D both directional vertical move from (0, 0) to (0, 40) advances to (200, 200) or closest y>0 pair.
    assert_eq!(
        scene.snap_offset_for(
            Some(grid_id),
            ScrollOffset::new(200, 0),
            ScrollOffset::new(200, 40),
            SnapScrollKind::Directional,
        ),
        ScrollOffset::new(200, 200)
    );
}

#[test]
fn overflow_hidden_and_overlay_block_snap_target_propagation() {
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view
                aria:label="page-root"
                style="width: 200px; scroll-snap-type: y mandatory; scroll-padding-top: 12px; scroll-behavior: smooth; scrollbar-color: #ff0000 #0000ff"
            >
                <view aria:label="direct-snap" style="width: 200px; height: 200px; scroll-snap-align: start" />
                <view style="width: 200px; height: 200px; overflow: hidden">
                    <view aria:label="trapped-snap" style="width: 200px; height: 200px; scroll-snap-align: start" />
                </view>
                <view style="width: 200px; height: 300px" />
                <overlay open={once(true)}>
                    <view style="width: 100px; height: 100px; scroll-snap-align: start" />
                </overlay>
            </view>
        }
    })
    .expect("mount");
    let snap = app.presentation().expect("snapshot");
    let direct = id_of(&snap, "direct-snap");
    let trapped = id_of(&snap, "trapped-snap");

    let scene = build_scene(&snap, 200.0, 250.0);
    let root_sc = scene.scroll_container(None).expect("window root");
    assert!(root_sc.scroll_snap_type().is_active());
    assert_eq!(root_sc.snapport(), Rect::new(0.0, 12.0, 200.0, 238.0));
    assert_eq!(
        root_sc.scrollbar_color(),
        Some(([255, 0, 0, 255], [0, 0, 255, 255]))
    );
    // Only `direct-snap` attaches to window root; `trapped-snap` (inside `overflow: hidden`) and
    // the overlay child must NOT leak to root!
    let targets = scene.scroll_snap_targets(None);
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0].node(), direct);
    assert_ne!(targets[0].node(), trapped);
}

#[test]
fn scrollbar_gutter_reserves_stable_space_across_overflow_rtl_and_box_sizing() {
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            // 1. Non-overflowing `stable` LTR (border-box 200px, sw=8 -> gutter=16px -> child=184px)
            <view aria:label="stable-short" style="width: 200px; height: 120px; overflow-y: auto; scrollbar-gutter: stable">
                <view aria:label="short-child" style="width: 100%; height: 40px" />
            </view>
            // 2. Overflowing `stable` LTR (identical child width=184px, zero layout shift!)
            <view aria:label="stable-tall" style="width: 200px; height: 120px; overflow-y: auto; scrollbar-gutter: stable">
                <view aria:label="tall-child" style="width: 100%; height: 300px" />
            </view>
            // 3. `stable` RTL reserves 16px on the LEFT edge.
            <view aria:label="stable-rtl" style="direction: rtl; width: 200px; height: 120px; overflow-y: auto; scrollbar-gutter: stable">
                <view aria:label="rtl-child" style="width: 100%; height: 300px" />
            </view>
            // 4. `stable both-edges` reserves 16px on BOTH left and right -> child width=168px.
            <view aria:label="both-edges" style="width: 200px; height: 120px; overflow-y: auto; scrollbar-gutter: stable both-edges">
                <view aria:label="both-child" style="width: 100%; height: 300px" />
            </view>
            // 5. `content-box` width=200px keeps outer border-box 200px and shrinks inner content to 184px.
            <view aria:label="content-box" style="box-sizing: content-box; width: 200px; height: 120px; overflow-y: auto; scrollbar-gutter: stable">
                <view aria:label="cb-child" style="width: 100%; height: 300px" />
            </view>
            // 6. `scrollbar-width: thin` (CSS 6px -> gutter=14px) & `scrollbar-width: none` (gutter=0px) & `overflow: clip` (gutter=0px).
            <view aria:label="thin-gutter" style="width: 200px; height: 120px; overflow-y: auto; scrollbar-width: thin; scrollbar-gutter: stable">
                <view aria:label="thin-child" style="width: 100%; height: 300px" />
            </view>
            <view aria:label="none-gutter" style="width: 200px; height: 120px; overflow-y: auto; scrollbar-width: none; scrollbar-gutter: stable">
                <view aria:label="none-child" style="width: 100%; height: 300px" />
            </view>
            <view aria:label="clip-gutter" style="width: 200px; height: 120px; overflow: clip; scrollbar-gutter: stable">
                <view aria:label="clip-child" style="width: 100%; height: 300px" />
            </view>
        }
    })
    .expect("mount");
    let snap = app.presentation().expect("snapshot");
    let scene = build_scene(&snap, 400.0, 1200.0);

    let w_short = scene
        .node(id_of(&snap, "short-child"))
        .unwrap()
        .rect()
        .width;
    let w_tall = scene.node(id_of(&snap, "tall-child")).unwrap().rect().width;
    assert_eq!(w_short, 184.0);
    assert_eq!(w_tall, 184.0, "zero layout shift when overflow appears");

    // Vertical scrollbar sits inside the reserved right gutter strip, outside padding_box.
    let tall_id = id_of(&snap, "stable-tall");
    let tall_sc = scene.scroll_container(Some(tall_id)).unwrap();
    let tall_bar = scene
        .scrollbars()
        .iter()
        .find(|b| b.container() == Some(tall_id) && b.axis() == ScrollAxis::Vertical)
        .expect("vertical scrollbar");
    assert_eq!(tall_sc.padding_box().width, 184.0);
    assert!(
        tall_bar.track().x >= tall_sc.padding_box().right(),
        "vertical scrollbar must sit inside reserved gutter strip"
    );

    // RTL gutter on left.
    let rtl_id = id_of(&snap, "stable-rtl");
    let rtl_child = scene.node(id_of(&snap, "rtl-child")).unwrap().rect();
    let rtl_box = scene.node(rtl_id).unwrap().rect();
    assert_eq!(rtl_child.x - rtl_box.x, 16.0);
    assert_eq!(rtl_child.width, 184.0);
    let rtl_sc = scene.scroll_container(Some(rtl_id)).unwrap();
    let rtl_bar = scene
        .scrollbars()
        .iter()
        .find(|b| b.container() == Some(rtl_id) && b.axis() == ScrollAxis::Vertical)
        .expect("rtl vertical scrollbar");
    assert!(
        rtl_bar.track().right() <= rtl_sc.padding_box().x,
        "RTL vertical scrollbar sits inside left gutter strip"
    );

    // Both edges.
    let both_child = scene.node(id_of(&snap, "both-child")).unwrap().rect();
    let both_box = scene.node(id_of(&snap, "both-edges")).unwrap().rect();
    assert_eq!(both_child.x - both_box.x, 16.0);
    assert_eq!(both_child.width, 168.0);

    // Content-box keeps outer 200px.
    let cb_box = scene.node(id_of(&snap, "content-box")).unwrap().rect();
    let cb_child = scene.node(id_of(&snap, "cb-child")).unwrap().rect();
    assert_eq!(cb_box.width, 200.0);
    assert_eq!(cb_child.width, 184.0);

    // CSS `scrollbar-width: thin` resolves to 6px (gutter = 6+8 = 14px -> child = 186px), none (0), clip (0).
    assert_eq!(
        scene.node(id_of(&snap, "thin-child")).unwrap().rect().width,
        186.0
    );
    assert_eq!(
        scene.node(id_of(&snap, "none-child")).unwrap().rect().width,
        200.0
    );
    assert_eq!(
        scene.node(id_of(&snap, "clip-child")).unwrap().rect().width,
        200.0
    );
}

#[test]
fn overscroll_behavior_blocks_chaining_independently_per_axis_and_on_hidden() {
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view aria:label="outer" style="position: relative; width: 240px; height: 240px; overflow: auto">
                <view style="width: 500px; height: 500px" />
                <view
                    aria:label="inner-y-contain"
                    style="position: absolute; left: 0px; top: 0px; width: 100px; height: 100px; overflow: auto; overscroll-behavior-y: contain"
                >
                    <view style="width: 200px; height: 200px" />
                </view>
                <view
                    aria:label="inner-hidden-contain"
                    style="position: absolute; left: 110px; top: 0px; width: 100px; height: 100px; overflow: hidden; overscroll-behavior-y: none"
                >
                    <view style="width: 80px; height: 80px" />
                </view>
                <view
                    aria:label="inner-clip-noncontainer"
                    style="position: absolute; left: 0px; top: 110px; width: 100px; height: 100px; overflow: clip; overscroll-behavior-y: contain"
                >
                    <view style="width: 80px; height: 80px" />
                </view>
            </view>
        }
    })
    .expect("mount");
    let snap = app.presentation().expect("snapshot");
    let outer = id_of(&snap, "outer");
    let inner_y = id_of(&snap, "inner-y-contain");
    let scene = build_scene(&snap, 300.0, 300.0);

    // Y blocked at inner_y; X still chains to outer.
    assert_eq!(
        scene.scroll_chain_at_axis(Point::new(50.0, 50.0), ScrollAxis::Vertical),
        vec![Some(inner_y)]
    );
    assert_eq!(
        scene.scroll_chain_at_axis(Point::new(50.0, 50.0), ScrollAxis::Horizontal),
        vec![Some(inner_y), Some(outer)]
    );
    // `overflow: hidden` is a scroll container, so `overscroll-behavior-y: none` blocks Y chain to outer/root!
    assert_eq!(
        scene.scroll_chain_at_axis(Point::new(150.0, 50.0), ScrollAxis::Vertical),
        Vec::<Option<NodeId>>::new()
    );
    // `overflow: clip` is NOT a scroll container, so `overscroll-behavior-y` does NOT block chaining!
    assert_eq!(
        scene.scroll_chain_at_axis(Point::new(50.0, 150.0), ScrollAxis::Vertical),
        vec![Some(outer), None]
    );
}

#[test]
fn scrollbar_color_forced_colors_tailwind_and_incremental_parity() {
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view
                aria:label="explicit"
                style="width: 120px; height: 80px; overflow-y: scroll; scrollbar-color: #ff0000 #00ff00"
            >
                <view style="width: 100px; height: 240px" />
            </view>
            <view
                aria:label="tw-hover"
                class="w-[120px] h-[80px] overflow-y-scroll scrollbar-thumb-[#112233] scrollbar-track-[#445566] hover:scrollbar-thumb-[#ff8800]"
            >
                <view style="width: 100px; height: 240px" />
            </view>
            <view
                aria:label="current-color"
                style="color: #aa22cc; width: 120px; height: 80px; overflow-y: scroll; scrollbar-color: currentColor #102030"
            >
                <view style="width: 100px; height: 240px" />
            </view>
        }
    })
    .expect("mount");
    let snap = app.presentation().expect("snapshot");
    let explicit = id_of(&snap, "explicit");
    let tw = id_of(&snap, "tw-hover");
    let cc = id_of(&snap, "current-color");

    let base_scene = build_scene(&snap, 300.0, 300.0);
    let bar_colors = |sc: &Scene, id: NodeId| {
        sc.scrollbars()
            .iter()
            .find(|b| b.container() == Some(id))
            .expect("bar")
            .colors()
    };
    assert_eq!(
        bar_colors(&base_scene, explicit),
        Some(([255, 0, 0, 255], [0, 255, 0, 255]))
    );
    assert_eq!(
        bar_colors(&base_scene, tw),
        Some(([0x11, 0x22, 0x33, 255], [0x44, 0x55, 0x66, 255]))
    );
    assert_eq!(
        bar_colors(&base_scene, cc),
        Some(([0xaa, 0x22, 0xcc, 255], [0x10, 0x20, 0x30, 255]))
    );

    // `high_contrast` maps to `prefers-contrast: more` (not `forced-colors: active`), preserving literal colors.
    let hc_env = SceneEnv::default().with_high_contrast(true);
    let hc_scene = build_scene_env(&snap, 300.0, 300.0, &hc_env);
    assert_eq!(
        bar_colors(&hc_scene, explicit),
        Some(([255, 0, 0, 255], [0, 255, 0, 255]))
    );

    // Incremental vs full parity on hover changing `scrollbar-color`.
    let vp = Viewport::new(300.0, 300.0, 1.0).expect("vp");
    let mut cache = SceneCache::new();
    let mut paint = PaintCache::new();
    let s1 = Scene::build_cached(
        &snap,
        vp,
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("s1");
    let _ = paint.prepare(&s1);
    paint.commit();

    let hover_env = SceneEnv::default()
        .with_hovered(Some(tw))
        .with_env_generation(1);
    let hover_paths = InteractionPaths::new(vec![tw], vec![], vec![], 1);
    let s2_inc = Scene::build_cached(&snap, vp, &hover_env, &hover_paths, &mut cache).expect("s2");
    let s2_full = Scene::build_with(&snap, vp, &hover_env, &hover_paths).expect("s2_full");
    assert_eq!(
        bar_colors(&s2_inc, tw),
        Some(([0xff, 0x88, 0x00, 255], [0x44, 0x55, 0x66, 255]))
    );
    assert_eq!(bar_colors(&s2_inc, tw), bar_colors(&s2_full, tw));
    let stats = paint.prepare(&s2_inc);
    assert!(
        !stats.damage().is_empty(),
        "changing scrollbar-color on hover must produce non-empty damage"
    );
}

#[test]
fn smooth_scroll_tracker_is_deterministic_monotonic_and_respects_reduced_motion() {
    let mut tracker = SmoothScrollTracker::new();
    assert!(!tracker.is_animating());
    assert_eq!(tracker.frame_delay(), None);

    // Reduced motion returns immediate destination without entering animating state.
    assert_eq!(
        tracker.start(None, ScrollOffset::ZERO, ScrollOffset::new(0, 300), true),
        Some(ScrollOffset::new(0, 300))
    );
    assert!(!tracker.is_animating());

    // Normal smooth scroll starts animating and eases monotonically to exact target.
    assert_eq!(
        tracker.start(None, ScrollOffset::ZERO, ScrollOffset::new(0, 300), false),
        None
    );
    assert!(tracker.is_animating());
    assert!(tracker.frame_delay().is_some());
    assert_eq!(tracker.target_offset(None), Some(ScrollOffset::new(0, 300)));

    let step1 = tracker.advance(Duration::from_millis(60));
    assert_eq!(step1.len(), 1);
    let y1 = step1[0].1.y();
    assert!(y1 > 0 && y1 < 300, "intermediate eased offset: {y1}");

    let step2 = tracker.advance(Duration::from_millis(60));
    let y2 = step2[0].1.y();
    assert!(y2 > y1 && y2 <= 300, "monotonic progression: {y1} -> {y2}");

    let final_step = tracker.advance(Duration::from_millis(400));
    assert_eq!(final_step, vec![(None, ScrollOffset::new(0, 300))]);
    assert!(!tracker.is_animating());
    assert_eq!(tracker.frame_delay(), None);

    // `retain_containers` drops vanished containers and clamps shrunken max_offset.
    assert_eq!(
        tracker.start(None, ScrollOffset::ZERO, ScrollOffset::new(0, 500), false),
        None
    );
    tracker.retain_containers(|_| Some((ScrollOffset::ZERO, ScrollOffset::new(0, 120))));
    assert_eq!(tracker.target_offset(None), Some(ScrollOffset::new(0, 120)));
    tracker.retain_containers(|_| None);
    assert!(!tracker.is_animating());
}

#[test]
fn logical_scroll_margin_flips_under_rtl() {
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view aria:label="scroller" style="position: relative; width: 100px; height: 100px; overflow-x: auto">
                <view style="position: absolute; left: 0px; top: 0px; width: 400px; height: 80px" />
                <view
                    aria:label="item"
                    style="position: absolute; left: 200px; top: 0px; width: 40px; height: 40px; scroll-margin-inline-start: 20px"
                />
            </view>
        }
    })
    .expect("mount");
    let snap = app.presentation().expect("snapshot");
    let scroller = id_of(&snap, "scroller");
    let item = id_of(&snap, "item");

    // LTR: scroll-margin-inline-start expands LEFT -> rect=[180..240]. From scroll=0, right=240 -> scroll_x=140.
    // From scroll=250 (past item), left=180 -> scroll_x=180.
    let ltr_env = SceneEnv::default()
        .with_direction(Direction::Ltr)
        .with_scroll_offsets([(scroller, ScrollOffset::new(250, 0))]);
    let ltr_scene = build_scene_env(&snap, 200.0, 200.0, &ltr_env);
    assert_eq!(
        ltr_scene.scroll_offsets_to_reveal_within(item, None),
        vec![(Some(scroller), ScrollOffset::new(180, 0))]
    );

    // RTL: scroll-margin-inline-start expands RIGHT -> rect=[200..260]. From scroll=0, right=260 -> scroll_x=160!
    let rtl_env = SceneEnv::default().with_direction(Direction::Rtl);
    let rtl_scene = build_scene_env(&snap, 200.0, 200.0, &rtl_env);
    assert_eq!(
        rtl_scene.scroll_offsets_to_reveal_within(item, None),
        vec![(Some(scroller), ScrollOffset::new(160, 0))]
    );
}

#[test]
fn scrollbar_gutter_no_double_application_during_animation_and_discrete_transition() {
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view
                aria:label="op-box"
                class="w-[200px] h-[120px] overflow-y-auto opacity-100 hover:opacity-50"
                style="scrollbar-gutter: stable; transition: opacity 200ms linear"
            >
                <view aria:label="op-child" style="width: 100%; height: 300px" />
            </view>
            <view
                aria:label="disc-box"
                class="w-[200px] h-[120px] overflow-y-auto"
                style="scrollbar-gutter: auto; transition: scrollbar-gutter 200ms linear allow-discrete"
            >
                <view aria:label="disc-child" style="width: 100%; height: 300px" />
            </view>
        }
    })
    .expect("mount");
    let snap = app.presentation().expect("snap");
    let op_box = id_of(&snap, "op-box");
    let op_child = id_of(&snap, "op-child");
    let vp = Viewport::new(300.0, 400.0, 1.0).expect("vp");
    let mut cache = SceneCache::new();

    // Frame 0: idle -> gutter applied once (child width = 184px, clip width = 184px).
    let s0 = Scene::build_cached(
        &snap,
        vp,
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("s0");
    assert_eq!(s0.node(op_child).unwrap().rect().width, 184.0);
    assert_eq!(s0.node(op_child).unwrap().clip().width, 184.0);

    // Frame 1: trigger opacity hover transition -> mid-transition at 100ms MUST keep child width 184px (never 168px!).
    let hover_env = SceneEnv::default()
        .with_hovered(Some(op_box))
        .with_env_generation(1);
    let hover_paths = InteractionPaths::new(vec![op_box], vec![], vec![], 1);
    let _ = Scene::build_cached(&snap, vp, &hover_env, &hover_paths, &mut cache).expect("s1");
    cache.advance(Duration::from_millis(100));
    let s_mid = Scene::build_cached(&snap, vp, &hover_env, &hover_paths, &mut cache).expect("mid");
    assert_eq!(
        s_mid.node(op_child).unwrap().rect().width,
        184.0,
        "opacity transition must not double-apply scrollbar-gutter"
    );
    assert_eq!(
        s_mid
            .scroll_container(Some(op_box))
            .unwrap()
            .padding_box()
            .width,
        184.0
    );

    // Discrete `scrollbar-gutter: auto <-> stable` transition via toggled signal.
    let mut app2 = Runtime::new();
    app2.mount(|| {
        let stable = signal(false);
        view! {
            <view style="width: 220px; height: 200px">
                <button
                    aria:label="toggle-gutter"
                    style="width: 1px; height: 1px; padding: 0px; border: 0px"
                    on:click={move || stable.set(!stable.get())}
                />
                <view
                    aria:label="toggle-box"
                    class={memo(move || {
                        if stable.get() {
                            "w-[200px] h-[120px] overflow-y-auto [scrollbar-gutter:stable]".to_owned()
                        } else {
                            "w-[200px] h-[120px] overflow-y-auto [scrollbar-gutter:auto]".to_owned()
                        }
                    })}
                    style="transition: scrollbar-gutter 200ms linear allow-discrete"
                >
                    <view aria:label="toggle-child" style="width: 100%; height: 300px" />
                </view>
            </view>
        }
    })
    .expect("mount2");
    let snap_a = app2.presentation().expect("snap_a");
    let child_id = id_of(&snap_a, "toggle-child");
    let mut cache2 = SceneCache::new();
    let sa = Scene::build_cached(
        &snap_a,
        vp,
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache2,
    )
    .expect("sa");
    assert_eq!(sa.node(child_id).unwrap().rect().width, 200.0);

    // Flip `auto -> stable`: at t=40ms (< 50%), discrete transition holds `auto` (200px); at t=160ms (> 50%), flips to `stable` (184px).
    app2.click_label("toggle-gutter").expect("toggle stable");
    let snap_b = app2.presentation().expect("snap_b");
    let _ = Scene::build_cached(
        &snap_b,
        vp,
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache2,
    )
    .expect("sb0");
    cache2.advance(Duration::from_millis(40));
    let sb_early = Scene::build_cached(
        &snap_b,
        vp,
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache2,
    )
    .expect("sb_early");
    assert_eq!(
        sb_early.node(child_id).unwrap().rect().width,
        200.0,
        "discrete auto->stable transition must not leak target gutter before 50%"
    );
    cache2.advance(Duration::from_millis(120));
    let sb_late = Scene::build_cached(
        &snap_b,
        vp,
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache2,
    )
    .expect("sb_late");
    assert_eq!(
        sb_late.node(child_id).unwrap().rect().width,
        184.0,
        "discrete auto->stable transition applies gutter cleanly after 50%"
    );

    // Finish transition, then flip `stable -> auto`: holds `stable` (184px) before 50%, restores `auto` (200px) after 50%.
    cache2.advance(Duration::from_millis(80));
    let _ = Scene::build_cached(
        &snap_b,
        vp,
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache2,
    )
    .expect("sb_done");
    app2.click_label("toggle-gutter").expect("toggle auto");
    let snap_c = app2.presentation().expect("snap_c");
    let _ = Scene::build_cached(
        &snap_c,
        vp,
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache2,
    )
    .expect("sc0");
    cache2.advance(Duration::from_millis(40));
    let sc_early = Scene::build_cached(
        &snap_c,
        vp,
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache2,
    )
    .expect("sc_early");
    assert_eq!(
        sc_early.node(child_id).unwrap().rect().width,
        184.0,
        "discrete stable->auto transition must keep animated gutter before 50%"
    );
    cache2.advance(Duration::from_millis(120));
    let sc_late = Scene::build_cached(
        &snap_c,
        vp,
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache2,
    )
    .expect("sc_late");
    assert_eq!(
        sc_late.node(child_id).unwrap().rect().width,
        200.0,
        "discrete stable->auto transition must undo gutter after 50%"
    );
}

#[test]
fn scrollbar_gutter_content_box_intrinsic_keywords_and_min_width() {
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view
                aria:label="fit-box"
                style="box-sizing: content-box; width: fit-content; height: 120px; overflow-y: auto; scrollbar-gutter: stable"
            >
                <view aria:label="fit-child" style="width: 120px; height: 240px" />
            </view>
            <view
                aria:label="minw-box"
                style="box-sizing: content-box; width: 150px; min-width: 200px; height: 120px; overflow-y: auto; scrollbar-gutter: stable"
            >
                <view aria:label="minw-child" style="width: 100%; height: 240px" />
            </view>
        }
    })
    .expect("mount");
    let snap = app.presentation().expect("snap");
    let scene = build_scene(&snap, 400.0, 400.0);

    // `fit-content` must NOT be misinterpreted as a calc() pointer: outer = 120 + 16 = 136px, child stays 120px!
    assert_eq!(
        scene.node(id_of(&snap, "fit-child")).unwrap().rect().width,
        120.0
    );
    assert_eq!(
        scene.node(id_of(&snap, "fit-box")).unwrap().rect().width,
        136.0
    );

    // `content-box` `min-width: 200px` with `scrollbar-gutter: stable`: outer stays 200px, child = 184px!
    assert_eq!(
        scene.node(id_of(&snap, "minw-box")).unwrap().rect().width,
        200.0
    );
    assert_eq!(
        scene.node(id_of(&snap, "minw-child")).unwrap().rect().width,
        184.0
    );
}

#[test]
fn scroll_snap_2d_always_stationary_axis_and_reveal_mandatory_proximity() {
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view
                aria:label="grid2d"
                style="width: 200px; height: 200px; overflow: auto; scroll-snap-type: both mandatory"
            >
                <view style="position: relative; width: 450px; height: 400px">
                    <view style="position: absolute; left: 0px; top: 0px; width: 100px; height: 100px; scroll-snap-align: start start" />
                    <view style="position: absolute; left: 150px; top: 100px; width: 100px; height: 100px; scroll-snap-align: start start; scroll-snap-stop: always" />
                    <view style="position: absolute; left: 0px; top: 300px; width: 100px; height: 100px; scroll-snap-align: start start" />
                </view>
            </view>
            <view
                aria:label="mand-reveal"
                style="width: 200px; height: 200px; overflow-y: auto; scroll-snap-type: y mandatory"
            >
                <view style="width: 180px; height: 200px; scroll-snap-align: start" />
                <view style="position: relative; width: 180px; height: 200px; scroll-snap-align: start">
                    <view aria:label="inner-btn" style="position: absolute; left: 0px; top: 10px; width: 80px; height: 20px" />
                </view>
            </view>
            <view
                aria:label="prox-reveal"
                style="width: 200px; height: 200px; overflow-y: auto; scroll-snap-type: y proximity"
            >
                <view style="width: 180px; height: 200px; scroll-snap-align: start" />
                <view aria:label="prox-slide" style="width: 180px; height: 200px; scroll-snap-align: start" />
            </view>
            <view
                aria:label="prox-nonsnap"
                style="width: 200px; height: 200px; overflow-y: auto; scroll-snap-type: y proximity"
            >
                <view style="width: 180px; height: 180px; scroll-snap-align: start" />
                <view style="width: 180px; height: 180px; scroll-snap-align: start" />
                <view style="width: 180px; height: 30px" />
                <view aria:label="prox-hidden-risk" style="width: 180px; height: 20px" />
                <view style="width: 180px; height: 200px" />
            </view>
            <view
                aria:label="both-single-axis"
                style="width: 200px; height: 200px; overflow: auto; scroll-snap-type: both mandatory"
            >
                <view style="position: relative; width: 450px; height: 450px">
                    <view style="position: absolute; left: 0px; top: 0px; width: 100px; height: 100px; scroll-snap-align: start none" />
                    <view style="position: absolute; left: 0px; top: 200px; width: 100px; height: 100px; scroll-snap-align: start none" />
                    <view aria:label="inline-only-snap" style="position: absolute; left: 160px; top: 220px; width: 100px; height: 60px; scroll-snap-align: none start" />
                    <view aria:label="both-nonsnap-far" style="position: absolute; left: 380px; top: 220px; width: 40px; height: 40px" />
                </view>
            </view>
        }
    })
    .expect("mount");
    let snap = app.presentation().expect("snap");
    let grid2d = id_of(&snap, "grid2d");
    let mand_reveal = id_of(&snap, "mand-reveal");
    let inner_btn = id_of(&snap, "inner-btn");
    let prox_reveal = id_of(&snap, "prox-reveal");
    let prox_slide = id_of(&snap, "prox-slide");
    let prox_nonsnap = id_of(&snap, "prox-nonsnap");
    let prox_hidden_risk = id_of(&snap, "prox-hidden-risk");
    let both_single_axis = id_of(&snap, "both-single-axis");
    let inline_only_snap = id_of(&snap, "inline-only-snap");
    let both_nonsnap_far = id_of(&snap, "both-nonsnap-far");
    let scene = build_scene(&snap, 500.0, 1200.0);

    // 2D `always` barrier at (150, 100) must intercept vertical directional scroll (0, 0) -> (0, 200).
    assert_eq!(
        scene.snap_offset_for(
            Some(grid2d),
            ScrollOffset::ZERO,
            ScrollOffset::new(0, 200),
            SnapScrollKind::Directional,
        ),
        ScrollOffset::new(150, 100)
    );
    // Extreme negative/positive `current` passed to public `snap_offset_for` must not overflow i64
    // squared-distance math when `always_hit` actually matches (150, 100).
    assert_eq!(
        scene.snap_offset_for(
            Some(grid2d),
            ScrollOffset::new(i32::MIN, i32::MIN),
            ScrollOffset::new(200, 200),
            SnapScrollKind::Directional,
        ),
        ScrollOffset::new(150, 100)
    );
    assert_eq!(
        scene.snap_offset_for(
            Some(grid2d),
            ScrollOffset::new(i32::MAX, i32::MAX),
            ScrollOffset::ZERO,
            SnapScrollKind::Directional,
        ),
        ScrollOffset::new(150, 100)
    );

    // Revealing non-snap descendant at y=210..230 inside mandatory slide 1 (y=200..400) snaps to 200 (not unsnapped 30!).
    assert_eq!(
        scene.scroll_offsets_to_reveal_within(inner_btn, None),
        vec![(Some(mand_reveal), ScrollOffset::new(0, 200))]
    );

    // Revealing a proximity slide when minimal reveal equals 200 (distance 0 <= threshold) snaps cleanly to 200.
    assert_eq!(
        scene.scroll_offsets_to_reveal_within(prox_slide, None),
        vec![(Some(prox_reveal), ScrollOffset::new(0, 200))]
    );

    // Revealing a non-snap descendant under `proximity` when no snap position intersects it must keep
    // minimal reveal (210) instead of snapping back to 180 and hiding the revealed element [390, 410].
    assert_eq!(
        scene.scroll_offsets_to_reveal_within(prox_hidden_risk, None),
        vec![(Some(prox_nonsnap), ScrollOffset::new(0, 210))]
    );

    // Revealing an inline-only snap target inside a `both mandatory` container snaps X to 160 AND
    // satisfies mandatory block-axis snapping to 200 (keeping y=220..280 visible inside [200, 400]).
    assert_eq!(
        scene.scroll_offsets_to_reveal_within(inline_only_snap, None),
        vec![(Some(both_single_axis), ScrollOffset::new(160, 200))]
    );

    // Revealing a non-snap descendant where only block-axis snap targets keep it visible still
    // enforces mandatory inline-axis snapping (160) alongside the visible block-axis snap (200).
    assert_eq!(
        scene.scroll_offsets_to_reveal_within(both_nonsnap_far, None),
        vec![(Some(both_single_axis), ScrollOffset::new(160, 200))]
    );
}

#[test]
fn smooth_scroll_tracker_monotonic_on_shrink_and_extreme_bounds_safe() {
    let mut tracker = SmoothScrollTracker::new();
    assert_eq!(
        tracker.start(None, ScrollOffset::ZERO, ScrollOffset::new(0, 1000), false),
        None
    );
    let step1 = tracker.advance(Duration::from_millis(100));
    let y1 = step1[0].1.y();
    assert!(y1 > 600 && y1 < 750, "expected ~704, got {y1}");

    // Content shrinks so max = 750 while current = y1 (~704): next tick must stay >= y1 (no backwards jump!).
    tracker.retain_containers(|_| Some((ScrollOffset::new(0, y1), ScrollOffset::new(0, 750))));
    let step2 = tracker.advance(Duration::from_millis(16));
    let y2 = step2[0].1.y();
    assert!(
        y2 >= y1 && y2 <= 750,
        "shrink mid-animation must remain strictly monotonic: {y1} -> {y2}"
    );
    let final_step = tracker.advance(Duration::from_millis(500));
    assert_eq!(final_step, vec![(None, ScrollOffset::new(0, 750))]);

    // Extreme i32 endpoints and negative max bounds must never overflow or panic.
    assert_eq!(
        tracker.start(
            None,
            ScrollOffset::new(i32::MIN, -1_500_000_000),
            ScrollOffset::new(i32::MAX, 1_500_000_000),
            false,
        ),
        None
    );
    let mid = tracker.advance(Duration::from_millis(50));
    assert_eq!(mid.len(), 1);
    tracker.retain_containers(|_| Some((ScrollOffset::ZERO, ScrollOffset::new(-10, -5))));
    assert!(!tracker.is_animating());
}
