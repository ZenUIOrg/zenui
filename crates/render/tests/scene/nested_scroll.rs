//! 验收：嵌套滚动容器、逐层裁剪、滚动条与滚动链（ADR-0048）。
//!
//! 每个用例用封闭 class 词表构造手工快照；偏移是 `SceneEnv` 的宿主环境
//! 输入，不进入快照。命中、damage、辅助功能边界与滚动条读取同一份场景。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui::style::StyleList;
use zenui::style::parse_class_literal;
use zenui_presentation::{
    Appearance, NodeRef, PresentationSnapshot, SnapshotAttr, SnapshotText, SnapshotValue,
};
use zenui_render::accessibility;
use zenui_render::{
    DecorationKind, Direction, IconPoint, InteractionPaths, PaintCache, Point, Rect, Scene,
    SceneCache, SceneEnv, ScrollAxis, ScrollOffset, Viewport,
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

/// 顶层容器：占满视口并提供元素的父级，避免顶层 grow 影响被测盒子。
fn page(children: Vec<SnapshotNode>) -> SnapshotNode {
    element(1, "page", "flex-col", Vec::new(), children)
}

/// 一个定位的滚动盒子；`relative` 使它成为绝对定位子节点的包含块。
fn scroll_box(
    slot: u32,
    class: &'static str,
    width_value: f32,
    height_value: f32,
    children: Vec<SnapshotNode>,
) -> SnapshotNode {
    let mut inline = classes(class);
    inline.extend([width(width_value), height(height_value)]);
    element(
        slot,
        "scroll box",
        "absolute left-0 top-0",
        inline,
        children,
    )
}

/// 盒子的绝对定位子节点，左上角固定，便于对溢出几何做确定性断言。
fn abs_child(slot: u32, left: i32, top: i32, width_value: f32, height_value: f32) -> SnapshotNode {
    element(
        slot,
        "content",
        "absolute",
        vec![
            points(Property::InsetLeft, left),
            points(Property::InsetTop, top),
            width(width_value),
            height(height_value),
        ],
        Vec::new(),
    )
}

fn scene_snapshot(revision: u64, roots: Vec<SnapshotNode>) -> PresentationSnapshot {
    PresentationSnapshot::new(roots, None, Appearance::Light, Vec::new(), revision)
}

fn build_with(
    snapshot: &PresentationSnapshot,
    offsets: Vec<(NodeId, ScrollOffset)>,
    direction: Direction,
    overlay_roots: Vec<NodeId>,
) -> Scene {
    let env = SceneEnv::default()
        .with_direction(direction)
        .with_scroll_offsets(offsets)
        .with_overlay_roots(overlay_roots);
    Scene::build_with(snapshot, viewport(), &env, &InteractionPaths::default()).expect("scene")
}

fn build(snapshot: &PresentationSnapshot) -> Scene {
    Scene::build(snapshot, viewport()).expect("scene")
}

/// 两行的简单文本盒，用于裁剪与命中几何之外的辅助功能名称。
fn text_in(slot: u32, label: &'static str) -> SnapshotNode {
    element(
        slot,
        label,
        "relative",
        vec![width(50.0), height(20.0)],
        vec![SnapshotNode::Text(SnapshotText::new(
            node(slot + 100).presentation_key(),
            String::from("row"),
        ))],
    )
}

#[test]
fn per_container_offsets_translate_clip_and_hit_test() {
    let container = node(10);
    let child = node(11);
    let snapshot = scene_snapshot(
        1,
        vec![page(vec![scroll_box(
            10,
            "overflow-y-auto overflow-x-hidden",
            300.0,
            200.0,
            vec![abs_child(11, 0, 0, 100.0, 600.0)],
        )])],
    );
    let scene = build(&snapshot);
    let metrics = *scene
        .scroll_container(Some(container))
        .expect("the box is a scroll container");
    assert_eq!(metrics.max_offset().y(), 400);
    assert_eq!(metrics.max_offset().x(), 0);
    assert!(metrics.scrollable_y());
    assert!(!metrics.scrollable_x());
    assert_eq!(scene.scroll_offset(), 0, "the window root does not scroll");
    assert_eq!(scene.scroll_container(Some(child)), None);

    let free = scene.node(child).expect("child");
    assert_eq!(free.rect(), Rect::new(0.0, 0.0, 100.0, 600.0));
    assert_eq!(free.clip(), Rect::new(0.0, 0.0, 300.0, 200.0));
    assert_eq!(scene.hit_test(Point::new(10.0, 150.0)), Some(child));

    let scrolled = build_with(
        &snapshot,
        vec![(container, ScrollOffset::new(0, 100))],
        Direction::Ltr,
        Vec::new(),
    );
    let moved = scrolled.node(child).expect("child after scroll");
    assert_eq!(moved.rect(), Rect::new(0.0, -100.0, 100.0, 600.0));
    assert_eq!(moved.clip(), Rect::new(0.0, 0.0, 300.0, 200.0));
    assert_eq!(
        moved.clipped_rect(),
        Rect::new(0.0, 0.0, 100.0, 200.0),
        "the clipped result is the visible slice"
    );
    let metrics = *scrolled
        .scroll_container(Some(container))
        .expect("still a container");
    assert_eq!(metrics.offset(), ScrollOffset::new(0, 100));
    assert_eq!(scrolled.hit_test(Point::new(10.0, 50.0)), Some(child));
    assert_ne!(
        scrolled.hit_test(Point::new(10.0, 250.0)),
        Some(child),
        "content outside the container clip is not hit"
    );
    assert_ne!(
        scrolled.hit_test(Point::new(350.0, 50.0)),
        Some(child),
        "content outside the horizontal clip is not hit"
    );

    let chain = scrolled.hit_chain(Point::new(10.0, 50.0)).expect("hit");
    let target = chain.levels().first().expect("target level");
    assert_eq!(target.node(), child);
    assert_eq!(target.clip(), Some(Rect::new(0.0, 0.0, 300.0, 200.0)));
    assert_eq!(target.scroll_offset(), 100);
    assert_eq!(target.scroll_x_offset(), 0);
}

#[test]
fn both_axes_are_independent_and_hidden_clips_without_scrolling() {
    let horizontal = node(20);
    let content = node(21);
    let snapshot = scene_snapshot(
        1,
        vec![page(vec![scroll_box(
            20,
            "overflow-x-auto",
            300.0,
            200.0,
            vec![abs_child(21, 0, 0, 600.0, 100.0)],
        )])],
    );
    let scene = build(&snapshot);
    let metrics = *scene.scroll_container(Some(horizontal)).expect("container");
    assert!(metrics.scrollable_x());
    assert!(!metrics.scrollable_y(), "the vertical axis stays visible");
    assert_eq!(metrics.content_width(), 600.0);
    assert_eq!(metrics.content_height(), 200.0);
    assert_eq!(metrics.max_offset().x(), 300);
    assert_eq!(metrics.max_offset().y(), 0);

    let bars: Vec<_> = scene.scrollbars().to_vec();
    assert_eq!(bars.len(), 1, "only the horizontal axis overflows");
    let bar = bars[0];
    assert_eq!(bar.axis(), ScrollAxis::Horizontal);
    assert_eq!(bar.container(), Some(horizontal));
    assert_eq!(bar.track(), Rect::new(4.0, 188.0, 292.0, 8.0));
    assert_eq!(bar.thumb(), Rect::new(4.0, 188.0, 146.0, 8.0));
    assert_eq!(
        scene.scrollbar_at(Point::new(80.0, 192.0)),
        Some(bar),
        "the overlay bar is hit before content"
    );

    let moved = build_with(
        &snapshot,
        vec![(horizontal, ScrollOffset::new(150, 0))],
        Direction::Ltr,
        Vec::new(),
    );
    assert_eq!(
        moved.node(content).expect("content").rect(),
        Rect::new(-150.0, 0.0, 600.0, 100.0)
    );
    assert_eq!(
        moved.scrollbars()[0].thumb(),
        Rect::new(77.0, 188.0, 146.0, 8.0),
        "the thumb follows the applied x offset"
    );

    let hidden = scene_snapshot(
        1,
        vec![page(vec![scroll_box(
            30,
            "overflow-hidden",
            300.0,
            200.0,
            vec![abs_child(31, 0, 0, 600.0, 600.0)],
        )])],
    );
    let hidden_scene = build(&hidden);
    assert!(
        hidden_scene.scroll_container(Some(node(30))).is_none(),
        "hidden clips but is not user-scrollable"
    );
    assert!(hidden_scene.scrollbars().is_empty());
    assert_eq!(
        hidden_scene.node(node(31)).expect("hidden content").clip(),
        Rect::new(0.0, 0.0, 300.0, 200.0)
    );
    assert_ne!(
        hidden_scene.hit_test(Point::new(10.0, 250.0)),
        Some(node(31))
    );
}

#[test]
fn nested_containers_chain_clips_and_reveal_offsets() {
    let outer = node(40);
    let inner = node(41);
    let content = node(43);
    let snapshot = scene_snapshot(
        1,
        vec![page(vec![scroll_box(
            40,
            "overflow-y-auto",
            300.0,
            200.0,
            vec![
                abs_child(42, 0, 0, 50.0, 400.0),
                element(
                    41,
                    "inner",
                    "absolute overflow-y-auto",
                    vec![
                        points(Property::InsetLeft, 20),
                        points(Property::InsetTop, 20),
                        width(100.0),
                        height(100.0),
                    ],
                    vec![abs_child(43, 0, 0, 100.0, 300.0)],
                ),
            ],
        )])],
    );
    let scene = build(&snapshot);
    let outer_metrics = *scene.scroll_container(Some(outer)).expect("outer");
    let inner_metrics = *scene.scroll_container(Some(inner)).expect("inner");
    assert_eq!(outer_metrics.content_height(), 400.0);
    assert_eq!(outer_metrics.max_offset().y(), 200);
    assert_eq!(
        inner_metrics.max_offset().y(),
        200,
        "the inner container absorbs its own overflow"
    );
    assert_eq!(
        outer_metrics.content_width(),
        300.0,
        "the clipped inner overflow does not widen the outer scroll range"
    );

    let scrolled = build_with(
        &snapshot,
        vec![
            (outer, ScrollOffset::new(0, 0)),
            (inner, ScrollOffset::new(0, 50)),
        ],
        Direction::Ltr,
        Vec::new(),
    );
    assert_eq!(
        scrolled.node(content).expect("content").rect(),
        Rect::new(20.0, -30.0, 100.0, 300.0)
    );
    assert_eq!(
        scrolled.node(content).expect("content").clip(),
        Rect::new(20.0, 20.0, 100.0, 100.0)
    );
    let chain = scrolled.scroll_chain_at(Point::new(30.0, 40.0)).to_vec();
    assert_eq!(chain, vec![Some(inner), Some(outer), None]);

    let outside_inner = scrolled.scroll_chain_at(Point::new(30.0, 150.0)).to_vec();
    assert_eq!(
        outside_inner,
        vec![Some(outer), None],
        "the point above the inner box only finds the outer container"
    );

    let reveal = scrolled.scroll_offsets_to_reveal(content);
    assert_eq!(
        reveal,
        vec![
            (Some(inner), ScrollOffset::new(0, 0)),
            (Some(outer), ScrollOffset::new(0, 120)),
        ],
        "reveal moves the inner container first, then the outer one"
    );
}

#[test]
fn overlay_containers_stop_the_wheel_chain_before_the_page() {
    let outer = node(50);
    let inner = node(51);
    let snapshot = scene_snapshot(
        1,
        vec![page(vec![scroll_box(
            50,
            "overflow-y-auto",
            300.0,
            200.0,
            vec![element(
                51,
                "overlay",
                "absolute overflow-y-auto",
                vec![
                    points(Property::InsetLeft, 20),
                    points(Property::InsetTop, 20),
                    width(100.0),
                    height(100.0),
                ],
                vec![abs_child(52, 0, 0, 100.0, 300.0)],
            )],
        )])],
    );
    let scene = build(&snapshot);
    assert_eq!(
        scene.scroll_chain_at(Point::new(30.0, 40.0)).to_vec(),
        vec![Some(inner), Some(outer), None]
    );
    let promoted = build_with(&snapshot, Vec::new(), Direction::Ltr, vec![inner]);
    assert_eq!(
        promoted.scroll_chain_at(Point::new(30.0, 40.0)).to_vec(),
        vec![Some(inner)],
        "an overlay container does not chain to the page"
    );
    assert_eq!(
        promoted.scroll_chain_at(Point::new(-5.0, 0.0)),
        vec![None],
        "a wheel outside the viewport falls back to the window root"
    );
}

#[test]
fn an_intrinsic_overlay_places_its_own_scroll_container_after_measurement() {
    let overlay = node(70);
    let content = node(71);
    let attrs = vec![
        SnapshotAttr::new("side", SnapshotValue::Text(String::from("bottom"))),
        SnapshotAttr::new("align", SnapshotValue::Text(String::from("start"))),
        SnapshotAttr::new("anchor-x", SnapshotValue::Text(String::from("100"))),
        SnapshotAttr::new("anchor-y", SnapshotValue::Text(String::from("50"))),
    ];
    let mut styles = classes("overflow-y-auto");
    styles.extend([width(100.0), height(400.0)]);
    let snapshot = scene_snapshot(
        1,
        vec![page(vec![
            element(2, "behind", "", vec![width(50.0), height(50.0)], Vec::new()),
            SnapshotNode::Element(SnapshotElement::new(
                overlay,
                "overlay",
                attrs,
                StyleList::from_vec(styles),
                None,
                semantics("overlay"),
                vec![abs_child(71, 0, 0, 100.0, 400.0)],
            )),
        ])],
    );
    let scene = build(&snapshot);
    // 虚拟锚点 (100, 50) 的底部可用高度是 400 - 8 - 50；内容 400 被夹到
    // 342，剩余 58 由 overlay 自己的滚动范围吸收。
    let overlay_rect = Rect::new(100.0, 50.0, 100.0, 342.0);
    assert_eq!(scene.node(overlay).expect("overlay").rect(), overlay_rect);
    let placement = scene.placement(overlay).expect("resolved placement");
    assert_eq!(
        placement.anchor_rect(),
        Some(Rect::new(100.0, 50.0, 0.0, 0.0))
    );
    assert!(placement.clamped());
    assert!(!placement.flipped());
    let metrics = *scene
        .scroll_container(Some(overlay))
        .expect("the placed overlay is a scroll container");
    assert_eq!(metrics.max_offset(), ScrollOffset::new(0, 58));
    assert_eq!(metrics.content_height(), 400.0);
    let content_element = scene.node(content).expect("overlay content");
    assert_eq!(content_element.clip(), overlay_rect);
    assert_eq!(content_element.clipped_rect(), overlay_rect);
    assert_eq!(
        scene.scroll_chain_at(Point::new(150.0, 60.0)).to_vec(),
        vec![Some(overlay)],
        "an intrinsic overlay scrolls its own container before the page"
    );
    let bar = scene
        .scrollbars()
        .iter()
        .find(|bar| bar.container() == Some(overlay) && bar.axis() == ScrollAxis::Vertical)
        .expect("the overlay content overflows its final rect");
    assert_eq!(bar.clip(), overlay_rect);

    let scrolled = build_with(
        &snapshot,
        vec![(overlay, ScrollOffset::new(0, 20))],
        Direction::Ltr,
        Vec::new(),
    );
    let content_element = scrolled.node(content).expect("scrolled overlay content");
    assert_eq!(
        content_element.rect(),
        Rect::new(100.0, 30.0, 100.0, 400.0),
        "the offset moves content inside the placed overlay"
    );
    assert_eq!(content_element.clip(), overlay_rect);
    assert_eq!(content_element.clipped_rect(), overlay_rect);
    assert_eq!(
        scrolled
            .scroll_container(Some(overlay))
            .expect("overlay metrics")
            .offset(),
        ScrollOffset::new(0, 20)
    );
    assert_eq!(
        scrolled.scroll_chain_at(Point::new(150.0, 60.0)).to_vec(),
        vec![Some(overlay)]
    );
}

#[test]
fn an_icon_inside_a_container_shares_the_scrolled_scene_geometry() {
    let container = node(80);
    let icon = node(81);
    let mut styles = classes("absolute");
    styles.extend([
        points(Property::InsetLeft, 0),
        points(Property::InsetTop, 10),
        width(16.0),
        height(16.0),
    ]);
    let snapshot = scene_snapshot(
        1,
        vec![page(vec![scroll_box(
            80,
            "overflow-y-auto",
            100.0,
            100.0,
            vec![
                SnapshotNode::Element(SnapshotElement::new(
                    icon,
                    "icon",
                    vec![SnapshotAttr::new(
                        "name",
                        SnapshotValue::Text(String::from("check")),
                    )],
                    StyleList::from_vec(styles),
                    None,
                    semantics("check icon"),
                    Vec::new(),
                )),
                abs_child(82, 0, 0, 50.0, 300.0),
            ],
        )])],
    );
    let scene = build_with(
        &snapshot,
        vec![(container, ScrollOffset::new(0, 5))],
        Direction::Ltr,
        Vec::new(),
    );
    let element = scene.node(icon).expect("icon element");
    assert_eq!(element.rect(), Rect::new(0.0, 5.0, 16.0, 16.0));
    assert_eq!(element.clip(), Rect::new(0.0, 0.0, 100.0, 100.0));
    let placed = element.icon().expect("a placed icon");
    assert_eq!(placed.rect(), Rect::new(0.0, 5.0, 16.0, 16.0));
    assert_eq!(
        placed.point(IconPoint::new(0.0, 0.0)),
        Point::new(0.0, 5.0),
        "the icon follows the container offset"
    );
}

#[test]
fn auto_and_scroll_bars_and_scrollbar_none() {
    let auto = node(60);
    let fits = scene_snapshot(
        1,
        vec![page(vec![scroll_box(
            60,
            "overflow-auto",
            200.0,
            200.0,
            vec![abs_child(61, 0, 0, 100.0, 100.0)],
        )])],
    );
    let scene = build(&fits);
    let metrics = *scene.scroll_container(Some(auto)).expect("auto container");
    assert!(metrics.accepts_vertical());
    assert!(!metrics.scrollable_y());
    assert!(
        scene.scrollbars().is_empty(),
        "auto hides the bar when the content fits"
    );

    let forced = scene_snapshot(
        1,
        vec![page(vec![scroll_box(
            62,
            "overflow-scroll",
            200.0,
            200.0,
            vec![abs_child(63, 0, 0, 100.0, 100.0)],
        )])],
    );
    let forced_scene = build(&forced);
    let bar = forced_scene.scrollbars()[0];
    assert_eq!(bar.axis(), ScrollAxis::Vertical);
    assert_eq!(bar.track(), bar.thumb(), "no travel when the content fits");
    assert!(!bar.has_travel());

    let none = scene_snapshot(
        1,
        vec![page(vec![scroll_box(
            64,
            "overflow-y-auto scrollbar-none",
            300.0,
            200.0,
            vec![abs_child(65, 0, 0, 100.0, 600.0)],
        )])],
    );
    let none_scene = build(&none);
    let metrics = *none_scene
        .scroll_container(Some(node(64)))
        .expect("container");
    assert!(metrics.scrollable_y());
    assert!(
        none_scene.scrollbars().is_empty(),
        "scrollbar-none hides the bar"
    );
    assert_eq!(
        none_scene.scroll_chain_at(Point::new(10.0, 10.0)).to_vec(),
        vec![Some(node(64)), None],
        "the axis still accepts wheel scrolling"
    );
}

#[test]
fn rtl_mirrors_the_vertical_track_and_horizontal_thumb() {
    let container = node(70);
    let snapshot = scene_snapshot(
        1,
        vec![page(vec![scroll_box(
            70,
            "overflow-auto",
            300.0,
            200.0,
            vec![abs_child(71, 0, 0, 600.0, 600.0)],
        )])],
    );
    let ltr = build_with(&snapshot, Vec::new(), Direction::Ltr, Vec::new());
    let rtl = build_with(
        &snapshot,
        vec![(container, ScrollOffset::new(0, 0))],
        Direction::Rtl,
        Vec::new(),
    );
    let ltr_vertical = ltr
        .scrollbars()
        .iter()
        .find(|bar| bar.axis() == ScrollAxis::Vertical)
        .expect("vertical bar");
    let rtl_vertical = rtl
        .scrollbars()
        .iter()
        .find(|bar| bar.axis() == ScrollAxis::Vertical)
        .expect("vertical bar");
    assert_eq!(ltr_vertical.track().x, 288.0);
    assert_eq!(rtl_vertical.track().x, 4.0);

    let ltr_horizontal = ltr
        .scrollbars()
        .iter()
        .find(|bar| bar.axis() == ScrollAxis::Horizontal)
        .expect("horizontal bar");
    let rtl_horizontal = rtl
        .scrollbars()
        .iter()
        .find(|bar| bar.axis() == ScrollAxis::Horizontal)
        .expect("horizontal bar");
    assert_eq!(ltr_horizontal.thumb().x, 4.0);
    assert_eq!(
        rtl_horizontal.thumb().right(),
        296.0,
        "RTL offset zero sits at the inline start (right)"
    );

    let end = build_with(
        &snapshot,
        vec![(container, ScrollOffset::new(300, 400))],
        Direction::Rtl,
        Vec::new(),
    );
    let end_horizontal = end
        .scrollbars()
        .iter()
        .find(|bar| bar.axis() == ScrollAxis::Horizontal)
        .expect("horizontal bar");
    assert_eq!(
        end_horizontal.thumb().x,
        4.0,
        "the RTL thumb travels to the left edge"
    );
}

#[test]
fn container_scroll_damage_is_bounded_and_reuses_records() {
    let container = node(80);
    let snapshot = scene_snapshot(
        1,
        vec![page(vec![scroll_box(
            80,
            "overflow-y-auto scrollbar-none",
            300.0,
            200.0,
            vec![abs_child(81, 0, 0, 100.0, 600.0)],
        )])],
    );
    let mut cache = PaintCache::new();
    let mut scene_cache = SceneCache::new();
    let paths = InteractionPaths::default();
    let first = Scene::build_cached(
        &snapshot,
        viewport(),
        &SceneEnv::default(),
        &paths,
        &mut scene_cache,
    )
    .expect("first scene");
    let stats = cache.prepare(&first);
    assert!(stats.full_rebuild());
    cache.commit();

    let env = SceneEnv::default().with_scroll_offsets(vec![(container, ScrollOffset::new(0, 40))]);
    let scrolled = Scene::build_cached(&snapshot, viewport(), &env, &paths, &mut scene_cache)
        .expect("scrolled scene");
    let stats = cache.prepare(&scrolled);
    assert!(
        !stats.full_rebuild(),
        "a container scroll keeps the baseline"
    );
    assert_eq!(
        stats.elements_rebuilt(),
        0,
        "content records are reused and the bar is hidden"
    );
    let bounds = stats.damage().bounds().expect("damage");
    assert!(
        bounds.x >= 0.0 && bounds.y >= 0.0 && bounds.right() <= 300.0 && bounds.bottom() <= 200.0,
        "container damage stays inside the container: {bounds:?}"
    );
}

#[test]
fn accessibility_reads_per_container_geometry_and_clipped_bounds() {
    let container = node(90);
    let content = node(91);
    let snapshot = scene_snapshot(
        1,
        vec![page(vec![scroll_box(
            90,
            "overflow-y-auto",
            300.0,
            200.0,
            vec![abs_child(91, 0, 100, 100.0, 600.0), text_in(92, "plain")],
        )])],
    );
    let scene = build_with(
        &snapshot,
        vec![(container, ScrollOffset::new(0, 50))],
        Direction::Ltr,
        Vec::new(),
    );
    let tree = accessibility::build(&snapshot, &scene, "scroll", true);
    assert!(
        tree.scroll_geometry().is_none(),
        "the window root does not expose geometry when its content fits"
    );
    let node = tree.node(container).expect("container node");
    let geometry = node.scroll_geometry().expect("per-container geometry");
    assert_eq!(geometry.max_offset(), 500);
    assert!(geometry.vertically_scrollable());
    assert!(!geometry.horizontally_scrollable());
    assert_eq!(geometry.offset(), 50);
    assert!(node.is_scroll_container());

    let content_node = tree.node(content).expect("content node");
    assert_eq!(
        scene.node(content).expect("scene content").clipped_rect(),
        Rect::new(0.0, 50.0, 100.0, 150.0)
    );
    assert_eq!(
        content_node.rect(),
        Rect::new(0.0, 50.0, 100.0, 150.0),
        "UIA bounds are the clipped result"
    );
    assert!(!content_node.offscreen());
}

/// 一个文本输入叶节点；caret 与 selection 用字符偏移表达。
fn text_input(
    slot: u32,
    label: &'static str,
    value: &str,
    caret: usize,
    selection: Option<(usize, usize)>,
    styles: Vec<StyleDeclaration>,
) -> SnapshotNode {
    SnapshotNode::Element(SnapshotElement::new(
        node(slot),
        "text-input",
        vec![SnapshotAttr::new(
            "value",
            SnapshotValue::Text(value.to_owned()),
        )],
        {
            let mut all = classes("absolute");
            all.extend(styles);
            StyleList::from_vec(all)
        },
        Some(TextEditState::new(caret, caret, selection, None, None)),
        semantics(label),
        Vec::new(),
    ))
}

fn focused_snapshot(
    revision: u64,
    focus: NodeId,
    roots: Vec<SnapshotNode>,
) -> PresentationSnapshot {
    PresentationSnapshot::new(roots, Some(focus), Appearance::Light, Vec::new(), revision)
}

fn build_scaled(
    offsets: Vec<(NodeId, ScrollOffset)>,
    snapshot: &PresentationSnapshot,
    scale: f32,
) -> Scene {
    let viewport = Viewport::new(600.0, 400.0, scale).expect("viewport");
    let env = SceneEnv::default().with_scroll_offsets(offsets);
    Scene::build_with(snapshot, viewport, &env, &InteractionPaths::default()).expect("scene")
}

/// caret 是显露目标：元素盒溢出容器时只移动 caret 需要的距离。
#[test]
fn reveal_prefers_the_caret_over_the_element_box() {
    let container = node(100);
    let input = node(101);
    let snapshot = focused_snapshot(
        1,
        input,
        vec![page(vec![scroll_box(
            100,
            "overflow-y-auto",
            300.0,
            100.0,
            vec![text_input(
                101,
                "draft",
                "abcd",
                2,
                None,
                vec![
                    points(Property::InsetLeft, 0),
                    points(Property::InsetTop, 0),
                    width(200.0),
                    height(200.0),
                    points(Property::PaddingTop, 150),
                ],
            )],
        )])],
    );
    let scene = build(&snapshot);
    let caret = scene
        .caret(input)
        .expect("the shaped focused input has a caret");
    assert_eq!(
        scene.reveal_rect_for(input),
        Some(caret),
        "caret geometry wins over the element border box"
    );
    let element = scene.node(input).expect("input").rect();
    assert!(
        element.bottom() > 100.0,
        "the element box overflows the container while the caret target is separate"
    );
    let changes = scene.scroll_offsets_to_reveal(input);
    let caret_delta = (caret.bottom() - 100.0).ceil() as i32;
    assert_eq!(
        changes,
        vec![(Some(container), ScrollOffset::new(0, caret_delta))],
        "the container moves just enough to reveal the caret"
    );
    assert!(
        caret_delta < (element.bottom() - 100.0).ceil() as i32,
        "the caret target needs less movement than the whole element box"
    );
}

/// 文本缩放放大 caret 几何；显露跟随缩放后的 caret，不读固定行高。
#[test]
fn caret_reveal_follows_text_scaling() {
    let container = node(102);
    let input = node(103);
    let snapshot = focused_snapshot(
        1,
        input,
        vec![page(vec![scroll_box(
            102,
            "overflow-y-auto",
            300.0,
            100.0,
            vec![text_input(
                103,
                "draft",
                "abcd",
                2,
                None,
                vec![
                    points(Property::InsetLeft, 0),
                    points(Property::InsetTop, 0),
                    width(200.0),
                    height(200.0),
                    points(Property::PaddingTop, 150),
                ],
            )],
        )])],
    );
    let env = SceneEnv::default().with_text_scale_percent(150);
    let scene = Scene::build_with(&snapshot, viewport(), &env, &InteractionPaths::default())
        .expect("scaled scene");
    let caret = scene.caret(input).expect("the scaled caret is shaped");
    let metrics = *scene.scroll_container(Some(container)).expect("container");
    let expected = ((caret.bottom() - metrics.padding_box().bottom()).ceil() as i32)
        .clamp(0, metrics.max_offset().y());
    assert!(expected > 0, "the scaled caret starts below the viewport");
    assert_eq!(
        scene.scroll_offsets_to_reveal(input),
        vec![(Some(container), ScrollOffset::new(0, expected))],
        "the reveal uses the scaled caret geometry"
    );
}

/// 没有 caret 时，非折叠 selection 的并集是显露目标。
#[test]
fn reveal_prefers_the_selection_union_when_no_caret_exists() {
    let container = node(110);
    let input = node(111);
    let snapshot = scene_snapshot(
        1,
        vec![page(vec![scroll_box(
            110,
            "overflow-y-auto",
            300.0,
            100.0,
            vec![text_input(
                111,
                "draft",
                "abcd",
                2,
                Some((0, 2)),
                vec![
                    points(Property::InsetLeft, 0),
                    points(Property::InsetTop, 0),
                    width(200.0),
                    height(200.0),
                    points(Property::PaddingTop, 150),
                ],
            )],
        )])],
    );
    let scene = build(&snapshot);
    assert!(
        scene.caret(input).is_none(),
        "an unfocused input publishes no caret"
    );
    let mut expected: Option<Rect> = None;
    for decoration in scene.decorations().iter().filter(|decoration| {
        decoration.node() == input && decoration.kind() == DecorationKind::Selection
    }) {
        let rect = decoration.rect();
        expected = Some(match expected {
            None => rect,
            Some(previous) => Rect::new(
                previous.x.min(rect.x),
                previous.y.min(rect.y),
                previous.right().max(rect.right()) - previous.x.min(rect.x),
                previous.bottom().max(rect.bottom()) - previous.y.min(rect.y),
            ),
        });
    }
    let selection = expected.expect("the selection decorations exist");
    assert_ne!(
        selection,
        scene.node(input).expect("input").rect(),
        "the selection target differs from the element box"
    );
    assert_eq!(scene.reveal_rect_for(input), Some(selection));
    let changes = scene.scroll_offsets_to_reveal(input);
    let delta = (selection.bottom() - 100.0).ceil() as i32;
    assert_eq!(
        changes,
        vec![(Some(container), ScrollOffset::new(0, delta))],
        "the selection union drives the reveal"
    );

    // 聚焦后同一个 selection 让位给 caret。
    let focused = focused_snapshot(
        2,
        input,
        vec![page(vec![scroll_box(
            110,
            "overflow-y-auto",
            300.0,
            100.0,
            vec![text_input(
                111,
                "draft",
                "abcd",
                2,
                Some((0, 2)),
                vec![
                    points(Property::InsetLeft, 0),
                    points(Property::InsetTop, 0),
                    width(200.0),
                    height(200.0),
                    points(Property::PaddingTop, 150),
                ],
            )],
        )])],
    );
    let focused_scene = build(&focused);
    assert_eq!(
        focused_scene.reveal_rect_for(input),
        focused_scene.caret(input),
        "a focused input always reveals the caret endpoint"
    );
}

/// 模态作用域根是容器链的上界；边界外的目标不产生任何显露。
#[test]
fn reveal_stops_at_a_boundary_and_ignores_targets_outside_it() {
    let outer = node(120);
    let inner = node(121);
    let inside = node(123);
    let outside = node(122);
    let snapshot = scene_snapshot(
        1,
        vec![page(vec![
            abs_child(129, 0, 0, 50.0, 500.0),
            element(
                120,
                "outer",
                "absolute overflow-y-auto",
                vec![
                    points(Property::InsetLeft, 0),
                    points(Property::InsetTop, 500),
                    width(300.0),
                    height(200.0),
                ],
                vec![
                    abs_child(122, 0, 0, 50.0, 400.0),
                    element(
                        121,
                        "inner",
                        "absolute overflow-y-auto",
                        vec![
                            points(Property::InsetLeft, 20),
                            points(Property::InsetTop, 20),
                            width(100.0),
                            height(100.0),
                        ],
                        vec![abs_child(123, 0, 0, 100.0, 300.0)],
                    ),
                ],
            ),
        ])],
    );
    let scrolled = build_with(
        &snapshot,
        vec![(inner, ScrollOffset::new(0, 50))],
        Direction::Ltr,
        Vec::new(),
    );
    let unbounded = scrolled.scroll_offsets_to_reveal(inside);
    assert!(
        unbounded.iter().any(|(target, _)| *target == Some(outer)),
        "without a boundary the outer container participates: {unbounded:?}"
    );
    assert_eq!(
        scrolled.scroll_offsets_to_reveal_within(inside, Some(inner)),
        vec![(Some(inner), ScrollOffset::new(0, 0))],
        "the modal root caps the chain before the outer container"
    );
    let bounded_by_outer: Vec<_> = scrolled
        .scroll_offsets_to_reveal_within(inside, Some(outer))
        .into_iter()
        .map(|(target, _)| target)
        .collect();
    assert_eq!(
        bounded_by_outer,
        vec![Some(inner), Some(outer)],
        "a higher boundary includes the containers below it but never the window root"
    );
    assert!(
        scrolled
            .scroll_offsets_to_reveal_within(outside, Some(inner))
            .is_empty(),
        "a background target outside the boundary is inert for reveal"
    );
}

/// 水平显露按物理矩形工作，LTR 与 RTL 共享同一组偏移。
#[test]
fn reveal_moves_horizontally_in_both_directions_for_both_directions() {
    let container = node(130);
    let right = node(131);
    let left = node(132);
    let snapshot = scene_snapshot(
        1,
        vec![page(vec![scroll_box(
            130,
            "overflow-x-auto",
            200.0,
            100.0,
            vec![
                abs_child(132, 0, 0, 50.0, 50.0),
                abs_child(131, 300, 0, 50.0, 50.0),
            ],
        )])],
    );
    for direction in [Direction::Ltr, Direction::Rtl] {
        let scene = build_with(&snapshot, Vec::new(), direction, Vec::new());
        assert_eq!(
            scene.scroll_offsets_to_reveal(right),
            vec![(Some(container), ScrollOffset::new(150, 0))],
            "an element beyond the right edge scrolls the container right ({direction:?})"
        );
        let scrolled = build_with(
            &snapshot,
            vec![(container, ScrollOffset::new(150, 0))],
            direction,
            Vec::new(),
        );
        assert_eq!(
            scrolled.scroll_offsets_to_reveal(left),
            vec![(Some(container), ScrollOffset::new(0, 0))],
            "an element beyond the left edge scrolls back to zero ({direction:?})"
        );
    }
}

/// overlay 层内的目标不把显露传给页面根。
#[test]
fn reveal_does_not_cross_an_overlay_layer_boundary() {
    let overlay = node(160);
    let content = node(161);
    let snapshot = scene_snapshot(
        1,
        vec![page(vec![
            abs_child(162, 0, 0, 100.0, 800.0),
            element(
                160,
                "overlay",
                "absolute overflow-y-auto",
                vec![
                    points(Property::InsetLeft, 0),
                    points(Property::InsetTop, 300),
                    width(100.0),
                    height(100.0),
                ],
                vec![abs_child(161, 0, 0, 100.0, 400.0)],
            ),
        ])],
    );
    let scene = build_with(&snapshot, Vec::new(), Direction::Ltr, vec![overlay]);
    assert_eq!(
        scene.scroll_offsets_to_reveal(content),
        vec![(Some(overlay), ScrollOffset::new(0, 300))],
        "the overlay container reveals its content without scrolling the page root"
    );
}

/// DPI 缩放不改变逻辑显露距离；目标几何本身就是逻辑像素。
#[test]
fn reveal_offsets_are_logical_pixels_at_any_viewport_scale() {
    let container = node(140);
    let content = node(141);
    let snapshot = scene_snapshot(
        1,
        vec![page(vec![scroll_box(
            140,
            "overflow-y-auto",
            300.0,
            100.0,
            vec![abs_child(141, 0, 350, 100.0, 50.0)],
        )])],
    );
    let base = build_with(&snapshot, Vec::new(), Direction::Ltr, Vec::new());
    let expected = vec![(Some(container), ScrollOffset::new(0, 300))];
    assert_eq!(base.scroll_offsets_to_reveal(content), expected);
    let scaled = build_scaled(Vec::new(), &snapshot, 2.0);
    assert_eq!(
        scaled.scroll_offsets_to_reveal(content),
        expected,
        "a 200% viewport uses the same logical offsets"
    );
}

/// 没有可滚动祖先或目标已完全可见时，显露是静默无操作。
#[test]
fn reveal_without_a_scrollable_ancestor_changes_nothing() {
    let clipped = node(150);
    let hidden = node(151);
    let snapshot = scene_snapshot(
        1,
        vec![page(vec![element(
            150,
            "clip",
            "overflow-hidden",
            vec![width(300.0), height(100.0)],
            vec![],
        )])],
    );
    let scene = build(&snapshot);
    assert!(
        scene.scroll_container(Some(clipped)).is_none(),
        "overflow-hidden clips but is not a scroll container"
    );
    assert!(scene.scroll_offsets_to_reveal(clipped).is_empty());
    assert!(scene.scroll_offsets_to_reveal(hidden).is_empty());
}
