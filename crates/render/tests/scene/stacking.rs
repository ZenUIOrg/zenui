#![allow(unused_braces)]

//! 验收：同级 z 排序、嵌套层叠上下文、overlay 层与逻辑顺序。
//!
//! 每个用例用封闭 class 词表构造手工快照，断言绘制顺序、命中、层归属与
//! damage。场景元素按最终绘制顺序发射：同级按 `z-index` 升序、同值按声明
//! 顺序，子树保持连续；页面内容层之后是窗口 overlay 层。辅助功能树不读取
//! 这份顺序，仍按快照先序发布并读取同一份几何。

use zenui::prelude::*;
use zenui::style::StyleList;
use zenui::style::theme::Theme;
use zenui::style::token::{TokenId, TokenValue, ZLayerToken};
use zenui::style::{Position, parse_class_literal};
use zenui_presentation::{NodeRef, PresentationDelta, PresentationSnapshot};
use zenui_render::{
    InteractionPaths, PaintCache, Point, Rect, Scene, SceneCache, SceneEnv, SceneError, SceneLayer,
    Viewport, accessibility,
};

fn viewport() -> Viewport {
    Viewport::new(400.0, 300.0, 1.0).expect("viewport")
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

fn inline(property: Property, value: f32) -> StyleDeclaration {
    StyleDeclaration::inline(property, StyleValue::Points(value as i32))
}

/// 一个 `view` 元素；class 声明在前，inline 声明在后。
fn element(
    slot: u32,
    label: &'static str,
    class: &'static str,
    inline_styles: Vec<StyleDeclaration>,
    children: Vec<SnapshotNode>,
) -> SnapshotNode {
    let mut styles = classes(class);
    styles.extend(inline_styles);
    SnapshotNode::Element(SnapshotElement::new(
        node(slot),
        "view",
        Vec::new(),
        StyleList::from_vec(styles),
        None,
        semantics(label),
        children,
    ))
}

/// 一个 100×100、与兄弟重叠的盒子，class 决定绝对定位与层叠。
fn box_at(slot: u32, label: &'static str, class: &'static str) -> SnapshotNode {
    element(
        slot,
        label,
        class,
        vec![width(100.0), height(100.0)],
        Vec::new(),
    )
}

fn wrapper(children: Vec<SnapshotNode>) -> SnapshotNode {
    element(
        1,
        "wrapper",
        "relative",
        vec![width(400.0), height(300.0)],
        children,
    )
}

fn scene_snapshot(revision: u64, roots: Vec<SnapshotNode>) -> PresentationSnapshot {
    PresentationSnapshot::new(roots, None, Appearance::Light, Vec::new(), revision)
}

fn build(snapshot: &PresentationSnapshot) -> Scene {
    Scene::build(snapshot, viewport()).expect("scene")
}

fn build_env(snapshot: &PresentationSnapshot, env: SceneEnv) -> Scene {
    Scene::build_with(snapshot, viewport(), &env, &InteractionPaths::default()).expect("scene")
}

fn paint_slots(scene: &Scene) -> Vec<u32> {
    scene
        .elements()
        .iter()
        .map(|element| element.id().slot())
        .collect()
}

/// 只保留给定槽位的绘制顺序。
fn among(scene: &Scene, slots: &[u32]) -> Vec<u32> {
    paint_slots(scene)
        .into_iter()
        .filter(|slot| slots.contains(slot))
        .collect()
}

fn hit_slot(scene: &Scene, point: Point) -> Option<u32> {
    scene.hit_test(point).map(|id| id.slot())
}

fn rect_of(scene: &Scene, slot: u32) -> Rect {
    scene
        .node(node(slot))
        .unwrap_or_else(|| panic!("no scene element for slot {slot}"))
        .rect()
}

fn layer_of(scene: &Scene, slot: u32) -> SceneLayer {
    scene
        .node(node(slot))
        .unwrap_or_else(|| panic!("no scene element for slot {slot}"))
        .layer()
}

/// 一个 100×100 的重叠盒子区域；所有用例的命中点都在这里。
fn overlap() -> Point {
    Point::new(10.0, 10.0)
}

fn overlap_rect() -> Rect {
    Rect::new(0.0, 0.0, 100.0, 100.0)
}

#[test]
fn sibling_z_order_paints_and_hits_from_low_to_high() {
    // 声明顺序与 z 顺序相反：绘制顺序必须按 z 重排，命中取最后一个。
    let snapshot = scene_snapshot(
        1,
        vec![wrapper(vec![
            box_at(2, "modal", "absolute top-0 left-0 z-modal"),
            box_at(3, "overlay", "absolute top-0 left-0 z-overlay"),
            box_at(4, "raised", "absolute top-0 left-0 z-raised"),
            box_at(5, "base", "absolute top-0 left-0 z-base"),
        ])],
    );
    let scene = build(&snapshot);
    assert_eq!(among(&scene, &[2, 3, 4, 5]), vec![5, 4, 3, 2]);
    assert_eq!(hit_slot(&scene, overlap()), Some(2));
    assert_eq!(
        scene
            .node(node(2))
            .expect("modal box")
            .resolved_style()
            .z_index(),
        Some(40)
    );
    assert_eq!(
        scene
            .node(node(4))
            .expect("raised box")
            .resolved_style()
            .z_index(),
        Some(10)
    );

    // 同值按声明顺序：未声明与显式 z-base 都是 0，后声明的在上。
    let tied = scene_snapshot(
        1,
        vec![wrapper(vec![
            box_at(2, "base", "absolute top-0 left-0 z-base"),
            box_at(3, "auto", "absolute top-0 left-0"),
            box_at(4, "late-base", "absolute top-0 left-0 z-base"),
        ])],
    );
    let scene = build(&tied);
    assert_eq!(among(&scene, &[2, 3, 4]), vec![2, 3, 4]);
    assert_eq!(hit_slot(&scene, overlap()), Some(4));
    assert_eq!(
        scene
            .node(node(3))
            .expect("auto box")
            .resolved_style()
            .z_index(),
        None,
        "an undeclared z-index stays automatic"
    );
}

#[test]
fn a_state_variant_cannot_change_the_stacking_order() {
    // class 解析会拒绝 hover:z-*；手工快照也必须由场景守同一规则。
    let snapshot = scene_snapshot(
        1,
        vec![wrapper(vec![SnapshotNode::Element(SnapshotElement::new(
            node(2),
            "view",
            Vec::new(),
            StyleList::from_vec(vec![
                StyleDeclaration::new(
                    Property::Position,
                    StyleValue::Position(Position::Absolute),
                    Condition::BASE,
                ),
                StyleDeclaration::new(Property::ZIndex, StyleValue::ZIndex(30), Condition::HOVER),
            ]),
            None,
            semantics("stateful z"),
            Vec::new(),
        ))])],
    );
    let error = Scene::build(&snapshot, viewport()).expect_err("stateful z-index");
    assert!(
        matches!(error, SceneError::UnsupportedStyle { .. }),
        "unexpected error: {error:?}"
    );
}

#[test]
fn typed_inline_z_index_orders_like_a_class_token() {
    let snapshot = scene_snapshot(
        1,
        vec![wrapper(vec![
            box_at(2, "raised", "absolute top-0 left-0 z-raised"),
            element(
                3,
                "inline",
                "absolute top-0 left-0",
                vec![
                    width(100.0),
                    height(100.0),
                    StyleDeclaration::inline(Property::ZIndex, StyleValue::ZIndex(50)),
                ],
                Vec::new(),
            ),
        ])],
    );
    let scene = build(&snapshot);
    assert_eq!(among(&scene, &[2, 3]), vec![2, 3]);
    assert_eq!(hit_slot(&scene, overlap()), Some(3));
    assert_eq!(
        scene
            .node(node(3))
            .expect("inline box")
            .resolved_style()
            .z_index(),
        Some(50)
    );
}

#[test]
fn nested_z_index_stays_inside_its_parent_group() {
    // inner 的 z=z-tooltip 只与 group 内部比较，不能把 group 抬到
    // 后声明的 blocker（z-raised）之上。
    let snapshot = scene_snapshot(
        1,
        vec![wrapper(vec![
            element(
                2,
                "group",
                "absolute top-0 left-0 z-base",
                vec![width(100.0), height(100.0)],
                vec![box_at(3, "inner", "absolute top-0 left-0 z-tooltip")],
            ),
            box_at(4, "blocker", "absolute top-0 left-0 z-raised"),
        ])],
    );
    let scene = build(&snapshot);
    assert_eq!(among(&scene, &[2, 3, 4]), vec![2, 3, 4]);
    assert_eq!(
        hit_slot(&scene, overlap()),
        Some(4),
        "the later sibling group stays on top"
    );
    assert_eq!(rect_of(&scene, 3), rect_of(&scene, 2));
}

#[test]
fn negative_z_index_sorts_first_but_stays_after_its_parent() {
    let mut theme = Theme::light();
    theme
        .set(TokenId::ZLayer(ZLayerToken::Raised), TokenValue::ZLayer(-5))
        .expect("the z-layer value keeps its category");
    let env = SceneEnv::default().with_theme(theme);
    let snapshot = scene_snapshot(
        1,
        vec![wrapper(vec![
            box_at(2, "base", "absolute top-0 left-0 z-base"),
            box_at(3, "negative", "absolute top-0 left-0 z-raised"),
        ])],
    );
    let scene = build_env(&snapshot, env.clone());
    assert_eq!(
        scene
            .node(node(3))
            .expect("negative box")
            .resolved_style()
            .z_index(),
        Some(-5)
    );
    // CSS 2.2 Appendix E：非 SC 定位父容器（仅 `relative`、无 `z-index`）不拦截负 `z-index`
    // 后代，负 z 子项排在父容器与同级 0 层之前；当父容器建立层叠上下文（如 `relative z-base`）
    // 时，负 z 后代被限制在父容器背景之后、同级 0 层之前。
    assert_eq!(among(&scene, &[2, 3]), vec![3, 2]);
    let order = paint_slots(&scene);
    assert!(
        order.iter().position(|slot| *slot == 3) < order.iter().position(|slot| *slot == 1),
        "a negative z-index child escapes a non-stacking-context positioned parent"
    );
    assert_eq!(hit_slot(&scene, overlap()), Some(2));

    let sc_snapshot = scene_snapshot(
        1,
        vec![element(
            1,
            "wrapper",
            "relative z-base",
            vec![width(200.0), height(200.0)],
            vec![
                box_at(2, "base", "absolute top-0 left-0 z-base"),
                box_at(3, "negative", "absolute top-0 left-0 z-raised"),
            ],
        )],
    );
    let sc_scene = build_env(&sc_snapshot, env);
    assert_eq!(among(&sc_scene, &[2, 3]), vec![3, 2]);
    let sc_order = paint_slots(&sc_scene);
    assert!(
        sc_order.iter().position(|slot| *slot == 1) < sc_order.iter().position(|slot| *slot == 3),
        "a stacking-context parent traps its negative z-index child after its backdrop"
    );
    assert_eq!(hit_slot(&sc_scene, overlap()), Some(2));
}

#[test]
fn absolute_positioning_without_z_index_keeps_declaration_order() {
    let snapshot = scene_snapshot(
        1,
        vec![wrapper(vec![
            box_at(2, "first", "absolute top-0 left-0"),
            box_at(3, "second", "absolute top-0 left-0"),
            box_at(4, "third", "absolute top-0 left-0"),
        ])],
    );
    let scene = build(&snapshot);
    assert_eq!(among(&scene, &[2, 3, 4]), vec![2, 3, 4]);
    assert_eq!(
        hit_slot(&scene, overlap()),
        Some(4),
        "the last declared absolute box wins"
    );
}

#[test]
fn overlay_roots_paint_after_content_and_hit_first() {
    let snapshot = scene_snapshot(
        1,
        vec![wrapper(vec![
            element(
                2,
                "overlay",
                "absolute top-0 left-0 z-base",
                vec![width(100.0), height(100.0)],
                vec![element(
                    3,
                    "overlay-child",
                    "absolute top-0 left-0",
                    vec![width(50.0), height(50.0)],
                    Vec::new(),
                )],
            ),
            box_at(4, "content", "absolute top-0 left-0 z-tooltip"),
        ])],
    );
    let promoted = build_env(
        &snapshot,
        SceneEnv::default().with_overlay_roots(vec![node(2)]),
    );
    // 内容层在前；overlay 根的整棵子树随后，层内仍按 z 排序。
    assert_eq!(among(&promoted, &[2, 3, 4]), vec![4, 2, 3]);
    assert_eq!(layer_of(&promoted, 2), SceneLayer::Overlay);
    assert_eq!(layer_of(&promoted, 3), SceneLayer::Overlay);
    assert_eq!(layer_of(&promoted, 4), SceneLayer::Content);
    assert_eq!(
        hit_slot(&promoted, overlap()),
        Some(3),
        "the promoted subtree hits before page content, child first"
    );
    assert_eq!(
        hit_slot(&promoted, Point::new(80.0, 80.0)),
        Some(2),
        "the overlay root itself remains hit-testable"
    );

    // 不提升时，内容层的 z-tooltip 覆盖 overlay 根。
    let plain = build(&snapshot);
    assert_eq!(among(&plain, &[2, 3, 4]), vec![2, 3, 4]);
    assert_eq!(hit_slot(&plain, overlap()), Some(4));
    assert_eq!(layer_of(&plain, 2), SceneLayer::Content);
}

#[test]
fn a_marked_root_inside_an_overlay_root_stays_in_its_unit() {
    // B 也在 overlay_roots 里，但它已被 A 的单元包含：不再单独参与层内排序。
    let snapshot = scene_snapshot(
        1,
        vec![wrapper(vec![
            element(
                2,
                "outer",
                "absolute top-0 left-0 z-base",
                vec![width(100.0), height(100.0)],
                vec![box_at(3, "inner", "absolute top-0 left-0 z-tooltip")],
            ),
            box_at(4, "sibling", "absolute top-0 left-0 z-raised"),
        ])],
    );
    let promoted = build_env(
        &snapshot,
        SceneEnv::default().with_overlay_roots(vec![node(2), node(3), node(4)]),
    );
    // 外层根按 z 排序；内层标记留在 A 的绘制单元里，不按 z-tooltip 提到 C 之后。
    assert_eq!(among(&promoted, &[2, 3, 4]), vec![2, 3, 4]);
    assert_eq!(
        visited_layers(&promoted, &[2, 3, 4]),
        [SceneLayer::Overlay; 3]
    );
    assert_eq!(hit_slot(&promoted, overlap()), Some(4));
}

/// 按槽位顺序读取层归属。
fn visited_layers(scene: &Scene, slots: &[u32]) -> Vec<SceneLayer> {
    paint_slots(scene)
        .into_iter()
        .filter(|slot| slots.contains(slot))
        .map(|slot| layer_of(scene, slot))
        .collect()
}

#[test]
fn overlay_roots_sort_by_z_then_logical_order() {
    let snapshot = scene_snapshot(
        1,
        vec![wrapper(vec![
            box_at(2, "modal", "absolute top-0 left-0 z-modal"),
            box_at(3, "base", "absolute top-0 left-0 z-base"),
            box_at(4, "content", "absolute top-0 left-0 z-tooltip"),
        ])],
    );
    let promoted = build_env(
        &snapshot,
        SceneEnv::default().with_overlay_roots(vec![node(2), node(3)]),
    );
    // overlay 层内部按 z 排序，页面内容层的 z-tooltip 不参与。
    assert_eq!(among(&promoted, &[2, 3, 4]), vec![4, 3, 2]);
    assert_eq!(hit_slot(&promoted, overlap()), Some(2));

    // 同 z 的 overlay 根按快照逻辑顺序，而不是内容层的绘制顺序。
    let tied = scene_snapshot(
        1,
        vec![wrapper(vec![
            box_at(2, "first", "absolute top-0 left-0 z-base"),
            box_at(3, "second", "absolute top-0 left-0 z-base"),
        ])],
    );
    let promoted = build_env(
        &tied,
        SceneEnv::default().with_overlay_roots(vec![node(3), node(2)]),
    );
    assert_eq!(among(&promoted, &[2, 3]), vec![2, 3]);
    assert_eq!(hit_slot(&promoted, overlap()), Some(3));
}

#[test]
fn the_accessibility_tree_keeps_logical_order_and_final_rects() {
    let snapshot = scene_snapshot(
        1,
        vec![wrapper(vec![
            box_at(2, "first", "absolute top-0 left-0 z-base"),
            box_at(3, "second", "absolute top-0 left-0 z-modal"),
        ])],
    );
    let scene = build_env(
        &snapshot,
        SceneEnv::default().with_overlay_roots(vec![node(2)]),
    );
    let tree = accessibility::build(&snapshot, &scene, "window", true);
    let wrapper = tree.node(node(1)).expect("the wrapper is accessible");
    let names: Vec<&str> = tree.children(wrapper).map(|node| node.name()).collect();
    assert_eq!(
        names,
        vec!["first", "second"],
        "UIA follows the snapshot, not paint order"
    );
    for slot in [2, 3] {
        let accessible = tree.node(node(slot)).expect("an accessible box");
        assert_eq!(
            accessible.rect(),
            scene.node(node(slot)).expect("a scene box").rect(),
            "UIA reads the same final rect"
        );
    }
    assert_eq!(layer_of(&scene, 3), SceneLayer::Content);
    assert_eq!(layer_of(&scene, 2), SceneLayer::Overlay);
}

#[test]
fn a_z_change_is_local_damage_in_paint_order() {
    let before = scene_snapshot(
        1,
        vec![wrapper(vec![
            box_at(2, "a", "absolute top-0 left-0 z-base"),
            box_at(3, "b", "absolute top-0 left-0 z-raised"),
        ])],
    );
    let after = scene_snapshot(
        2,
        vec![wrapper(vec![
            box_at(2, "a", "absolute top-0 left-0 z-raised"),
            box_at(3, "b", "absolute top-0 left-0 z-base"),
        ])],
    );
    let mut cache = SceneCache::new();
    let mut paint = PaintCache::new();
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();
    let first = Scene::build_cached(&before, viewport(), &env, &paths, &mut cache)
        .expect("the first scene");
    let stats = paint.prepare(&first);
    assert!(stats.full_rebuild(), "the first frame falls back");
    paint.commit();
    assert_eq!(among(&first, &[2, 3]), vec![2, 3]);

    let delta = PresentationDelta::between(&before, &after).expect("a continuous delta");
    let second =
        Scene::build_cached_with_delta(&after, Some(&delta), viewport(), &env, &paths, &mut cache)
            .expect("the second scene");
    let stats = paint.prepare(&second);
    assert!(
        !stats.full_rebuild(),
        "a z-only change keeps the retained path"
    );
    assert!(
        stats.damage().intersects(overlap_rect()),
        "damage covers the reordered boxes: {:?}",
        stats.damage().rects()
    );
    assert_eq!(among(&second, &[2, 3]), vec![3, 2]);
    assert_eq!(hit_slot(&second, overlap()), Some(2));
}

#[test]
fn overlay_promotion_reorders_hit_and_damage_without_relayout() {
    let snapshot = scene_snapshot(
        1,
        vec![wrapper(vec![
            box_at(2, "overlay", "absolute top-0 left-0 z-base"),
            box_at(3, "content", "absolute top-0 left-0 z-tooltip"),
        ])],
    );
    let mut cache = SceneCache::new();
    let mut paint = PaintCache::new();
    let paths = InteractionPaths::default();
    let plain = SceneEnv::default();
    let promoted = plain.clone().with_overlay_roots(vec![node(2)]);

    let first = Scene::build_cached(&snapshot, viewport(), &plain, &paths, &mut cache)
        .expect("the content scene");
    let stats = paint.prepare(&first);
    assert!(stats.full_rebuild());
    paint.commit();
    assert_eq!(hit_slot(&first, overlap()), Some(3));

    let second = Scene::build_cached(&snapshot, viewport(), &promoted, &paths, &mut cache)
        .expect("the overlay scene");
    let stats = paint.prepare(&second);
    assert!(
        !stats.full_rebuild(),
        "changing the overlay roots does not relayout"
    );
    assert!(
        stats.damage().intersects(overlap_rect()),
        "the reordered boxes are damaged: {:?}",
        stats.damage().rects()
    );
    assert_eq!(hit_slot(&second, overlap()), Some(2));
    assert_eq!(layer_of(&second, 2), SceneLayer::Overlay);
}

#[test]
fn culling_keeps_paint_order_and_offscreen_overlay_stays_queryable() {
    let snapshot = scene_snapshot(
        1,
        vec![wrapper(vec![
            box_at(2, "visible-overlay", "absolute top-0 left-0 z-base"),
            element(
                3,
                "offscreen-overlay",
                "absolute top-0 left-0 z-base",
                vec![
                    width(50.0),
                    height(50.0),
                    inline(Property::InsetLeft, 1000.0),
                ],
                Vec::new(),
            ),
            box_at(4, "content", "absolute top-0 left-0 z-tooltip"),
        ])],
    );
    let scene = build_env(
        &snapshot,
        SceneEnv::default().with_overlay_roots(vec![node(2), node(3)]),
    );
    assert_eq!(among(&scene, &[2, 3, 4]), vec![4, 2, 3]);

    let visible: Vec<u32> = scene
        .visible_elements()
        .map(|element| element.id().slot())
        .collect();
    let visible_order: Vec<u32> = visible
        .iter()
        .copied()
        .filter(|slot| [2, 3, 4].contains(slot))
        .collect();
    assert_eq!(
        visible_order,
        vec![4, 2],
        "the visible index filters paint order without reordering it"
    );
    assert!(
        !visible.contains(&3),
        "the offscreen overlay root leaves only the visible index"
    );
    let offscreen = scene
        .node(node(3))
        .expect("offscreen elements stay queryable");
    assert_eq!(offscreen.layer(), SceneLayer::Overlay);
    assert_eq!(hit_slot(&scene, overlap()), Some(2));
}
