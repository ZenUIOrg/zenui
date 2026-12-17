//! 验收：视口断点、container 尺寸条件、第二次布局与循环拒绝。
//!
//! 场景先用基础样式布局，再测量声明容器的内容盒；container 条件按最近
//! 合格祖先解析，只对样式真正变化的子树做第二次布局。第二次布局后条件若
//! 仍然变化，场景返回显式循环错误，不振荡也不改变 Node ID。resize 只是新的
//! viewport 输入：几何变化，快照与业务状态不变。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui::style::StyleList;
use zenui::style::parse_class_literal;
use zenui::style::theme::Theme;
use zenui::style::token::{BreakpointToken, TokenId, TokenValue};
use zenui_presentation::{NodeRef, PresentationDelta, PresentationSnapshot, SnapshotSemantics};
use zenui_render::{
    Direction, InteractionPaths, PaintCache, Rect, Scene, SceneCache, SceneEnv, SceneError,
    ScrollOffset, Viewport,
};

fn viewport(width: f32, height: f32) -> Viewport {
    Viewport::new(width, height, 1.0).expect("viewport")
}

fn node(slot: u32) -> NodeId {
    NodeId::mint(1, NodeRef::new(slot, 1).expect("a nonzero generation"))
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
        SnapshotSemantics::default(),
        children,
    ))
}

fn snapshot(revision: u64, roots: Vec<SnapshotNode>) -> PresentationSnapshot {
    PresentationSnapshot::new(roots, None, Appearance::Light, Vec::new(), revision)
}

fn build(snapshot: &PresentationSnapshot, viewport: Viewport) -> Scene {
    Scene::build(snapshot, viewport).expect("scene")
}

fn rect(scene: &Scene, slot: u32) -> Rect {
    scene
        .node(node(slot))
        .unwrap_or_else(|| panic!("no scene element for slot {slot}"))
        .rect()
}

/// 两个 32×16 方块；父级方向决定它们横排还是纵排。
fn two_boxes(
    parent_slot: u32,
    parent_class: &'static str,
    parent_inline: Vec<StyleDeclaration>,
) -> SnapshotNode {
    element(
        parent_slot,
        parent_class,
        parent_inline,
        vec![
            element(2, "w-8 h-4", Vec::new(), Vec::new()),
            element(3, "w-8 h-4", Vec::new(), Vec::new()),
        ],
    )
}

fn assert_row(scene: &Scene) {
    let first = rect(scene, 2);
    let second = rect(scene, 3);
    assert_eq!(first.y, second.y, "row children share their top edge");
    assert!(second.x > first.x, "row children advance horizontally");
}

fn assert_column(scene: &Scene) {
    let first = rect(scene, 2);
    let second = rect(scene, 3);
    assert_eq!(first.x, second.x, "column children share their left edge");
    assert!(second.y > first.y, "column children advance vertically");
}

/// 视口宽 600 小于默认 `sm`（640），宽 700 落在 `sm` 与 `md`（768）之间。
#[test]
fn viewport_width_breakpoints_select_layout() {
    let scene = snapshot(
        1,
        vec![two_boxes(1, "flex flex-col md:flex-row", Vec::new())],
    );
    let narrow = build(&scene, viewport(700.0, 400.0));
    assert_column(&narrow);
    let wide = build(&scene, viewport(800.0, 400.0));
    assert_row(&wide);
}

/// 高度断点独立于宽度：宽 700 不动，视口高从 600 跨过默认 `sm`。
#[test]
fn viewport_height_breakpoints_select_layout() {
    let scene = snapshot(
        1,
        vec![two_boxes(1, "flex flex-col h-sm:flex-row", Vec::new())],
    );
    let short = build(&scene, viewport(700.0, 600.0));
    assert_column(&short);
    let tall = build(&scene, viewport(700.0, 700.0));
    assert_row(&tall);
}

/// `3xl` 与 `4xl` 按登记的阈值解析：1599 不成立，1600 与 2000 成立。
#[test]
fn the_wide_breakpoint_tiers_resolve_through_the_theme() {
    let three = snapshot(
        1,
        vec![two_boxes(1, "flex flex-col 3xl:flex-row", Vec::new())],
    );
    assert_column(&build(&three, viewport(1599.0, 400.0)));
    assert_row(&build(&three, viewport(1600.0, 400.0)));

    let four = snapshot(
        1,
        vec![two_boxes(1, "flex flex-col 4xl:flex-row", Vec::new())],
    );
    assert_column(&build(&four, viewport(1999.0, 400.0)));
    assert_row(&build(&four, viewport(2000.0, 400.0)));
}

/// container 条件查询声明容器的内容盒，而不是视口。
#[test]
fn container_width_breakpoints_use_the_declared_container() {
    let wide = snapshot(
        1,
        vec![element(
            1,
            "container",
            vec![width(700.0)],
            vec![two_boxes(4, "flex flex-col @sm:flex-row", Vec::new())],
        )],
    );
    assert_row(&build(&wide, viewport(800.0, 400.0)));
    let narrow = snapshot(
        1,
        vec![element(
            1,
            "container",
            vec![width(500.0)],
            vec![two_boxes(4, "flex flex-col @sm:flex-row", Vec::new())],
        )],
    );
    assert_column(&build(&narrow, viewport(800.0, 400.0)));
}

/// 没有声明容器时 container 条件不成立；不会退化成视口条件。
#[test]
fn container_conditions_require_a_declared_container() {
    let scene = snapshot(
        1,
        vec![element(
            1,
            "",
            vec![width(700.0)],
            vec![two_boxes(4, "flex flex-col @sm:flex-row", Vec::new())],
        )],
    );
    assert_column(&build(&scene, viewport(800.0, 400.0)));
}

/// 最近的合格容器胜出；更远的视口级容器不参与。
#[test]
fn nested_containers_resolve_against_the_nearest_ancestor() {
    let scene = snapshot(
        1,
        vec![element(
            1,
            "container",
            vec![width(700.0)],
            vec![element(
                4,
                "container",
                vec![width(400.0)],
                vec![two_boxes(5, "flex flex-col @sm:flex-row", Vec::new())],
            )],
        )],
    );
    assert_column(&build(&scene, viewport(800.0, 400.0)));
}

/// 高度条件只接受 `container-size`；`container` 只响应宽度。
#[test]
fn container_height_conditions_need_a_size_container() {
    let inline_only = snapshot(
        1,
        vec![element(
            1,
            "container",
            vec![width(700.0), height(700.0)],
            vec![two_boxes(4, "flex flex-col @h-sm:flex-row", Vec::new())],
        )],
    );
    assert_column(&build(&inline_only, viewport(800.0, 400.0)));
    let sized = snapshot(
        1,
        vec![element(
            1,
            "container-size",
            vec![width(700.0), height(700.0)],
            vec![two_boxes(4, "flex flex-col @h-sm:flex-row", Vec::new())],
        )],
    );
    assert_row(&build(&sized, viewport(800.0, 400.0)));
}

/// 断点是半开下界：恰好等于阈值成立，零尺寸不成立。
#[test]
fn breakpoint_boundaries_are_inclusive_min_sizes() {
    let s = |container_width: f32| {
        snapshot(
            1,
            vec![element(
                1,
                "container",
                vec![width(container_width)],
                vec![two_boxes(4, "flex flex-col @sm:flex-row", Vec::new())],
            )],
        )
    };
    assert_column(&build(&s(639.0), viewport(800.0, 400.0)));
    assert_row(&build(&s(640.0), viewport(800.0, 400.0)));
    assert_column(&build(&s(0.0), viewport(800.0, 400.0)));
}

/// RTL 只改变行方向；container 条件仍按同一宽度解析。
#[test]
fn container_conditions_keep_rtl_mirroring() {
    let scene = snapshot(
        1,
        vec![element(
            1,
            "container",
            vec![width(700.0)],
            vec![two_boxes(4, "flex flex-col @sm:flex-row", Vec::new())],
        )],
    );
    let viewport = viewport(800.0, 400.0);
    let ltr = Scene::build_with(
        &scene,
        viewport,
        &SceneEnv::default(),
        &InteractionPaths::default(),
    )
    .expect("ltr scene");
    let rtl = Scene::build_with(
        &scene,
        viewport,
        &SceneEnv::default().with_direction(Direction::Rtl),
        &InteractionPaths::default(),
    )
    .expect("rtl scene");
    assert_row(&ltr);
    let first = rect(&rtl, 2);
    let second = rect(&rtl, 3);
    assert_eq!(first.y, second.y, "RTL row children share their top edge");
    assert!(
        first.x > second.x,
        "the first child starts at the RTL inline start"
    );
}

/// 自定义断点使小尺寸容器也能跨档；主题阈值是唯一的解析来源。
fn compact_theme() -> Theme {
    let mut theme = Theme::light();
    for (token, points) in [
        (BreakpointToken::Small, 40),
        (BreakpointToken::Medium, 80),
        (BreakpointToken::Large, 120),
        (BreakpointToken::XLarge, 160),
    ] {
        theme
            .set(TokenId::Breakpoint(token), TokenValue::Breakpoint(points))
            .expect("a breakpoint value fits a breakpoint token");
    }
    theme
}

/// 条件依赖自己被查询的容器尺寸时第二次布局不收敛：显式循环错误。
#[test]
fn a_container_condition_that_controls_its_own_size_is_a_cycle() {
    let scene = snapshot(
        1,
        vec![element(
            1,
            "flex flex-col",
            Vec::new(),
            vec![element(
                4,
                "container self-start",
                Vec::new(),
                vec![element(5, "w-24 @sm:w-4", Vec::new(), Vec::new())],
            )],
        )],
    );
    let env = SceneEnv::default().with_theme(compact_theme());
    let paths = InteractionPaths::default();
    let viewport = viewport(400.0, 300.0);
    let mut cache = SceneCache::new();
    for attempt in 0..2 {
        let error = match Scene::build_cached(&scene, viewport, &env, &paths, &mut cache) {
            Ok(_) => panic!("attempt {attempt}: a self-oscillating condition must not settle"),
            Err(error) => error,
        };
        match error {
            SceneError::SizeConditionCycle {
                node: offending,
                container,
            } => {
                assert_eq!(offending, node(5));
                assert_eq!(container, Some(node(4)));
            }
            other => panic!("expected a size-condition cycle, got {other:?}"),
        }
    }
}

/// 内容 delta 改变容器宽度时，第二次布局在保留路径上重新解析条件。
#[test]
fn a_delta_that_resizes_a_container_updates_conditions_incrementally() {
    fn page(revision: u64, container_width: f32) -> PresentationSnapshot {
        snapshot(
            revision,
            vec![element(
                1,
                "container",
                vec![width(container_width)],
                vec![two_boxes(4, "flex flex-col @sm:flex-row", Vec::new())],
            )],
        )
    }
    let before = page(1, 400.0);
    let after = page(2, 700.0);
    let delta = PresentationDelta::between(&before, &after).expect("a contiguous delta");
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();
    let viewport = viewport(800.0, 400.0);
    let mut cache = SceneCache::new();
    let first = Scene::build_cached(&before, viewport, &env, &paths, &mut cache).expect("first");
    assert_column(&first);
    let second =
        Scene::build_cached_with_delta(&after, Some(&delta), viewport, &env, &paths, &mut cache)
            .expect("second");
    assert_row(&second);
    assert_eq!(
        second.layout_stats().full_rebuilds(),
        0,
        "the delta keeps the retained tree"
    );
    let delta_back = PresentationDelta::between(&after, &before).expect("a reverse delta");
    let third = Scene::build_cached_with_delta(
        &before,
        Some(&delta_back),
        viewport,
        &env,
        &paths,
        &mut cache,
    )
    .expect("third");
    assert_column(&third);
}

/// delta 插入第一个 container 条件时也要启动第二次布局。
#[test]
fn a_delta_can_introduce_the_first_container_condition() {
    let before = snapshot(
        1,
        vec![element(
            1,
            "container",
            vec![width(700.0)],
            vec![two_boxes(4, "flex flex-col", Vec::new())],
        )],
    );
    let after = snapshot(
        2,
        vec![element(
            1,
            "container",
            vec![width(700.0)],
            vec![two_boxes(4, "flex flex-col @sm:flex-row", Vec::new())],
        )],
    );
    let delta = PresentationDelta::between(&before, &after).expect("a contiguous delta");
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();
    let viewport = viewport(800.0, 400.0);
    let mut cache = SceneCache::new();
    let first = Scene::build_cached(&before, viewport, &env, &paths, &mut cache).expect("first");
    assert_column(&first);
    let second =
        Scene::build_cached_with_delta(&after, Some(&delta), viewport, &env, &paths, &mut cache)
            .expect("second");
    assert_row(&second);
}

/// 主题覆盖断点阈值后，同一容器尺寸得到不同结果；保留布局继续复用。
#[test]
fn breakpoint_token_overrides_re_resolve_conditions() {
    let scene = snapshot(
        1,
        vec![element(
            1,
            "container",
            vec![width(100.0)],
            vec![element(5, "w-24 @sm:w-4", Vec::new(), Vec::new())],
        )],
    );
    let viewport = viewport(400.0, 300.0);
    let paths = InteractionPaths::default();
    let mut cache = SceneCache::new();
    let low = Scene::build_cached(
        &scene,
        viewport,
        &SceneEnv::default().with_theme(compact_theme()),
        &paths,
        &mut cache,
    )
    .expect("low breakpoint");
    assert_eq!(rect(&low, 5).width, 16.0, "@sm applies at 40 points");
    let mut raised = compact_theme();
    raised
        .set(
            TokenId::Breakpoint(BreakpointToken::Small),
            TokenValue::Breakpoint(120),
        )
        .expect("a breakpoint value fits its token");
    let high = Scene::build_cached(
        &scene,
        viewport,
        &SceneEnv::default().with_theme(raised),
        &paths,
        &mut cache,
    )
    .expect("raised breakpoint");
    assert_eq!(rect(&high, 5).width, 96.0, "@sm is inactive at 120 points");
    assert_eq!(
        high.layout_stats().full_rebuilds(),
        0,
        "a theme change re-resolves styles without discarding retained layout"
    );
}

/// 同一快照重复构建时条件状态被缓存：没有变化就不重排，也不改变身份。
#[test]
fn resolved_conditions_are_cached_and_identities_are_stable() {
    let scene = snapshot(
        1,
        vec![element(
            1,
            "container",
            vec![width(700.0)],
            vec![two_boxes(4, "flex flex-col @sm:flex-row", Vec::new())],
        )],
    );
    let viewport = viewport(800.0, 400.0);
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();
    let mut cache = SceneCache::new();
    let first = Scene::build_cached(&scene, viewport, &env, &paths, &mut cache).expect("first");
    assert_row(&first);
    assert_eq!(first.layout_stats().full_rebuilds(), 1);
    assert!(
        first.layout_stats().nodes_recomputed() >= first.elements().len() as u64,
        "the first build lays out every node, then re-lays out the affected subtree"
    );
    let second = Scene::build_cached(&scene, viewport, &env, &paths, &mut cache).expect("second");
    assert_eq!(second.layout_stats().full_rebuilds(), 0);
    assert_eq!(
        second.layout_stats().nodes_recomputed(),
        0,
        "an unchanged scene reuses the resolved condition state"
    );
    assert_eq!(first.layout_stats().full_rebuilds(), 1);
    assert_eq!(
        second
            .elements()
            .iter()
            .map(|element| element.id())
            .collect::<Vec<_>>(),
        first
            .elements()
            .iter()
            .map(|element| element.id())
            .collect::<Vec<_>>(),
        "Node IDs are stable across rebuilds"
    );
}

/// resize 改变由视口驱动的容器宽度：条件重新解析，几何更新，身份不变。
#[test]
fn resize_re_resolves_container_conditions_without_changing_identities() {
    let scene = snapshot(
        1,
        vec![element(
            1,
            "container w-full",
            Vec::new(),
            vec![two_boxes(4, "flex flex-col @md:flex-row", Vec::new())],
        )],
    );
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();
    let mut cache = SceneCache::new();
    let wide = Scene::build_cached(&scene, viewport(800.0, 400.0), &env, &paths, &mut cache)
        .expect("wide");
    assert_row(&wide);
    let ids = wide
        .elements()
        .iter()
        .map(|element| element.id())
        .collect::<Vec<_>>();
    let narrow = Scene::build_cached(&scene, viewport(700.0, 400.0), &env, &paths, &mut cache)
        .expect("narrow");
    assert_eq!(
        narrow.layout_stats().full_rebuilds(),
        1,
        "viewport is a rebuild input"
    );
    assert_column(&narrow);
    assert_eq!(
        wide.cache_key().snapshot_revision(),
        narrow.cache_key().snapshot_revision(),
        "resize does not commit a new snapshot"
    );
    assert_eq!(
        narrow
            .elements()
            .iter()
            .map(|element| element.id())
            .collect::<Vec<_>>(),
        ids,
        "resize keeps Node identities"
    );
    let revisit = Scene::build_cached(&scene, viewport(800.0, 400.0), &env, &paths, &mut cache)
        .expect("wide again");
    assert_row(&revisit);
}

/// 条件翻转改变绘制几何；paint cache 的 damage 覆盖新旧位置。
#[test]
fn resized_conditions_produce_damage_for_the_changed_subtree() {
    let scene = snapshot(
        1,
        vec![element(
            1,
            "container w-full",
            Vec::new(),
            vec![two_boxes(4, "flex flex-col @md:flex-row", Vec::new())],
        )],
    );
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();
    let mut cache = SceneCache::new();
    let mut paint = PaintCache::new();
    let wide = Scene::build_cached(&scene, viewport(800.0, 400.0), &env, &paths, &mut cache)
        .expect("wide");
    paint.prepare(&wide);
    paint.commit();
    let narrow = Scene::build_cached(&scene, viewport(700.0, 400.0), &env, &paths, &mut cache)
        .expect("narrow");
    let stats = paint.prepare(&narrow);
    paint.commit();
    assert!(
        stats
            .damage()
            .rects()
            .iter()
            .any(|damage| damage.width > 0.0 && damage.height > 0.0),
        "the flipped row/column produces damage"
    );
    for slot in [2, 3] {
        let old = rect(&wide, slot);
        let new = rect(&narrow, slot);
        assert!(
            stats.damage().intersects(Rect::new(
                old.x.min(new.x),
                old.y.min(new.y),
                old.right().max(new.right()) - old.x.min(new.x),
                old.bottom().max(new.bottom()) - old.y.min(new.y),
            )),
            "damage covers slot {slot} in both layouts"
        );
    }
}

/// 尺寸条件引用断点 token；主题缺项是显式错误，不回退默认阈值。
#[test]
fn a_theme_without_breakpoints_reports_the_missing_token() {
    let light = Theme::light();
    let mut theme = Theme::empty();
    for token in TokenId::all() {
        if matches!(token, TokenId::Breakpoint(_)) {
            continue;
        }
        theme
            .set(
                token,
                light.get(token).expect("the light theme covers the token"),
            )
            .expect("the value keeps its category");
    }
    let scene = snapshot(1, vec![two_boxes(1, "sm:flex-row", Vec::new())]);
    let error = Scene::build_with(
        &scene,
        viewport(800.0, 400.0),
        &SceneEnv::default().with_theme(theme),
        &InteractionPaths::default(),
    )
    .expect_err("a missing breakpoint token is explicit");
    match error {
        SceneError::MissingStyleToken {
            token: TokenId::Breakpoint(BreakpointToken::Small),
            ..
        } => {}
        other => panic!("expected a missing breakpoint token, got {other:?}"),
    }
}

/// 零尺寸与超大视口都稳定：没有任何断点成立，或全部断点成立。
#[test]
fn zero_and_oversized_viewports_are_stable() {
    let scene = snapshot(
        1,
        vec![two_boxes(1, "flex flex-col sm:flex-row", Vec::new())],
    );
    assert_column(&build(&scene, viewport(0.0, 0.0)));
    assert_row(&build(&scene, viewport(10_000.0, 10_000.0)));
}

/// 容器尺寸取内容盒：边框与内边距缩小查询宽度；滚动偏移不参与。
#[test]
fn container_queries_use_the_content_box_and_ignore_scroll() {
    fn page(outer_width: f32) -> PresentationSnapshot {
        snapshot(
            1,
            vec![element(
                1,
                "container overflow-auto p-2 border",
                vec![width(outer_width), height(100.0)],
                vec![two_boxes(4, "flex flex-col @sm:flex-row", Vec::new())],
            )],
        )
    }
    // 内容宽 = 边框盒 - 2 × 内边距(8) - 2 × 边框(1)。
    assert_row(&build(&page(660.0), viewport(800.0, 400.0)));
    assert_row(&build(&page(658.0), viewport(800.0, 400.0)));
    assert_column(&build(&page(657.0), viewport(800.0, 400.0)));
    assert_column(&build(&page(655.0), viewport(800.0, 400.0)));
    let env = SceneEnv::default().with_scroll_offsets(vec![(node(1), ScrollOffset::new(0, 50))]);
    let scrolled = Scene::build_with(
        &page(660.0),
        viewport(800.0, 400.0),
        &env,
        &InteractionPaths::default(),
    )
    .expect("scrolled scene");
    assert_row(&scrolled);
}

/// grid 容器内的尺寸条件：跨列变化在第二次布局里重新自动放置。
#[test]
fn container_conditions_span_grid_tracks() {
    fn page(container_width: f32) -> PresentationSnapshot {
        snapshot(
            1,
            vec![element(
                1,
                "container grid grid-cols-2 gap-0",
                vec![width(container_width)],
                vec![
                    element(2, "h-4", Vec::new(), Vec::new()),
                    element(3, "h-4 @sm:col-span-full", Vec::new(), Vec::new()),
                ],
            )],
        )
    }
    let wide = build(&page(700.0), viewport(800.0, 400.0));
    assert_eq!(rect(&wide, 2).width, 350.0);
    assert_eq!(
        rect(&wide, 3).width,
        700.0,
        "the conditional full span covers both tracks"
    );
    assert!(
        rect(&wide, 3).y > rect(&wide, 2).y,
        "the spanned item moves to the next grid row"
    );
    let narrow = build(&page(500.0), viewport(800.0, 400.0));
    assert_eq!(rect(&narrow, 2).width, 250.0);
    assert_eq!(rect(&narrow, 3).width, 250.0);
    assert_eq!(
        rect(&narrow, 2).y,
        rect(&narrow, 3).y,
        "without the span both items share the first row"
    );
}

/// 声明容器本身可以是 grid item：条件查询轨道给出的内容宽度。
#[test]
fn a_grid_item_can_declare_the_query_container() {
    fn page() -> PresentationSnapshot {
        snapshot(
            1,
            vec![element(
                1,
                "grid grid-cols-2 gap-0",
                Vec::new(),
                vec![
                    element(
                        2,
                        "container",
                        Vec::new(),
                        vec![element(4, "h-4 @sm:h-8", Vec::new(), Vec::new())],
                    ),
                    element(3, "", Vec::new(), Vec::new()),
                ],
            )],
        )
    }
    let narrow = build(&page(), viewport(600.0, 400.0));
    assert_eq!(rect(&narrow, 2).width, 300.0);
    assert_eq!(rect(&narrow, 4).height, 16.0);
    let wide = build(&page(), viewport(1300.0, 400.0));
    assert_eq!(rect(&wide, 2).width, 650.0);
    assert_eq!(
        rect(&wide, 4).height,
        32.0,
        "the grid item's track width activates the container condition"
    );
}

/// overlay 的尺寸由放置阶段独立测量，container 条件在那里无法有界解析。
#[test]
fn container_conditions_inside_overlays_are_rejected() {
    let overlay = SnapshotNode::Element(SnapshotElement::new(
        node(1),
        "overlay",
        Vec::new(),
        StyleList::from_vec(classes("container")),
        None,
        SnapshotSemantics::default(),
        vec![element(2, "@sm:flex-row", Vec::new(), Vec::new())],
    ));
    let scene = snapshot(1, vec![overlay]);
    let error = Scene::build(&scene, viewport(800.0, 400.0))
        .expect_err("container conditions cannot resolve inside an overlay");
    match error {
        SceneError::UnsupportedSizeCondition {
            node: offending, ..
        } => {
            assert_eq!(offending, node(2));
        }
        other => panic!("expected an unsupported size condition, got {other:?}"),
    }
}
