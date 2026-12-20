//! 验收：renderer 拥有的动效、阴影、绘制变换与 reduced motion。
//!
//! 用例用手工快照与持久 `SceneCache` 推进确定性时钟，断言中间帧、overlay
//! 进出场与卸载、阴影/变换的 damage 覆盖，以及布局、命中、滚动与辅助功能
//! 边界始终读取稳定几何。

#![allow(unused_braces)]

use std::time::Duration;
use zenui::style::StyleList;

use zenui::prelude::*;
use zenui::style::theme::Theme;
use zenui::style::token::{
    ColorToken, CubicBezier, MotionEasingToken, ShadowToken, TokenId, TokenValue, TransformToken,
};
use zenui::style::{Color, PaintTransform, Property, StyleDeclaration, StyleValue};
use zenui_presentation::{
    NodeRef, PresentationSnapshot, SnapshotAttr, SnapshotElement, SnapshotNode, SnapshotSemantics,
    SnapshotValue,
};
use zenui_render::{
    InteractionPaths, MOTION_FRAME_INTERVAL, PaintCache, Point, Rect, Scene, SceneCache, SceneEnv,
    Viewport, accessibility,
};

fn viewport() -> Viewport {
    Viewport::new(400.0, 300.0, 1.0).expect("viewport")
}

fn node(slot: u32) -> NodeId {
    NodeId::mint(1, NodeRef::new(slot, 1).expect("a nonzero generation"))
}

fn classes(text: &'static str) -> Vec<StyleDeclaration> {
    zenui::style::parse_class_literal(text).unwrap_or_else(|errors| panic!("{text:?}: {errors:?}"))
}

fn size(width: f32, height: f32) -> Vec<StyleDeclaration> {
    vec![
        StyleDeclaration::inline(Property::Width, StyleValue::Length(px(width))),
        StyleDeclaration::inline(Property::Height, StyleValue::Length(px(height))),
    ]
}

fn semantics(label: &'static str) -> SnapshotSemantics {
    SnapshotSemantics::default().with_label(label)
}

#[allow(clippy::too_many_arguments)]
fn element(
    slot: u32,
    tag: &'static str,
    label: &'static str,
    class: &'static str,
    mut inline_styles: Vec<StyleDeclaration>,
    attrs: Vec<SnapshotAttr>,
    children: Vec<SnapshotNode>,
) -> SnapshotNode {
    let mut styles = classes(class);
    styles.append(&mut inline_styles);
    SnapshotNode::Element(SnapshotElement::new(
        node(slot),
        tag,
        attrs,
        StyleList::from_vec(styles),
        None,
        semantics(label),
        children,
    ))
}

fn view(
    slot: u32,
    class: &'static str,
    width: f32,
    height: f32,
    children: Vec<SnapshotNode>,
) -> SnapshotNode {
    element(
        slot,
        "view",
        "",
        class,
        size(width, height),
        Vec::new(),
        children,
    )
}

fn page(children: Vec<SnapshotNode>) -> SnapshotNode {
    view(1, "", 400.0, 300.0, children)
}

fn overlay(slot: u32, open: bool, children: Vec<SnapshotNode>) -> SnapshotNode {
    element(
        slot,
        "overlay",
        "overlay",
        "transition-fast",
        Vec::new(),
        vec![SnapshotAttr::new("open", SnapshotValue::Bool(open))],
        children,
    )
}

fn snapshot(revision: u64, roots: Vec<SnapshotNode>) -> PresentationSnapshot {
    PresentationSnapshot::new(roots, None, Appearance::Light, Vec::new(), revision)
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

fn theme() -> Theme {
    Theme::light()
}

fn color(token: ColorToken) -> [u8; 4] {
    theme()
        .color(token)
        .expect("builtin theme covers every color")
}

fn literal(value: Option<Color>) -> [u8; 4] {
    match value {
        Some(Color::Literal(color)) => color,
        other => panic!("expected a resolved literal color, found {other:?}"),
    }
}

fn easing() -> CubicBezier {
    theme()
        .motion_easing(MotionEasingToken::Standard)
        .expect("the builtin theme covers the easing token")
}

fn lerp_color(from: [u8; 4], to: [u8; 4], progress: f32) -> [u8; 4] {
    let channel = |from: u8, to: u8| {
        (f32::from(from) + (f32::from(to) - f32::from(from)) * progress)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    [
        channel(from[0], to[0]),
        channel(from[1], to[1]),
        channel(from[2], to[2]),
        channel(from[3], to[3]),
    ]
}

fn background(scene: &Scene, slot: u32) -> [u8; 4] {
    literal(
        scene
            .node(node(slot))
            .unwrap_or_else(|| panic!("no element for slot {slot}"))
            .resolved_style()
            .background(),
    )
}

fn opacity(scene: &Scene, slot: u32) -> f32 {
    scene
        .node(node(slot))
        .unwrap_or_else(|| panic!("no element for slot {slot}"))
        .resolved_style()
        .opacity()
}

#[test]
fn paint_transitions_interpolate_deterministically_and_finish_at_the_target() {
    let snapshot = snapshot(
        1,
        vec![page(vec![view(
            2,
            "transition-fast bg-accent hover:bg-danger",
            100.0,
            40.0,
            Vec::new(),
        )])],
    );
    let mut cache = SceneCache::new();
    let base = SceneEnv::default();
    let start = build(&mut cache, &snapshot, &base);
    assert!(!start.is_animating(), "the first build has no transition");
    assert_eq!(start.frame_delay(), None);
    assert_eq!(background(&start, 2), color(ColorToken::Primary));
    let rect = start.node(node(2)).expect("target").rect();
    let clip = start.node(node(2)).expect("target").clip();

    // 目标变化发生在 t=30；t=80 时进度是 50/100。
    cache.advance(Duration::from_millis(30));
    let hovered = base.clone().with_hovered(Some(node(2)));
    let changed = build(&mut cache, &snapshot, &hovered);
    assert!(changed.is_animating());
    assert_eq!(
        background(&changed, 2),
        color(ColorToken::Primary),
        "a transition starts from the current value"
    );
    assert_eq!(changed.frame_delay(), Some(MOTION_FRAME_INTERVAL));

    cache.advance(Duration::from_millis(50));
    let middle = build(&mut cache, &snapshot, &hovered);
    let expected = lerp_color(
        color(ColorToken::Primary),
        color(ColorToken::Destructive),
        easing().sample(0.5),
    );
    assert_eq!(background(&middle, 2), expected);
    assert!(middle.is_animating());
    assert_eq!(
        middle.node(node(2)).expect("target").rect(),
        rect,
        "the animated color never moves geometry"
    );
    assert_eq!(middle.node(node(2)).expect("target").clip(), clip);
    assert!(
        middle.frame_delay().expect("active transition") <= MOTION_FRAME_INTERVAL,
        "the delay never exceeds one frame"
    );

    cache.advance(Duration::from_millis(60));
    let finished = build(&mut cache, &snapshot, &hovered);
    assert_eq!(background(&finished, 2), color(ColorToken::Destructive));
    assert!(!finished.is_animating(), "the transition completed");
    assert_eq!(finished.frame_delay(), None);
}

#[test]
fn interrupting_and_reversing_a_transition_starts_from_the_current_frame() {
    let first = snapshot(
        1,
        vec![page(vec![view(
            2,
            "transition-fast bg-accent hover:bg-danger",
            100.0,
            40.0,
            Vec::new(),
        )])],
    );
    let second = snapshot(
        2,
        vec![page(vec![view(
            2,
            "transition-fast bg-accent hover:bg-control",
            100.0,
            40.0,
            Vec::new(),
        )])],
    );
    let mut cache = SceneCache::new();
    let base = SceneEnv::default();
    build(&mut cache, &first, &base);
    cache.advance(Duration::from_millis(30));
    let hovered = base.clone().with_hovered(Some(node(2)));
    build(&mut cache, &first, &hovered);
    cache.advance(Duration::from_millis(50));
    let middle = build(&mut cache, &first, &hovered);
    let current = background(&middle, 2);

    // 中途换到第三个目标：新轨迹从当前帧继续，不回到起点。
    let interrupted = build(&mut cache, &second, &hovered);
    assert_eq!(
        background(&interrupted, 2),
        current,
        "the new transition starts from the interpolated frame"
    );
    assert!(interrupted.is_animating());
    cache.advance(Duration::from_millis(100));
    let settled = build(&mut cache, &second, &hovered);
    assert_eq!(background(&settled, 2), color(ColorToken::Muted));
    assert!(!settled.is_animating());

    // 反向过渡同样从当前帧出发。
    let reversed = build(&mut cache, &second, &base);
    assert_eq!(background(&reversed, 2), color(ColorToken::Muted));
    cache.advance(Duration::from_millis(100));
    let home = build(&mut cache, &second, &base);
    assert_eq!(background(&home, 2), color(ColorToken::Primary));
    assert!(!home.is_animating());
}

#[test]
fn zero_duration_reduced_motion_and_high_contrast_skip_intermediate_frames() {
    for modifier in ["", "with_reduced_motion", "with_high_contrast"] {
        let snapshot = snapshot(
            1,
            vec![page(vec![view(
                2,
                "transition-fast bg-accent hover:bg-danger",
                100.0,
                40.0,
                Vec::new(),
            )])],
        );
        let mut cache = SceneCache::new();
        let base = match modifier {
            "" => SceneEnv::default(),
            "with_reduced_motion" => SceneEnv::default().with_reduced_motion(true),
            _ => SceneEnv::default().with_high_contrast(true),
        };
        build(&mut cache, &snapshot, &base);
        cache.advance(Duration::from_millis(30));
        let hovered = base.clone().with_hovered(Some(node(2)));
        let scene = build(&mut cache, &snapshot, &hovered);
        if modifier.is_empty() {
            assert_eq!(background(&scene, 2), color(ColorToken::Primary));
            assert!(scene.is_animating());
        } else {
            assert_eq!(
                background(&scene, 2),
                color(ColorToken::Destructive),
                "{modifier} jumps to the final value"
            );
            assert!(!scene.is_animating(), "{modifier} requests no frames");
            assert_eq!(scene.frame_delay(), None);
        }
    }

    // 零时长声明与减少动态一样直接完成。
    let snapshot = snapshot(
        1,
        vec![page(vec![view(
            2,
            "transition-none bg-accent hover:bg-danger",
            100.0,
            40.0,
            Vec::new(),
        )])],
    );
    let mut cache = SceneCache::new();
    let base = SceneEnv::default();
    build(&mut cache, &snapshot, &base);
    cache.advance(Duration::from_millis(20));
    let hovered = base.clone().with_hovered(Some(node(2)));
    let scene = build(&mut cache, &snapshot, &hovered);
    assert_eq!(background(&scene, 2), color(ColorToken::Destructive));
    assert!(!scene.is_animating());
}

#[test]
fn overlays_enter_with_a_transition_and_keep_stable_geometry() {
    let closed = snapshot(
        1,
        vec![page(vec![overlay(
            3,
            false,
            vec![view(4, "bg-accent", 120.0, 60.0, Vec::new())],
        )])],
    );
    let open = snapshot(
        2,
        vec![page(vec![overlay(
            3,
            true,
            vec![view(4, "bg-accent", 120.0, 60.0, Vec::new())],
        )])],
    );
    let mut cache = SceneCache::new();
    let env = SceneEnv::default();
    let before = build(&mut cache, &closed, &env);
    assert!(before.node(node(3)).is_none());
    assert!(!before.is_animating());
    assert!(before.entered_overlay_roots().is_empty());

    let entering = build(&mut cache, &open, &env);
    assert!(
        entering.entered_overlay_roots().is_empty(),
        "the enter phase is not finished on its first frame"
    );
    let root = entering.node(node(3)).expect("the opened overlay is live");
    assert!(
        entering.is_animating(),
        "the declared overlay transition runs"
    );
    assert!(
        (opacity(&entering, 3) - 0.0).abs() < 0.001,
        "the first enter frame is transparent"
    );
    let rect = root.rect();
    let final_bounds = root.paint_bounds();
    assert_eq!(
        entering.hit_test(Point::new(
            rect.x + rect.width / 2.0,
            rect.y + rect.height / 2.0
        )),
        Some(node(4)),
        "enter keeps the stable hit target of the subtree"
    );

    cache.advance(Duration::from_millis(50));
    let middle = build(&mut cache, &open, &env);
    assert_eq!(opacity(&middle, 3), easing().sample(0.5));
    assert_eq!(middle.node(node(3)).expect("overlay").rect(), rect);
    let tree = accessibility::build(&open, &middle, "window", true);
    let mid_el = middle.node(node(3)).expect("overlay");
    assert_eq!(
        tree.node(node(3)).expect("accessible overlay").rect(),
        mid_el.uia_bounds(),
        "UIA bounds follow the current-frame transformed visual bounds (ADR-0077)"
    );
    assert!(
        mid_el.uia_bounds().width < rect.width && mid_el.uia_bounds().height < rect.height,
        "mid-enter scale shrinks transformed UIA bounds inside final rect"
    );
    assert_ne!(
        mid_el.paint_bounds(),
        final_bounds,
        "the enter transform changes painted bounds"
    );

    cache.advance(Duration::from_millis(60));
    let done = build(&mut cache, &open, &env);
    assert!((opacity(&done, 3) - 1.0).abs() < 0.001);
    assert!(!done.is_animating());
    assert_eq!(done.frame_delay(), None);
    assert_eq!(done.node(node(3)).expect("overlay").rect(), rect);
    let done_tree = accessibility::build(&open, &done, "window", true);
    assert_eq!(
        done_tree.node(node(3)).expect("accessible overlay").rect(),
        rect,
        "settled overlay UIA bounds converge to final rect"
    );
    assert_eq!(
        done.entered_overlay_roots(),
        [node(3)],
        "the build after the last enter frame reports completion once"
    );
}

#[test]
fn overlays_fade_out_after_closing_then_unmount() {
    let open = snapshot(
        1,
        vec![page(vec![overlay(
            3,
            true,
            vec![view(4, "bg-accent", 120.0, 60.0, Vec::new())],
        )])],
    );
    let closed = snapshot(
        2,
        vec![page(vec![overlay(
            3,
            false,
            vec![view(4, "bg-accent", 120.0, 60.0, Vec::new())],
        )])],
    );
    let mut cache = SceneCache::new();
    let env = SceneEnv::default();
    let open_scene = build(&mut cache, &open, &env);
    assert!(
        !open_scene.is_animating(),
        "a first build shows an already-open overlay statically"
    );
    assert_eq!(
        open_scene.entered_overlay_roots(),
        [node(3)],
        "a statically presented overlay still reports enter completion"
    );
    assert!((opacity(&open_scene, 3) - 1.0).abs() < 0.001);
    let rect = open_scene.node(node(3)).expect("open overlay").rect();
    let center = Point::new(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0);

    let exiting = build(&mut cache, &closed, &env);
    assert!(
        exiting.node(node(3)).is_none(),
        "a closing overlay leaves the element list immediately"
    );
    assert_eq!(exiting.exiting_overlay_roots(), [node(3)]);
    assert!(exiting.is_animating());
    assert_ne!(
        exiting.hit_test(center),
        Some(node(3)),
        "exit paint records are not hit targets"
    );
    let tree = accessibility::build(&closed, &exiting, "window", true);
    assert!(
        tree.node(node(3)).is_none(),
        "a closing overlay leaves the accessibility tree immediately"
    );

    cache.advance(Duration::from_millis(50));
    let middle = build(&mut cache, &closed, &env);
    assert_eq!(middle.exiting_overlay_roots(), [node(3)]);
    assert!(middle.is_animating());

    cache.advance(Duration::from_millis(60));
    let unmounted = build(&mut cache, &closed, &env);
    assert!(unmounted.exiting_overlay_roots().is_empty());
    assert!(!unmounted.is_animating());
    assert_eq!(unmounted.frame_delay(), None);
    assert_eq!(
        unmounted.exited_overlay_roots(),
        [node(3)],
        "the build that drops the exit record reports completion once"
    );
}

#[test]
fn reopening_an_overlay_cancels_its_exit() {
    let open = snapshot(
        1,
        vec![page(vec![overlay(
            3,
            true,
            vec![view(4, "bg-accent", 120.0, 60.0, Vec::new())],
        )])],
    );
    let closed = snapshot(
        2,
        vec![page(vec![overlay(
            3,
            false,
            vec![view(4, "bg-accent", 120.0, 60.0, Vec::new())],
        )])],
    );
    let reopened = snapshot(
        3,
        vec![page(vec![overlay(
            3,
            true,
            vec![view(4, "bg-accent", 120.0, 60.0, Vec::new())],
        )])],
    );
    let mut cache = SceneCache::new();
    let env = SceneEnv::default();
    build(&mut cache, &open, &env);
    cache.advance(Duration::from_millis(30));
    let exiting = build(&mut cache, &closed, &env);
    assert_eq!(exiting.exiting_overlay_roots(), [node(3)]);

    cache.advance(Duration::from_millis(20));
    let scene = build(&mut cache, &reopened, &env);
    assert!(
        scene.exiting_overlay_roots().is_empty(),
        "the stale exit is dropped"
    );
    assert!(
        scene.exited_overlay_roots().is_empty(),
        "a cancelled exit is not reported as finished"
    );
    assert!(scene.node(node(3)).is_some(), "the overlay is live again");
    assert!(
        (opacity(&scene, 3) - 0.0).abs() < 0.001,
        "the reopened overlay restarts its enter transition"
    );
    assert!(scene.is_animating());
}

#[test]
fn reduced_motion_unmounts_overlays_without_enter_or_exit_frames() {
    let closed = snapshot(
        1,
        vec![page(vec![overlay(
            3,
            false,
            vec![view(4, "bg-accent", 120.0, 60.0, Vec::new())],
        )])],
    );
    let open = snapshot(
        2,
        vec![page(vec![overlay(
            3,
            true,
            vec![view(4, "bg-accent", 120.0, 60.0, Vec::new())],
        )])],
    );
    let mut cache = SceneCache::new();
    let env = SceneEnv::default().with_reduced_motion(true);
    build(&mut cache, &closed, &env);
    let entered = build(&mut cache, &open, &env);
    assert!(!entered.is_animating());
    assert!((opacity(&entered, 3) - 1.0).abs() < 0.001);
    assert_eq!(entered.entered_overlay_roots(), [node(3)]);

    let exited = build(&mut cache, &closed, &env);
    assert!(exited.exiting_overlay_roots().is_empty());
    assert!(!exited.is_animating());
    assert_eq!(exited.exited_overlay_roots(), [node(3)]);
}

#[test]
fn shadows_extend_paint_bounds_but_not_geometry_or_accessibility() {
    let shadowed = snapshot(
        1,
        vec![page(vec![view(
            2,
            "shadow-md bg-accent",
            100.0,
            40.0,
            Vec::new(),
        )])],
    );
    let plain = snapshot(
        1,
        vec![page(vec![view(2, "bg-accent", 100.0, 40.0, Vec::new())])],
    );
    let first = Scene::build_with(
        &shadowed,
        viewport(),
        &SceneEnv::default(),
        &InteractionPaths::default(),
    )
    .expect("shadowed scene");
    let second = Scene::build_with(
        &plain,
        viewport(),
        &SceneEnv::default(),
        &InteractionPaths::default(),
    )
    .expect("plain scene");
    let element = first.node(node(2)).expect("shadowed element");
    let shadow = element
        .resolved_style()
        .shadow()
        .expect("shadow-md resolves");
    let token = theme()
        .shadow(ShadowToken::Medium)
        .expect("the builtin theme covers the shadow token");
    assert_eq!(shadow.offset_x(), token.offset_x() as f32);
    assert_eq!(shadow.offset_y(), token.offset_y() as f32);
    assert_eq!(shadow.blur(), token.blur() as f32);
    assert_eq!(shadow.spread(), token.spread() as f32);
    assert_eq!(shadow.color(), color(token.color()));

    assert_eq!(
        element.rect(),
        second.node(node(2)).expect("plain").rect(),
        "a shadow never moves layout"
    );
    assert_eq!(element.clip(), second.node(node(2)).expect("plain").clip());
    assert!(
        element.paint_bounds().bottom() > element.rect().bottom(),
        "the shadow extends the painted bounds below the box"
    );
    let outside = Rect::new(
        element.rect().x + 4.0,
        element.rect().bottom() + 4.0,
        10.0,
        2.0,
    );
    assert!(first.node(node(2)).expect("element").paint_bounds().x <= outside.x);
    assert!(element.paint_bounds().bottom() >= outside.bottom());
    assert_ne!(
        first.hit_test(Point::new(outside.x + 2.0, outside.y + 1.0)),
        Some(node(2)),
        "the shadow is not hit-testable"
    );

    let tree = accessibility::build(&shadowed, &first, "window", true);
    let accessible = tree.node(node(2)).expect("the element is exposed");
    assert_eq!(accessible.rect(), element.rect());
}

#[test]
fn paint_transforms_move_pixels_but_not_geometry_or_hit() {
    let translated = snapshot(
        1,
        vec![page(vec![view(
            2,
            "translate-y-2 bg-accent",
            100.0,
            40.0,
            Vec::new(),
        )])],
    );
    let plain = snapshot(
        1,
        vec![page(vec![view(2, "bg-accent", 100.0, 40.0, Vec::new())])],
    );
    let scene = Scene::build_with(
        &translated,
        viewport(),
        &SceneEnv::default(),
        &InteractionPaths::default(),
    )
    .expect("translated scene");
    let element = scene.node(node(2)).expect("element");
    let baseline = Scene::build_with(
        &plain,
        viewport(),
        &SceneEnv::default(),
        &InteractionPaths::default(),
    )
    .expect("plain scene")
    .node(node(2))
    .expect("plain element")
    .rect();
    assert_eq!(element.rect(), baseline, "transform does not move layout");
    assert!((element.resolved_style().transform().translate_y() - 8.0).abs() < 0.01);
    assert!(
        (element.paint_bounds().y - (baseline.y + 8.0 - 1.0)).abs() < 0.5,
        "paint bounds follow the transform: {:?}",
        element.paint_bounds()
    );
    // ADR-0077：布局 `rect()` 不变，命中与 UIA 边界同步跟随 `translate-y-2`（+8px）变换。
    assert_ne!(
        scene.hit_test(Point::new(baseline.x + 10.0, baseline.y + 2.0)),
        Some(node(2)),
        "the vacated top strip is not hittable after translate-y-2"
    );
    assert_eq!(
        scene.hit_test(Point::new(baseline.x + 10.0, baseline.bottom() + 4.0)),
        Some(node(2)),
        "hit testing follows the translated pixels"
    );
    let tree = accessibility::build(&translated, &scene, "window", true);
    let expected_uia = Rect::new(
        baseline.x,
        baseline.y + 8.0,
        baseline.width,
        baseline.height,
    );
    assert_eq!(tree.node(node(2)).expect("accessible").rect(), expected_uia);
}

#[test]
fn transform_classes_follow_theme_transform_tokens() {
    let snapshot = snapshot(
        1,
        vec![page(vec![view(
            2,
            "translate-y-2 bg-accent",
            100.0,
            40.0,
            Vec::new(),
        )])],
    );
    let mut theme = Theme::light();
    theme
        .set(
            TokenId::Transform(TransformToken::TranslateY2),
            TokenValue::Transform(PaintTransform::translate(0.0, 20.0)),
        )
        .expect("a transform value fits a transform token");
    let scene = Scene::build_with(
        &snapshot,
        viewport(),
        &SceneEnv::default().with_theme(theme),
        &InteractionPaths::default(),
    )
    .expect("themed transform scene");
    let element = scene.node(node(2)).expect("element");
    assert!(
        (element.resolved_style().transform().translate_y() - 20.0).abs() < 0.01,
        "the class reads the overridden transform token"
    );
    assert_eq!(
        element.rect().height,
        40.0,
        "a transform token never changes layout"
    );
}

#[test]
fn nested_and_rotated_transforms_compose_over_stable_geometry() {
    let nested = snapshot(
        1,
        vec![page(vec![view(
            2,
            "translate-y-2",
            200.0,
            100.0,
            vec![view(3, "bg-accent", 100.0, 40.0, Vec::new())],
        )])],
    );
    let scene = Scene::build_with(
        &nested,
        viewport(),
        &SceneEnv::default(),
        &InteractionPaths::default(),
    )
    .expect("nested transform scene");
    let parent_rect = scene.node(node(2)).expect("parent").rect();
    let child = scene.node(node(3)).expect("child");
    let baseline = Scene::build_with(
        &snapshot(
            1,
            vec![page(vec![view(
                2,
                "",
                200.0,
                100.0,
                vec![view(3, "bg-accent", 100.0, 40.0, Vec::new())],
            )])],
        ),
        viewport(),
        &SceneEnv::default(),
        &InteractionPaths::default(),
    )
    .expect("plain scene");
    let child_rect = baseline.node(node(3)).expect("plain child").rect();
    assert_eq!(
        child.rect(),
        child_rect,
        "ancestor transform leaves layout alone"
    );
    assert_eq!(
        parent_rect,
        baseline.node(node(2)).expect("plain parent").rect()
    );
    assert!(
        (child.paint_bounds().y - (child_rect.y + 8.0 - 1.0)).abs() < 0.5,
        "the child inherits the ancestor paint transform: {:?}",
        child.paint_bounds()
    );

    let rotated = snapshot(
        1,
        vec![page(vec![view(
            2,
            "rotate-90 bg-accent",
            40.0,
            20.0,
            Vec::new(),
        )])],
    );
    let scene = Scene::build_with(
        &rotated,
        viewport(),
        &SceneEnv::default(),
        &InteractionPaths::default(),
    )
    .expect("rotated scene");
    let element = scene.node(node(2)).expect("rotated element");
    assert_eq!(element.rect().width, 40.0);
    assert_eq!(element.rect().height, 20.0);
    // 记录范围比边框盒四周各多一个逻辑像素的抗锯齿余量；转过 90° 后
    // 宽高互换。
    assert!(
        (element.paint_bounds().width - 22.0).abs() < 1.0
            && (element.paint_bounds().height - 42.0).abs() < 1.0,
        "a quarter turn swaps the painted extents: {:?}",
        element.paint_bounds()
    );
}

#[test]
fn animated_transform_and_shadow_changes_damage_their_visual_bounds() {
    let snapshot = snapshot(
        1,
        vec![page(vec![view(
            2,
            "transition-fast bg-accent shadow-sm hover:translate-y-2 hover:shadow-lg",
            100.0,
            40.0,
            Vec::new(),
        )])],
    );
    let mut cache = SceneCache::new();
    let base = SceneEnv::default();
    let first = build(&mut cache, &snapshot, &base);
    let mut paint = PaintCache::new();
    paint.prepare(&first);
    paint.commit();
    let first_bounds = first.node(node(2)).expect("element").paint_bounds();

    cache.advance(Duration::from_millis(30));
    let hovered = base.clone().with_hovered(Some(node(2)));
    let changed = build(&mut cache, &snapshot, &hovered);
    paint.prepare(&changed);
    paint.commit();

    cache.advance(Duration::from_millis(50));
    let middle = build(&mut cache, &snapshot, &hovered);
    let stats = paint.prepare(&middle);
    assert!(
        !stats.damage().is_empty(),
        "an animated frame damages pixels"
    );
    assert!(
        stats.damage().intersects(first_bounds),
        "the previous painted bounds are repaired"
    );
    let current = middle.node(node(2)).expect("element").paint_bounds();
    assert!(
        stats.damage().intersects(current),
        "the current painted bounds are repaired"
    );
    assert!(
        current.y < first_bounds.y || current.height > first_bounds.height,
        "the hover target moved and grew the shadow"
    );
    paint.commit();

    cache.advance(Duration::from_millis(100));
    let done = build(&mut cache, &snapshot, &hovered);
    paint.prepare(&done);
    paint.commit();
    assert!(!done.is_animating());
    let done_bounds = done.node(node(2)).expect("element").paint_bounds();

    // 反向过渡：移出悬停后阴影与位移一起收回，旧范围与新范围都要重绘。
    cache.advance(Duration::from_millis(30));
    let leaving = build(&mut cache, &snapshot, &base);
    let stats = paint.prepare(&leaving);
    let leaving_bounds = leaving.node(node(2)).expect("element").paint_bounds();
    assert!(stats.damage().intersects(done_bounds));
    assert!(stats.damage().intersects(leaving_bounds));
    paint.commit();
    cache.advance(Duration::from_millis(100));
    let home = build(&mut cache, &snapshot, &base);
    paint.prepare(&home);
    paint.commit();
    assert!(!home.is_animating());

    // 空闲构建不产生记录重建，也不请求下一帧。
    let idle = build(&mut cache, &snapshot, &base);
    let stats = paint.prepare(&idle);
    assert!(stats.damage().is_empty(), "idle frames have no damage");
    assert_eq!(stats.elements_rebuilt(), 0);
    assert_eq!(idle.frame_delay(), None);

    // 设备丢失只丢弃已应用记录；下一次准备是整客户区回退，动画状态不变。
    paint.invalidate();
    let stats = paint.prepare(&idle);
    assert!(stats.full_rebuild());
    assert!(
        stats
            .damage()
            .intersects(idle.node(node(2)).expect("element").paint_bounds())
    );
    assert!(!idle.is_animating());
}

#[test]
fn clipped_animated_elements_damage_only_inside_the_stable_clip() {
    let snapshot = snapshot(
        1,
        vec![page(vec![view(
            2,
            "overflow-hidden",
            100.0,
            40.0,
            vec![view(
                3,
                "transition-fast bg-accent hover:translate-y-2",
                90.0,
                20.0,
                Vec::new(),
            )],
        )])],
    );
    let mut cache = SceneCache::new();
    let env = SceneEnv::default();
    let first = build(&mut cache, &snapshot, &env);
    let clip = first.node(node(3)).expect("child").clip();
    let mut paint = PaintCache::new();
    paint.prepare(&first);
    paint.commit();

    cache.advance(Duration::from_millis(10));
    let hovered = env.clone().with_hovered(Some(node(3)));
    build(&mut cache, &snapshot, &hovered);
    cache.advance(Duration::from_millis(50));
    let scene = build(&mut cache, &snapshot, &hovered);
    let stats = paint.prepare(&scene);
    assert!(!stats.damage().is_empty());
    assert_eq!(
        scene.node(node(3)).expect("child").clip(),
        clip,
        "the clip stays in stable scene coordinates"
    );
    for rect in stats.damage().rects() {
        assert!(
            rect.x >= clip.x - 0.001
                && rect.y >= clip.y - 0.001
                && rect.right() <= clip.right() + 0.001
                && rect.bottom() <= clip.bottom() + 0.001,
            "damage {rect:?} stays inside the stable clip {clip:?}"
        );
    }
}

#[test]
fn scroll_geometry_is_untouched_by_paint_transforms() {
    let snapshot = snapshot(
        1,
        vec![page(vec![view(
            2,
            "relative overflow-y-scroll translate-y-2",
            200.0,
            50.0,
            vec![element(
                3,
                "view",
                "",
                "absolute left-0 top-0",
                size(100.0, 400.0),
                Vec::new(),
                Vec::new(),
            )],
        )])],
    );
    let scene = Scene::build_with(
        &snapshot,
        viewport(),
        &SceneEnv::default(),
        &InteractionPaths::default(),
    )
    .expect("scrollable scene");
    let container = scene
        .scroll_container(Some(node(2)))
        .expect("the container stays scrollable");
    assert_eq!(container.max_offset().y(), 350);
    assert_eq!(
        scene.scroll_chain_at(Point::new(20.0, 20.0)),
        vec![Some(node(2)), None]
    );
}

/// 一个窗口框架内的贴边面板；`slide` 是面板的 `slide-from` 值。
fn sheet_frame(open: bool, slide: &str) -> SnapshotNode {
    element(
        3,
        "overlay",
        "frame",
        "relative transition-fast",
        Vec::new(),
        vec![
            SnapshotAttr::new("frame", SnapshotValue::Text(String::from("window"))),
            SnapshotAttr::new("open", SnapshotValue::Bool(open)),
        ],
        vec![
            element(
                5,
                "view",
                "backdrop",
                "absolute inset-0",
                Vec::new(),
                Vec::new(),
                Vec::new(),
            ),
            element(
                4,
                "view",
                "panel",
                "absolute top-0 bottom-0 right-0",
                size(100.0, 300.0),
                vec![SnapshotAttr::new(
                    "slide-from",
                    SnapshotValue::Text(String::from(slide)),
                )],
                Vec::new(),
            ),
        ],
    )
}

#[test]
fn slide_from_translates_the_marked_panel_only_during_the_overlay_enter() {
    let closed = snapshot(1, vec![page(vec![sheet_frame(false, "end")])]);
    let open = snapshot(2, vec![page(vec![sheet_frame(true, "end")])]);
    let mut cache = SceneCache::new();
    let env = SceneEnv::default();
    build(&mut cache, &closed, &env);

    let entering = build(&mut cache, &open, &env);
    let panel = entering.node(node(4)).expect("the entering panel");
    let rect = panel.rect();
    assert_eq!(rect, Rect::new(300.0, 0.0, 100.0, 300.0));
    assert!(
        entering.is_animating(),
        "the declared frame transition runs"
    );
    assert!(
        (panel.paint_bounds().x - 399.0).abs() < 1.5,
        "the slide starts fully outside the panel's final right edge: {:?}",
        panel.paint_bounds()
    );
    assert!(
        (panel.paint_bounds().width - (rect.width + 2.0)).abs() < 0.5,
        "the slide is a translation, not a resize"
    );
    // ADR-0077：进场淡入落在 overlay 根的单一组级 `EffectNode` 上，不再把透明度逐个乘到子节点。
    let frame = entering.node(node(3)).expect("the entering overlay root");
    assert!(
        frame.resolved_style().opacity() < 0.001,
        "the overlay root fades in as a single group opacity layer"
    );
    assert!(
        (panel.resolved_style().opacity() - 1.0).abs() < 0.001,
        "child panel keeps its own opacity=1.0 inside the root opacity group"
    );
    let backdrop = entering.node(node(5)).expect("the backdrop");
    let backdrop_bounds = backdrop.paint_bounds();
    assert!(
        (backdrop_bounds.x + 1.0).abs() < 0.5
            && (backdrop_bounds.y + 1.0).abs() < 0.5
            && (backdrop_bounds.width - 402.0).abs() < 0.5
            && (backdrop_bounds.height - 302.0).abs() < 0.5,
        "the backdrop does not slide: {backdrop_bounds:?}"
    );
    assert!(
        (backdrop.resolved_style().opacity() - 1.0).abs() < 0.001,
        "child backdrop keeps its own opacity=1.0 inside the root opacity group"
    );

    cache.advance(Duration::from_millis(50));
    let middle = build(&mut cache, &open, &env);
    let panel = middle.node(node(4)).expect("the sliding panel");
    assert_eq!(panel.rect(), rect, "hit geometry stays stable");
    assert!(
        panel.paint_bounds().x > rect.x + 10.0,
        "the panel is still sliding in at the midpoint: {:?}",
        panel.paint_bounds()
    );

    cache.advance(Duration::from_millis(70));
    let done = build(&mut cache, &open, &env);
    let panel = done.node(node(4)).expect("the settled panel");
    assert_eq!(panel.rect(), rect);
    assert!(
        (panel.paint_bounds().x - (rect.x - 1.0)).abs() < 0.5
            && (panel.paint_bounds().width - (rect.width + 2.0)).abs() < 0.5,
        "the settled panel paints on its final rect: {:?}",
        panel.paint_bounds()
    );
    assert!((panel.resolved_style().opacity() - 1.0).abs() < 0.001);
    assert!(!done.is_animating());
}

#[test]
fn slide_from_resolves_logical_edges_against_the_environment_direction() {
    let closed = snapshot(1, vec![page(vec![sheet_frame(false, "start")])]);
    let open = snapshot(2, vec![page(vec![sheet_frame(true, "start")])]);
    let mut cache = SceneCache::new();
    let env = SceneEnv::default().with_direction(zenui::style::Direction::Rtl);
    build(&mut cache, &closed, &env);
    let entering = build(&mut cache, &open, &env);
    let panel = entering.node(node(4)).expect("the entering panel");
    assert_eq!(
        panel.rect().x,
        300.0,
        "the panel is on the physical right in RTL"
    );
    assert!(
        (panel.paint_bounds().x - 399.0).abs() < 1.5,
        "logical start slides in from the RTL start edge: {:?}",
        panel.paint_bounds()
    );
}

#[test]
fn reduced_motion_skips_the_slide_and_presents_the_final_rect() {
    let closed = snapshot(1, vec![page(vec![sheet_frame(false, "end")])]);
    let open = snapshot(2, vec![page(vec![sheet_frame(true, "end")])]);
    let mut cache = SceneCache::new();
    let env = SceneEnv::default().with_reduced_motion(true);
    build(&mut cache, &closed, &env);
    let scene = build(&mut cache, &open, &env);
    let panel = scene.node(node(4)).expect("the panel");
    assert_eq!(panel.rect(), Rect::new(300.0, 0.0, 100.0, 300.0));
    assert!(
        (panel.paint_bounds().x - 299.0).abs() < 0.5
            && (panel.paint_bounds().width - 102.0).abs() < 0.5,
        "reduced motion paints the final rect with the damage margin: {:?}",
        panel.paint_bounds()
    );
    assert!(!scene.is_animating());
}

#[test]
fn slide_from_rejects_unknown_edges() {
    let snapshot = snapshot(
        1,
        vec![page(vec![element(
            2,
            "view",
            "bad slide",
            "",
            size(10.0, 10.0),
            vec![SnapshotAttr::new(
                "slide-from",
                SnapshotValue::Text(String::from("diagonal")),
            )],
            Vec::new(),
        )])],
    );
    let error = Scene::build(&snapshot, viewport()).expect_err("an unknown slide edge");
    assert!(
        matches!(error, zenui_render::SceneError::InvalidAttributeValue { node, .. } if node == self::node(2)),
        "unexpected error: {error:?}"
    );
}
