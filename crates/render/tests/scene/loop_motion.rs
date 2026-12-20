//! 验收：循环绘制动画（`animate-spin`/`animate-pulse`）的确定性帧、
//! 稳定几何、damage 与减少动态回退。

#![allow(unused_braces)]

use std::time::Duration;
use zenui::style::StyleList;

use zenui::prelude::*;
use zenui_presentation::{
    NodeRef, PresentationSnapshot, SnapshotElement, SnapshotNode, SnapshotSemantics,
};
use zenui_render::{
    InteractionPaths, MOTION_FRAME_INTERVAL, PaintCache, Point, Scene, SceneCache, SceneEnv,
    Viewport,
};

fn viewport() -> Viewport {
    Viewport::new(400.0, 300.0, 1.0).expect("viewport")
}

fn node(slot: u32) -> NodeId {
    NodeId::mint(1, NodeRef::new(slot, 1).expect("a nonzero generation"))
}

fn view(
    slot: u32,
    class: &'static str,
    width: f32,
    height: f32,
    children: Vec<SnapshotNode>,
) -> SnapshotNode {
    let mut styles = zenui::style::parse_class_literal(class).expect("class");
    styles.push(StyleDeclaration::inline(
        Property::Width,
        StyleValue::Length(px(width)),
    ));
    styles.push(StyleDeclaration::inline(
        Property::Height,
        StyleValue::Length(px(height)),
    ));
    SnapshotNode::Element(SnapshotElement::new(
        node(slot),
        "view",
        Vec::new(),
        StyleList::from_vec(styles),
        None,
        SnapshotSemantics::default(),
        children,
    ))
}

fn snapshot(class: &'static str) -> PresentationSnapshot {
    PresentationSnapshot::new(
        vec![view(
            1,
            "",
            400.0,
            300.0,
            vec![view(2, class, 100.0, 40.0, Vec::new())],
        )],
        None,
        Appearance::Light,
        Vec::new(),
        1,
    )
}

fn build(cache: &mut SceneCache, snapshot: &PresentationSnapshot, env: &SceneEnv) -> Scene {
    Scene::build_cached_with_delta(
        snapshot,
        None,
        viewport(),
        env,
        &InteractionPaths::default(),
        cache,
    )
    .expect("scene")
}

#[test]
fn a_spinning_element_advances_paint_only_and_keeps_scheduling_frames() {
    let snapshot = snapshot("animate-spin");
    let env = SceneEnv::default();
    let mut cache = SceneCache::new();
    let start = build(&mut cache, &snapshot, &env);
    assert!(
        start.is_animating(),
        "a loop keeps the frame scheduler busy"
    );
    assert_eq!(start.frame_delay(), Some(MOTION_FRAME_INTERVAL));
    let rect = start.node(node(2)).expect("target").rect();
    let clip = start.node(node(2)).expect("target").clip();
    let start_bounds = start.node(node(2)).expect("target").paint_bounds();
    assert!(
        start_bounds.width > start_bounds.height,
        "zero degrees paints the unrotated box: {start_bounds:?}"
    );

    let mut paint = PaintCache::new();
    paint.prepare(&start);
    paint.commit();

    cache.advance(Duration::from_millis(250));
    let quarter = build(&mut cache, &snapshot, &env);
    let quarter_bounds = quarter.node(node(2)).expect("target").paint_bounds();
    assert!(
        (quarter_bounds.width - start_bounds.height).abs() < 0.01
            && (quarter_bounds.height - start_bounds.width).abs() < 0.01,
        "a quarter turn swaps the painted extents: {quarter_bounds:?}"
    );
    assert_eq!(
        quarter.node(node(2)).expect("target").rect(),
        rect,
        "the stable layout rectangle does not rotate"
    );
    assert_eq!(quarter.node(node(2)).expect("target").clip(), clip);
    // ADR-0077：90 度旋转将 (0,0,100,40) 绕中心 (50,20) 映为 x∈[30,70], y∈[-30,70]，
    // 命中测试跟随当前帧旋转后的实际可视几何。
    assert_ne!(
        quarter.hit_test(Point::new(10.0, 20.0)),
        Some(node(2)),
        "the vacated left arm of the unrotated box is no longer hit at 90 degrees"
    );
    assert_eq!(
        quarter.hit_test(Point::new(50.0, 20.0)),
        Some(node(2)),
        "the rotation center remains hittable"
    );
    assert_eq!(
        quarter.hit_test(Point::new(50.0, 60.0)),
        Some(node(2)),
        "the rotated lower arm is hittable at its painted position"
    );
    assert!(quarter.is_animating());
    assert!(
        quarter
            .frame_delay()
            .is_some_and(|delay| delay <= MOTION_FRAME_INTERVAL)
    );
    let stats = paint.prepare(&quarter);
    assert!(
        !stats.damage().is_empty(),
        "a rotated frame damages its previous and current pixels"
    );
    paint.commit();

    cache.advance(Duration::from_millis(250));
    let full = build(&mut cache, &snapshot, &env);
    let full_bounds = full.node(node(2)).expect("target").paint_bounds();
    assert!(
        (full_bounds.width - start_bounds.width).abs() < 0.01
            && (full_bounds.height - start_bounds.height).abs() < 0.01,
        "a half turn paints the original extents again"
    );
    assert!(
        full.is_animating(),
        "the loop never reports completion while it is mounted"
    );
}

#[test]
fn reduced_motion_and_high_contrast_render_the_static_frame() {
    let snapshot = snapshot("animate-spin");
    let mut baseline = SceneCache::new();
    let upright = build(&mut baseline, &snapshot, &SceneEnv::default())
        .node(node(2))
        .expect("target")
        .paint_bounds();
    for env in [
        SceneEnv::default().with_reduced_motion(true),
        SceneEnv::default().with_high_contrast(true),
    ] {
        let mut cache = SceneCache::new();
        cache.advance(Duration::from_millis(250));
        let scene = build(&mut cache, &snapshot, &env);
        assert!(!scene.is_animating());
        assert_eq!(scene.frame_delay(), None);
        assert_eq!(
            scene.node(node(2)).expect("target").paint_bounds(),
            upright,
            "the static frame keeps the unrotated box"
        );
    }
}

#[test]
fn a_pulsing_element_changes_opacity_without_moving_geometry() {
    let snapshot = snapshot("animate-pulse");
    let env = SceneEnv::default();
    let mut cache = SceneCache::new();
    let start = build(&mut cache, &snapshot, &env);
    assert!(start.is_animating());
    assert_eq!(
        start
            .node(node(2))
            .expect("target")
            .resolved_style()
            .opacity(),
        1.0
    );
    let rect = start.node(node(2)).expect("target").rect();
    let mut paint = PaintCache::new();
    paint.prepare(&start);
    paint.commit();

    cache.advance(Duration::from_millis(800));
    let dim = build(&mut cache, &snapshot, &env);
    let opacity = dim
        .node(node(2))
        .expect("target")
        .resolved_style()
        .opacity();
    assert!(
        (opacity - 0.5).abs() < 0.001,
        "half a pulse is half opacity: {opacity}"
    );
    assert_eq!(dim.node(node(2)).expect("target").rect(), rect);
    assert!(dim.is_animating());
    let stats = paint.prepare(&dim);
    assert!(
        !stats.damage().is_empty(),
        "an opacity change repaints the element"
    );
    paint.commit();

    cache.advance(Duration::from_millis(800));
    let back = build(&mut cache, &snapshot, &env);
    assert!(
        (back
            .node(node(2))
            .expect("target")
            .resolved_style()
            .opacity()
            - 1.0)
            .abs()
            < 0.001,
        "a full period returns to full opacity"
    );

    let reduced = SceneEnv::default().with_reduced_motion(true);
    let static_frame = build(&mut cache, &snapshot, &reduced);
    assert!(!static_frame.is_animating());
    assert_eq!(
        static_frame
            .node(node(2))
            .expect("target")
            .resolved_style()
            .opacity(),
        1.0
    );
}

#[test]
fn animate_none_is_not_a_running_loop() {
    let snapshot = snapshot("animate-none");
    let mut cache = SceneCache::new();
    let scene = build(&mut cache, &snapshot, &SceneEnv::default());
    assert!(!scene.is_animating());
    assert_eq!(scene.frame_delay(), None);
}

#[test]
fn percent_widths_resolve_against_the_containing_block() {
    let fill = SnapshotNode::Element(SnapshotElement::new(
        node(2),
        "view",
        Vec::new(),
        StyleList::from_vec(vec![
            StyleDeclaration::inline(Property::Width, StyleValue::Length(Length::percent(25.0))),
            StyleDeclaration::inline(Property::Height, StyleValue::Length(px(8.0))),
        ]),
        None,
        SnapshotSemantics::default(),
        Vec::new(),
    ));
    let snapshot = PresentationSnapshot::new(
        vec![view(1, "", 400.0, 300.0, vec![fill])],
        None,
        Appearance::Light,
        Vec::new(),
        1,
    );
    let mut cache = SceneCache::new();
    let scene = build(&mut cache, &snapshot, &SceneEnv::default());
    let rect = scene.node(node(2)).expect("fill").rect();
    assert!(
        (rect.width - 100.0).abs() < 0.01,
        "a quarter of the 400-point containing block: {rect:?}"
    );
    assert!((rect.height - 8.0).abs() < 0.01);
    assert!(
        (rect.x - 0.0).abs() < 0.01,
        "LTR fills start at the left edge"
    );

    let rtl = SceneEnv::default().with_direction(Direction::Rtl);
    let rtl_scene = build(&mut cache, &snapshot, &rtl);
    let rtl_rect = rtl_scene.node(node(2)).expect("fill").rect();
    assert!(
        (rtl_rect.x - 300.0).abs() < 0.01,
        "RTL fills start at the right edge without a physical branch: {rtl_rect:?}"
    );
}
