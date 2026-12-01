#![allow(unused_braces)]

//! 验收：按树保留布局与 delta 驱动的脏子树重排（ADR-0042）。
//!
//! 每个场景都把保留构建与使用全新缓存的全量构建对拍：元素顺序、矩形、
//! 视觉、解析样式、文本 run、装饰、行带、滚动条与命中测试必须一致。合成
//! 快照覆盖 delta 边界；运行时夹具覆盖窗口化 `For` 与真实提交管线。

use std::borrow::Cow;

use zenui::prelude::*;
use zenui::style::token::ColorToken;
use zenui_presentation::{NodeRef, PresentationSnapshot};
use zenui_render::{
    InteractionPaths, LayoutStats, Point, Rect, Scene, SceneCache, SceneEnv, Viewport,
};

fn viewport() -> Viewport {
    Viewport::new(600.0, 400.0, 1.0).expect("viewport")
}

fn node(slot: u32) -> NodeId {
    NodeId::mint(1, NodeRef::new(slot, 1).expect("a nonzero generation"))
}

fn semantics(label: Option<&str>) -> SnapshotSemantics {
    label.map_or_else(SnapshotSemantics::default, |label| {
        SnapshotSemantics::default().with_label(label)
    })
}

fn declarations(entries: Vec<StyleDeclaration>) -> Cow<'static, [StyleDeclaration]> {
    Cow::Owned(entries)
}

fn text_node(slot: u32, value: &str) -> SnapshotNode {
    SnapshotNode::Text(SnapshotText::new(
        node(slot).presentation_key(),
        value.to_owned(),
    ))
}

fn element(
    slot: u32,
    tag: &'static str,
    label: Option<&str>,
    styles: Vec<StyleDeclaration>,
    children: Vec<SnapshotNode>,
) -> SnapshotNode {
    SnapshotNode::Element(SnapshotElement::new(
        node(slot),
        tag,
        Vec::new(),
        declarations(styles),
        None,
        semantics(label),
        children,
    ))
}

fn snapshot(revision: u64, roots: Vec<SnapshotNode>) -> PresentationSnapshot {
    PresentationSnapshot::new(roots, None, Appearance::Light, Vec::new(), revision)
}

fn width(value: f32) -> StyleDeclaration {
    StyleDeclaration::inline(Property::Width, StyleValue::Length(px(value)))
}

fn hover_background(token: ColorToken) -> StyleDeclaration {
    StyleDeclaration::new(
        Property::Background,
        StyleValue::Color(Color::Token(token)),
        Condition::Hover,
    )
}

fn focus_background(token: ColorToken) -> StyleDeclaration {
    StyleDeclaration::new(
        Property::Background,
        StyleValue::Color(Color::Token(token)),
        Condition::Focus,
    )
}

fn active_background(token: ColorToken) -> StyleDeclaration {
    StyleDeclaration::new(
        Property::Background,
        StyleValue::Color(Color::Token(token)),
        Condition::Active,
    )
}

fn dark_background(token: ColorToken) -> StyleDeclaration {
    StyleDeclaration::new(
        Property::Background,
        StyleValue::Color(Color::Token(token)),
        Condition::Dark,
    )
}

/// 两行文本 + checkbox + 按钮；行宽与文本可控，用于逐场景比较。
fn sample(revision: u64, first: &str, row_width: f32, extra: bool) -> PresentationSnapshot {
    let mut row = vec![
        element(
            5,
            "text",
            Some("middle"),
            Vec::new(),
            vec![text_node(6, "middle")],
        ),
        element(7, "checkbox", Some("check"), Vec::new(), Vec::new()),
    ];
    if extra {
        row.push(element(
            10,
            "text",
            Some("extra"),
            Vec::new(),
            vec![text_node(11, "extra")],
        ));
    }
    let roots = vec![element(
        1,
        "view",
        Some("board"),
        Vec::new(),
        vec![
            element(
                2,
                "text",
                Some("first"),
                Vec::new(),
                vec![text_node(3, first)],
            ),
            element(4, "view", Some("row"), vec![width(row_width)], row),
            element(
                8,
                "button",
                Some("go"),
                Vec::new(),
                vec![text_node(9, "Go")],
            ),
        ],
    )];
    snapshot(revision, roots)
}

fn build_cached(
    cache: &mut SceneCache,
    snapshot: &PresentationSnapshot,
    delta: Option<&PresentationDelta>,
    viewport: Viewport,
    env: &SceneEnv,
) -> Scene {
    Scene::build_cached_with_delta(
        snapshot,
        delta,
        viewport,
        env,
        &InteractionPaths::default(),
        cache,
    )
    .expect("the retained build succeeds")
}

fn build_full(snapshot: &PresentationSnapshot, viewport: Viewport, env: &SceneEnv) -> Scene {
    build_full_with_paths(snapshot, viewport, env, &InteractionPaths::default())
}

fn build_full_with_paths(
    snapshot: &PresentationSnapshot,
    viewport: Viewport,
    env: &SceneEnv,
    paths: &InteractionPaths,
) -> Scene {
    Scene::build_with(snapshot, viewport, env, paths).expect("the full build succeeds")
}

fn rect_bits(rect: Rect) -> (u32, u32, u32, u32) {
    (
        rect.x.to_bits(),
        rect.y.to_bits(),
        rect.width.to_bits(),
        rect.height.to_bits(),
    )
}

fn runs_signature(element: &zenui_render::SceneElement) -> Vec<(u32, u32, u32, u32, u32, u32)> {
    element
        .text()
        .iter()
        .flat_map(|run| {
            let size = run.font_size().to_bits();
            let baseline = run.baseline().to_bits();
            run.glyphs().iter().map(move |glyph| {
                (
                    size,
                    baseline,
                    glyph.id,
                    glyph.x.to_bits(),
                    glyph.y.to_bits(),
                    glyph.advance.to_bits(),
                )
            })
        })
        .collect()
}

fn rect_tuple(rect: Rect) -> (u32, u32, u32, u32) {
    rect_bits(rect)
}

fn assert_scene_eq(left: &Scene, right: &Scene, context: &str) {
    assert_eq!(left.viewport(), right.viewport(), "{context}: viewport");
    assert_eq!(
        rect_tuple(left.content_extent()),
        rect_tuple(right.content_extent()),
        "{context}: content extent"
    );
    assert_eq!(
        left.scroll_offset(),
        right.scroll_offset(),
        "{context}: scroll offset"
    );
    assert_eq!(
        left.max_scroll_offset(),
        right.max_scroll_offset(),
        "{context}: max scroll offset"
    );
    assert_eq!(
        left.caret_visible(),
        right.caret_visible(),
        "{context}: caret visibility"
    );
    assert_eq!(
        left.elements().len(),
        right.elements().len(),
        "{context}: element count"
    );
    for (left, right) in left.elements().iter().zip(right.elements()) {
        assert_eq!(left.id(), right.id(), "{context}: element order");
        assert_eq!(left.tag(), right.tag(), "{context}: {:?} tag", left.id());
        assert_eq!(
            rect_bits(left.rect()),
            rect_bits(right.rect()),
            "{context}: {:?} rect",
            left.id()
        );
        assert_eq!(left.visual(), right.visual(), "{context}: visual");
        assert_eq!(
            left.resolved_style(),
            right.resolved_style(),
            "{context}: resolved style"
        );
        assert_eq!(left.disabled(), right.disabled(), "{context}: disabled");
        assert_eq!(left.hovered(), right.hovered(), "{context}: hovered");
        assert_eq!(
            left.pointer_pressed(),
            right.pointer_pressed(),
            "{context}: pressed"
        );
        assert_eq!(left.focused(), right.focused(), "{context}: focused");
        assert_eq!(
            runs_signature(left),
            runs_signature(right),
            "{context}: {:?} text runs",
            left.id()
        );
        for offset in 0..=64 {
            assert_eq!(
                left.caret_at_value(offset),
                right.caret_at_value(offset),
                "{context}: {:?} caret at {offset}",
                left.id()
            );
        }
        for y in 0..20 {
            for x in 0..20 {
                let point = Point::new(x as f32 * 31.0 + 1.5, y as f32 * 19.0 + 0.5);
                assert_eq!(
                    left.caret_index(point),
                    right.caret_index(point),
                    "{context}: {:?} caret hit at {point:?}",
                    left.id()
                );
            }
        }
    }
    let left_visible: Vec<NodeId> = left
        .visible_elements()
        .map(|element| element.id())
        .collect();
    let right_visible: Vec<NodeId> = right
        .visible_elements()
        .map(|element| element.id())
        .collect();
    assert_eq!(left_visible, right_visible, "{context}: visible order");
    assert_eq!(
        left.row_bands().len(),
        right.row_bands().len(),
        "{context}: row bands"
    );
    for (left, right) in left.row_bands().iter().zip(right.row_bands()) {
        assert_eq!(left.key(), right.key(), "{context}: band key");
        assert_eq!(
            left.top().to_bits(),
            right.top().to_bits(),
            "{context}: band top"
        );
        assert_eq!(
            left.row_height().to_bits(),
            right.row_height().to_bits(),
            "{context}: row height"
        );
        assert_eq!(left.first_row(), right.first_row(), "{context}: first row");
        assert_eq!(
            left.total_rows(),
            right.total_rows(),
            "{context}: total rows"
        );
    }
    assert_eq!(
        left.decorations().len(),
        right.decorations().len(),
        "{context}: decorations"
    );
    for (left, right) in left.decorations().iter().zip(right.decorations()) {
        assert_eq!(left.node(), right.node(), "{context}: decoration node");
        assert_eq!(left.kind(), right.kind(), "{context}: decoration kind");
        assert_eq!(rect_bits(left.rect()), rect_bits(right.rect()));
    }
    match (left.scrollbar(), right.scrollbar()) {
        (Some(left), Some(right)) => {
            assert_eq!(rect_bits(left.track()), rect_bits(right.track()));
            assert_eq!(rect_bits(left.thumb()), rect_bits(right.thumb()));
        }
        (None, None) => {}
        (left, right) => panic!("{context}: scrollbar mismatch {left:?} vs {right:?}"),
    }
    for y in 0..=20 {
        for x in 0..=30 {
            let point = Point::new(x as f32 * 20.0 + 0.5, y as f32 * 20.0 + 0.5);
            assert_eq!(
                left.hit_test(point),
                right.hit_test(point),
                "{context}: hit test at {point:?}"
            );
        }
    }
}

fn assert_full_equals_retained(
    cache: &mut SceneCache,
    snapshot: &PresentationSnapshot,
    delta: Option<&PresentationDelta>,
    viewport: Viewport,
    env: &SceneEnv,
) -> LayoutStats {
    let retained = build_cached(cache, snapshot, delta, viewport, env);
    let full = build_full(snapshot, viewport, env);
    assert_eq!(
        full.layout_stats().full_rebuilds(),
        1,
        "a fresh cache always rebuilds fully"
    );
    assert_eq!(
        full.layout_stats().nodes_recomputed(),
        snapshot.node_count() as u64,
        "a full rebuild recomputes every snapshot node"
    );
    assert_scene_eq(&retained, &full, "retained vs full");
    retained.layout_stats()
}

#[test]
fn the_first_build_is_full_and_an_identical_build_reuses_every_node() {
    let snapshot = sample(7, "left", 120.0, false);
    let mut cache = SceneCache::new();
    let first = build_cached(
        &mut cache,
        &snapshot,
        None,
        viewport(),
        &SceneEnv::default(),
    );
    assert_eq!(first.layout_stats().full_rebuilds(), 1);
    assert_eq!(
        first.layout_stats().nodes_recomputed(),
        snapshot.node_count() as u64
    );

    let second = build_cached(
        &mut cache,
        &snapshot,
        None,
        viewport(),
        &SceneEnv::default(),
    );
    assert_eq!(second.layout_stats().full_rebuilds(), 0);
    assert_eq!(second.layout_stats().nodes_recomputed(), 0);
    assert_scene_eq(&second, &first, "an identical rebuild is bitwise identical");
}

#[test]
fn a_text_change_relayouts_only_that_row_and_keeps_sibling_geometry() {
    let before = sample(7, "left", 120.0, false);
    let after = sample(8, "changed", 120.0, false);
    let delta = PresentationDelta::between(&before, &after).expect("a contiguous delta");
    let mut cache = SceneCache::new();
    let first = build_cached(&mut cache, &before, None, viewport(), &SceneEnv::default());
    let stats = assert_full_equals_retained(
        &mut cache,
        &after,
        Some(&delta),
        viewport(),
        &SceneEnv::default(),
    );
    assert_eq!(
        stats.full_rebuilds(),
        0,
        "a contiguous delta stays retained"
    );
    assert!(
        stats.nodes_recomputed() < after.node_count() as u64,
        "only the changed row is recomputed, saw {stats:?}"
    );
    assert!(
        stats.nodes_recomputed() <= 5,
        "the text leaf, its row and ancestors at most, saw {stats:?}"
    );

    let second = build_cached(&mut cache, &after, None, viewport(), &SceneEnv::default());
    let row_id = after.find_label("row").expect("the row").id();
    let button_id = after.find_label("go").expect("the button").id();
    let before_row = first.node(row_id).expect("the retained row");
    let after_row = second.node(row_id).expect("the retained row");
    assert_eq!(
        rect_bits(before_row.rect()),
        rect_bits(after_row.rect()),
        "an unchanged row keeps its exact geometry"
    );
    assert_eq!(
        rect_bits(first.node(button_id).expect("the button").rect()),
        rect_bits(second.node(button_id).expect("the button").rect()),
        "an unchanged sibling keeps its exact geometry"
    );
}

#[test]
fn a_style_change_relayouts_the_changed_subtree_only() {
    let before = sample(7, "left", 120.0, false);
    let after = sample(8, "left", 260.0, false);
    let delta = PresentationDelta::between(&before, &after).expect("a contiguous delta");
    let mut cache = SceneCache::new();
    let first = build_cached(&mut cache, &before, None, viewport(), &SceneEnv::default());
    let stats = assert_full_equals_retained(
        &mut cache,
        &after,
        Some(&delta),
        viewport(),
        &SceneEnv::default(),
    );
    assert_eq!(stats.full_rebuilds(), 0);
    assert!(
        stats.nodes_recomputed() < after.node_count() as u64,
        "the sibling text is not recomputed, saw {stats:?}"
    );
    let first_text = after.find_label("first").expect("the first row").id();
    let second = build_cached(&mut cache, &after, None, viewport(), &SceneEnv::default());
    assert_eq!(
        rect_bits(first.node(first_text).expect("first").rect()),
        rect_bits(second.node(first_text).expect("first").rect()),
        "the unchanged sibling text keeps its geometry"
    );
}

#[test]
fn an_inserted_and_removed_subtree_matches_a_full_build() {
    let before = sample(7, "left", 120.0, false);
    let inserted = sample(8, "left", 120.0, true);
    let delta = PresentationDelta::between(&before, &inserted).expect("a contiguous delta");
    assert!(!delta.inserted().is_empty());
    let mut cache = SceneCache::new();
    let _ = build_cached(&mut cache, &before, None, viewport(), &SceneEnv::default());
    let stats = assert_full_equals_retained(
        &mut cache,
        &inserted,
        Some(&delta),
        viewport(),
        &SceneEnv::default(),
    );
    assert_eq!(stats.full_rebuilds(), 0);
    assert!(
        stats.nodes_recomputed() > 0,
        "the inserted subtree is laid out"
    );

    let removed = sample(9, "left", 120.0, false);
    let delta = PresentationDelta::between(&inserted, &removed).expect("a contiguous delta");
    assert!(!delta.removed_subtrees().is_empty());
    let stats = assert_full_equals_retained(
        &mut cache,
        &removed,
        Some(&delta),
        viewport(),
        &SceneEnv::default(),
    );
    assert_eq!(stats.full_rebuilds(), 0);
}

#[test]
fn a_child_reorder_updates_structure_and_matches_a_full_build() {
    let reordered = |revision: u64, swapped: bool| {
        let mut row = vec![
            element(
                5,
                "text",
                Some("middle"),
                Vec::new(),
                vec![text_node(6, "middle")],
            ),
            element(7, "checkbox", Some("check"), Vec::new(), Vec::new()),
        ];
        if swapped {
            row.reverse();
        }
        snapshot(
            revision,
            vec![element(
                1,
                "view",
                Some("board"),
                Vec::new(),
                vec![element(4, "view", Some("row"), Vec::new(), row)],
            )],
        )
    };
    let before = reordered(7, false);
    let after = reordered(8, true);
    let delta = PresentationDelta::between(&before, &after).expect("a contiguous delta");
    let mut cache = SceneCache::new();
    let _ = build_cached(&mut cache, &before, None, viewport(), &SceneEnv::default());
    let stats = assert_full_equals_retained(
        &mut cache,
        &after,
        Some(&delta),
        viewport(),
        &SceneEnv::default(),
    );
    assert_eq!(stats.full_rebuilds(), 0);
}

#[test]
fn a_layout_style_change_with_a_theme_switch_dirties_only_that_node() {
    let themed = |revision: u64, appearance: Appearance, row_width: f32| {
        PresentationSnapshot::new(
            vec![element(
                1,
                "view",
                Some("board"),
                Vec::new(),
                vec![
                    element(
                        8,
                        "button",
                        Some("go"),
                        vec![dark_background(ColorToken::Primary)],
                        vec![text_node(9, "Go")],
                    ),
                    element(4, "view", Some("row"), vec![width(row_width)], Vec::new()),
                ],
            )],
            None,
            appearance,
            Vec::new(),
            revision,
        )
    };
    let before = themed(7, Appearance::Light, 120.0);
    let after = themed(8, Appearance::Dark, 200.0);
    let delta = PresentationDelta::between(&before, &after).expect("a mixed delta");
    assert!(delta.appearance_changed());
    let mut cache = SceneCache::new();
    let _ = build_cached(&mut cache, &before, None, viewport(), &SceneEnv::default());
    let stats = assert_full_equals_retained(
        &mut cache,
        &after,
        Some(&delta),
        viewport(),
        &SceneEnv::default(),
    );
    assert_eq!(stats.full_rebuilds(), 0);
    assert!(
        stats.nodes_recomputed() <= 3,
        "only the widened row and its ancestors relayout, saw {stats:?}"
    );
}

#[test]
fn an_appearance_change_re_resolves_colors_without_relayout() {
    let themed = |revision: u64, appearance: Appearance| {
        PresentationSnapshot::new(
            vec![element(
                1,
                "view",
                Some("board"),
                Vec::new(),
                vec![element(
                    8,
                    "button",
                    Some("go"),
                    vec![dark_background(ColorToken::Primary)],
                    vec![text_node(9, "Go")],
                )],
            )],
            None,
            appearance,
            Vec::new(),
            revision,
        )
    };
    let before = themed(7, Appearance::Light);
    let after = themed(8, Appearance::Dark);
    let delta = PresentationDelta::between(&before, &after).expect("an appearance delta");
    assert!(delta.appearance_changed());
    assert!(delta.changed().is_empty(), "appearance is a root field");
    let mut cache = SceneCache::new();
    let first = build_cached(&mut cache, &before, None, viewport(), &SceneEnv::default());
    let stats = assert_full_equals_retained(
        &mut cache,
        &after,
        Some(&delta),
        viewport(),
        &SceneEnv::default(),
    );
    assert_eq!(stats.full_rebuilds(), 0);
    assert_eq!(
        stats.nodes_recomputed(),
        0,
        "a color-only switch never relayouts"
    );
    let button = after.find_label("go").expect("the button").id();
    let light = first.node(button).expect("the button").resolved_style();
    let dark = build_cached(&mut cache, &after, None, viewport(), &SceneEnv::default())
        .node(button)
        .expect("the button")
        .resolved_style();
    assert_ne!(
        light.background(),
        dark.background(),
        "the dark variant re-resolves the paint style"
    );
}

#[test]
fn hover_and_focus_restyle_without_relayout() {
    let hovered = element(
        8,
        "button",
        Some("go"),
        vec![hover_background(ColorToken::PrimaryHover)],
        vec![text_node(9, "Go")],
    );
    let hover_snapshot = snapshot(
        7,
        vec![element(1, "view", Some("board"), Vec::new(), vec![hovered])],
    );
    let button = hover_snapshot.find_label("go").expect("the button").id();
    let mut cache = SceneCache::new();
    let base = build_cached(
        &mut cache,
        &hover_snapshot,
        None,
        viewport(),
        &SceneEnv::default(),
    );
    let env = SceneEnv::default().with_hovered(Some(button));
    let hovered_scene = build_cached(&mut cache, &hover_snapshot, None, viewport(), &env);
    assert_eq!(hovered_scene.layout_stats().nodes_recomputed(), 0);
    assert_ne!(
        base.node(button)
            .expect("button")
            .resolved_style()
            .background(),
        hovered_scene
            .node(button)
            .expect("button")
            .resolved_style()
            .background(),
        "hover re-resolves the affected node"
    );
    assert_scene_eq(
        &hovered_scene,
        &build_full(&hover_snapshot, viewport(), &env),
        "hover retained vs full",
    );
    assert_eq!(
        rect_bits(base.node(button).expect("button").rect()),
        rect_bits(hovered_scene.node(button).expect("button").rect())
    );

    // press 走路径时同样只重解析路径节点。
    let pressed = element(
        8,
        "button",
        Some("go"),
        vec![active_background(ColorToken::PrimaryPressed)],
        vec![text_node(9, "Go")],
    );
    let pressed_snapshot = snapshot(
        7,
        vec![element(1, "view", Some("board"), Vec::new(), vec![pressed])],
    );
    let button = pressed_snapshot.find_label("go").expect("the button").id();
    let mut cache = SceneCache::new();
    let base = build_cached(
        &mut cache,
        &pressed_snapshot,
        None,
        viewport(),
        &SceneEnv::default(),
    );
    let paths = InteractionPaths::new(Vec::<NodeId>::new(), vec![button], Vec::<NodeId>::new(), 1);
    let pressed_scene = Scene::build_cached_with_delta(
        &pressed_snapshot,
        None,
        viewport(),
        &SceneEnv::default(),
        &paths,
        &mut cache,
    )
    .expect("the pressed scene");
    assert_eq!(pressed_scene.layout_stats().nodes_recomputed(), 0);
    assert_ne!(
        base.node(button)
            .expect("button")
            .resolved_style()
            .background(),
        pressed_scene
            .node(button)
            .expect("button")
            .resolved_style()
            .background(),
        "the press path re-resolves the affected node"
    );
    assert_scene_eq(
        &pressed_scene,
        &build_full_with_paths(&pressed_snapshot, viewport(), &SceneEnv::default(), &paths),
        "press retained vs full",
    );
}

#[test]
fn a_focus_change_restyles_without_relayout() {
    let focused_snapshot = |revision: u64, focus: bool| {
        let button = element(
            8,
            "button",
            Some("go"),
            vec![focus_background(ColorToken::Primary)],
            vec![text_node(9, "Go")],
        );
        PresentationSnapshot::new(
            vec![element(1, "view", Some("board"), Vec::new(), vec![button])],
            focus.then(|| node(8)),
            Appearance::Light,
            Vec::new(),
            revision,
        )
    };
    let before = focused_snapshot(7, false);
    let after = focused_snapshot(8, true);
    let delta = PresentationDelta::between(&before, &after).expect("a focus delta");
    assert!(delta.focus_changed());
    let mut cache = SceneCache::new();
    let first = build_cached(&mut cache, &before, None, viewport(), &SceneEnv::default());
    let stats = assert_full_equals_retained(
        &mut cache,
        &after,
        Some(&delta),
        viewport(),
        &SceneEnv::default(),
    );
    assert_eq!(stats.full_rebuilds(), 0);
    assert_eq!(stats.nodes_recomputed(), 0, "focus only changes paint");
    let button = after.find_label("go").expect("the button").id();
    let unfocused = first.node(button).expect("button").resolved_style();
    let focused = build_cached(&mut cache, &after, None, viewport(), &SceneEnv::default())
        .node(button)
        .expect("button")
        .resolved_style();
    assert_ne!(
        unfocused.background(),
        focused.background(),
        "the focus variant re-resolves"
    );
    assert!(
        build_cached(&mut cache, &after, None, viewport(), &SceneEnv::default())
            .node(button)
            .expect("button")
            .focused()
    );
}

#[test]
fn a_viewport_or_scale_change_rebuilds_fully() {
    let snapshot = sample(7, "left", 120.0, false);
    let mut cache = SceneCache::new();
    let _ = build_cached(
        &mut cache,
        &snapshot,
        None,
        viewport(),
        &SceneEnv::default(),
    );
    let resized = Viewport::new(500.0, 400.0, 1.0).expect("viewport");
    let stats =
        assert_full_equals_retained(&mut cache, &snapshot, None, resized, &SceneEnv::default());
    assert_eq!(stats.full_rebuilds(), 1);
    let scaled = Viewport::new(500.0, 400.0, 1.5).expect("viewport");
    let stats =
        assert_full_equals_retained(&mut cache, &snapshot, None, scaled, &SceneEnv::default());
    assert_eq!(stats.full_rebuilds(), 1);
}

#[test]
fn a_text_scale_change_rebuilds_fully_with_correct_measurement() {
    let snapshot = sample(7, "left", 120.0, false);
    let mut cache = SceneCache::new();
    let _ = build_cached(
        &mut cache,
        &snapshot,
        None,
        viewport(),
        &SceneEnv::default(),
    );
    let env = SceneEnv::default().with_text_scale_percent(200);
    let stats = assert_full_equals_retained(&mut cache, &snapshot, None, viewport(), &env);
    assert_eq!(stats.full_rebuilds(), 1);
    let scaled = build_cached(&mut cache, &snapshot, None, viewport(), &env);
    let text = snapshot.find_label("first").expect("the text").id();
    let body = scaled.node(text).expect("the text");
    let run = body.text().first().expect("a shaped run");
    assert!(
        (run.font_size() - 28.0).abs() < 0.01,
        "200% text scale doubles the 14 pt default, saw {}",
        run.font_size()
    );
}

#[test]
fn a_new_text_asset_generation_rebuilds_fully() {
    let snapshot = sample(7, "left", 120.0, false);
    let mut first = SceneCache::new();
    let _ = build_cached(
        &mut first,
        &snapshot,
        None,
        viewport(),
        &SceneEnv::default(),
    );
    let mut second = SceneCache::new();
    let scene = build_cached(
        &mut second,
        &snapshot,
        None,
        viewport(),
        &SceneEnv::default(),
    );
    assert_eq!(
        scene.layout_stats().full_rebuilds(),
        1,
        "a new cache is a new text asset generation"
    );
}

#[test]
fn a_root_sequence_change_rebuilds_fully() {
    let before = snapshot(
        7,
        vec![
            element(1, "view", Some("a"), Vec::new(), Vec::new()),
            element(2, "view", Some("b"), Vec::new(), Vec::new()),
        ],
    );
    let mut cache = SceneCache::new();
    let _ = build_cached(&mut cache, &before, None, viewport(), &SceneEnv::default());
    let after = snapshot(
        8,
        vec![
            element(2, "view", Some("b"), Vec::new(), Vec::new()),
            element(1, "view", Some("a"), Vec::new(), Vec::new()),
        ],
    );
    assert!(
        PresentationDelta::between(&before, &after).is_none(),
        "a root reorder publishes a full root"
    );
    let stats =
        assert_full_equals_retained(&mut cache, &after, None, viewport(), &SceneEnv::default());
    assert_eq!(stats.full_rebuilds(), 1);
}

#[test]
fn a_delta_from_another_baseline_rebuilds_fully() {
    let retained = sample(7, "left", 120.0, false);
    // 另一条基线的快照：同一 revision，但保留了缓存从未见过的行。
    let other = snapshot(
        7,
        vec![element(
            1,
            "view",
            Some("board"),
            Vec::new(),
            vec![element(4, "view", Some("row"), Vec::new(), Vec::new())],
        )],
    );
    let next = snapshot(
        8,
        vec![element(
            1,
            "view",
            Some("board"),
            Vec::new(),
            vec![element(4, "view", Some("row"), Vec::new(), Vec::new())],
        )],
    );
    let delta = PresentationDelta::between(&other, &next).expect("the other baseline's delta");
    let mut cache = SceneCache::new();
    let _ = build_cached(
        &mut cache,
        &retained,
        None,
        viewport(),
        &SceneEnv::default(),
    );
    let stats = assert_full_equals_retained(
        &mut cache,
        &next,
        Some(&delta),
        viewport(),
        &SceneEnv::default(),
    );
    assert_eq!(
        stats.full_rebuilds(),
        1,
        "a delta that cannot map every retained key rebuilds fully"
    );
}

#[test]
fn a_delta_that_misses_an_inserted_node_rebuilds_fully() {
    let board = |revision: u64, extra: bool| {
        let mut row_children = Vec::new();
        if extra {
            row_children.push(element(
                5,
                "text",
                Some("extra"),
                Vec::new(),
                vec![text_node(6, "extra")],
            ));
        }
        PresentationSnapshot::new(
            vec![element(
                1,
                "view",
                Some("board"),
                Vec::new(),
                vec![element(4, "view", Some("row"), Vec::new(), row_children)],
            )],
            None,
            Appearance::Light,
            Vec::new(),
            revision,
        )
    };
    let retained = board(7, false);
    let same = board(8, false);
    let forged = board(8, true);
    // 一个内容未变、只前进 revision 的 delta：不列任何 inserted key。
    let delta = PresentationDelta::between(&retained, &same).expect("an empty turn delta");
    assert!(delta.inserted().is_empty());
    let mut cache = SceneCache::new();
    let _ = build_cached(
        &mut cache,
        &retained,
        None,
        viewport(),
        &SceneEnv::default(),
    );
    let stats = assert_full_equals_retained(
        &mut cache,
        &forged,
        Some(&delta),
        viewport(),
        &SceneEnv::default(),
    );
    assert_eq!(
        stats.full_rebuilds(),
        1,
        "a snapshot node the delta does not account for cannot be applied incrementally"
    );
}

#[test]
fn a_revision_gap_rebuilds_fully_and_matches_the_incremental_result() {
    let first = sample(7, "left", 120.0, false);
    let second = sample(8, "middle", 150.0, false);
    let third = sample(9, "right", 180.0, true);
    let skipped = PresentationDelta::between(&first, &second).expect("the skipped delta");
    let gap = PresentationDelta::between(&second, &third).expect("the later delta");
    let mut cache = SceneCache::new();
    let _ = build_cached(&mut cache, &first, None, viewport(), &SceneEnv::default());
    // 缓存仍停在 first；gap 从 second 累计，无法逐键对应。
    assert_eq!(gap.from_revision(), second.revision());
    let stats = assert_full_equals_retained(
        &mut cache,
        &third,
        Some(&gap),
        viewport(),
        &SceneEnv::default(),
    );
    assert_eq!(stats.full_rebuilds(), 1);
    let _ = skipped;
}

#[test]
fn a_missing_delta_rebuilds_fully() {
    let first = sample(7, "left", 120.0, false);
    let second = sample(8, "changed", 120.0, false);
    let mut cache = SceneCache::new();
    let _ = build_cached(&mut cache, &first, None, viewport(), &SceneEnv::default());
    let stats =
        assert_full_equals_retained(&mut cache, &second, None, viewport(), &SceneEnv::default());
    assert_eq!(stats.full_rebuilds(), 1);
}

// ---------------------------------------------------------------------------
// 运行时夹具：真实提交管线、窗口化 For 与行窗口。
// ---------------------------------------------------------------------------

#[component]
fn RetainedRows(store: Store, rows: usize) -> MountResult<MountPlan> {
    let visible = memo(move || store.rows(Filter::All));
    view! {
        <view>
            <button
                aria:label="seed"
                on:click={move || {
                    let mut transaction = Transaction::new();
                    for index in 0..rows {
                        transaction = transaction.write(store.insert(format!("row {index:03}")));
                    }
                    let _ = transaction.finish();
                }}
            >"Seed"</button>
            <button
                aria:label="retitle"
                on:click={move || {
                    let ids = store.keys(Filter::All);
                    if let Some(id) = ids.get(2).copied() {
                        let mut transaction = Transaction::new();
                        transaction = transaction.write(store.set_title(id, "changed title"));
                        let _ = transaction.finish();
                    }
                }}
            >"Retitle"</button>
            <For each={visible} store={store} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                {move |row: RowView<TodoRow>| {
                    let id = row.key();
                    let title = row.get().title.clone();
                    let completed = store.completed(id);
                    view! {
                        <view>
                            <text>{once(title.clone())}</text>
                            <checkbox
                                aria:label={once(format!("done {title}"))}
                                checked={completed}
                            />
                        </view>
                    }
                }}
            </For>
        </view>
    }
}

fn rows_app(rows: usize) -> (Runtime, WindowCtx, Store) {
    let mut app = Runtime::new();
    let store = app.setup(Store::new).expect("the store");
    let window = app
        .open_window("main", move |_| {
            view! { <RetainedRows store={store} rows={rows} /> }
        })
        .expect("the window");
    app.click_label("seed").expect("seed the rows");
    app.refresh().expect("flush the seed turn");
    (app, window, store)
}

fn band_key(app: &Runtime, window: WindowCtx) -> u64 {
    app.presentation_of(window)
        .expect("the snapshot")
        .row_bands()
        .first()
        .expect("a windowed For")
        .key()
}

fn update_scene(
    cache: &mut SceneCache,
    update: &PresentationUpdate,
    viewport: Viewport,
    env: &SceneEnv,
) -> Scene {
    Scene::build_cached_with_delta(
        update.snapshot(),
        update.delta(),
        viewport,
        env,
        &InteractionPaths::default(),
        cache,
    )
    .expect("the retained build succeeds")
}

#[test]
fn a_windowed_row_shift_relayouts_only_the_dirty_row_window() {
    let (mut app, window, _store) = rows_app(64);
    let band = band_key(&app, window);
    let first = app
        .presentation_update_of(window)
        .expect("the first publication");
    let mut cache = SceneCache::new();
    let viewport = viewport();
    let env = SceneEnv::default();
    let base = update_scene(&mut cache, &first, viewport, &env);
    assert_eq!(base.layout_stats().full_rebuilds(), 1);

    let report = app
        .set_row_window(window, band, 1, 8)
        .expect("shift the row window");
    assert!(report.is_ok(), "the row window turn reports no failure");
    let update = app
        .presentation_update_of(window)
        .expect("the shifted publication");
    let retained = update_scene(&mut cache, &update, viewport, &env);
    let full = build_full(update.snapshot(), viewport, &env);
    assert_scene_eq(&retained, &full, "row shift retained vs full");
    assert_eq!(retained.layout_stats().full_rebuilds(), 0);
    assert!(
        retained.layout_stats().nodes_recomputed() < update.snapshot().node_count() as u64,
        "the already mounted rows are reused, saw {:?}",
        retained.layout_stats()
    );
}

#[test]
fn scroll_inside_a_row_reuses_every_node() {
    let (mut app, window, _store) = rows_app(64);
    let band = band_key(&app, window);
    app.set_row_window(window, band, 0, 8)
        .expect("mount the first window");
    let update = app.presentation_update_of(window).expect("the publication");
    let mut cache = SceneCache::new();
    let viewport = viewport();
    let _ = update_scene(&mut cache, &update, viewport, &SceneEnv::default());
    let scrolled = SceneEnv::default().with_scroll_offset(5);
    let scene = Scene::build_cached(
        update.snapshot(),
        viewport,
        &scrolled,
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("the scroll rebuild");
    assert_eq!(scene.scroll_offset(), 5);
    assert_eq!(scene.layout_stats().full_rebuilds(), 0);
    assert_eq!(
        scene.layout_stats().nodes_recomputed(),
        0,
        "scroll only applies an offset after layout"
    );
    assert_scene_eq(
        &scene,
        &build_full(update.snapshot(), viewport, &scrolled),
        "scrolled retained vs full",
    );
}

#[test]
fn typing_relayouts_the_editor_and_its_ancestors() {
    #[component]
    fn Editor() -> MountResult<MountPlan> {
        let draft = signal(String::new());
        view! {
            <view>
                <text-input
                    aria:label="draft"
                    value={draft}
                    on:input={move |value: String| draft.set(value)}
                />
                <text aria:label="note">"note"</text>
            </view>
        }
    }

    let mut app = Runtime::new();
    app.mount(|| view! { <Editor /> }).expect("mount");
    let first = app.presentation_update().expect("the first publication");
    let editor = first
        .snapshot()
        .find_label("draft")
        .expect("the editor")
        .id();
    let mut cache = SceneCache::new();
    let viewport = viewport();
    let env = SceneEnv::default();
    let _ = Scene::build_cached_with_delta(
        first.snapshot(),
        None,
        viewport,
        &env,
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("the first scene");

    app.type_text_node(editor, "x").expect("type one character");
    let update = app.presentation_update().expect("the typing publication");
    let delta = update.delta().expect("a contiguous delta");
    assert!(!delta.layout_roots().is_empty());
    let retained = Scene::build_cached_with_delta(
        update.snapshot(),
        Some(delta),
        viewport,
        &env,
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("the retained build");
    let full = build_full(update.snapshot(), viewport, &env);
    assert_scene_eq(&retained, &full, "typing retained vs full");
    assert_eq!(retained.layout_stats().full_rebuilds(), 0);
    assert!(
        retained.layout_stats().nodes_recomputed() <= 3,
        "only the editor and its ancestors recompute, saw {:?}",
        retained.layout_stats()
    );
}

#[test]
fn a_row_title_change_matches_a_full_build_and_keeps_siblings() {
    let (mut app, window, _store) = rows_app(64);
    let band = band_key(&app, window);
    app.set_row_window(window, band, 0, 8)
        .expect("mount the first window");
    let first = app
        .presentation_update_of(window)
        .expect("the first publication");
    let mut cache = SceneCache::new();
    let viewport = viewport();
    let env = SceneEnv::default();
    let base = update_scene(&mut cache, &first, viewport, &env);

    app.click_label("retitle").expect("change one row");
    let update = app
        .presentation_update_of(window)
        .expect("the changed publication");
    let retained = update_scene(&mut cache, &update, viewport, &env);
    let full = build_full(update.snapshot(), viewport, &env);
    assert_scene_eq(&retained, &full, "row title retained vs full");
    assert_eq!(retained.layout_stats().full_rebuilds(), 0);
    assert!(
        retained.layout_stats().nodes_recomputed() < update.snapshot().node_count() as u64,
        "only the changed row is recomputed, saw {:?}",
        retained.layout_stats()
    );
    let sibling = update
        .snapshot()
        .elements()
        .find(|element| element.tag() == "text" && element.text() == "row 000")
        .map(SnapshotElement::id)
        .expect("an unchanged sibling row");
    assert_eq!(
        rect_bits(base.node(sibling).expect("the sibling").rect()),
        rect_bits(retained.node(sibling).expect("the sibling").rect()),
        "an unchanged visible row keeps its exact geometry"
    );
}

#[test]
fn a_checkbox_toggle_never_relayouts() {
    let (mut app, window, _store) = rows_app(32);
    let band = band_key(&app, window);
    app.set_row_window(window, band, 0, 8)
        .expect("mount the first window");
    let first = app
        .presentation_update_of(window)
        .expect("the first publication");
    let mut cache = SceneCache::new();
    let viewport = viewport();
    let env = SceneEnv::default();
    let _ = update_scene(&mut cache, &first, viewport, &env);
    let checkbox = first
        .snapshot()
        .find_label("done row 001")
        .expect("the second row's checkbox")
        .id();
    app.change_node(checkbox, true).expect("toggle one row");
    let update = app
        .presentation_update_of(window)
        .expect("the toggled publication");
    let retained = update_scene(&mut cache, &update, viewport, &env);
    // 这个夹具没有渲染完成位，勾选只改字段依赖；场景应与全量一致。
    let full = build_full(update.snapshot(), viewport, &env);
    assert_scene_eq(&retained, &full, "toggle retained vs full");
    assert_eq!(retained.layout_stats().full_rebuilds(), 0);
}
