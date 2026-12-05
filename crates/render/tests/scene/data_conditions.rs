#![allow(unused_braces)]

//! 验收：数据属性条件、类型化状态条件与颜色 alpha 修饰的场景解析。
//!
//! 数据属性条件读元素已提交的 `data-*` 属性；状态键（open、closed、checked…）
//! 读类型化语义，不读属性文本；alpha 修饰按百分比缩放主题给出的 alpha 通道。

use zenui::prelude::*;
use zenui::style::StyleList;
use zenui::style::theme::Theme;
use zenui::style::token::ColorToken;
use zenui_presentation::{
    NodeRef, PresentationSnapshot, SnapshotAttr, SnapshotElement, SnapshotSemantics, SnapshotState,
    SnapshotValue,
};
use zenui_render::{InteractionPaths, Scene, SceneEnv, Viewport};

fn viewport() -> Viewport {
    Viewport::new(400.0, 300.0, 1.0).expect("viewport")
}

fn node(slot: u32) -> NodeId {
    NodeId::mint(1, NodeRef::new(slot, 1).expect("a nonzero generation"))
}

fn classes(text: &'static str) -> Vec<StyleDeclaration> {
    zenui::style::parse_class_literal(text).expect("registered class tokens")
}

fn text_attr(name: &'static str, value: &str) -> SnapshotAttr {
    SnapshotAttr::new(name, SnapshotValue::Text(value.to_owned()))
}

fn build(
    styles: Vec<StyleDeclaration>,
    attrs: Vec<SnapshotAttr>,
    semantics: SnapshotSemantics,
) -> Scene {
    let element = SnapshotNode::Element(SnapshotElement::new(
        node(1),
        "view",
        attrs,
        StyleList::from_vec(styles),
        None,
        semantics,
        Vec::new(),
    ));
    let snapshot = PresentationSnapshot::new(vec![element], None, Appearance::Light, Vec::new(), 1);
    Scene::build_with(
        &snapshot,
        viewport(),
        &SceneEnv::default(),
        &InteractionPaths::default(),
    )
    .expect("scene")
}

fn build_in(styles: Vec<StyleDeclaration>, appearance: Appearance, env: &SceneEnv) -> Scene {
    let element = SnapshotNode::Element(SnapshotElement::new(
        node(1),
        "view",
        Vec::new(),
        StyleList::from_vec(styles),
        None,
        SnapshotSemantics::default(),
        Vec::new(),
    ));
    let snapshot = PresentationSnapshot::new(vec![element], None, appearance, Vec::new(), 1);
    Scene::build_with(&snapshot, viewport(), env, &InteractionPaths::default()).expect("scene")
}

fn background(scene: &Scene) -> Option<Color> {
    scene
        .node(node(1))
        .expect("element")
        .resolved_style()
        .background()
}

fn theme_color(token: ColorToken) -> [u8; 4] {
    Theme::light().color(token).expect("theme token")
}

#[test]
fn a_data_attribute_condition_matches_the_committed_value() {
    let styles = classes("bg-accent data-[variant=outline]:bg-surface");

    let matched = build(
        styles.clone(),
        vec![text_attr("data-variant", "outline")],
        SnapshotSemantics::default(),
    );
    assert_eq!(
        background(&matched),
        Some(Color::Literal(theme_color(ColorToken::Surface))),
        "属性值命中时条件成立"
    );

    let unmatched = build(
        styles,
        vec![text_attr("data-variant", "ghost")],
        SnapshotSemantics::default(),
    );
    assert_eq!(
        background(&unmatched),
        Some(Color::Literal(theme_color(ColorToken::Primary))),
        "属性值不命中时回落到基础声明"
    );
}

#[test]
fn a_presence_condition_only_requires_the_attribute() {
    let styles = classes("bg-accent data-slot:bg-surface");

    let present = build(
        styles.clone(),
        vec![text_attr("data-slot", "card-header")],
        SnapshotSemantics::default(),
    );
    assert_eq!(
        background(&present),
        Some(Color::Literal(theme_color(ColorToken::Surface)))
    );

    let absent = build(styles, Vec::new(), SnapshotSemantics::default());
    assert_eq!(
        background(&absent),
        Some(Color::Literal(theme_color(ColorToken::Primary)))
    );
}

#[test]
fn alpha_modifiers_scale_the_theme_alpha_channel() {
    let scene = build(
        classes("bg-accent/50"),
        Vec::new(),
        SnapshotSemantics::default(),
    );
    let mut expected = theme_color(ColorToken::Primary);
    expected[3] = u8::try_from((u32::from(expected[3]) * 50 + 50) / 100).expect("alpha");
    assert_eq!(
        background(&scene),
        Some(Color::Literal(expected)),
        "alpha 修饰按百分比缩放主题 alpha"
    );
}

#[test]
fn new_roles_resolve_through_the_theme_before_alpha_scaling() {
    let styles = vec![StyleDeclaration::inline(
        Property::Background,
        StyleValue::Color(Color::TokenAlpha(ColorToken::SidebarBorder, 50)),
    )];

    let light = build_in(styles.clone(), Appearance::Light, &SceneEnv::default());
    assert_eq!(
        background(&light),
        Some(Color::Literal([229, 229, 229, 128])),
        "浅色主题的 sidebar-border 不透明，缩放后 alpha 是 128"
    );

    let dark = build_in(
        styles,
        Appearance::Dark,
        &SceneEnv::default().with_theme(Theme::dark()),
    );
    assert_eq!(
        background(&dark),
        Some(Color::Literal([255, 255, 255, 13])),
        "深色主题的 sidebar-border 自带 26 的 alpha，缩放后是 13"
    );
}

#[test]
fn closed_reads_the_typed_expanded_state() {
    let styles = classes("bg-accent data-closed:bg-surface");

    let collapsed = build(styles.clone(), Vec::new(), SnapshotSemantics::default());
    assert_eq!(
        background(&collapsed),
        Some(Color::Literal(theme_color(ColorToken::Surface))),
        "未展开时 data-closed 成立"
    );

    let expanded = build(
        styles,
        Vec::new(),
        SnapshotSemantics::default().with_state(SnapshotState::Expanded, true),
    );
    assert_eq!(
        background(&expanded),
        Some(Color::Literal(theme_color(ColorToken::Primary))),
        "展开时 data-closed 不成立"
    );
}

#[test]
fn unchecked_reads_the_typed_checked_and_indeterminate_states() {
    let styles = classes("bg-accent data-unchecked:bg-control");

    let unchecked = build(styles.clone(), Vec::new(), SnapshotSemantics::default());
    assert_eq!(
        background(&unchecked),
        Some(Color::Literal(theme_color(ColorToken::Muted))),
        "未勾选时 data-unchecked 成立"
    );

    let checked = build(
        styles.clone(),
        Vec::new(),
        SnapshotSemantics::default().with_state(SnapshotState::Checked, true),
    );
    assert_eq!(
        background(&checked),
        Some(Color::Literal(theme_color(ColorToken::Primary))),
        "已勾选时 data-unchecked 不成立"
    );

    let indeterminate = build(
        styles,
        Vec::new(),
        SnapshotSemantics::default().with_state(SnapshotState::Indeterminate, true),
    );
    assert_eq!(
        background(&indeterminate),
        Some(Color::Literal(theme_color(ColorToken::Primary))),
        "部分选中时 data-unchecked 不成立"
    );
}
