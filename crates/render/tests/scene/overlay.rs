#![allow(unused_braces)]

//! 验收：overlay intrinsic 的锚点放置、翻转/shift/clamp、max-height、嵌套栈
//! 与 UIA/hit/damage 一致性。
//!
//! 每个用例用手工快照构造页面与 overlay，断言最终矩形、`ResolvedPlacement`
//! 字段、绘制/命中顺序、辅助功能边界与 damage。放置只读取逻辑几何；
//! viewport scale 不改变任何断言。

use zenui::prelude::*;
use zenui::style::vocabulary::{AttrKey, PlacementAlign, PlacementSide};
use zenui_presentation::{
    NodeRef, PresentationDelta, PresentationSnapshot, SnapshotAttr, SnapshotElement, SnapshotNode,
    SnapshotSemantics, SnapshotText, SnapshotValue,
};
use zenui_render::{
    InteractionPaths, PaintCache, Point, Rect, Scene, SceneCache, SceneEnv, SceneError, SceneLayer,
    Viewport, accessibility,
};

use crate::tw_fixture;

fn viewport() -> Viewport {
    Viewport::new(400.0, 300.0, 1.0).expect("viewport")
}

fn scaled_viewport(scale: f32) -> Viewport {
    Viewport::new(400.0, 300.0, scale).expect("viewport")
}

fn node(slot: u32) -> NodeId {
    NodeId::mint(1, NodeRef::new(slot, 1).expect("a nonzero generation"))
}

fn width(value: f32) -> String {
    format!("width: {value}px")
}

fn height(value: f32) -> String {
    format!("height: {value}px")
}

fn padding_left(value: f32) -> String {
    format!("padding-left: {value}px")
}

fn padding_right(value: f32) -> String {
    format!("padding-right: {value}px")
}

fn text_attr(name: &'static str, value: &str) -> SnapshotAttr {
    SnapshotAttr::new(name, SnapshotValue::Text(value.to_owned()))
}

fn bool_attr(name: &'static str, value: bool) -> SnapshotAttr {
    SnapshotAttr::new(name, SnapshotValue::Bool(value))
}

fn semantics(label: &'static str) -> SnapshotSemantics {
    SnapshotSemantics::default().with_label(label)
}

fn element(
    slot: u32,
    tag: &'static str,
    label: &'static str,
    class: &'static str,
    inline_styles: Vec<String>,
    attrs: Vec<SnapshotAttr>,
    children: Vec<SnapshotNode>,
) -> SnapshotNode {
    SnapshotNode::Element(
        SnapshotElement::new(node(slot), tag, attrs, None, semantics(label), children)
            .with_style_set(tw_fixture::style_set(class))
            .with_inline_decls(tw_fixture::join_css(&inline_styles)),
    )
}

fn boxed(
    slot: u32,
    label: &'static str,
    class: &'static str,
    w: f32,
    h: f32,
    children: Vec<SnapshotNode>,
) -> SnapshotNode {
    element(
        slot,
        "view",
        label,
        class,
        vec![width(w), height(h)],
        Vec::new(),
        children,
    )
}

fn panel(slot: u32, width: f32, height: f32) -> SnapshotNode {
    boxed(slot, "panel", "", width, height, Vec::new())
}

/// 一个带锚点关系的 overlay；`anchor` 是触发元素槽位，`attrs` 是放置键。
fn overlay(
    slot: u32,
    anchor: Option<u32>,
    attrs: Vec<SnapshotAttr>,
    children: Vec<SnapshotNode>,
) -> SnapshotNode {
    let mut semantics = semantics("overlay");
    if let Some(anchor) = anchor {
        semantics.apply_relation_node(AttrKey::Anchor, node(anchor));
    }
    let element = SnapshotElement::new(node(slot), "overlay", attrs, None, semantics, children);
    SnapshotNode::Element(element)
}

fn placement_attrs(side: &str, align: &str, offset: f32) -> Vec<SnapshotAttr> {
    vec![
        text_attr("side", side),
        text_attr("align", align),
        text_attr("offset", &format!("{offset}")),
    ]
}

/// 页面：带左内边距与可选 spacer 的 wrapper，含一个 trigger。
fn page(
    slot: u32,
    label: &'static str,
    wrapper_styles: Vec<String>,
    children: Vec<SnapshotNode>,
) -> SnapshotNode {
    element(
        1,
        "view",
        "wrapper",
        "relative",
        {
            let mut styles = vec![width(400.0), height(300.0)];
            styles.extend(wrapper_styles);
            styles
        },
        Vec::new(),
        vec![boxed(slot, label, "", 100.0, 30.0, Vec::new())]
            .into_iter()
            .chain(children)
            .collect(),
    )
}

fn snapshot(roots: Vec<SnapshotNode>) -> PresentationSnapshot {
    snapshot_rev(1, roots)
}

fn snapshot_rev(revision: u64, roots: Vec<SnapshotNode>) -> PresentationSnapshot {
    PresentationSnapshot::new(roots, None, Appearance::Light, Vec::new(), revision)
}

fn text_node(slot: u32, value: &str) -> SnapshotNode {
    SnapshotNode::Text(SnapshotText::new(
        node(slot).presentation_key(),
        value.to_owned(),
    ))
}

fn build(snapshot: &PresentationSnapshot) -> Scene {
    Scene::build(snapshot, viewport()).expect("scene")
}

fn build_env(snapshot: &PresentationSnapshot, env: SceneEnv) -> Scene {
    Scene::build_with(snapshot, viewport(), &env, &InteractionPaths::default()).expect("scene")
}

fn build_scaled(snapshot: &PresentationSnapshot, scale: f32) -> Scene {
    Scene::build(snapshot, scaled_viewport(scale)).expect("scene")
}

fn rect_of(scene: &Scene, slot: u32) -> Rect {
    scene
        .node(node(slot))
        .unwrap_or_else(|| panic!("no scene element for slot {slot}"))
        .rect()
}

fn placement_of(scene: &Scene, slot: u32) -> zenui_render::ResolvedPlacement {
    scene
        .placement(node(slot))
        .unwrap_or_else(|| panic!("slot {slot} has no resolved placement"))
}

fn hit_slot(scene: &Scene, point: Point) -> Option<u32> {
    scene.hit_test(point).map(|id| id.slot())
}

fn paint_slots(scene: &Scene) -> Vec<u32> {
    scene
        .elements()
        .iter()
        .map(|element| element.id().slot())
        .collect()
}

fn layer_of(scene: &Scene, slot: u32) -> SceneLayer {
    scene
        .node(node(slot))
        .unwrap_or_else(|| panic!("no scene element for slot {slot}"))
        .layer()
}

#[test]
fn an_anchored_overlay_places_below_the_trigger_and_paints_above_content() {
    let snapshot = snapshot(vec![page(
        2,
        "trigger",
        Vec::new(),
        vec![overlay(
            3,
            Some(2),
            placement_attrs("bottom", "start", 4.0),
            vec![panel(4, 120.0, 80.0)],
        )],
    )]);
    let scene = build(&snapshot);
    let anchor = rect_of(&scene, 2);
    let overlay = rect_of(&scene, 3);
    assert_eq!(
        overlay,
        Rect::new(anchor.x.max(8.0), anchor.bottom() + 4.0, 120.0, 80.0),
        "start alignment shifts inside the safe margin"
    );
    let placement = placement_of(&scene, 3);
    assert_eq!(placement.side(), PlacementSide::Bottom);
    assert_eq!(placement.align(), PlacementAlign::Start);
    assert_eq!(placement.anchor_rect(), Some(anchor));
    assert_eq!(placement.transform_origin(), Point::new(0.0, 0.0));
    assert!(placement.anchor_visible());
    assert!(!placement.flipped());
    assert!(
        placement.clamped(),
        "start alignment is shifted to the safe margin"
    );
    assert_eq!(placement.available_width(), 384.0);
    assert_eq!(
        placement.available_height(),
        300.0 - 8.0 - (anchor.bottom() + 4.0)
    );

    assert_eq!(layer_of(&scene, 3), SceneLayer::Overlay);
    assert_eq!(layer_of(&scene, 4), SceneLayer::Overlay);
    assert_eq!(layer_of(&scene, 2), SceneLayer::Content);
    // overlay 层后绘制、先命中；页面 trigger 仍可命中。
    assert_eq!(hit_slot(&scene, Point::new(10.0, 10.0)), Some(2));
    assert_eq!(
        hit_slot(&scene, Point::new(10.0, anchor.bottom() + 10.0)),
        Some(4),
        "the panel inside the overlay is hit before its root"
    );
    // UIA 使用同一份最终矩形，并保持快照逻辑父子关系。
    let tree = accessibility::build(&snapshot, &scene, "window", true);
    let accessible_overlay = tree.node(node(3)).expect("the overlay is accessible");
    assert_eq!(accessible_overlay.rect(), overlay);
    assert_eq!(
        accessible_overlay.control_type(),
        accessibility::ControlType::Group
    );
    let wrapper_index = tree
        .iter()
        .position(|accessible| accessible.node_id() == Some(node(1)))
        .expect("wrapper index");
    assert_eq!(accessible_overlay.parent_index(), Some(wrapper_index));
    let accessible_panel = tree.node(node(4)).expect("the panel is accessible");
    assert_eq!(
        accessible_panel.parent_index(),
        Some(
            tree.iter()
                .position(|accessible| accessible.node_id() == Some(node(3)))
                .expect("overlay index")
        )
    );
}

/// 页面包含 100 点左内边距与 100 点 spacer，触发元素落在 `(100, 100)`。
fn centered_trigger(overlay: SnapshotNode) -> SnapshotNode {
    element(
        1,
        "view",
        "wrapper",
        "relative",
        vec![width(400.0), height(300.0), padding_left(100.0)],
        Vec::new(),
        vec![
            boxed(6, "spacer", "", 100.0, 100.0, Vec::new()),
            boxed(2, "trigger", "", 100.0, 30.0, Vec::new()),
            overlay,
        ],
    )
}

#[test]
fn every_side_and_alignment_places_against_the_anchor() {
    let sides = ["top", "bottom", "left", "right"];
    let aligns = ["start", "center", "end"];
    for side in sides {
        for align in aligns {
            let overlay = overlay(
                3,
                Some(2),
                placement_attrs(side, align, 6.0),
                vec![panel(4, 60.0, 40.0)],
            );
            let scene = build(&snapshot(vec![centered_trigger(overlay)]));
            let anchor = rect_of(&scene, 2);
            assert_eq!(anchor, Rect::new(100.0, 100.0, 100.0, 30.0));
            let rect = rect_of(&scene, 3);
            let placement = placement_of(&scene, 3);
            match side {
                "top" => {
                    assert_eq!(rect.y, anchor.y - 6.0 - 40.0, "{side} {align} y");
                    assert_eq!(placement.side(), PlacementSide::Top);
                    assert_eq!(
                        placement.available_height(),
                        anchor.y - 6.0 - 8.0,
                        "{side} {align} available"
                    );
                    assert_eq!(placement.transform_origin().y, 40.0);
                }
                "bottom" => {
                    assert_eq!(rect.y, anchor.bottom() + 6.0, "{side} {align} y");
                    assert_eq!(placement.side(), PlacementSide::Bottom);
                    assert_eq!(
                        placement.available_height(),
                        300.0 - 8.0 - (anchor.bottom() + 6.0),
                        "{side} {align} available"
                    );
                    assert_eq!(placement.transform_origin().y, 0.0);
                }
                "left" => {
                    assert_eq!(rect.x, anchor.x - 6.0 - 60.0, "{side} {align} x");
                    assert_eq!(placement.side(), PlacementSide::Left);
                    assert_eq!(
                        placement.available_width(),
                        anchor.x - 6.0 - 8.0,
                        "{side} {align} available"
                    );
                    assert_eq!(placement.transform_origin().x, 60.0);
                }
                "right" => {
                    assert_eq!(rect.x, anchor.right() + 6.0, "{side} {align} x");
                    assert_eq!(placement.side(), PlacementSide::Right);
                    assert_eq!(
                        placement.available_width(),
                        400.0 - 8.0 - (anchor.right() + 6.0),
                        "{side} {align} available"
                    );
                    assert_eq!(placement.transform_origin().x, 0.0);
                }
                other => panic!("unexpected side {other}"),
            }
            let expected_align = match align {
                "start" => PlacementAlign::Start,
                "center" => PlacementAlign::Center,
                "end" => PlacementAlign::End,
                other => panic!("unexpected align {other}"),
            };
            assert_eq!(placement.align(), expected_align);
            if side == "top" || side == "bottom" {
                let expected_x = match expected_align {
                    PlacementAlign::Start => anchor.x,
                    PlacementAlign::Center => anchor.x + 50.0 - 30.0,
                    PlacementAlign::End => anchor.right() - 60.0,
                };
                assert_eq!(rect.x, expected_x, "{side} {align} cross axis");
                assert_eq!(rect.width, 60.0);
                assert_eq!(rect.height, 40.0);
            } else {
                let expected_y = match expected_align {
                    PlacementAlign::Start => anchor.y,
                    PlacementAlign::Center => anchor.y + 15.0 - 20.0,
                    PlacementAlign::End => anchor.bottom() - 40.0,
                };
                assert_eq!(rect.y, expected_y, "{side} {align} cross axis");
                assert_eq!(rect.width, 60.0);
                assert_eq!(rect.height, 40.0);
            }
        }
    }
}

#[test]
fn an_overlay_flips_to_the_side_with_more_space() {
    // 触发元素贴近底边：首选 bottom 只剩 4 点，翻到 top。
    let snapshot = snapshot(vec![element(
        1,
        "view",
        "wrapper",
        "relative",
        vec![width(400.0), height(300.0)],
        Vec::new(),
        vec![
            boxed(6, "spacer", "", 100.0, 250.0, Vec::new()),
            boxed(2, "trigger", "", 100.0, 30.0, Vec::new()),
            overlay(
                3,
                Some(2),
                placement_attrs("bottom", "start", 4.0),
                vec![panel(4, 60.0, 40.0)],
            ),
        ],
    )]);
    let scene = build(&snapshot);
    let anchor = rect_of(&scene, 2);
    let rect = rect_of(&scene, 3);
    let placement = placement_of(&scene, 3);
    assert_eq!(placement.side(), PlacementSide::Top);
    assert!(placement.flipped());
    assert_eq!(rect.y, anchor.y - 4.0 - 40.0);
    assert_eq!(rect.x, anchor.x.max(8.0));
    assert_eq!(placement.available_height(), anchor.y - 4.0 - 8.0);
}

#[test]
fn a_cross_axis_overflow_shifts_inside_the_safe_margin() {
    // 触发元素在右侧：start 对齐会让 overlay 越过右边距，沿 x 轴 shift。
    let snapshot = snapshot(vec![element(
        1,
        "view",
        "wrapper",
        "relative flex flex-col",
        vec![width(400.0), height(300.0)],
        Vec::new(),
        vec![
            boxed(2, "trigger", "self-end", 100.0, 30.0, Vec::new()),
            overlay(
                3,
                Some(2),
                placement_attrs("bottom", "start", 0.0),
                vec![panel(4, 120.0, 80.0)],
            ),
        ],
    )]);
    let scene = build(&snapshot);
    let anchor = rect_of(&scene, 2);
    assert_eq!(
        anchor.x, 300.0,
        "self-end puts the trigger at the right edge"
    );
    let rect = rect_of(&scene, 3);
    assert_eq!(rect.x, 400.0 - 8.0 - 120.0);
    assert_eq!(rect.y, anchor.bottom());
    let placement = placement_of(&scene, 3);
    assert_eq!(placement.side(), PlacementSide::Bottom);
    assert!(placement.clamped());
    assert!(!placement.flipped());
}

#[test]
fn max_height_clamps_to_the_side_and_limits_hit_testing() {
    // 内容 400 点高、viewport 只有 300：主轴夹到该侧可用空间。
    let snapshot = snapshot(vec![page(
        2,
        "trigger",
        Vec::new(),
        vec![overlay(
            3,
            Some(2),
            placement_attrs("bottom", "start", 0.0),
            vec![panel(4, 50.0, 400.0)],
        )],
    )]);
    let scene = build(&snapshot);
    let anchor = rect_of(&scene, 2);
    let rect = rect_of(&scene, 3);
    let placement = placement_of(&scene, 3);
    let available = 300.0 - 8.0 - anchor.bottom();
    assert_eq!(placement.side(), PlacementSide::Bottom);
    assert_eq!(rect.height, available);
    assert_eq!(rect.y, anchor.bottom());
    assert!(placement.clamped());
    assert_eq!(placement.available_height(), available);
    assert_eq!(
        rect.bottom(),
        300.0 - 8.0,
        "the clamped overlay ends at the safe margin"
    );
    // 内容与最终矩形相交的部分仍参与绘制；命中按最终矩形裁剪，矩形之外
    // 不再命中内容；声明 overflow 后由 overlay 自己的滚动容器接管溢出。
    assert!(
        scene
            .visible_elements()
            .any(|element| element.id() == node(4)),
        "the overflowing panel still intersects the visible clip"
    );
    let below = Point::new(rect.x + 10.0, rect.bottom() + 4.0);
    assert!(below.y < 300.0);
    assert_eq!(hit_slot(&scene, below), Some(1));
    assert_eq!(
        hit_slot(&scene, Point::new(rect.x + 10.0, rect.bottom() - 4.0)),
        Some(4)
    );
}

#[test]
fn a_virtual_anchor_uses_window_logical_coordinates() {
    let point_attrs = vec![
        text_attr("side", "bottom"),
        text_attr("align", "center"),
        text_attr("offset", "5"),
        text_attr("anchor-x", "200"),
        text_attr("anchor-y", "100"),
    ];
    let anchored = snapshot(vec![page(
        2,
        "trigger",
        Vec::new(),
        vec![overlay(3, None, point_attrs, vec![panel(4, 60.0, 40.0)])],
    )]);
    let scene = build(&anchored);
    let rect = rect_of(&scene, 3);
    assert_eq!(rect, Rect::new(170.0, 105.0, 60.0, 40.0));
    let placement = placement_of(&scene, 3);
    assert_eq!(
        placement.anchor_rect(),
        Some(Rect::new(200.0, 100.0, 0.0, 0.0))
    );
    assert!(placement.anchor_visible());
    assert_eq!(placement.side(), PlacementSide::Bottom);
    assert_eq!(placement.align(), PlacementAlign::Center);

    // 点滚出 viewport 时锚点不可见；overlay 仍夹在安全边距内。
    let offscreen = vec![
        text_attr("side", "bottom"),
        text_attr("anchor-x", "200"),
        text_attr("anchor-y", "340"),
    ];
    let offscreen = snapshot(vec![page(
        2,
        "trigger",
        Vec::new(),
        vec![overlay(3, None, offscreen, vec![panel(4, 60.0, 40.0)])],
    )]);
    let scene = build(&offscreen);
    let placement = placement_of(&scene, 3);
    assert!(!placement.anchor_visible());
    assert!(placement.flipped());
    assert!(placement.clamped());
    let rect = rect_of(&scene, 3);
    assert_eq!(rect.y, 300.0 - 8.0 - 40.0);
    assert!(rect.bottom() <= 300.0 - 8.0);
}

#[test]
fn a_window_frame_fills_the_viewport_and_centers_its_content() {
    let attrs = vec![text_attr("frame", "window")];
    let snapshot = snapshot(vec![page(
        2,
        "trigger",
        Vec::new(),
        vec![element(
            3,
            "overlay",
            "frame",
            "flex flex-col items-center justify-center",
            Vec::new(),
            attrs,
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
                    "relative",
                    vec![width(120.0), height(80.0)],
                    Vec::new(),
                    Vec::new(),
                ),
            ],
        )],
    )]);
    let scene = build(&snapshot);
    assert_eq!(rect_of(&scene, 3), Rect::new(0.0, 0.0, 400.0, 300.0));
    assert_eq!(rect_of(&scene, 5), Rect::new(0.0, 0.0, 400.0, 300.0));
    assert_eq!(rect_of(&scene, 4), Rect::new(140.0, 110.0, 120.0, 80.0));
    assert_eq!(
        scene.node(node(3)).expect("frame").clip(),
        Rect::new(0.0, 0.0, 400.0, 300.0)
    );
    let placement = placement_of(&scene, 3);
    assert_eq!(placement.anchor_rect(), None);
    assert_eq!(placement.available_width(), 400.0);
    assert_eq!(placement.available_height(), 300.0);
    assert_eq!(placement.transform_origin(), Point::new(200.0, 150.0));
    assert!(placement.anchor_visible());
    assert!(!placement.flipped());
    assert!(!placement.clamped());
    assert_eq!(layer_of(&scene, 3), SceneLayer::Overlay);
    assert_eq!(layer_of(&scene, 5), SceneLayer::Overlay);
    assert_eq!(hit_slot(&scene, Point::new(10.0, 10.0)), Some(5));
    assert_eq!(hit_slot(&scene, Point::new(200.0, 150.0)), Some(4));
}

#[test]
fn a_window_frame_rejects_anchor_and_side_placement_keys() {
    let frame_error = |attrs: Vec<SnapshotAttr>| {
        let snapshot = snapshot(vec![page(
            2,
            "trigger",
            Vec::new(),
            vec![element(
                3,
                "overlay",
                "frame",
                "items-center justify-center",
                Vec::new(),
                attrs,
                vec![panel(4, 10.0, 10.0)],
            )],
        )]);
        Scene::build(&snapshot, viewport()).expect_err("invalid window frame")
    };
    for attrs in [
        vec![text_attr("frame", "window"), text_attr("side", "top")],
        vec![text_attr("frame", "window"), text_attr("align", "center")],
        vec![text_attr("frame", "window"), text_attr("offset", "4")],
        vec![text_attr("frame", "window"), text_attr("collision", "none")],
        vec![
            text_attr("frame", "window"),
            text_attr("anchor-x", "10"),
            text_attr("anchor-y", "10"),
        ],
        vec![text_attr("frame", "diagonal")],
    ] {
        let error = frame_error(attrs);
        assert!(
            matches!(error, SceneError::InvalidPlacement { node, .. } if node == self::node(3)),
            "unexpected error: {error:?}"
        );
    }

    // 带锚点关系的 overlay 不能声明窗口框架。
    let mut semantics = semantics("frame");
    semantics.apply_relation_node(AttrKey::Anchor, node(2));
    let snapshot = snapshot(vec![page(
        2,
        "trigger",
        Vec::new(),
        vec![SnapshotNode::Element(tw_fixture::element(
            node(3),
            "overlay",
            "items-center justify-center",
            "",
            vec![text_attr("frame", "window")],
            None,
            semantics,
            vec![panel(4, 10.0, 10.0)],
        ))],
    )]);
    let error = Scene::build(&snapshot, viewport()).expect_err("a frame with an anchor");
    assert!(
        matches!(error, SceneError::InvalidPlacement { node, .. } if node == self::node(3)),
        "unexpected error: {error:?}"
    );
}

#[test]
fn an_overlay_follows_its_anchor_across_scroll_and_reports_visibility() {
    let snapshot = snapshot(vec![element(
        1,
        "view",
        "wrapper",
        "relative",
        vec![width(400.0), height(600.0)],
        Vec::new(),
        vec![
            boxed(2, "trigger", "", 100.0, 30.0, Vec::new()),
            overlay(
                3,
                Some(2),
                placement_attrs("bottom", "start", 4.0),
                vec![panel(4, 60.0, 40.0)],
            ),
        ],
    )]);
    let top = build(&snapshot);
    let scrolled = build_env(&snapshot, SceneEnv::default().with_scroll_offset(20));
    assert_eq!(scrolled.scroll_offset(), 20);
    let top_anchor = rect_of(&top, 2);
    let scrolled_anchor = rect_of(&scrolled, 2);
    assert_eq!(scrolled_anchor.y, top_anchor.y - 20.0);
    assert_eq!(rect_of(&scrolled, 3).y, rect_of(&top, 3).y - 20.0);
    assert!(placement_of(&scrolled, 3).anchor_visible());

    let hidden = build_env(&snapshot, SceneEnv::default().with_scroll_offset(100_000));
    assert_eq!(hidden.scroll_offset(), hidden.max_scroll_offset());
    let placement = placement_of(&hidden, 3);
    assert!(!placement.anchor_visible(), "the anchor scrolled away");
    let rect = rect_of(&hidden, 3);
    assert_eq!(rect.y, 8.0, "the overlay stays inside the safe margin");
    assert!(placement.clamped());
}

#[test]
fn nested_overlays_stack_in_logical_order_and_keep_parentage() {
    let snapshot = snapshot(vec![page(
        2,
        "trigger",
        Vec::new(),
        vec![overlay(
            3,
            Some(2),
            placement_attrs("bottom", "start", 2.0),
            vec![
                boxed(4, "inner-trigger", "", 50.0, 20.0, Vec::new()),
                overlay(
                    5,
                    Some(4),
                    placement_attrs("right", "start", 2.0),
                    vec![panel(6, 40.0, 25.0)],
                ),
            ],
        )],
    )]);
    let scene = build(&snapshot);
    let outer = rect_of(&scene, 3);
    let inner_anchor = rect_of(&scene, 4);
    let inner = rect_of(&scene, 5);
    assert_eq!(outer.width, 50.0);
    assert_eq!(inner_anchor, Rect::new(outer.x, outer.y, 50.0, 20.0));
    assert_eq!(
        inner,
        Rect::new(inner_anchor.right() + 2.0, inner_anchor.y, 40.0, 25.0)
    );
    assert_eq!(placement_of(&scene, 5).side(), PlacementSide::Right);
    assert_eq!(
        paint_slots(&scene)
            .into_iter()
            .filter(|slot| [3, 4, 5, 6].contains(slot))
            .collect::<Vec<_>>(),
        vec![3, 4, 5, 6],
        "the nested overlay is emitted after its parent"
    );
    assert_eq!(
        hit_slot(&scene, Point::new(inner.x + 2.0, inner.y + 2.0)),
        Some(6),
        "the innermost panel is hit first"
    );
    let tree = accessibility::build(&snapshot, &scene, "window", true);
    let index_of = |slot: u32| {
        tree.iter()
            .position(|accessible| accessible.node_id() == Some(node(slot)))
            .unwrap_or_else(|| panic!("slot {slot} is not accessible"))
    };
    assert_eq!(
        tree.node(node(5)).expect("inner overlay").parent_index(),
        Some(index_of(3))
    );
    assert_eq!(
        tree.node(node(6)).expect("inner panel").parent_index(),
        Some(index_of(5))
    );
    assert_eq!(
        tree.node(node(4)).expect("inner trigger").parent_index(),
        Some(index_of(3))
    );
}

#[test]
fn a_closed_overlay_does_not_enter_paint_hit_or_accessibility() {
    let mut attrs = placement_attrs("bottom", "start", 0.0);
    attrs.push(bool_attr("open", false));
    let closed = snapshot(vec![page(
        2,
        "trigger",
        Vec::new(),
        vec![overlay(3, Some(2), attrs, vec![panel(4, 60.0, 40.0)])],
    )]);
    let scene = build(&closed);
    assert!(scene.node(node(3)).is_none());
    assert!(scene.node(node(4)).is_none());
    assert!(scene.placement(node(3)).is_none());
    assert_eq!(
        hit_slot(&scene, Point::new(10.0, 40.0)),
        Some(1),
        "the closed overlay contributes no hit target"
    );
    let tree = accessibility::build(&closed, &scene, "window", true);
    assert!(tree.node(node(3)).is_none());
    assert!(tree.node(node(4)).is_none());

    // 显式 open = true 与缺省相同。
    let mut open = placement_attrs("bottom", "start", 0.0);
    open.push(bool_attr("open", true));
    let snapshot = snapshot(vec![page(
        2,
        "trigger",
        Vec::new(),
        vec![overlay(3, Some(2), open, vec![panel(4, 60.0, 40.0)])],
    )]);
    let scene = build(&snapshot);
    assert!(scene.node(node(3)).is_some());
}

#[test]
fn invalid_placement_inputs_fail_explicitly() {
    let scene_error = |overlay: SnapshotNode| {
        let snapshot = snapshot(vec![page(2, "trigger", Vec::new(), vec![overlay])]);
        Scene::build(&snapshot, viewport()).expect_err("invalid overlay placement")
    };
    let error = scene_error(overlay(
        3,
        Some(2),
        vec![text_attr("side", "diagonal")],
        vec![panel(4, 10.0, 10.0)],
    ));
    assert!(
        matches!(error, SceneError::InvalidPlacement { node, .. } if node == self::node(3)),
        "unexpected error: {error:?}"
    );

    let error = scene_error(overlay(
        3,
        None,
        vec![text_attr("anchor-x", "10")],
        vec![panel(4, 10.0, 10.0)],
    ));
    assert!(
        matches!(error, SceneError::InvalidPlacement { node, .. } if node == self::node(3)),
        "an unpaired virtual coordinate is rejected: {error:?}"
    );

    let error = scene_error(overlay(
        3,
        Some(2),
        vec![text_attr("anchor-x", "10"), text_attr("anchor-y", "10")],
        vec![panel(4, 10.0, 10.0)],
    ));
    assert!(
        matches!(error, SceneError::InvalidPlacement { node, .. } if node == self::node(3)),
        "a relation and a virtual point are mutually exclusive: {error:?}"
    );

    let error = scene_error(overlay(
        3,
        Some(999),
        placement_attrs("bottom", "start", 0.0),
        vec![panel(4, 10.0, 10.0)],
    ));
    assert!(
        matches!(error, SceneError::MissingAnchor { node, anchor } if node == self::node(3) && anchor == self::node(999)),
        "unexpected error: {error:?}"
    );

    // 放置键只属于 overlay；其他 intrinsic 上的同名属性仍是显式错误。
    for name in ["side", "frame"] {
        let attrs = vec![text_attr(name, "top")];
        let snapshot = snapshot(vec![element(
            1,
            "view",
            "wrapper",
            "relative",
            vec![width(400.0), height(300.0)],
            attrs,
            Vec::new(),
        )]);
        let error = Scene::build(&snapshot, viewport()).expect_err("a placement key on a view");
        assert!(
            matches!(error, SceneError::UnsupportedAttribute { name: actual, .. } if actual == name),
            "unexpected error: {error:?}"
        );
    }
}

#[test]
fn moving_the_anchor_damages_the_old_and_new_overlay_rects() {
    let make = |revision: u64, spacer: f32| {
        snapshot_rev(
            revision,
            vec![element(
                1,
                "view",
                "wrapper",
                "relative",
                vec![width(400.0), height(300.0)],
                Vec::new(),
                vec![
                    boxed(6, "spacer", "", 100.0, spacer, Vec::new()),
                    boxed(2, "trigger", "", 100.0, 30.0, Vec::new()),
                    overlay(
                        3,
                        Some(2),
                        placement_attrs("bottom", "start", 0.0),
                        vec![panel(4, 60.0, 40.0)],
                    ),
                ],
            )],
        )
    };
    let before = make(1, 0.0);
    let after = make(2, 60.0);
    let mut cache = SceneCache::new();
    let mut paint = PaintCache::new();
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();
    let first = Scene::build_cached(&before, viewport(), &env, &paths, &mut cache)
        .expect("the first scene");
    let old_overlay = rect_of(&first, 3);
    let stats = paint.prepare(&first);
    assert!(stats.full_rebuild(), "the first frame falls back");
    paint.commit();

    let delta = PresentationDelta::between(&before, &after).expect("a continuous delta");
    let second =
        Scene::build_cached_with_delta(&after, Some(&delta), viewport(), &env, &paths, &mut cache)
            .expect("the second scene");
    let new_overlay = rect_of(&second, 3);
    assert_ne!(old_overlay, new_overlay);
    let stats = paint.prepare(&second);
    assert!(
        !stats.full_rebuild(),
        "the anchored overlay keeps the delta path"
    );
    for rect in [old_overlay, new_overlay] {
        let probe = Rect::new(rect.x + 2.0, rect.y + 2.0, 2.0, 2.0);
        assert!(
            stats.damage().intersects(probe),
            "damage covers {rect:?}: {:?}",
            stats.damage().rects()
        );
    }
    paint.commit();
    // 相同快照再次构建：overlay 记录不变，只有 overlay 重新测量，不产生画面 damage。
    let third =
        Scene::build_cached(&after, viewport(), &env, &paths, &mut cache).expect("the third scene");
    let stats = paint.prepare(&third);
    assert!(
        stats.damage().is_empty(),
        "unchanged overlay placement emits no damage: {:?}",
        stats.damage().rects()
    );
}

#[test]
fn overlay_geometry_is_logical_and_scale_invariant() {
    let snapshot = snapshot(vec![page(
        2,
        "trigger",
        Vec::new(),
        vec![overlay(
            3,
            Some(2),
            placement_attrs("bottom", "end", 4.0),
            vec![panel(4, 60.0, 40.0)],
        )],
    )]);
    let plain = build_scaled(&snapshot, 1.0);
    let scaled = build_scaled(&snapshot, 2.0);
    assert_eq!(rect_of(&plain, 3), rect_of(&scaled, 3));
    assert_eq!(placement_of(&plain, 3), placement_of(&scaled, 3));
    let scaled_overlay = rect_of(&scaled, 3);
    assert_eq!(
        hit_slot(
            &scaled,
            Point::new(scaled_overlay.x + 2.0, scaled_overlay.y + 2.0)
        ),
        Some(4)
    );
    assert_eq!(scaled.viewport().scale(), 2.0);
}

#[test]
fn text_scale_regrows_overlay_content_and_placement() {
    let snapshot = snapshot(vec![page(
        2,
        "trigger",
        Vec::new(),
        vec![overlay(
            3,
            Some(2),
            placement_attrs("bottom", "start", 0.0),
            vec![element(
                4,
                "text",
                "label",
                "",
                Vec::new(),
                Vec::new(),
                vec![text_node(5, "overlay label")],
            )],
        )],
    )]);
    let normal = build(&snapshot);
    let scaled = build_env(&snapshot, SceneEnv::default().with_text_scale_percent(150));
    let normal_rect = rect_of(&normal, 3);
    let scaled_rect = rect_of(&scaled, 3);
    assert!(
        scaled_rect.width > normal_rect.width,
        "150% text grows the measured overlay width: {normal_rect:?} -> {scaled_rect:?}"
    );
    assert!(scaled_rect.height > normal_rect.height);
    let placement = placement_of(&scaled, 3);
    assert_eq!(placement.side(), PlacementSide::Bottom);
    assert_eq!(placement.anchor_rect(), Some(rect_of(&scaled, 2)));
    assert_eq!(rect_of(&scaled, 3).y, rect_of(&scaled, 2).bottom());
}

#[test]
fn intrinsic_overlays_share_the_overlay_stack_with_promoted_roots() {
    let snapshot = snapshot(vec![element(
        1,
        "view",
        "wrapper",
        "relative",
        vec![width(400.0), height(300.0)],
        Vec::new(),
        vec![
            boxed(6, "trigger", "", 100.0, 30.0, Vec::new()),
            boxed(
                2,
                "promoted",
                "absolute top-0 left-0",
                100.0,
                100.0,
                Vec::new(),
            ),
            overlay(
                3,
                Some(6),
                placement_attrs("bottom", "start", 4.0),
                vec![panel(4, 80.0, 40.0)],
            ),
        ],
    )]);
    let scene = build_env(
        &snapshot,
        SceneEnv::default().with_overlay_roots(vec![node(2)]),
    );
    assert_eq!(
        paint_slots(&scene)
            .into_iter()
            .filter(|slot| [2, 3].contains(slot))
            .collect::<Vec<_>>(),
        vec![2, 3],
        "promoted roots and intrinsic overlays sort in one overlay stack"
    );
    assert_eq!(layer_of(&scene, 2), SceneLayer::Overlay);
    assert_eq!(layer_of(&scene, 3), SceneLayer::Overlay);
    assert_eq!(
        hit_slot(&scene, Point::new(10.0, rect_of(&scene, 3).y + 2.0)),
        Some(4),
        "the later intrinsic overlay sits above the promoted root"
    );
}

#[test]
fn the_collision_policy_can_keep_the_side_or_ignore_collisions() {
    let near_bottom = |collision: &str| {
        let snapshot = snapshot(vec![element(
            1,
            "view",
            "wrapper",
            "relative",
            vec![width(400.0), height(300.0)],
            Vec::new(),
            vec![
                boxed(6, "spacer", "", 100.0, 250.0, Vec::new()),
                boxed(2, "trigger", "", 100.0, 30.0, Vec::new()),
                overlay(
                    3,
                    Some(2),
                    vec![
                        text_attr("side", "bottom"),
                        text_attr("offset", "0"),
                        text_attr("collision", collision),
                    ],
                    vec![panel(4, 60.0, 40.0)],
                ),
            ],
        )]);
        build(&snapshot)
    };

    // clamp 保持首选边，把高度限制在该侧可用空间内。
    let clamped = near_bottom("clamp");
    let anchor = rect_of(&clamped, 2);
    let rect = rect_of(&clamped, 3);
    let placement = placement_of(&clamped, 3);
    assert_eq!(placement.side(), PlacementSide::Bottom);
    assert!(!placement.flipped());
    assert!(placement.clamped());
    assert_eq!(rect.y, anchor.bottom());
    assert_eq!(rect.height, 300.0 - 8.0 - anchor.bottom());

    // none 不做翻转或夹取：请求位置原样使用，允许越出视口。
    let ignored = near_bottom("none");
    let rect = rect_of(&ignored, 3);
    let placement = placement_of(&ignored, 3);
    assert_eq!(placement.side(), PlacementSide::Bottom);
    assert!(!placement.flipped());
    assert!(!placement.clamped());
    assert!(rect.bottom() > 300.0 - 8.0);
}

#[test]
fn an_unanchored_overlay_is_a_static_floating_panel() {
    let snapshot = snapshot(vec![page(
        2,
        "trigger",
        Vec::new(),
        vec![overlay(
            3,
            None,
            vec![text_attr("offset", "12")],
            vec![panel(4, 70.0, 30.0)],
        )],
    )]);
    let scene = build(&snapshot);
    assert_eq!(rect_of(&scene, 3), Rect::new(8.0, 8.0, 70.0, 30.0));
    let placement = placement_of(&scene, 3);
    assert_eq!(placement.anchor_rect(), None);
    assert!(placement.anchor_visible());
    assert!(!placement.flipped());
    assert_eq!(placement.available_width(), 384.0);
    assert_eq!(placement.available_height(), 284.0);
}

#[test]
fn declared_max_size_constrains_the_overlay_measurement() {
    let snapshot = snapshot(vec![page(
        2,
        "trigger",
        Vec::new(),
        vec![element(
            3,
            "overlay",
            "overlay",
            "max-w-12 max-h-8",
            Vec::new(),
            placement_attrs("bottom", "start", 0.0),
            vec![panel(4, 200.0, 200.0)],
        )],
    )]);
    let scene = build(&snapshot);
    let rect = rect_of(&scene, 3);
    assert_eq!(rect.width, 48.0, "max-w-12 caps the measured width");
    assert_eq!(rect.height, 32.0, "max-h-8 caps the measured height");
    assert_eq!(placement_of(&scene, 3).side(), PlacementSide::Bottom);
}

/// 虚拟锚点的 overlay；`panel` 宽高由调用方给出。
fn virtual_overlay(
    side: &str,
    align: &str,
    offset: f32,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
) -> SnapshotNode {
    let mut attrs = placement_attrs(side, align, offset);
    attrs.push(text_attr("anchor-x", &format!("{x}")));
    attrs.push(text_attr("anchor-y", &format!("{y}")));
    overlay(3, None, attrs, vec![panel(4, width, height)])
}

#[test]
fn an_arrow_sits_on_the_overlay_edge_facing_the_anchor_center() {
    for (side, expected_side, edge) in [
        ("bottom", PlacementSide::Bottom, "top"),
        ("top", PlacementSide::Top, "bottom"),
        ("right", PlacementSide::Right, "left"),
        ("left", PlacementSide::Left, "right"),
    ] {
        let snapshot = snapshot(vec![page(
            2,
            "trigger",
            Vec::new(),
            vec![virtual_overlay(
                side, "center", 0.0, 200.0, 150.0, 60.0, 40.0,
            )],
        )]);
        let scene = build(&snapshot);
        let rect = rect_of(&scene, 3);
        let arrow = scene
            .overlay_arrow(node(3), 10.0)
            .unwrap_or_else(|| panic!("{side} has an arrow"));
        assert_eq!(arrow.side(), expected_side);
        let center = arrow.center();
        match edge {
            "top" => {
                assert_eq!(center.y, rect.y);
                assert_eq!(center.x, 200.0, "the arrow aims at the virtual anchor");
            }
            "bottom" => {
                assert_eq!(center.y, rect.bottom());
                assert_eq!(center.x, 200.0);
            }
            "left" => {
                assert_eq!(center.x, rect.x);
                assert_eq!(center.y, 150.0);
            }
            "right" => {
                assert_eq!(center.x, rect.right());
                assert_eq!(center.y, 150.0);
            }
            other => panic!("unexpected edge {other}"),
        }
    }
}

#[test]
fn the_arrow_stays_on_the_overlay_edge_across_the_offset_gap() {
    let snapshot = snapshot(vec![page(
        2,
        "trigger",
        Vec::new(),
        vec![virtual_overlay(
            "bottom", "center", 6.0, 200.0, 150.0, 60.0, 40.0,
        )],
    )]);
    let scene = build(&snapshot);
    let rect = rect_of(&scene, 3);
    assert_eq!(
        rect.y, 156.0,
        "the offset separates the overlay from the anchor"
    );
    let arrow = scene.overlay_arrow(node(3), 10.0).expect("arrow");
    assert_eq!(arrow.center().y, rect.y);
    assert_eq!(arrow.center().x, 200.0);
}

#[test]
fn the_arrow_center_is_clamped_inside_a_shifted_overlay() {
    let snapshot = snapshot(vec![page(
        2,
        "trigger",
        Vec::new(),
        vec![virtual_overlay(
            "bottom", "center", 0.0, 10.0, 150.0, 60.0, 40.0,
        )],
    )]);
    let scene = build(&snapshot);
    let rect = rect_of(&scene, 3);
    assert_eq!(rect.x, 8.0, "the overlay is clamped to the safe margin");
    let arrow = scene.overlay_arrow(node(3), 10.0).expect("arrow");
    assert_eq!(
        arrow.center().x,
        rect.x + 5.0,
        "half the arrow width keeps the base inside the edge"
    );
    assert_eq!(arrow.center().y, rect.y);
}

#[test]
fn flipping_keeps_the_arrow_on_the_edge_that_faces_the_anchor() {
    let snapshot = snapshot(vec![page(
        2,
        "trigger",
        Vec::new(),
        vec![virtual_overlay(
            "bottom", "center", 0.0, 200.0, 290.0, 60.0, 40.0,
        )],
    )]);
    let scene = build(&snapshot);
    let placement = placement_of(&scene, 3);
    assert_eq!(placement.side(), PlacementSide::Top);
    assert!(placement.flipped());
    let rect = rect_of(&scene, 3);
    let arrow = scene.overlay_arrow(node(3), 10.0).expect("arrow");
    assert_eq!(arrow.side(), PlacementSide::Top);
    assert_eq!(arrow.center().y, rect.bottom());
    assert_eq!(arrow.center().x, 200.0);
}

#[test]
fn an_arrow_wider_than_the_overlay_uses_the_edge_midpoint() {
    let snapshot = snapshot(vec![page(
        2,
        "trigger",
        Vec::new(),
        vec![virtual_overlay(
            "bottom", "start", 0.0, 200.0, 150.0, 4.0, 4.0,
        )],
    )]);
    let scene = build(&snapshot);
    let rect = rect_of(&scene, 3);
    let arrow = scene.overlay_arrow(node(3), 20.0).expect("arrow");
    assert_eq!(arrow.center().x, rect.x + rect.width / 2.0);
    assert_eq!(arrow.center().y, rect.y);
}

#[test]
fn arrows_are_absent_without_a_visible_anchor_or_valid_size() {
    let unanchored = snapshot(vec![page(
        2,
        "trigger",
        Vec::new(),
        vec![overlay(
            3,
            None,
            placement_attrs("bottom", "start", 0.0),
            vec![panel(4, 60.0, 40.0)],
        )],
    )]);
    let scene = build(&unanchored);
    assert!(
        scene.overlay_arrow(node(3), 8.0).is_none(),
        "a static floating panel has no anchor and no arrow"
    );
    assert!(
        scene.overlay_arrow(node(2), 8.0).is_none(),
        "not an overlay"
    );

    let anchored = snapshot(vec![element(
        1,
        "view",
        "wrapper",
        "relative",
        vec![width(400.0), height(600.0)],
        Vec::new(),
        vec![
            boxed(2, "trigger", "", 100.0, 30.0, Vec::new()),
            overlay(
                3,
                Some(2),
                placement_attrs("bottom", "start", 0.0),
                vec![panel(4, 60.0, 40.0)],
            ),
        ],
    )]);
    let scrolled = build_env(&anchored, SceneEnv::default().with_scroll_offset(100_000));
    assert!(!placement_of(&scrolled, 3).anchor_visible());
    assert!(
        scrolled.overlay_arrow(node(3), 8.0).is_none(),
        "a hidden anchor has no arrow"
    );

    let visible = build(&anchored);
    assert!(visible.overlay_arrow(node(3), f32::NAN).is_none());
    assert!(visible.overlay_arrow(node(3), -1.0).is_none());
    assert!(visible.overlay_arrow(node(3), 0.0).is_some());
}

#[test]
fn a_hit_transparent_window_frame_leaves_page_content_hittable() {
    let frame = |hit_transparent: bool| {
        let mut attrs = vec![text_attr("frame", "window")];
        if hit_transparent {
            attrs.push(bool_attr("hit-transparent", true));
        }
        snapshot(vec![page(
            2,
            "trigger",
            Vec::new(),
            vec![
                element(
                    6,
                    "view",
                    "surface",
                    "",
                    vec![width(400.0), height(300.0)],
                    Vec::new(),
                    Vec::new(),
                ),
                element(
                    3,
                    "overlay",
                    "frame",
                    "relative",
                    Vec::new(),
                    attrs,
                    vec![element(
                        4,
                        "view",
                        "panel",
                        "absolute top-0 bottom-0 right-0",
                        vec![width(100.0), height(300.0)],
                        Vec::new(),
                        Vec::new(),
                    )],
                ),
            ],
        )])
    };
    let opaque = build(&frame(false));
    assert_eq!(
        hit_slot(&opaque, Point::new(50.0, 50.0)),
        Some(3),
        "the window frame is a hit target by default"
    );
    assert_eq!(hit_slot(&opaque, Point::new(350.0, 50.0)), Some(4));

    let transparent = build(&frame(true));
    assert_eq!(
        hit_slot(&transparent, Point::new(50.0, 50.0)),
        Some(6),
        "the transparent frame falls through to the page content"
    );
    assert_eq!(
        hit_slot(&transparent, Point::new(350.0, 50.0)),
        Some(4),
        "the panel subtree still hits"
    );
    assert!(
        transparent
            .node(node(3))
            .expect("the frame stays painted")
            .hit_transparent()
    );
}

#[test]
fn hit_transparent_requires_a_bool() {
    let snapshot = snapshot(vec![page(
        2,
        "trigger",
        Vec::new(),
        vec![element(
            3,
            "overlay",
            "frame",
            "relative",
            Vec::new(),
            vec![
                text_attr("frame", "window"),
                text_attr("hit-transparent", "yes"),
            ],
            vec![panel(4, 10.0, 10.0)],
        )],
    )]);
    let error = Scene::build(&snapshot, viewport()).expect_err("a text hit-transparent");
    assert!(
        matches!(
            error,
            SceneError::InvalidAttributeValue { node, name, .. }
                if node == self::node(3) && name == "hit-transparent"
        ),
        "unexpected error: {error:?}"
    );
}

#[test]
fn logical_sides_and_vertical_alignment_follow_rtl_direction() {
    use zenui::style::Direction;

    // 对称左右留白让锚点在 LTR 与 RTL 下都位于水平中心 (150..250)，两侧都有充足空间。
    let centered_symmetric = |ov: SnapshotNode| {
        element(
            1,
            "view",
            "wrapper",
            "relative",
            vec![
                width(400.0),
                height(300.0),
                padding_left(150.0),
                padding_right(150.0),
            ],
            Vec::new(),
            vec![
                boxed(6, "spacer", "", 100.0, 100.0, Vec::new()),
                boxed(2, "trigger", "", 100.0, 30.0, Vec::new()),
                ov,
            ],
        )
    };

    for (logical, ltr_side, rtl_side) in [
        ("start", PlacementSide::Left, PlacementSide::Right),
        ("inline-start", PlacementSide::Left, PlacementSide::Right),
        ("end", PlacementSide::Right, PlacementSide::Left),
        ("inline-end", PlacementSide::Right, PlacementSide::Left),
    ] {
        let snapshot = snapshot(vec![centered_symmetric(overlay(
            3,
            Some(2),
            placement_attrs(logical, "start", 6.0),
            vec![panel(4, 60.0, 40.0)],
        ))]);
        let ltr = build_env(
            &snapshot,
            SceneEnv::default().with_direction(Direction::Ltr),
        );
        let rtl = build_env(
            &snapshot,
            SceneEnv::default().with_direction(Direction::Rtl),
        );

        let anchor_ltr = rect_of(&ltr, 2);
        let rect_ltr = rect_of(&ltr, 3);
        assert_eq!(placement_of(&ltr, 3).side(), ltr_side, "{logical} LTR");
        if ltr_side == PlacementSide::Left {
            assert_eq!(rect_ltr.x, anchor_ltr.x - 6.0 - 60.0);
        } else {
            assert_eq!(rect_ltr.x, anchor_ltr.right() + 6.0);
        }

        let anchor_rtl = rect_of(&rtl, 2);
        let rect_rtl = rect_of(&rtl, 3);
        assert_eq!(placement_of(&rtl, 3).side(), rtl_side, "{logical} RTL");
        if rtl_side == PlacementSide::Right {
            assert_eq!(rect_rtl.x, anchor_rtl.right() + 6.0);
        } else {
            assert_eq!(rect_rtl.x, anchor_rtl.x - 6.0 - 60.0);
        }
    }

    // 竖直边的 start/end 对齐在 RTL 下跟随书写方向。
    let vertical = snapshot(vec![centered_symmetric(overlay(
        3,
        Some(2),
        placement_attrs("bottom", "start", 4.0),
        vec![panel(4, 60.0, 40.0)],
    ))]);
    let rtl_scene = build_env(
        &vertical,
        SceneEnv::default().with_direction(Direction::Rtl),
    );
    let anchor = rect_of(&rtl_scene, 2);
    let rect = rect_of(&rtl_scene, 3);
    assert_eq!(placement_of(&rtl_scene, 3).align(), PlacementAlign::Start);
    assert_eq!(rect.x, anchor.right() - 60.0);
}

#[test]
fn align_offset_collision_padding_and_arrow_padding_are_applied_and_validated() {
    let mut attrs = placement_attrs("bottom", "start", 4.0);
    attrs.push(text_attr("align-offset", "12"));
    attrs.push(text_attr("collision-padding", "20"));
    attrs.push(text_attr("arrow-padding", "14"));
    let snap = snapshot(vec![centered_trigger(overlay(
        3,
        Some(2),
        attrs,
        vec![panel(4, 60.0, 40.0)],
    ))]);
    let scene = build(&snap);
    let anchor = rect_of(&scene, 2);
    let rect = rect_of(&scene, 3);
    let placement = placement_of(&scene, 3);
    assert_eq!(rect.x, anchor.x + 12.0);
    assert_eq!(rect.y, anchor.bottom() + 4.0);
    assert_eq!(placement.available_width(), 400.0 - 40.0);
    assert_eq!(placement.arrow_padding(), 14.0);

    // 锚点靠近左端且浮层偏右：arrow-padding 把箭头夹在 [rect.x + 14 + size/2, ...]。
    let shifted_snap = snapshot(vec![virtual_overlay(
        "bottom", "start", 4.0, 20.0, 60.0, 120.0, 40.0,
    )]);
    let mut padded_attrs = placement_attrs("bottom", "start", 4.0);
    padded_attrs.push(text_attr("anchor-x", "20"));
    padded_attrs.push(text_attr("anchor-y", "60"));
    padded_attrs.push(text_attr("align-offset", "30"));
    padded_attrs.push(text_attr("arrow-padding", "14"));
    let padded_snap = snapshot(vec![element(
        1,
        "view",
        "root",
        "relative",
        vec![width(400.0), height(300.0)],
        Vec::new(),
        vec![overlay(3, None, padded_attrs, vec![panel(4, 120.0, 40.0)])],
    )]);
    let base_scene = build(&shifted_snap);
    let padded_scene = build(&padded_snap);
    let padded_rect = rect_of(&padded_scene, 3);
    let arrow = padded_scene
        .overlay_arrow(node(3), 10.0)
        .expect("padded arrow");
    assert_eq!(arrow.center().x, padded_rect.x + 14.0 + 5.0);
    assert!(base_scene.overlay_arrow(node(3), 10.0).is_some());

    // 负 collision-padding / arrow-padding 显式报错。
    for bad_key in ["collision-padding", "arrow-padding"] {
        let mut bad_attrs = placement_attrs("bottom", "start", 0.0);
        bad_attrs.push(text_attr(bad_key, "-2"));
        let bad = snapshot(vec![centered_trigger(overlay(
            3,
            Some(2),
            bad_attrs,
            vec![panel(4, 60.0, 40.0)],
        ))]);
        assert!(matches!(
            Scene::build(&bad, viewport()),
            Err(SceneError::InvalidPlacement { .. })
        ));
    }
}

#[test]
fn flip_only_switches_when_opposite_overflow_is_strictly_smaller() {
    // 视口高 300，安全边距 8：虚拟锚点在 y=150（上下可用空间均为 142），
    // 浮层高 200（两边溢出均为 58）：不翻转，保留请求的 bottom。
    let equal_overflow = snapshot(vec![virtual_overlay(
        "bottom", "start", 0.0, 200.0, 150.0, 80.0, 200.0,
    )]);
    let scene = build(&equal_overflow);
    let placement = placement_of(&scene, 3);
    assert_eq!(placement.side(), PlacementSide::Bottom);
    assert!(!placement.flipped());
}

#[test]
fn inside_anchor_fallback_places_overlay_inside_tall_anchor_when_neither_side_fits() {
    // 锚点几乎填满视口（y=10..290，高 280），浮层高 80：上下两侧均放不下且锚点高度 >= 80，
    // 回退到锚点内部且不把浮层压扁。
    let snap = snapshot(vec![element(
        1,
        "view",
        "root",
        "relative",
        vec![width(400.0), height(300.0)],
        Vec::new(),
        vec![
            boxed(5, "top-pad", "", 100.0, 10.0, Vec::new()),
            boxed(2, "canvas", "", 200.0, 280.0, Vec::new()),
            overlay(
                3,
                Some(2),
                placement_attrs("bottom", "start", 4.0),
                vec![panel(4, 100.0, 80.0)],
            ),
        ],
    )]);
    let scene = build(&snap);
    let anchor = rect_of(&scene, 2);
    let rect = rect_of(&scene, 3);
    let placement = placement_of(&scene, 3);
    assert!(placement.inside());
    assert!(placement.clamped());
    assert_eq!(rect.height, 80.0);
    assert!(rect.y >= anchor.y && rect.bottom() <= anchor.bottom());
    assert!(rect.y >= 8.0 && rect.bottom() <= 300.0 - 8.0);

    // `collision="clamp"` 不允许走 inside-anchor 回退，保持请求侧并仅在安全边距内夹紧。
    let mut clamp_attrs = placement_attrs("bottom", "start", 4.0);
    clamp_attrs.push(text_attr("collision", "clamp"));
    let clamp_snap = snapshot(vec![element(
        1,
        "view",
        "root",
        "relative",
        vec![width(400.0), height(300.0)],
        Vec::new(),
        vec![
            boxed(5, "top-pad", "", 100.0, 10.0, Vec::new()),
            boxed(2, "canvas", "", 200.0, 280.0, Vec::new()),
            overlay(3, Some(2), clamp_attrs, vec![panel(4, 100.0, 80.0)]),
        ],
    )]);
    let clamp_scene = build(&clamp_snap);
    let clamp_placement = placement_of(&clamp_scene, 3);
    assert!(!clamp_placement.inside());
    assert!(!clamp_placement.flipped());
    assert_eq!(clamp_placement.side(), PlacementSide::Bottom);
}

#[test]
fn cross_axis_shift_never_crosses_the_anchors_far_edge() {
    // 虚拟锚点位于视口左侧之外（x = -60, y = 40）：浮层宽 50，向视口内 shift
    // 时不能越过锚点右缘（x = -60），因此停在 -60 而不是跳进视口 x = 8。
    let left_offscreen = snapshot(vec![virtual_overlay(
        "bottom", "start", 4.0, -60.0, 40.0, 50.0, 30.0,
    )]);
    let scene_left = build(&left_offscreen);
    let rect_left = rect_of(&scene_left, 3);
    assert_eq!(rect_left.x, -60.0);

    // 虚拟锚点位于视口右侧之外（x = 480, y = 40）：浮层宽 50，向视口内 shift
    // 时不能越过锚点左缘减自身宽度（480 - 50 = 430）。
    let right_offscreen = snapshot(vec![virtual_overlay(
        "bottom", "start", 4.0, 480.0, 40.0, 50.0, 30.0,
    )]);
    let scene_right = build(&right_offscreen);
    let rect_right = rect_of(&scene_right, 3);
    assert_eq!(rect_right.x, 430.0);
}

#[test]
fn overlay_placement_feedback_populates_data_side_and_css_custom_properties() {
    // 锚点宽 140、高 30，位于视口底部附近（y = 250），请求 `side="bottom"` 必然翻转到 `top`。
    // 浮层使用 `w-[var(--anchor-width)]` 继承锚点宽度，并检查子元素响应 `[[data-side=top]_&]:opacity-50`。
    let snap = snapshot(vec![element(
        1,
        "view",
        "root",
        "relative",
        vec![width(400.0), height(300.0)],
        Vec::new(),
        vec![
            boxed(5, "top-spacer", "", 10.0, 250.0, Vec::new()),
            boxed(2, "trigger", "", 140.0, 30.0, Vec::new()),
            overlay(
                3,
                Some(2),
                placement_attrs("bottom", "start", 4.0),
                vec![element(
                    4,
                    "view",
                    "panel",
                    "w-[var(--anchor-width)] h-[60px] [[data-side=top]_&]:opacity-50",
                    Vec::new(),
                    Vec::new(),
                    Vec::new(),
                )],
            ),
        ],
    )]);
    let scene = build(&snap);
    let placement = placement_of(&scene, 3);
    assert_eq!(placement.side(), PlacementSide::Top);
    assert!(placement.flipped());

    let panel_el = scene.node(node(4)).expect("panel");
    assert_eq!(
        panel_el.rect().width,
        140.0,
        "w-[var(--anchor-width)] must size the overlay panel to match the 140px anchor"
    );
    assert_eq!(
        panel_el.resolved_style().opacity(),
        0.5,
        "[[data-side=top]_&]:opacity-50 must activate when the overlay flips to top"
    );
    let ov_computed = scene.node(node(3)).expect("overlay").computed_style();
    let custom = &ov_computed
        .custom
        .as_deref()
        .expect("overlay custom props")
        .values;
    let get_prop = |name: &str| {
        zenui_style::cascade::CustomPropId::lookup_existing(name)
            .and_then(|id| custom.get(&id))
            .and_then(|v| match v {
                zenui_style::cascade::CustomPropValue::Valid(s) => Some(s.as_str()),
                zenui_style::cascade::CustomPropValue::GuaranteedInvalid => None,
            })
    };
    assert_eq!(get_prop("--anchor-width"), Some("140px"));
    assert_eq!(get_prop("--anchor-height"), Some("30px"));
    assert!(get_prop("--available-width").is_some());
    assert!(get_prop("--available-height").is_some());
    assert!(get_prop("--transform-origin").is_some());
    assert!(get_prop("--arrow-offset").is_some());
}

#[test]
fn overlay_placement_feedback_never_leaks_value_pool_across_moving_frames() {
    use zenui_style::cascade::value_pool_contains_custom_raw;

    let mut cache = SceneCache::new();
    let vp = Viewport::new(600.0, 400.0, 1.0).expect("vp");
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();
    let make_snap = |anchor_x: f32, anchor_w: f32| {
        snapshot(vec![element(
            1,
            "view",
            "root",
            "relative flex flex-row",
            vec![width(600.0), height(400.0)],
            Vec::new(),
            vec![
                boxed(5, "left-spacer", "", anchor_x, 20.0, Vec::new()),
                boxed(2, "trigger", "", anchor_w, 28.0, Vec::new()),
                overlay(
                    3,
                    Some(2),
                    placement_attrs("bottom", "start", 4.0),
                    vec![element(
                        4,
                        "view",
                        "panel",
                        "w-[var(--anchor-width)] h-[40px]",
                        Vec::new(),
                        Vec::new(),
                        Vec::new(),
                    )],
                ),
            ],
        )])
    };

    // 正向控制：先确认池探针确实能观测到经 `InlineDecl::parse_css` 驻留的自定义属性原文。
    let _sentinel = zenui_style::cascade::InlineDecl::parse_css(
        "--zen-pool-probe-sentinel: 777.375px",
        zenui_style::cascade::CapabilityMatrix::CURRENT,
    )
    .expect("sentinel decl");
    assert!(
        value_pool_contains_custom_raw("777.375px"),
        "positive control: pool probe must detect an actually interned custom raw value"
    );

    // 预热第一帧（完成基础静态 token 驻留与 6 个固定 CustomPropId 驻留）。
    let first = make_snap(10.0, 100.0);
    let s0 = Scene::build_cached(&first, vp, &env, &paths, &mut cache).expect("warmup");
    assert_eq!(s0.node(node(4)).expect("panel").rect().width, 100.0);

    // 随后 120 帧持续移动锚点位置并赋予唯一小数宽度（`.375` 哨兵尾数），验证全局 `VALUE_POOL`
    // 绝不驻留任何逐帧浮层自定义属性值（并行测试安全），同时面板宽度逐帧准确跟踪 `--anchor-width`。
    for step in 1..=120 {
        let w = 90.375 + (step as f32);
        let x = 12.125 + (step as f32) * 0.75;
        let snap = make_snap(x, w);
        let sc = Scene::build_cached(&snap, vp, &env, &paths, &mut cache).expect("frame");
        let panel_w = sc.node(node(4)).expect("panel").rect().width;
        assert!(
            (panel_w - w).abs() <= 1.0,
            "frame {step}: expected panel width ~{w}, got {panel_w}"
        );
        let needle = format!("{w}px");
        assert!(
            !value_pool_contains_custom_raw(&needle),
            "frame {step}: ephemeral overlay custom prop `{needle}` must never be interned into VALUE_POOL"
        );
    }
}

#[test]
fn overlay_pass2_feedback_relayouts_arrow_child_and_incremental_refresh_preserves_data_side() {
    // 1. Pass-2 重排：锚点宽 200、居右靠边，Pass-1 时面板默认窄（导致初始 arrow-offset 与 Pass-2 不同）；
    //    `w-[var(--anchor-width)]` 在 Pass-1 后把面板拉宽到 200px，Pass-2 重新算出 `--arrow-offset = 100px`，
    //    子箭头 `ml-[var(--arrow-offset)]` 必须落在新位置，而不是停留在 Pass-1 的旧布局。
    let vp = Viewport::new(400.0, 300.0, 1.0).expect("vp");
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();
    let snap = snapshot(vec![element(
        1,
        "view",
        "root",
        "relative flex flex-col",
        vec![width(400.0), height(300.0)],
        Vec::new(),
        vec![
            boxed(5, "top-spacer", "", 10.0, 250.0, Vec::new()),
            boxed(2, "trigger", "", 200.0, 30.0, Vec::new()),
            overlay(
                3,
                Some(2),
                placement_attrs("bottom", "start", 4.0),
                vec![element(
                    4,
                    "view",
                    "panel",
                    "w-[var(--anchor-width)] h-[60px] transition-opacity duration-300 [[data-side=top]_&]:opacity-50",
                    Vec::new(),
                    Vec::new(),
                    vec![element(
                        6,
                        "view",
                        "arrow",
                        "w-2 h-2 ml-[var(--arrow-offset)]",
                        Vec::new(),
                        Vec::new(),
                        Vec::new(),
                    )],
                )],
            ),
        ],
    )]);

    let mut cache = SceneCache::new();
    let s1 = Scene::build_cached(&snap, vp, &env, &paths, &mut cache).expect("s1");
    let panel1 = s1.node(node(4)).expect("panel");
    let arrow1 = s1.node(node(6)).expect("arrow");
    assert_eq!(panel1.rect().width, 200.0);
    // 锚点 [0..200] 中心为 100px，面板受默认 collision_padding 限制落于 panel1.rect().x，
    // Pass-2 重新布局后的子箭头左边缘须严格对齐锚点中心 `100.0`（`ml-[var(--arrow-offset)]`）。
    let expected_offset = 100.0 - panel1.rect().x;
    let arrow_local_x = arrow1.rect().x - panel1.rect().x;
    assert!(
        (arrow_local_x - expected_offset).abs() < 1.0,
        "pass-2 relayout must position arrow child at updated --arrow-offset (~{expected_offset}px), got {arrow_local_x}"
    );
    assert_eq!(panel1.resolved_style().opacity(), 0.5);

    // 2. 增量非拓扑属性更新：给 overlay 改一个无关数据属性（`data-ping="1"`），
    //    `sync_element_facts_incremental` 不得抹除 `data-side="top"` 从而触发伪 opacity 过渡。
    let mut snap2_attrs = placement_attrs("bottom", "start", 4.0);
    snap2_attrs.push(SnapshotAttr::new(
        "data-ping",
        SnapshotValue::Text(String::from("1")),
    ));
    let snap2 = snapshot(vec![element(
        1,
        "view",
        "root",
        "relative flex flex-col",
        vec![width(400.0), height(300.0)],
        Vec::new(),
        vec![
            boxed(5, "top-spacer", "", 10.0, 250.0, Vec::new()),
            boxed(2, "trigger", "", 200.0, 30.0, Vec::new()),
            overlay(
                3,
                Some(2),
                snap2_attrs,
                vec![element(
                    4,
                    "view",
                    "panel",
                    "w-[var(--anchor-width)] h-[60px] transition-opacity duration-300 [[data-side=top]_&]:opacity-50",
                    Vec::new(),
                    Vec::new(),
                    vec![element(
                        6,
                        "view",
                        "arrow",
                        "w-2 h-2 ml-[var(--arrow-offset)]",
                        Vec::new(),
                        Vec::new(),
                        Vec::new(),
                    )],
                )],
            ),
        ],
    )]);
    cache.advance(std::time::Duration::from_millis(50));
    let s2 = Scene::build_cached(&snap2, vp, &env, &paths, &mut cache).expect("s2");
    assert!(
        !s2.is_animating(),
        "non-topology update on flipped overlay must preserve data-side without spurious CSS transitions"
    );
    assert_eq!(
        s2.node(node(4)).expect("panel").resolved_style().opacity(),
        0.5
    );
}

#[test]
fn scene_element_css_content_rect_subtracts_border_and_padding() {
    let snap = snapshot(vec![element(
        1,
        "view",
        "box",
        "w-[100px] h-[80px] border-4 p-3",
        Vec::new(),
        Vec::new(),
        Vec::new(),
    )]);
    let scene = build(&snap);
    let el = scene.node(node(1)).expect("box");
    let r = el.rect();
    let c = el.css_content_rect();
    assert_eq!((r.width, r.height), (100.0, 80.0));
    // border=4px + padding=12px => 16px inset per side -> content box = 68x48.
    assert!((c.x - (r.x + 16.0)).abs() < 0.01, "c={c:?} r={r:?}");
    assert!((c.y - (r.y + 16.0)).abs() < 0.01, "c={c:?} r={r:?}");
    assert!((c.width - 68.0).abs() < 0.01, "c={c:?} r={r:?}");
    assert!((c.height - 48.0).abs() < 0.01, "c={c:?} r={r:?}");
}
