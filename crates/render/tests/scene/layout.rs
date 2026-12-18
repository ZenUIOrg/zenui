//! 验收：绝对定位、inset、尺寸约束、align-self 与 aspect-ratio 的场景几何。
//!
//! 每个用例用封闭 class 词表构造手工快照，断言布局矩形；命中、damage 与
//! 辅助功能树读取同一份场景几何。绝对定位子节点不参与父级尺寸，包含块是
//! 最近的定位祖先（没有时是合成根），视口外的几何照旧被裁剪。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui::style::StyleList;
use zenui::style::parse_class_literal;
use zenui_presentation::{NodeRef, PresentationSnapshot, SnapshotText};
use zenui_render::{
    AnchorAlign, AnchorSide, Direction, InteractionPaths, PaintCache, PhysicalAlign, PhysicalSide,
    Point, Rect, Scene, SceneCache, SceneEnv, Viewport,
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

fn snapshot(revision: u64, roots: Vec<SnapshotNode>) -> PresentationSnapshot {
    PresentationSnapshot::new(roots, None, Appearance::Light, Vec::new(), revision)
}

fn build(snapshot: &PresentationSnapshot) -> Scene {
    Scene::build(snapshot, viewport()).expect("scene")
}

fn build_directed(snapshot: &PresentationSnapshot, direction: Direction) -> Scene {
    Scene::build_with(
        snapshot,
        viewport(),
        &SceneEnv::default().with_direction(direction),
        &InteractionPaths::default(),
    )
    .expect("directed scene")
}

/// 一个带裸文本子节点的 `text` 元素。
fn text_element(
    slot: u32,
    text_slot: u32,
    class: &'static str,
    inline_styles: Vec<StyleDeclaration>,
    value: &str,
) -> SnapshotNode {
    let mut styles = classes(class);
    styles.extend(inline_styles);
    SnapshotNode::Element(SnapshotElement::new(
        node(slot),
        "text",
        Vec::new(),
        StyleList::from_vec(styles),
        None,
        semantics("text"),
        vec![SnapshotNode::Text(SnapshotText::new(
            node(text_slot).presentation_key(),
            value.to_owned(),
        ))],
    ))
}

fn first_glyph_x(scene: &Scene, slot: u32) -> f32 {
    scene
        .node(node(slot))
        .unwrap_or_else(|| panic!("no scene element for slot {slot}"))
        .text()
        .iter()
        .flat_map(|run| run.glyphs())
        .map(|glyph| glyph.x)
        .fold(f32::MAX, f32::min)
}

fn rect(scene: &Scene, slot: u32) -> Rect {
    scene
        .node(node(slot))
        .unwrap_or_else(|| panic!("no scene element for slot {slot}"))
        .rect()
}

fn assert_rect(scene: &Scene, slot: u32, expected: Rect) {
    assert_eq!(
        rect(scene, slot),
        expected,
        "slot {slot} has unexpected geometry"
    );
}

/// 顶层的 `wrapper` 占满交叉轴；`parent` 是它的第一个子元素。
fn parent_and_child(
    revision: u64,
    parent_class: &'static str,
    parent_inline: Vec<StyleDeclaration>,
    child_class: &'static str,
    child_inline: Vec<StyleDeclaration>,
) -> PresentationSnapshot {
    snapshot(
        revision,
        vec![element(
            1,
            "wrapper",
            "p-6",
            Vec::new(),
            vec![element(
                2,
                "parent",
                parent_class,
                parent_inline,
                vec![element(3, "child", child_class, child_inline, Vec::new())],
            )],
        )],
    )
}

#[test]
fn absolute_insets_resolve_against_the_padding_box() {
    let snapshot = snapshot(
        1,
        vec![element(
            1,
            "wrapper",
            "p-6",
            Vec::new(),
            vec![element(
                2,
                "parent",
                "relative p-4",
                vec![width(300.0), height(200.0)],
                vec![
                    element(3, "fill", "absolute inset-0", Vec::new(), Vec::new()),
                    element(
                        4,
                        "lt",
                        "absolute top-2 left-4",
                        vec![width(20.0), height(30.0)],
                        Vec::new(),
                    ),
                    element(
                        5,
                        "rb",
                        "absolute right-3 bottom-1",
                        vec![width(20.0), height(10.0)],
                        Vec::new(),
                    ),
                    element(
                        6,
                        "stretch-h",
                        "absolute top-0 left-2 right-3",
                        vec![height(10.0)],
                        Vec::new(),
                    ),
                    element(
                        7,
                        "stretch-v",
                        "absolute left-0 top-2 bottom-3",
                        vec![width(10.0)],
                        Vec::new(),
                    ),
                ],
            )],
        )],
    );
    let scene = build(&snapshot);
    let parent = rect(&scene, 2);
    assert_eq!(parent, Rect::new(24.0, 24.0, 300.0, 200.0));
    // 包含块是父级的边框盒（无边框时等于 padding box）；父级的 p-4 不收缩
    // inset 的解析范围。
    assert_rect(&scene, 3, Rect::new(24.0, 24.0, 300.0, 200.0));
    assert_rect(&scene, 4, Rect::new(40.0, 32.0, 20.0, 30.0));
    assert_rect(&scene, 5, Rect::new(292.0, 210.0, 20.0, 10.0));
    assert_rect(&scene, 6, Rect::new(32.0, 24.0, 280.0, 10.0));
    assert_rect(&scene, 7, Rect::new(24.0, 32.0, 10.0, 180.0));
}

#[test]
fn absolute_children_do_not_contribute_to_parent_size_or_sibling_spacing() {
    let snapshot = snapshot(
        1,
        vec![element(
            1,
            "wrapper",
            "",
            Vec::new(),
            vec![element(
                2,
                "parent",
                "flex flex-col gap-1",
                Vec::new(),
                vec![
                    element(3, "before", "", vec![width(10.0), height(20.0)], Vec::new()),
                    element(
                        4,
                        "absolute",
                        "absolute top-0 left-0",
                        vec![width(50.0), height(200.0)],
                        Vec::new(),
                    ),
                    element(5, "after", "", vec![width(10.0), height(10.0)], Vec::new()),
                ],
            )],
        )],
    );
    let scene = build(&snapshot);
    // 两个正常流子节点：20 + gap 4 + 10；绝对定位子节点不占行也不产生 gap。
    assert_eq!(rect(&scene, 2).height, 34.0);
    assert_eq!(rect(&scene, 3).y, rect(&scene, 2).y);
    assert_eq!(
        rect(&scene, 5).y,
        rect(&scene, 2).y + 20.0 + 4.0,
        "the following sibling keeps the normal-flow position"
    );
    assert_eq!(rect(&scene, 4).height, 200.0);
}

#[test]
fn the_containing_block_is_the_nearest_positioned_ancestor() {
    let snapshot = snapshot(
        1,
        vec![element(
            1,
            "wrapper",
            "p-6",
            Vec::new(),
            vec![element(
                2,
                "outer",
                "relative",
                vec![width(300.0), height(200.0)],
                vec![
                    element(3, "spacer", "", vec![height(30.0)], Vec::new()),
                    element(
                        4,
                        "middle",
                        "",
                        Vec::new(),
                        vec![element(
                            5,
                            "absolute",
                            "absolute top-1 left-2",
                            vec![width(20.0), height(20.0)],
                            Vec::new(),
                        )],
                    ),
                ],
            )],
        )],
    );
    let scene = build(&snapshot);
    let outer = rect(&scene, 2);
    assert_eq!(outer, Rect::new(24.0, 24.0, 300.0, 200.0));
    assert_eq!(
        rect(&scene, 4).y,
        outer.y + 30.0,
        "the declared parent is offset from the containing block"
    );
    assert_rect(
        &scene,
        5,
        Rect::new(outer.x + 8.0, outer.y + 4.0, 20.0, 20.0),
    );
}

#[test]
fn a_static_positioned_element_does_not_establish_a_containing_block() {
    let snapshot = snapshot(
        1,
        vec![element(
            1,
            "wrapper",
            "p-6",
            Vec::new(),
            vec![element(
                2,
                "parent",
                "",
                vec![width(300.0), height(200.0)],
                vec![element(
                    3,
                    "absolute",
                    "absolute top-1 left-2",
                    vec![width(20.0), height(20.0)],
                    Vec::new(),
                )],
            )],
        )],
    );
    let scene = build(&snapshot);
    // 没有定位祖先：包含块是合成根，父级的位置不参与。
    assert_rect(&scene, 3, Rect::new(8.0, 4.0, 20.0, 20.0));
}

#[test]
fn dynamic_inline_min_and_max_lengths_constrain_layout() {
    let snapshot = snapshot(
        1,
        vec![element(
            1,
            "row",
            "flex-row",
            Vec::new(),
            vec![
                element(
                    2,
                    "min-width",
                    "",
                    vec![
                        StyleDeclaration::inline(Property::MinWidth, StyleValue::Length(px(180.0))),
                        width(40.0),
                        height(10.0),
                    ],
                    Vec::new(),
                ),
                element(
                    3,
                    "max-height",
                    "",
                    vec![
                        StyleDeclaration::inline(Property::MaxHeight, StyleValue::Length(px(30.0))),
                        width(50.0),
                        height(100.0),
                    ],
                    Vec::new(),
                ),
            ],
        )],
    );
    let scene = build(&snapshot);
    assert_eq!(
        scene.node(node(2)).expect("min-width node").rect().width,
        180.0,
        "a dynamic inline min-width keeps the flex item from shrinking"
    );
    assert_eq!(
        scene.node(node(3)).expect("max-height node").rect().height,
        30.0,
        "a dynamic inline max-height clamps the box"
    );
}

#[test]
fn min_and_max_constraints_clamp_the_absolute_box() {
    let snapshot = snapshot(
        1,
        vec![element(
            1,
            "wrapper",
            "p-6",
            Vec::new(),
            vec![element(
                2,
                "parent",
                "relative",
                vec![width(300.0), height(200.0)],
                vec![
                    element(
                        3,
                        "max-width",
                        "absolute top-0 left-0 w-full max-w-16",
                        vec![height(10.0)],
                        Vec::new(),
                    ),
                    element(
                        4,
                        "min-width",
                        "absolute top-0 left-0 min-w-20",
                        vec![width(10.0), height(10.0)],
                        Vec::new(),
                    ),
                    element(
                        5,
                        "max-height",
                        "absolute top-0 left-0 max-h-8",
                        vec![width(10.0), height(100.0)],
                        Vec::new(),
                    ),
                    element(
                        6,
                        "min-height",
                        "absolute top-0 left-0 min-h-12",
                        vec![width(10.0), height(10.0)],
                        Vec::new(),
                    ),
                    element(
                        7,
                        "min-wins",
                        "absolute top-0 left-0 min-w-20 max-w-4",
                        vec![height(10.0)],
                        Vec::new(),
                    ),
                ],
            )],
        )],
    );
    let scene = build(&snapshot);
    assert_eq!(rect(&scene, 3).width, 64.0, "w-full is clamped by max-w-16");
    assert_eq!(rect(&scene, 4).width, 80.0, "min-w-20 grows an explicit 10");
    assert_eq!(
        rect(&scene, 5).height,
        32.0,
        "max-h-8 clamps an explicit 100"
    );
    assert_eq!(
        rect(&scene, 6).height,
        48.0,
        "min-h-12 grows an explicit 10"
    );
    assert_eq!(
        rect(&scene, 7).width,
        80.0,
        "the minimum wins when min exceeds max"
    );
}

#[test]
fn a_dynamic_inline_max_height_clamps_the_box() {
    let max_height =
        |value: Length| StyleDeclaration::inline(Property::MaxHeight, StyleValue::Length(value));
    let snapshot = snapshot(
        1,
        vec![element(
            1,
            "column",
            "",
            Vec::new(),
            vec![element(
                2,
                "parent",
                "",
                vec![width(200.0), height(200.0)],
                vec![
                    element(
                        3,
                        "pixel-cap",
                        "",
                        vec![height(100.0), max_height(px(40.0))],
                        Vec::new(),
                    ),
                    element(
                        4,
                        "percent-cap",
                        "",
                        vec![height(100.0), max_height(Length::percent(25.0))],
                        Vec::new(),
                    ),
                ],
            )],
        )],
    );
    let scene = build(&snapshot);
    assert_eq!(
        rect(&scene, 3).height,
        40.0,
        "a dynamic px max height clamps an explicit 100"
    );
    assert_eq!(
        rect(&scene, 4).height,
        50.0,
        "a dynamic percent max height resolves against the containing block"
    );
}

#[test]
fn an_inline_max_height_caps_an_auto_height_box_and_creates_overflow() {
    use zenui::style::Overflow;

    let snapshot = snapshot(
        1,
        vec![element(
            1,
            "viewport",
            "",
            vec![
                StyleDeclaration::inline(Property::MaxHeight, StyleValue::Length(px(100.0))),
                StyleDeclaration::inline(
                    Property::OverflowX,
                    StyleValue::Overflow(Overflow::Hidden),
                ),
                StyleDeclaration::inline(Property::OverflowY, StyleValue::Overflow(Overflow::Auto)),
            ],
            vec![element(
                2,
                "content-view",
                "shrink-0",
                Vec::new(),
                vec![element(3, "content", "", vec![height(300.0)], Vec::new())],
            )],
        )],
    );
    let scene = build(&snapshot);
    assert_eq!(
        rect(&scene, 1).height,
        100.0,
        "the auto-height box shrinks to its max-height"
    );
    assert_eq!(
        rect(&scene, 2).height,
        300.0,
        "the shrink-0 content view keeps its declared extent"
    );
    let container = scene
        .scroll_container(Some(node(1)))
        .expect("the capped box is a scroll container");
    assert_eq!(container.max_offset().y(), 200);
    assert_eq!(container.offset().y(), 0);
    assert!(
        container.accepts_vertical(),
        "the capped content stays reachable"
    );
}

#[test]
fn aspect_ratio_derives_the_missing_dimension() {
    let snapshot = snapshot(
        1,
        vec![element(
            1,
            "wrapper",
            "p-6",
            Vec::new(),
            vec![element(
                2,
                "parent",
                "relative",
                vec![width(300.0), height(200.0)],
                vec![
                    element(
                        3,
                        "square",
                        "absolute top-0 left-0 aspect-square",
                        vec![width(100.0)],
                        Vec::new(),
                    ),
                    element(
                        4,
                        "video",
                        "absolute top-0 left-0 aspect-video",
                        vec![width(160.0)],
                        Vec::new(),
                    ),
                    element(
                        5,
                        "video-from-height",
                        "absolute top-0 left-0 aspect-video",
                        vec![height(90.0)],
                        Vec::new(),
                    ),
                    element(
                        6,
                        "explicit-both",
                        "absolute top-0 left-0 aspect-video",
                        vec![width(100.0), height(100.0)],
                        Vec::new(),
                    ),
                    element(
                        7,
                        "clamped",
                        "absolute top-0 left-0 aspect-video max-h-8",
                        vec![width(160.0)],
                        Vec::new(),
                    ),
                ],
            )],
        )],
    );
    let scene = build(&snapshot);
    assert_eq!(rect(&scene, 3).width, 100.0);
    assert_eq!(rect(&scene, 3).height, 100.0);
    assert_eq!(rect(&scene, 4).width, 160.0);
    assert_eq!(rect(&scene, 4).height, 90.0);
    assert_eq!(
        rect(&scene, 5),
        Rect::new(24.0, 24.0, 160.0, 90.0),
        "a known height derives the width"
    );
    assert_eq!(
        rect(&scene, 6),
        Rect::new(24.0, 24.0, 100.0, 100.0),
        "explicit width and height both win over the ratio"
    );
    assert_eq!(
        rect(&scene, 7),
        Rect::new(24.0, 24.0, 57.0, 32.0),
        "max-h-8 transfers through the ratio and clamps the width too"
    );
}

#[test]
fn full_size_utilities_fill_the_containing_block() {
    let snapshot = snapshot(
        1,
        vec![element(
            1,
            "wrapper",
            "p-6",
            Vec::new(),
            vec![element(
                2,
                "parent",
                "relative",
                vec![width(300.0), height(200.0)],
                vec![
                    element(
                        3,
                        "absolute-fill",
                        "absolute top-0 left-0 w-full h-full",
                        Vec::new(),
                        Vec::new(),
                    ),
                    element(4, "flow-fill", "w-full h-full", Vec::new(), Vec::new()),
                ],
            )],
        )],
    );
    let scene = build(&snapshot);
    let parent = rect(&scene, 2);
    assert_rect(&scene, 3, parent);
    assert_rect(&scene, 4, parent);
}

#[test]
fn align_self_places_children_on_the_cross_axis() {
    let snapshot = snapshot(
        1,
        vec![element(
            1,
            "wrapper",
            "p-6",
            Vec::new(),
            vec![element(
                2,
                "row",
                "flex flex-row",
                vec![width(300.0), height(100.0)],
                vec![
                    element(
                        3,
                        "start",
                        "self-start",
                        vec![width(20.0), height(20.0)],
                        Vec::new(),
                    ),
                    element(
                        4,
                        "center",
                        "self-center",
                        vec![width(20.0), height(20.0)],
                        Vec::new(),
                    ),
                    element(
                        5,
                        "end",
                        "self-end",
                        vec![width(20.0), height(20.0)],
                        Vec::new(),
                    ),
                    element(6, "stretch", "self-stretch", vec![width(20.0)], Vec::new()),
                ],
            )],
        )],
    );
    let scene = build(&snapshot);
    let row = rect(&scene, 2);
    assert_eq!(rect(&scene, 3).y, row.y);
    assert_eq!(rect(&scene, 4).y, row.y + 40.0);
    assert_eq!(rect(&scene, 5).y, row.y + 80.0);
    assert_eq!(rect(&scene, 6).height, 100.0);
}

#[test]
fn auto_insets_use_the_static_position_and_self_alignment() {
    let snapshot = snapshot(
        1,
        vec![element(
            1,
            "wrapper",
            "p-6",
            Vec::new(),
            vec![element(
                2,
                "parent",
                "relative flex flex-col",
                vec![width(300.0), height(200.0)],
                vec![element(
                    3,
                    "absolute",
                    "absolute self-end",
                    vec![width(20.0), height(20.0)],
                    Vec::new(),
                )],
            )],
        )],
    );
    let scene = build(&snapshot);
    let parent = rect(&scene, 2);
    assert_eq!(
        rect(&scene, 3),
        Rect::new(parent.x + 280.0, parent.y, 20.0, 20.0),
        "auto insets fall back to the static position; self-end aligns the cross axis"
    );
}

#[test]
fn relative_offsets_move_only_the_declaring_element() {
    let snapshot = snapshot(
        1,
        vec![element(
            1,
            "wrapper",
            "p-6",
            Vec::new(),
            vec![element(
                2,
                "row",
                "flex flex-row",
                vec![width(300.0), height(100.0)],
                vec![
                    element(
                        3,
                        "moved",
                        "relative top-1 left-2",
                        vec![width(20.0), height(20.0)],
                        Vec::new(),
                    ),
                    element(
                        4,
                        "sibling",
                        "",
                        vec![width(20.0), height(20.0)],
                        Vec::new(),
                    ),
                ],
            )],
        )],
    );
    let scene = build(&snapshot);
    let moved = rect(&scene, 3);
    let sibling = rect(&scene, 4);
    assert_eq!(moved.x, 24.0 + 8.0);
    assert_eq!(moved.y, 24.0 + 4.0);
    assert_eq!(
        sibling.x,
        24.0 + 20.0,
        "the sibling keeps its normal-flow slot"
    );
    assert_eq!(sibling.y, 24.0);
}

#[test]
fn hit_damage_and_uia_share_the_absolute_geometry() {
    let first = parent_and_child(
        1,
        "relative p-4",
        vec![width(300.0), height(200.0)],
        "absolute top-4 left-4",
        vec![width(100.0), height(80.0)],
    );
    let scene = build(&first);
    let child = rect(&scene, 3);
    assert_eq!(child, Rect::new(40.0, 40.0, 100.0, 80.0));
    assert_eq!(
        scene.hit_test(Point::new(child.x + 10.0, child.y + 10.0)),
        Some(node(3))
    );
    assert_eq!(
        scene.hit_test(Point::new(300.0, 200.0)),
        Some(node(2)),
        "the parent still owns the uncovered area"
    );
    assert_eq!(scene.hit_test(Point::new(-1.0, 10.0)), None);

    let uia = zenui_render::accessibility::build(&first, &scene, "Layout", true);
    for slot in [2, 3] {
        assert_eq!(
            uia.node(node(slot)).expect("an accessible node").rect(),
            rect(&scene, slot),
            "UIA bounds and scene geometry agree for slot {slot}"
        );
    }

    let second = parent_and_child(
        2,
        "relative p-4",
        vec![width(300.0), height(200.0)],
        "absolute top-4 left-12",
        vec![width(100.0), height(80.0)],
    );
    let mut cache = SceneCache::new();
    let mut paint = PaintCache::new();
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();
    let first_scene =
        Scene::build_cached_with_delta(&first, None, viewport(), &env, &paths, &mut cache)
            .expect("the first scene");
    paint.prepare(&first_scene);
    paint.commit();
    let delta = zenui::presentation::PresentationDelta::between(&first, &second)
        .expect("a contiguous delta");
    let second_scene =
        Scene::build_cached_with_delta(&second, Some(&delta), viewport(), &env, &paths, &mut cache)
            .expect("the second scene");
    let stats = paint.prepare(&second_scene);
    assert!(
        !stats.full_rebuild(),
        "a moved absolute box is a local change"
    );
    let moved = rect(&second_scene, 3);
    assert_eq!(moved, Rect::new(72.0, 40.0, 100.0, 80.0));
    assert!(
        stats.damage().intersects(child),
        "damage keeps the old absolute rect"
    );
    assert!(
        stats.damage().intersects(moved),
        "damage keeps the new absolute rect"
    );
    assert_eq!(
        second_scene.hit_test(Point::new(moved.x + 10.0, moved.y + 10.0)),
        Some(node(3))
    );
}

#[test]
fn an_absolute_text_input_keeps_text_and_caret_inside_its_rect() {
    let input = SnapshotElement::new(
        node(3),
        "text-input",
        vec![SnapshotAttr::new(
            "value",
            SnapshotValue::Text(String::from("hello")),
        )],
        StyleList::from_vec(classes("absolute top-4 left-4")),
        Some(TextEditState::new(2, 2, None, None, None)),
        semantics("draft"),
        Vec::new(),
    );
    let snapshot = PresentationSnapshot::new(
        vec![element(
            1,
            "wrapper",
            "p-6",
            Vec::new(),
            vec![element(
                2,
                "parent",
                "relative",
                vec![width(300.0), height(200.0)],
                vec![SnapshotNode::Element(input)],
            )],
        )],
        Some(node(3)),
        Appearance::Light,
        Vec::new(),
        1,
    );
    let scene = build(&snapshot);
    let rect = rect(&scene, 3);
    assert_eq!(rect.x, 40.0);
    assert_eq!(rect.y, 40.0);
    assert!(rect.width >= 80.0 && rect.height >= 24.0);
    let element = scene.node(node(3)).expect("the input element");
    let glyphs: Vec<_> = element.text().iter().flat_map(|run| run.glyphs()).collect();
    assert!(!glyphs.is_empty(), "the value is shaped");
    assert!(
        glyphs
            .iter()
            .all(|glyph| glyph.x >= rect.x && glyph.x < rect.right()),
        "glyph positions share the absolute rect"
    );
    let caret = scene.caret(node(3)).expect("the focused caret");
    assert!(
        caret.x >= rect.x && caret.x <= rect.right(),
        "the caret is placed inside the absolute rect: {caret:?} vs {rect:?}"
    );
    assert!(
        caret.y >= rect.y && caret.y < rect.bottom(),
        "the caret is placed inside the absolute rect: {caret:?} vs {rect:?}"
    );
    assert_eq!(
        scene.hit_test(Point::new(rect.x + 5.0, rect.y + 5.0)),
        Some(node(3))
    );
    let uia = zenui_render::accessibility::build(&snapshot, &scene, "Layout", true);
    let node = uia.node(node(3)).expect("the accessible input");
    assert_eq!(node.rect(), rect);
    assert_eq!(
        node.text_geometry()
            .and_then(|geometry| geometry.caret_rect()),
        Some(caret)
    );
}

#[test]
fn a_delta_that_switches_to_absolute_rebuilds_the_hoisted_geometry() {
    let in_flow = parent_and_child(1, "", Vec::new(), "", vec![width(20.0), height(20.0)]);
    let absolute = parent_and_child(
        2,
        "",
        Vec::new(),
        "absolute top-0 left-0",
        vec![width(20.0), height(20.0)],
    );
    let mut cache = SceneCache::new();
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();
    let first =
        Scene::build_cached_with_delta(&in_flow, None, viewport(), &env, &paths, &mut cache)
            .expect("the in-flow scene");
    assert_eq!(rect(&first, 2).height, 20.0);
    assert_eq!(rect(&first, 3).y, rect(&first, 2).y);
    let delta = zenui::presentation::PresentationDelta::between(&in_flow, &absolute)
        .expect("a contiguous delta");
    let second = Scene::build_cached_with_delta(
        &absolute,
        Some(&delta),
        viewport(),
        &env,
        &paths,
        &mut cache,
    )
    .expect("the absolute scene");
    assert_eq!(
        rect(&second, 2).height,
        0.0,
        "the out-of-flow child stops sizing the parent"
    );
    // 父级不是定位祖先：绝对定位子节点改用合成根的包含块。
    assert_rect(&second, 3, Rect::new(0.0, 0.0, 20.0, 20.0));
}

#[test]
fn overflow_and_negative_insets_keep_emitted_geometry_finite() {
    let snapshot = snapshot(
        1,
        vec![element(
            1,
            "wrapper",
            "p-6",
            Vec::new(),
            vec![element(
                2,
                "parent",
                "relative",
                vec![width(100.0), height(100.0)],
                vec![
                    element(
                        3,
                        "large",
                        "absolute top-1 left-1",
                        vec![width(800.0), height(800.0)],
                        Vec::new(),
                    ),
                    element(
                        4,
                        "negative",
                        "absolute top-2 left-2",
                        vec![width(20.0), height(20.0), inline(Property::InsetLeft, -8.0)],
                        Vec::new(),
                    ),
                    element(
                        5,
                        "degenerate",
                        "absolute top-0 left-0",
                        vec![width(-40.0), height(-40.0)],
                        Vec::new(),
                    ),
                ],
            )],
        )],
    );
    let scene = build(&snapshot);
    let parent = rect(&scene, 2);
    assert_eq!(parent, Rect::new(24.0, 24.0, 100.0, 100.0));
    let large = rect(&scene, 3);
    assert_eq!(large, Rect::new(28.0, 28.0, 800.0, 800.0));
    assert_eq!(
        scene.hit_test(Point::new(500.0, 300.0)),
        Some(node(3)),
        "a point inside the viewport hits the overflowing box"
    );
    assert_eq!(
        scene.hit_test(Point::new(700.0, 500.0)),
        None,
        "the viewport still clips hit testing"
    );
    assert_eq!(rect(&scene, 4).x, 16.0, "negative insets stay negative");
    let degenerate = rect(&scene, 5);
    assert!(
        degenerate.width >= 0.0 && degenerate.height >= 0.0,
        "negative sizes clamp to zero instead of producing an invalid rect: {degenerate:?}"
    );
}

#[test]
fn rtl_reverses_the_row_main_axis() {
    let snapshot = snapshot(
        1,
        vec![element(
            1,
            "wrapper",
            "flex flex-row w-full",
            Vec::new(),
            vec![
                element(2, "a", "", vec![width(50.0), height(10.0)], Vec::new()),
                element(3, "b", "", vec![width(70.0), height(10.0)], Vec::new()),
            ],
        )],
    );
    let ltr = build_directed(&snapshot, Direction::Ltr);
    let wrapper = rect(&ltr, 1);
    assert_eq!(rect(&ltr, 2).x, wrapper.x);
    assert_eq!(rect(&ltr, 3).x, wrapper.x + 50.0);

    let rtl = build_directed(&snapshot, Direction::Rtl);
    let wrapper = rect(&rtl, 1);
    assert_eq!(
        rect(&rtl, 2).x,
        wrapper.right() - 50.0,
        "the first row child starts at the inline start (right) edge"
    );
    assert_eq!(
        rect(&rtl, 3).x,
        wrapper.right() - 50.0 - 70.0,
        "row order advances toward the inline end (left)"
    );
    assert_eq!(
        rect(&rtl, 2).width,
        50.0,
        "mirroring changes order, not sizes"
    );
}

#[test]
fn rtl_mirrors_start_end_self_alignment_but_not_explicit_left_right() {
    let snapshot = snapshot(
        1,
        vec![element(
            1,
            "wrapper",
            "flex flex-col w-full",
            Vec::new(),
            vec![
                element(
                    2,
                    "start",
                    "self-start",
                    vec![width(40.0), height(10.0)],
                    Vec::new(),
                ),
                element(
                    3,
                    "end",
                    "self-end",
                    vec![width(40.0), height(10.0)],
                    Vec::new(),
                ),
            ],
        )],
    );
    let ltr = build_directed(&snapshot, Direction::Ltr);
    let wrapper = rect(&ltr, 1);
    assert_eq!(rect(&ltr, 2).x, wrapper.x);
    assert_eq!(rect(&ltr, 3).x, wrapper.right() - 40.0);

    let rtl = build_directed(&snapshot, Direction::Rtl);
    let wrapper = rect(&rtl, 1);
    assert_eq!(
        rect(&rtl, 2).x,
        wrapper.right() - 40.0,
        "self-start is the inline start, which is the right edge in RTL"
    );
    assert_eq!(
        rect(&rtl, 3).x,
        wrapper.x,
        "self-end is the inline end, which is the left edge in RTL"
    );
}

#[test]
fn rtl_keeps_physical_insets_on_their_explicit_sides() {
    let snapshot = snapshot(
        1,
        vec![element(
            1,
            "wrapper",
            "w-full",
            Vec::new(),
            vec![element(
                2,
                "parent",
                "relative",
                vec![width(300.0), height(100.0)],
                vec![
                    element(
                        3,
                        "left",
                        "absolute left-0",
                        vec![width(20.0), height(10.0)],
                        Vec::new(),
                    ),
                    element(
                        4,
                        "right",
                        "absolute right-0",
                        vec![width(20.0), height(10.0)],
                        Vec::new(),
                    ),
                ],
            )],
        )],
    );
    for direction in [Direction::Ltr, Direction::Rtl] {
        let scene = build_directed(&snapshot, direction);
        let parent = rect(&scene, 2);
        assert_eq!(
            rect(&scene, 3).x,
            parent.x,
            "left-0 stays on the physical left in {direction:?}"
        );
        assert_eq!(
            rect(&scene, 4).x,
            parent.right() - 20.0,
            "right-0 stays on the physical right in {direction:?}"
        );
    }
}

#[test]
fn rtl_mirrors_text_start_and_end_but_not_physical_left_and_right() {
    let snapshot = snapshot(
        1,
        vec![element(
            1,
            "wrapper",
            "w-full",
            Vec::new(),
            vec![
                text_element(2, 12, "", vec![width(200.0)], "ab"),
                text_element(3, 13, "text-left", vec![width(200.0)], "ab"),
                text_element(4, 14, "text-right", vec![width(200.0)], "ab"),
                text_element(5, 15, "text-start", vec![width(200.0)], "ab"),
                text_element(6, 16, "text-end", vec![width(200.0)], "ab"),
            ],
        )],
    );
    let ltr = build_directed(&snapshot, Direction::Ltr);
    for slot in [2, 3, 5] {
        let element = rect(&ltr, slot);
        let glyph = first_glyph_x(&ltr, slot);
        assert!(
            glyph - element.x < 8.0,
            "slot {slot} starts at the left edge in LTR: glyph={glyph} box={element:?}"
        );
    }
    for slot in [4, 6] {
        let element = rect(&ltr, slot);
        let glyph = first_glyph_x(&ltr, slot);
        assert!(
            element.right() - glyph < 40.0,
            "slot {slot} starts at the right edge in LTR: glyph={glyph} box={element:?}"
        );
    }

    let rtl = build_directed(&snapshot, Direction::Rtl);
    for slot in [2, 5] {
        let element = rect(&rtl, slot);
        let glyph = first_glyph_x(&rtl, slot);
        assert!(
            element.right() - glyph < 40.0,
            "slot {slot} starts at the right edge in RTL: glyph={glyph} box={element:?}"
        );
    }
    let left = rect(&rtl, 3);
    assert!(
        first_glyph_x(&rtl, 3) - left.x < 8.0,
        "text-left stays physical in RTL"
    );
    let right = rect(&rtl, 4);
    assert!(
        right.right() - first_glyph_x(&rtl, 4) < 40.0,
        "text-right stays physical in RTL"
    );
    let end = rect(&rtl, 6);
    assert!(
        first_glyph_x(&rtl, 6) - end.x < 8.0,
        "text-end is the inline end, which is the left edge in RTL"
    );
}

#[test]
fn rtl_places_the_scrollbar_on_the_inline_end_edge() {
    let snapshot = snapshot(
        1,
        vec![element(1, "wrapper", "", vec![height(900.0)], Vec::new())],
    );
    let ltr = build_directed(&snapshot, Direction::Ltr);
    let ltr_bar = ltr.scrollbar().expect("overflow has a scrollbar");
    assert_eq!(ltr_bar.track().x, 588.0, "LTR keeps the track on the right");

    let rtl = build_directed(&snapshot, Direction::Rtl);
    let rtl_bar = rtl.scrollbar().expect("overflow has a scrollbar");
    assert_eq!(rtl_bar.track().x, 4.0, "RTL moves the track to the left");
    assert_eq!(rtl_bar.track().width, ltr_bar.track().width);
    assert_eq!(rtl_bar.thumb().height, ltr_bar.thumb().height);
    assert!(rtl_bar.hit(Point::new(8.0, 200.0)));
    assert!(!rtl_bar.hit(Point::new(592.0, 200.0)));

    let scrolled = Scene::build_with(
        &snapshot,
        viewport(),
        &SceneEnv::default()
            .with_direction(Direction::Rtl)
            .with_scroll_offset(120),
        &InteractionPaths::default(),
    )
    .expect("scrolled RTL scene");
    assert_eq!(
        scrolled.scroll_offset(),
        120,
        "direction does not change scroll metrics"
    );
    assert_eq!(scrolled.max_scroll_offset(), rtl.max_scroll_offset());
    assert_eq!(rect(&scrolled, 1).y, rect(&rtl, 1).y - 120.0);
}

#[test]
fn directional_graphics_mirror_only_when_explicitly_marked() {
    let snapshot = snapshot(
        1,
        vec![element(
            1,
            "wrapper",
            "w-full",
            Vec::new(),
            vec![
                element(
                    2,
                    "chevron",
                    "mirror-rtl",
                    vec![width(16.0), height(16.0)],
                    Vec::new(),
                ),
                element(3, "badge", "", vec![width(16.0), height(16.0)], Vec::new()),
            ],
        )],
    );
    let ltr = build_directed(&snapshot, Direction::Ltr);
    let rtl = build_directed(&snapshot, Direction::Rtl);
    assert!(
        !ltr.node(node(2))
            .expect("chevron")
            .resolved_style()
            .mirrored()
    );
    assert!(
        rtl.node(node(2))
            .expect("chevron")
            .resolved_style()
            .mirrored()
    );
    for scene in [&ltr, &rtl] {
        assert!(
            !scene
                .node(node(3))
                .expect("badge")
                .resolved_style()
                .mirrored(),
            "the marker is opt-in, not inherited"
        );
    }
    assert_eq!(
        rect(&rtl, 2).width,
        rect(&ltr, 2).width,
        "mirroring is a paint flag, not a size change"
    );
    assert_eq!(
        rect(&rtl, 2).height,
        rect(&ltr, 2).height,
        "mirroring is a paint flag, not a size change"
    );
}

#[test]
fn direction_changes_force_a_full_retained_layout_rebuild() {
    let snapshot = snapshot(
        1,
        vec![element(
            1,
            "wrapper",
            "flex-row w-full",
            Vec::new(),
            vec![element(
                2,
                "child",
                "",
                vec![width(40.0), height(10.0)],
                Vec::new(),
            )],
        )],
    );
    let mut cache = SceneCache::new();
    let ltr = Scene::build_cached(
        &snapshot,
        viewport(),
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("LTR scene");
    let rtl = Scene::build_cached(
        &snapshot,
        viewport(),
        &SceneEnv::default().with_direction(Direction::Rtl),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("RTL scene");
    assert_eq!(
        rtl.layout_stats().full_rebuilds(),
        1,
        "the direction is a layout input; reuse would keep LTR geometry"
    );
    assert_ne!(
        rect(&ltr, 2).x,
        rect(&rtl, 2).x,
        "the rebuild emits mirrored geometry"
    );
    assert_eq!(rtl.direction(), Direction::Rtl);
}

#[test]
fn anchor_sides_and_alignment_resolve_in_logical_order() {
    for direction in [Direction::Ltr, Direction::Rtl] {
        assert_eq!(AnchorSide::Top.resolve(direction), PhysicalSide::Top);
        assert_eq!(AnchorSide::Bottom.resolve(direction), PhysicalSide::Bottom);
        assert_eq!(AnchorSide::Left.resolve(direction), PhysicalSide::Left);
        assert_eq!(AnchorSide::Right.resolve(direction), PhysicalSide::Right);
    }
    assert_eq!(
        AnchorSide::Start.resolve(Direction::Ltr),
        PhysicalSide::Left
    );
    assert_eq!(
        AnchorSide::Start.resolve(Direction::Rtl),
        PhysicalSide::Right
    );
    assert_eq!(AnchorSide::End.resolve(Direction::Ltr), PhysicalSide::Right);
    assert_eq!(AnchorSide::End.resolve(Direction::Rtl), PhysicalSide::Left);
    assert_eq!(
        AnchorAlign::Start.resolve(AnchorSide::Bottom, Direction::Rtl),
        PhysicalAlign::Right,
        "a bottom overlay aligns its inline start to the right in RTL"
    );
    assert_eq!(
        AnchorAlign::End.resolve(AnchorSide::Start, Direction::Ltr),
        PhysicalAlign::Bottom,
        "left/right overlay sides align on the vertical axis"
    );
    assert_eq!(
        AnchorAlign::End.resolve(AnchorSide::Start, Direction::Rtl),
        PhysicalAlign::Bottom
    );
}

#[test]
fn inline_length_max_constraints_resolve_like_explicit_sizes() {
    let snapshot = snapshot(
        1,
        vec![element(
            1,
            "bounded",
            "flex flex-col",
            vec![
                StyleDeclaration::inline(Property::MaxWidth, StyleValue::Length(px(50.0))),
                StyleDeclaration::inline(Property::MaxHeight, StyleValue::Length(em(2.0))),
            ],
            vec![element(
                2,
                "content",
                "",
                vec![width(200.0), height(200.0)],
                Vec::new(),
            )],
        )],
    );
    let scene = build(&snapshot);
    assert_eq!(
        rect(&scene, 1),
        Rect::new(0.0, 0.0, 50.0, 32.0),
        "inline max-width/max-height clamp the auto-sized box; em resolves against the intrinsic font size"
    );
}
