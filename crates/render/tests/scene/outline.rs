#![allow(unused_braces)]

//! 验收：outline / ring 的样式词表、主题解析、焦点环与几何不变式。
//!
//! 外轮廓只参与绘制：它不改变布局矩形、命中测试或辅助功能边界。焦点环由
//! `focus-visible:` 条件选择，只在键盘模态下出现；颜色来自主题的
//! `color.ring` / `color.ring-border`，高对比度因此使用宿主高亮色。

use zenui::prelude::*;
use zenui::style::theme::{HighContrastColors, Theme};
use zenui::style::token::ColorToken;
use zenui_presentation::{NodeRef, PresentationSnapshot, SnapshotElement, SnapshotSemantics};
use zenui_render::{InteractionPaths, Point, Scene, SceneEnv, Viewport, accessibility};

fn viewport() -> Viewport {
    Viewport::new(400.0, 300.0, 1.0).expect("viewport")
}

fn node(slot: u32) -> NodeId {
    NodeId::mint(1, NodeRef::new(slot, 1).expect("a nonzero generation"))
}

fn classes(text: &'static str) -> StyleSet {
    crate::tw_fixture::style_set(text)
}

fn element(
    slot: u32,
    tag: &'static str,
    styles: StyleSet,
    children: Vec<SnapshotNode>,
) -> SnapshotNode {
    SnapshotNode::Element(
        SnapshotElement::new(
            node(slot),
            tag,
            Vec::new(),
            None,
            SnapshotSemantics::default(),
            children,
        )
        .with_style_set(styles),
    )
}

fn make_snapshot(
    revision: u64,
    focus: Option<NodeId>,
    roots: Vec<SnapshotNode>,
) -> PresentationSnapshot {
    PresentationSnapshot::new(roots, focus, Appearance::Light, Vec::new(), revision)
}

/// 一个聚焦按钮放在带内边距的页面里；环带落在按钮外、页面内。
fn focused_button_snapshot(class: &'static str) -> PresentationSnapshot {
    let button = element(2, "button", classes(class), Vec::new());
    let page = element(1, "view", classes("p-8"), vec![button]);
    make_snapshot(1, Some(node(2)), vec![page])
}

fn build(snapshot: &PresentationSnapshot, env: &SceneEnv) -> Scene {
    Scene::build_with(snapshot, viewport(), env, &InteractionPaths::default()).expect("scene")
}

fn high_contrast_colors() -> HighContrastColors {
    HighContrastColors {
        window: [10, 11, 12, 255],
        window_text: [20, 21, 22, 255],
        button_face: [30, 31, 32, 255],
        button_highlight: [40, 41, 42, 255],
        button_shadow: [50, 51, 52, 255],
        gray_text: [60, 61, 62, 255],
        highlight: [70, 71, 72, 255],
        highlight_text: [80, 81, 82, 255],
        window_frame: [90, 91, 92, 255],
    }
}

#[test]
fn outline_utilities_resolve_width_offset_radius_and_theme_colors() {
    let snapshot = make_snapshot(
        1,
        None,
        vec![element(
            1,
            "view",
            classes("outline outline-2 outline-ring outline-offset-2 rounded-md"),
            Vec::new(),
        )],
    );
    let light = build(&snapshot, &SceneEnv::default());
    let style = light.node(node(1)).expect("element").resolved_style();
    assert_eq!(style.outline_width(), 2.0, "outline-2 wins over outline");
    assert_eq!(
        style.outline_offset(),
        2.0,
        "outline-offset-2 is 2px in Tailwind 4"
    );
    assert_eq!(
        style.outline_radius(),
        None,
        "outline follows element border-radius"
    );
    assert!(!style.is_outline_radius_full());
    assert_eq!(
        style.outline_color(),
        Some(Color::Literal(
            Theme::light().color(ColorToken::Ring).expect("ring")
        )),
        "outline-ring resolves through the light theme"
    );

    let dark_env = SceneEnv::default().with_theme(Theme::dark());
    let dark = build(&snapshot, &dark_env);
    assert_eq!(
        dark.node(node(1))
            .expect("element")
            .resolved_style()
            .outline_color(),
        Some(Color::Literal(
            Theme::dark().color(ColorToken::Ring).expect("ring")
        )),
        "the same class follows the dark theme"
    );

    let colors = high_contrast_colors();
    let hc_env = SceneEnv::default()
        .with_theme(Theme::high_contrast(colors))
        .with_high_contrast(true);
    let hc = build(&snapshot, &hc_env);
    assert_eq!(
        hc.node(node(1))
            .expect("element")
            .resolved_style()
            .outline_color(),
        Some(Color::Literal(colors.highlight)),
        "high contrast maps the ring color to the host highlight"
    );
}

#[test]
fn an_outline_without_a_declared_color_uses_current_color() {
    let snapshot = make_snapshot(
        1,
        None,
        vec![element(
            1,
            "view",
            classes("outline rounded-md"),
            Vec::new(),
        )],
    );
    let scene = build(&snapshot, &SceneEnv::default());
    let style = scene.node(node(1)).expect("element").resolved_style();
    assert_eq!(style.outline_width(), 1.0);
    assert_eq!(
        style.outline_color(),
        Some(Color::Literal(
            Theme::light().color(ColorToken::Foreground).expect("fg")
        )),
        "CSS initial outline-color is currentColor"
    );
    assert_eq!(
        scene.palette().ring,
        Theme::light().color(ColorToken::Ring).expect("ring")
    );
    assert_eq!(
        scene.palette().ring_border,
        Theme::light().color(ColorToken::RingBorder).expect("ring")
    );
}

#[test]
fn a_focus_visible_ring_appears_only_under_keyboard_modality() {
    let snapshot = focused_button_snapshot(
        "focus-visible:outline-1 focus-visible:outline-ring focus-visible:outline-offset-2",
    );
    let button = scene_button(&snapshot);

    let pointer = build(&snapshot, &SceneEnv::default().with_focus_visible(false));
    let pointer_style = pointer.node(button).expect("button").resolved_style();
    assert_eq!(
        pointer_style.outline_width(),
        0.0,
        "pointer focus does not show the ring"
    );
    assert_eq!(pointer_style.outline_offset(), 0.0);

    let keyboard = build(&snapshot, &SceneEnv::default().with_focus_visible(true));
    let keyboard_style = keyboard.node(button).expect("button").resolved_style();
    assert_eq!(
        keyboard_style.outline_width(),
        1.0,
        "outline-1 is one point"
    );
    assert_eq!(keyboard_style.outline_offset(), 2.0);
    assert_eq!(
        keyboard_style.outline_color(),
        Some(Color::Literal(
            Theme::light().color(ColorToken::Ring).expect("ring")
        ))
    );

    // 焦点不在该按钮时，即使宿主处于键盘模态也不显示环。
    let elsewhere = make_snapshot(2, Some(node(1)), snapshot.roots().to_vec());
    let other = build(&elsewhere, &SceneEnv::default().with_focus_visible(true));
    assert_eq!(
        other
            .node(button)
            .expect("button")
            .resolved_style()
            .outline_width(),
        0.0
    );
}

#[test]
fn a_focus_ring_does_not_change_layout_hit_testing_or_uia_bounds() {
    let snapshot = focused_button_snapshot(
        "w-24 h-8 focus-visible:outline-1 focus-visible:outline-ring focus-visible:outline-offset-2",
    );
    let button = scene_button(&snapshot);
    let without = build(&snapshot, &SceneEnv::default());
    let with = build(&snapshot, &SceneEnv::default().with_focus_visible(true));
    let plain_rect = without.node(button).expect("button").rect();
    let ring_rect = with.node(button).expect("button").rect();
    assert_eq!(
        plain_rect, ring_rect,
        "the ring occupies no layout space and moves nothing"
    );

    let ring_point = Point::new(plain_rect.x - 2.5, plain_rect.y + plain_rect.height / 2.0);
    assert!(
        !plain_rect.contains(ring_point),
        "the probe lies outside the committed border box"
    );
    assert_eq!(
        without.hit_test(ring_point),
        with.hit_test(ring_point),
        "the ring is not hit-testable"
    );
    assert_eq!(
        with.hit_test(ring_point),
        Some(node(1)),
        "the ring band belongs to the page, not the button"
    );
    let inside = Point::new(plain_rect.x + 3.0, plain_rect.y + plain_rect.height / 2.0);
    assert_eq!(without.hit_test(inside), Some(button));
    assert_eq!(with.hit_test(inside), Some(button));

    let plain_tree = accessibility::build(&snapshot, &without, "test", true);
    let ring_tree = accessibility::build(&snapshot, &with, "test", true);
    assert_eq!(
        plain_tree.node(button).expect("UIA button").rect(),
        ring_tree.node(button).expect("UIA button").rect(),
        "UIA bounds read the same committed rect"
    );
}

#[test]
fn nested_rounded_elements_keep_their_own_outline_radius() {
    let inner = element(
        3,
        "view",
        classes("rounded-md outline outline-primary"),
        Vec::new(),
    );
    let outer = element(
        2,
        "view",
        classes("rounded-lg outline-2 outline-ring outline-offset-1"),
        vec![inner],
    );
    let page = element(1, "view", classes("p-4"), vec![outer]);
    let snapshot = make_snapshot(1, None, vec![page]);
    let scene = build(&snapshot, &SceneEnv::default());
    let outer_style = scene.node(node(2)).expect("outer").resolved_style();
    let inner_style = scene.node(node(3)).expect("inner").resolved_style();
    assert_eq!(outer_style.outline_width(), 2.0);
    assert_eq!(outer_style.outline_radius(), None, "follows rounded-lg");
    assert_eq!(outer_style.radius(), 10.0);
    assert_eq!(inner_style.outline_width(), 1.0);
    assert_eq!(
        inner_style.outline_color(),
        Some(Color::Literal(
            Theme::light().color(ColorToken::Primary).expect("accent")
        ))
    );
    assert_eq!(inner_style.outline_radius(), None, "follows rounded-md");
    assert_eq!(inner_style.radius(), 8.0);
}

fn scene_button(snapshot: &PresentationSnapshot) -> NodeId {
    snapshot
        .elements()
        .find(|element| element.tag() == "button")
        .map(SnapshotElement::id)
        .expect("a button in the snapshot")
}
