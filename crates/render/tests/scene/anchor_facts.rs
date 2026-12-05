//! 验收：已提交场景的锚点可见性读数与序号（ADR-0064）。
//!
//! 读数只读取该帧的有效裁剪：viewport 与祖先滚动/浮层裁剪的交集。它区分
//! 几何被裁掉、关闭浮层子树隐藏与身份不存在三种情况，宿主据此构造锚点事实。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui::style::StyleList;
use zenui::style::parse_class_literal;
use zenui_presentation::{
    Appearance, NodeRef, PresentationSnapshot, SnapshotAttr, SnapshotElement, SnapshotValue,
};
use zenui_render::{
    AnchorVisibility, Direction, InteractionPaths, Rect, Scene, SceneEnv, ScrollOffset, Viewport,
};

fn viewport() -> Viewport {
    Viewport::new(600.0, 400.0, 1.0).expect("viewport")
}

fn node(slot: u32) -> NodeId {
    NodeId::mint(1, NodeRef::new(slot, 1).expect("a nonzero generation"))
}

fn semantics(label: &'static str) -> SnapshotSemantics {
    SnapshotSemantics::default().with_label(label)
}

fn classes(text: &'static str) -> Vec<StyleDeclaration> {
    parse_class_literal(text).unwrap_or_else(|errors| panic!("{text:?}: {errors:?}"))
}

fn width(value: f32) -> StyleDeclaration {
    StyleDeclaration::inline(Property::Width, StyleValue::Length(px(value)))
}

fn height(value: f32) -> StyleDeclaration {
    StyleDeclaration::inline(Property::Height, StyleValue::Length(px(value)))
}

fn points(property: Property, value: i32) -> StyleDeclaration {
    StyleDeclaration::inline(property, StyleValue::Points(value))
}

fn bool_attr(name: &'static str, value: bool) -> SnapshotAttr {
    SnapshotAttr::new(name, SnapshotValue::Bool(value))
}

fn element(
    slot: u32,
    tag: &'static str,
    label: &'static str,
    class: &'static str,
    inline_styles: Vec<StyleDeclaration>,
    attrs: Vec<SnapshotAttr>,
    children: Vec<SnapshotNode>,
) -> SnapshotNode {
    let mut styles = classes(class);
    styles.extend(inline_styles);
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

fn page(children: Vec<SnapshotNode>) -> SnapshotNode {
    element(
        1,
        "view",
        "page",
        "flex-col",
        Vec::new(),
        Vec::new(),
        children,
    )
}

fn scroll_box(
    slot: u32,
    width_value: f32,
    height_value: f32,
    children: Vec<SnapshotNode>,
) -> SnapshotNode {
    element(
        slot,
        "view",
        "scroll box",
        "absolute left-0 top-0 overflow-y-auto overflow-x-hidden",
        vec![width(width_value), height(height_value)],
        Vec::new(),
        children,
    )
}

fn abs_child(slot: u32, left: i32, top: i32, width_value: f32, height_value: f32) -> SnapshotNode {
    element(
        slot,
        "view",
        "anchor",
        "absolute",
        vec![
            points(Property::InsetLeft, left),
            points(Property::InsetTop, top),
            width(width_value),
            height(height_value),
        ],
        Vec::new(),
        Vec::new(),
    )
}

fn overlay(slot: u32, open: bool, children: Vec<SnapshotNode>) -> SnapshotNode {
    element(
        slot,
        "overlay",
        "overlay",
        "",
        vec![width(100.0), height(100.0)],
        vec![bool_attr("open", open)],
        children,
    )
}

fn snapshot(roots: Vec<SnapshotNode>) -> PresentationSnapshot {
    PresentationSnapshot::new(roots, None, Appearance::Light, Vec::new(), 1)
}

fn build(snapshot: &PresentationSnapshot) -> Scene {
    Scene::build(snapshot, viewport()).expect("scene")
}

fn build_scrolled(snapshot: &PresentationSnapshot, container: NodeId, offset: (i32, i32)) -> Scene {
    let env = SceneEnv::default()
        .with_direction(Direction::Ltr)
        .with_scroll_offsets(vec![(container, ScrollOffset::new(offset.0, offset.1))]);
    Scene::build_with(snapshot, viewport(), &env, &InteractionPaths::default()).expect("scene")
}

fn visibility(scene: &Scene, slot: u32) -> AnchorVisibility {
    scene.anchor_visibility(node(slot))
}

#[test]
fn ancestor_scroll_clip_not_the_viewport_decides_visibility() {
    // 锚点仍在 600x400 viewport 内（y = 300..350），但滚动容器只有 200 高。
    let snapshot = snapshot(vec![page(vec![scroll_box(
        10,
        300.0,
        200.0,
        vec![abs_child(11, 0, 300, 50.0, 50.0)],
    )])]);
    let scene = build(&snapshot);
    let anchor = scene.node(node(11)).expect("the anchor is laid out");
    assert_eq!(anchor.rect(), Rect::new(0.0, 300.0, 50.0, 50.0));
    assert_eq!(
        anchor.clip(),
        Rect::new(0.0, 0.0, 300.0, 200.0),
        "the effective clip is the scroll container, not the viewport"
    );
    assert_eq!(
        visibility(&scene, 11),
        AnchorVisibility::Clipped,
        "a viewport-only predicate would wrongly report this anchor visible"
    );

    let scrolled = build_scrolled(&snapshot, node(10), (0, 110));
    let moved = scrolled.node(node(11)).expect("the anchor after scrolling");
    assert_eq!(
        visibility(&scrolled, 11),
        AnchorVisibility::Visible,
        "scrolling the container down brings the anchor into its clip: rect {:?} clip {:?}",
        moved.rect(),
        moved.clip()
    );
}

#[test]
fn a_partially_clipped_anchor_is_visible() {
    let partially_clipped = snapshot(vec![page(vec![scroll_box(
        10,
        300.0,
        200.0,
        vec![abs_child(11, 0, 180, 50.0, 50.0)],
    )])]);
    let scene = build(&partially_clipped);
    assert_eq!(
        scene.node(node(11)).expect("anchor").rect(),
        Rect::new(0.0, 180.0, 50.0, 50.0)
    );
    assert_eq!(
        visibility(&scene, 11),
        AnchorVisibility::Visible,
        "positive overlap on both axes is visible"
    );

    let outside = snapshot(vec![page(vec![scroll_box(
        10,
        300.0,
        200.0,
        vec![abs_child(11, 0, 200, 50.0, 50.0)],
    )])]);
    let scene = build(&outside);
    assert_eq!(
        visibility(&scene, 11),
        AnchorVisibility::Clipped,
        "touching the clip edge without overlap is not visible"
    );
}

#[test]
fn a_zero_size_anchor_uses_the_point_rule() {
    let inside = snapshot(vec![page(vec![scroll_box(
        10,
        300.0,
        200.0,
        vec![abs_child(11, 0, 200, 0.0, 0.0)],
    )])]);
    let scene = build(&inside);
    assert_eq!(
        visibility(&scene, 11),
        AnchorVisibility::Visible,
        "a point on the inclusive clip edge is visible"
    );

    let outside = snapshot(vec![page(vec![scroll_box(
        10,
        300.0,
        200.0,
        vec![abs_child(11, 0, 201, 0.0, 0.0)],
    )])]);
    let scene = build(&outside);
    assert_eq!(
        visibility(&scene, 11),
        AnchorVisibility::Clipped,
        "a point beyond the clip edge is not visible"
    );
}

#[test]
fn a_closed_overlay_subtree_reports_hidden_and_an_absent_node_reports_missing() {
    let closed = snapshot(vec![page(vec![overlay(
        20,
        false,
        vec![abs_child(21, 0, 0, 50.0, 50.0)],
    )])]);
    let scene = build(&closed);
    assert_eq!(
        visibility(&scene, 20),
        AnchorVisibility::Hidden,
        "the closed overlay root stays in the committed snapshot"
    );
    assert_eq!(
        visibility(&scene, 21),
        AnchorVisibility::Hidden,
        "descendants of a closed overlay are hidden, not missing"
    );
    assert_eq!(
        visibility(&scene, 99),
        AnchorVisibility::Missing,
        "an identity absent from the snapshot is missing"
    );

    let open = snapshot(vec![page(vec![overlay(
        20,
        true,
        vec![abs_child(21, 0, 0, 50.0, 50.0)],
    )])]);
    let scene = build(&open);
    let anchor = scene
        .node(node(21))
        .expect("the open overlay lays out its child");
    assert_eq!(
        visibility(&scene, 21),
        AnchorVisibility::Visible,
        "an open overlay lays its subtree out: rect {:?} clip {:?}",
        anchor.rect(),
        anchor.clip()
    );
}

#[test]
fn scene_sequence_grows_with_every_successful_build() {
    let snapshot = snapshot(vec![page(Vec::new())]);
    let first = build(&snapshot);
    let second = build(&snapshot);
    assert!(
        second.sequence() > first.sequence(),
        "the host uses the sequence to reject stale anchor readings"
    );
}
