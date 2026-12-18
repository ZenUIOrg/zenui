//! 验收：grid 布局模式的几何、跨行跨列、自动放置、gap、min/max 与 RTL。
//!
//! 每个用例用封闭 class 词表构造手工快照；布局唯一权威仍是 Taffy。场景矩形、
//! 命中、damage 与辅助功能边界读取同一份发射几何，grid 只替换容器内部的
//! 布局算法，不引入第二套几何。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui::style::StyleList;
use zenui::style::parse_class_literal;
use zenui_presentation::{NodeRef, PresentationSnapshot, SnapshotText};
use zenui_render::{
    Direction, InteractionPaths, PaintCache, Point, Rect, Scene, SceneCache, SceneEnv,
    ScrollOffset, Viewport,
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

/// 顶层 `wrapper` 内的一个 grid 容器；wrapper 的 p-6 给出 24 的固定原点。
fn grid_snapshot(
    revision: u64,
    grid_class: &'static str,
    grid_inline: Vec<StyleDeclaration>,
    children: Vec<SnapshotNode>,
) -> PresentationSnapshot {
    snapshot(
        revision,
        vec![element(
            1,
            "wrapper",
            "p-6",
            Vec::new(),
            vec![element(2, "grid", grid_class, grid_inline, children)],
        )],
    )
}

fn child(slot: u32, class: &'static str, inline: Vec<StyleDeclaration>) -> SnapshotNode {
    element(slot, "item", class, inline, Vec::new())
}

#[test]
fn equal_fr_tracks_split_the_container_and_rows_follow_content() {
    let snapshot = grid_snapshot(
        1,
        "grid grid-cols-2 gap-0",
        vec![width(300.0)],
        vec![
            child(3, "", vec![height(20.0)]),
            child(4, "", vec![height(30.0)]),
        ],
    );
    let scene = build(&snapshot);
    assert_eq!(rect(&scene, 2), Rect::new(24.0, 24.0, 300.0, 30.0));
    // 两列相等：每列 150；行高取该行内容的最大高度。
    assert_rect(&scene, 3, Rect::new(24.0, 24.0, 150.0, 20.0));
    assert_rect(&scene, 4, Rect::new(174.0, 24.0, 150.0, 30.0));
}

#[test]
fn fixed_implicit_tracks_stay_fixed_under_column_flow() {
    let snapshot = grid_snapshot(
        1,
        "grid grid-cols-none grid-flow-col auto-cols-4 gap-0",
        vec![width(100.0)],
        vec![
            child(3, "", vec![height(10.0)]),
            child(4, "", vec![height(10.0)]),
            child(5, "", vec![height(10.0)]),
        ],
    );
    let scene = build(&snapshot);
    // 16 点的隐式固定列；每项占一列、不收缩。
    assert_rect(&scene, 3, Rect::new(24.0, 24.0, 16.0, 10.0));
    assert_rect(&scene, 4, Rect::new(40.0, 24.0, 16.0, 10.0));
    assert_rect(&scene, 5, Rect::new(56.0, 24.0, 16.0, 10.0));
}

#[test]
fn auto_flow_wraps_to_implicit_rows() {
    let snapshot = grid_snapshot(
        1,
        "grid grid-cols-2 gap-0",
        vec![width(300.0)],
        vec![
            child(3, "", vec![height(10.0)]),
            child(4, "", vec![height(10.0)]),
            child(5, "", vec![height(10.0)]),
        ],
    );
    let scene = build(&snapshot);
    assert_rect(&scene, 3, Rect::new(24.0, 24.0, 150.0, 10.0));
    assert_rect(&scene, 4, Rect::new(174.0, 24.0, 150.0, 10.0));
    // 第三项换到隐式第二行；行高由内容决定。
    assert_rect(&scene, 5, Rect::new(24.0, 34.0, 150.0, 10.0));
    assert_eq!(rect(&scene, 2).height, 20.0);
}

#[test]
fn column_spans_cover_multiple_tracks() {
    let snapshot = grid_snapshot(
        1,
        "grid grid-cols-3 gap-0",
        vec![width(300.0)],
        vec![
            child(3, "col-span-2", vec![height(10.0)]),
            child(4, "", vec![height(10.0)]),
            child(5, "", vec![height(10.0)]),
        ],
    );
    let scene = build(&snapshot);
    assert_rect(&scene, 3, Rect::new(24.0, 24.0, 200.0, 10.0));
    assert_rect(&scene, 4, Rect::new(224.0, 24.0, 100.0, 10.0));
    // 第二行是隐式的，只有一项。
    assert_rect(&scene, 5, Rect::new(24.0, 34.0, 100.0, 10.0));
}

#[test]
fn row_spans_cover_multiple_rows() {
    let snapshot = grid_snapshot(
        1,
        "grid grid-cols-2 grid-rows-2 gap-0",
        vec![width(200.0), height(40.0)],
        vec![
            child(3, "row-span-2", Vec::new()),
            child(4, "", Vec::new()),
            child(5, "", Vec::new()),
        ],
    );
    let scene = build(&snapshot);
    assert_rect(&scene, 3, Rect::new(24.0, 24.0, 100.0, 40.0));
    assert_rect(&scene, 4, Rect::new(124.0, 24.0, 100.0, 20.0));
    assert_rect(&scene, 5, Rect::new(124.0, 44.0, 100.0, 20.0));
}

#[test]
fn full_spans_cover_the_explicit_grid_in_both_directions() {
    let snapshot = grid_snapshot(
        1,
        "grid grid-cols-3 grid-rows-2 gap-0",
        vec![width(300.0), height(40.0)],
        vec![child(3, "col-span-full row-span-full", Vec::new())],
    );
    let scene = build(&snapshot);
    assert_rect(&scene, 3, Rect::new(24.0, 24.0, 300.0, 40.0));
}

#[test]
fn dense_flow_backfills_holes_left_by_spans() {
    let items = || {
        vec![
            child(3, "col-span-2", vec![height(10.0)]),
            child(4, "", vec![height(10.0)]),
            child(5, "col-span-2", vec![height(10.0)]),
            child(6, "", vec![height(10.0)]),
        ]
    };
    // 稀疏流：第三项跨两列放不进第二行剩余的列，跳过第二行；第四项
    // 只能继续往下，第二行右边的空单元保留。
    let sparse = grid_snapshot(
        1,
        "grid grid-cols-2 grid-flow-row gap-0",
        vec![width(300.0)],
        items(),
    );
    let scene = build(&sparse);
    assert_rect(&scene, 3, Rect::new(24.0, 24.0, 300.0, 10.0));
    assert_rect(&scene, 4, Rect::new(24.0, 34.0, 150.0, 10.0));
    assert_rect(&scene, 5, Rect::new(24.0, 44.0, 300.0, 10.0));
    assert_rect(&scene, 6, Rect::new(24.0, 54.0, 150.0, 10.0));

    // 密集流：第四项回填第二行剩下的空单元。
    let dense = grid_snapshot(
        1,
        "grid grid-cols-2 grid-flow-row-dense gap-0",
        vec![width(300.0)],
        items(),
    );
    let scene = build(&dense);
    assert_rect(&scene, 3, Rect::new(24.0, 24.0, 300.0, 10.0));
    assert_rect(&scene, 4, Rect::new(24.0, 34.0, 150.0, 10.0));
    assert_rect(&scene, 5, Rect::new(24.0, 44.0, 300.0, 10.0));
    assert_rect(&scene, 6, Rect::new(174.0, 34.0, 150.0, 10.0));
}

#[test]
fn gaps_separate_rows_and_columns() {
    let snapshot = grid_snapshot(
        1,
        "grid grid-cols-2 gap-4",
        vec![width(320.0)],
        vec![
            child(3, "", vec![height(10.0)]),
            child(4, "", vec![height(10.0)]),
            child(5, "", vec![height(10.0)]),
        ],
    );
    let scene = build(&snapshot);
    // 列宽 (320 - 16) / 2 = 152；行间距 16。
    assert_rect(&scene, 3, Rect::new(24.0, 24.0, 152.0, 10.0));
    assert_rect(&scene, 4, Rect::new(192.0, 24.0, 152.0, 10.0));
    assert_rect(&scene, 5, Rect::new(24.0, 50.0, 152.0, 10.0));
    assert_eq!(rect(&scene, 2).height, 36.0);
}

#[test]
fn axis_gaps_override_the_shared_gap() {
    let snapshot = grid_snapshot(
        1,
        "grid grid-cols-2 gap-4 gap-x-2 gap-y-6",
        vec![width(320.0)],
        vec![
            child(3, "", vec![height(10.0)]),
            child(4, "", vec![height(10.0)]),
            child(5, "", vec![height(10.0)]),
        ],
    );
    let scene = build(&snapshot);
    // 列间距 8、行间距 24；列宽 (320 - 8) / 2 = 156。
    assert_rect(&scene, 3, Rect::new(24.0, 24.0, 156.0, 10.0));
    assert_rect(&scene, 4, Rect::new(188.0, 24.0, 156.0, 10.0));
    assert_rect(&scene, 5, Rect::new(24.0, 58.0, 156.0, 10.0));
}

#[test]
fn fixed_auto_rows_stay_fixed_and_auto_rows_follow_content() {
    let fixed = grid_snapshot(
        1,
        "grid grid-cols-1 grid-flow-row auto-rows-4 gap-0",
        vec![width(100.0)],
        vec![child(3, "", Vec::new()), child(4, "", Vec::new())],
    );
    let scene = build(&fixed);
    assert_rect(&scene, 3, Rect::new(24.0, 24.0, 100.0, 16.0));
    assert_rect(&scene, 4, Rect::new(24.0, 40.0, 100.0, 16.0));
    assert_eq!(rect(&scene, 2).height, 32.0);

    let auto = grid_snapshot(
        1,
        "grid grid-cols-1 grid-flow-row auto-rows-auto gap-0",
        vec![width(100.0)],
        vec![
            child(3, "", vec![height(20.0)]),
            child(4, "", vec![height(30.0)]),
        ],
    );
    let scene = build(&auto);
    assert_rect(&scene, 3, Rect::new(24.0, 24.0, 100.0, 20.0));
    assert_rect(&scene, 4, Rect::new(24.0, 44.0, 100.0, 30.0));
    assert_eq!(rect(&scene, 2).height, 50.0);
}

#[test]
fn content_tracks_follow_min_max_and_fixed_sizing() {
    let min = grid_snapshot(
        1,
        "grid grid-cols-min gap-0",
        Vec::new(),
        vec![text_element(3, 13, "", Vec::new(), "alpha beta gamma")],
    );
    let max = grid_snapshot(
        1,
        "grid grid-cols-max gap-0",
        Vec::new(),
        vec![text_element(3, 13, "", Vec::new(), "alpha beta gamma")],
    );
    let min_scene = build(&min);
    let max_scene = build(&max);
    let min_width = rect(&min_scene, 3).width;
    let max_width = rect(&max_scene, 3).width;
    assert!(min_width > 0.0, "a min-content track has content");
    assert!(
        min_width <= max_width,
        "min-content ({min_width}) does not exceed max-content ({max_width})"
    );

    let fixed = grid_snapshot(
        1,
        "grid grid-cols-fixed-4 gap-0",
        Vec::new(),
        vec![child(3, "", vec![height(10.0)])],
    );
    let scene = build(&fixed);
    assert_rect(&scene, 3, Rect::new(24.0, 24.0, 16.0, 10.0));
}

#[test]
fn nested_grids_compose_cell_geometry() {
    let snapshot = grid_snapshot(
        1,
        "grid grid-cols-2 gap-0",
        vec![width(300.0)],
        vec![
            element(
                3,
                "inner",
                "grid grid-cols-2 gap-0",
                Vec::new(),
                vec![
                    child(4, "", vec![height(10.0)]),
                    child(5, "", vec![height(10.0)]),
                ],
            ),
            child(6, "", vec![height(10.0)]),
        ],
    );
    let scene = build(&snapshot);
    assert_rect(&scene, 3, Rect::new(24.0, 24.0, 150.0, 10.0));
    // 内层 grid 的单元格宽 75，和外层第二个单元格并存。
    assert_rect(&scene, 4, Rect::new(24.0, 24.0, 75.0, 10.0));
    assert_rect(&scene, 5, Rect::new(99.0, 24.0, 75.0, 10.0));
    assert_rect(&scene, 6, Rect::new(174.0, 24.0, 150.0, 10.0));
}

#[test]
fn absolute_children_of_a_grid_use_the_containing_block() {
    let snapshot = grid_snapshot(
        1,
        "relative grid grid-cols-2 gap-0",
        vec![width(300.0), height(200.0)],
        vec![
            child(3, "", vec![height(10.0)]),
            child(4, "absolute top-2 left-2", vec![width(20.0), height(20.0)]),
        ],
    );
    let scene = build(&snapshot);
    // 正常流子项只占第一格；绝对定位子项以 grid 容器的边框盒为包含块，
    // 不参与轨道尺寸或兄弟排布。
    assert_rect(&scene, 3, Rect::new(24.0, 24.0, 150.0, 10.0));
    assert_rect(&scene, 4, Rect::new(32.0, 32.0, 20.0, 20.0));
}

#[test]
fn grid_overflow_reports_scroll_metrics_and_translates_children() {
    let snapshot = grid_snapshot(
        1,
        "grid grid-cols-1 gap-0 overflow-y-auto",
        vec![width(100.0), height(100.0)],
        (3..=7)
            .map(|slot| child(slot, "", vec![height(40.0)]))
            .collect(),
    );
    let scene = build(&snapshot);
    let container = scene.scroll_container(Some(node(2))).expect("grid scrolls");
    assert_eq!(container.content_width(), 100.0);
    assert_eq!(container.content_height(), 200.0);
    assert_eq!(container.max_offset(), ScrollOffset::new(0, 100));

    let scrolled = Scene::build_with(
        &snapshot,
        viewport(),
        &SceneEnv::default().with_scroll_offsets([(node(2), ScrollOffset::new(0, 40))]),
        &InteractionPaths::default(),
    )
    .expect("scrolled grid");
    assert_rect(&scrolled, 3, Rect::new(24.0, -16.0, 100.0, 40.0));
    assert_rect(&scrolled, 4, Rect::new(24.0, 24.0, 100.0, 40.0));
    assert_eq!(
        scrolled
            .scroll_container(Some(node(2)))
            .expect("container")
            .offset(),
        ScrollOffset::new(0, 40)
    );
}

#[test]
fn rtl_mirrors_columns_but_keeps_span_semantics() {
    // 容器铺满 wrapper 的内容盒：方向只镜像列顺序，不移动容器自身。
    let snapshot = grid_snapshot(
        1,
        "grid grid-cols-2 gap-0 w-full",
        Vec::new(),
        vec![
            child(3, "", vec![height(10.0)]),
            child(4, "", vec![height(10.0)]),
            child(5, "col-span-full", vec![height(10.0)]),
        ],
    );
    let ltr = build_directed(&snapshot, Direction::Ltr);
    assert_rect(&ltr, 3, Rect::new(24.0, 24.0, 276.0, 10.0));
    assert_rect(&ltr, 4, Rect::new(300.0, 24.0, 276.0, 10.0));
    assert_rect(&ltr, 5, Rect::new(24.0, 34.0, 552.0, 10.0));

    let rtl = build_directed(&snapshot, Direction::Rtl);
    // 列顺序反向：第一项在右，第二项在左；跨列覆盖整行。
    assert_rect(&rtl, 3, Rect::new(300.0, 24.0, 276.0, 10.0));
    assert_rect(&rtl, 4, Rect::new(24.0, 24.0, 276.0, 10.0));
    assert_rect(&rtl, 5, Rect::new(24.0, 34.0, 552.0, 10.0));
}

#[test]
fn hit_damage_and_uia_share_grid_geometry() {
    let first = grid_snapshot(
        1,
        "grid grid-cols-2 gap-0",
        vec![width(300.0)],
        vec![
            child(3, "", vec![height(20.0)]),
            child(4, "", vec![height(20.0)]),
        ],
    );
    let scene = build(&first);
    let left = rect(&scene, 3);
    let right = rect(&scene, 4);
    assert_eq!(
        scene.hit_test(Point::new(left.x + 10.0, left.y + 10.0)),
        Some(node(3))
    );
    assert_eq!(
        scene.hit_test(Point::new(right.x + 10.0, right.y + 10.0)),
        Some(node(4))
    );

    let uia = zenui_render::accessibility::build(&first, &scene, "Grid", true);
    for slot in [2, 3, 4] {
        assert_eq!(
            uia.node(node(slot)).expect("an accessible node").rect(),
            rect(&scene, slot),
            "UIA bounds and scene geometry agree for slot {slot}"
        );
    }

    // 第二个网格项跨两列：几何移动只伤害旧/新位置，并保持同一命中。
    let second = grid_snapshot(
        2,
        "grid grid-cols-2 gap-0",
        vec![width(300.0)],
        vec![
            child(3, "", vec![height(20.0)]),
            child(4, "col-span-2", vec![height(20.0)]),
        ],
    );
    let mut cache = SceneCache::new();
    let mut paint = PaintCache::new();
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();
    let first_scene =
        Scene::build_cached_with_delta(&first, None, viewport(), &env, &paths, &mut cache)
            .expect("first grid scene");
    paint.prepare(&first_scene);
    paint.commit();
    let delta = zenui::presentation::PresentationDelta::between(&first, &second)
        .expect("a contiguous delta");
    let second_scene =
        Scene::build_cached_with_delta(&second, Some(&delta), viewport(), &env, &paths, &mut cache)
            .expect("second grid scene");
    let stats = paint.prepare(&second_scene);
    let moved = rect(&second_scene, 4);
    assert_eq!(moved, Rect::new(24.0, 44.0, 300.0, 20.0));
    assert!(
        stats.damage().intersects(right),
        "damage keeps the old grid rect"
    );
    assert!(
        stats.damage().intersects(moved),
        "damage keeps the new grid rect"
    );
    assert_eq!(
        second_scene.hit_test(Point::new(moved.x + 10.0, moved.y + 10.0)),
        Some(node(4))
    );
}

#[test]
fn an_empty_grid_has_no_geometry_failures() {
    for class in [
        "grid",
        "grid grid-cols-none",
        "grid grid-cols-3 grid-rows-2",
    ] {
        let snapshot = grid_snapshot(1, class, vec![width(100.0), height(50.0)], Vec::new());
        let scene = build(&snapshot);
        assert_eq!(rect(&scene, 2), Rect::new(24.0, 24.0, 100.0, 50.0));
        assert_eq!(scene.hit_test(Point::new(40.0, 40.0)), Some(node(2)));
    }
}

#[test]
fn grid_interops_with_flex_siblings() {
    let snapshot = snapshot(
        1,
        vec![element(
            1,
            "wrapper",
            "flex flex-row w-full",
            vec![height(100.0)],
            vec![
                element(
                    2,
                    "grid",
                    "grid grid-cols-2 gap-0 flex-1",
                    Vec::new(),
                    vec![
                        child(3, "", vec![height(10.0)]),
                        child(4, "", vec![height(10.0)]),
                    ],
                ),
                child(5, "", vec![width(40.0), height(10.0)]),
            ],
        )],
    );
    let scene = build(&snapshot);
    // flex-1 给 grid 剩余宽度 560；两列各 280，固定 sibling 不被挤压。
    assert_eq!(rect(&scene, 2).x, 0.0);
    assert_eq!(rect(&scene, 2).width, 560.0);
    assert_rect(&scene, 3, Rect::new(0.0, rect(&scene, 3).y, 280.0, 10.0));
    assert_eq!(rect(&scene, 4).x, 280.0);
    assert_eq!(rect(&scene, 4).width, 280.0);
    assert_eq!(
        rect(&scene, 5),
        Rect::new(560.0, rect(&scene, 5).y, 40.0, 10.0)
    );
}

#[test]
fn tracks_measure_the_content_box_inside_padding() {
    let snapshot = grid_snapshot(
        1,
        "grid grid-cols-2 gap-0 p-4",
        vec![width(300.0)],
        vec![
            child(3, "", vec![height(10.0)]),
            child(4, "", vec![height(10.0)]),
        ],
    );
    let scene = build(&snapshot);
    // 内容盒 300 - 32 = 268，两列各 134；行高 10，容器高度含上下内边距。
    assert_eq!(rect(&scene, 2), Rect::new(24.0, 24.0, 300.0, 42.0));
    assert_rect(&scene, 3, Rect::new(40.0, 40.0, 134.0, 10.0));
    assert_rect(&scene, 4, Rect::new(174.0, 40.0, 134.0, 10.0));
}

#[test]
fn spans_beyond_the_explicit_template_create_implicit_tracks() {
    let snapshot = grid_snapshot(
        1,
        "grid grid-cols-2 gap-0",
        vec![width(300.0)],
        vec![
            child(3, "col-span-3", vec![height(10.0)]),
            child(4, "", vec![height(10.0)]),
        ],
    );
    let scene = build(&snapshot);
    // 显式两列各 150；跨度自动生成第三列，第一项覆盖三列。
    assert_eq!(rect(&scene, 3).height, 10.0);
    assert!(rect(&scene, 3).width >= 300.0);
    assert_eq!(rect(&scene, 4).y, rect(&scene, 3).bottom());
}

#[test]
fn switching_between_flex_and_grid_relayouts_and_damages_the_cells() {
    let children = || {
        vec![
            child(3, "", vec![height(10.0)]),
            child(4, "", vec![height(10.0)]),
        ]
    };
    let flex = grid_snapshot(1, "flex-col gap-0", vec![width(300.0)], children());
    let grid = grid_snapshot(2, "grid grid-cols-2 gap-0", vec![width(300.0)], children());
    let mut cache = SceneCache::new();
    let mut paint = PaintCache::new();
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();
    let flex_scene =
        Scene::build_cached_with_delta(&flex, None, viewport(), &env, &paths, &mut cache)
            .expect("flex scene");
    paint.prepare(&flex_scene);
    paint.commit();
    let old = rect(&flex_scene, 4);
    let delta =
        zenui::presentation::PresentationDelta::between(&flex, &grid).expect("a contiguous delta");
    let grid_scene =
        Scene::build_cached_with_delta(&grid, Some(&delta), viewport(), &env, &paths, &mut cache)
            .expect("grid scene");
    let stats = paint.prepare(&grid_scene);
    let new = rect(&grid_scene, 4);
    assert_eq!(new, Rect::new(174.0, 24.0, 150.0, 10.0));
    assert!(stats.damage().intersects(old), "damage keeps the flex rect");
    assert!(stats.damage().intersects(new), "damage keeps the grid rect");
}

#[test]
fn horizontal_grid_overflow_reports_content_width() {
    let snapshot = grid_snapshot(
        1,
        "grid grid-cols-none grid-flow-col auto-cols-8 gap-0 overflow-x-auto",
        vec![width(100.0), height(40.0)],
        (3..=7)
            .map(|slot| child(slot, "", vec![height(10.0)]))
            .collect(),
    );
    let scene = build(&snapshot);
    let container = scene.scroll_container(Some(node(2))).expect("grid scrolls");
    // 5 个 32 点隐式列 = 160 点内容宽度。
    assert_eq!(container.content_width(), 160.0);
    assert_eq!(container.max_offset(), ScrollOffset::new(60, 0));

    let scrolled = Scene::build_with(
        &snapshot,
        viewport(),
        &SceneEnv::default().with_scroll_offsets([(node(2), ScrollOffset::new(60, 0))]),
        &InteractionPaths::default(),
    )
    .expect("horizontally scrolled grid");
    assert_rect(&scrolled, 3, Rect::new(-36.0, 24.0, 32.0, 10.0));
    assert_eq!(
        scrolled
            .scroll_container(Some(node(2)))
            .expect("container")
            .offset(),
        ScrollOffset::new(60, 0)
    );
}

#[test]
fn item_size_constraints_clamp_inside_grid_cells() {
    let snapshot = grid_snapshot(
        1,
        "grid grid-cols-2 gap-0",
        vec![width(300.0)],
        vec![
            child(3, "w-10 max-w-4 h-4", Vec::new()),
            child(4, "w-1 min-w-16 h-4", Vec::new()),
        ],
    );
    let scene = build(&snapshot);
    // 最大宽度夹取显式宽度；最小宽度大于显式宽度时最小值胜出。
    assert_rect(&scene, 3, Rect::new(24.0, 24.0, 16.0, 16.0));
    assert_rect(&scene, 4, Rect::new(174.0, 24.0, 64.0, 16.0));
}
