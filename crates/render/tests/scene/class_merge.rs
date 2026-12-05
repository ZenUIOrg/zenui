#![allow(unused_braces)]

//! 验收：配方与调用方 class 的合并顺序。
//!
//! 同一属性在同一条件下的冲突按“后来者胜”解决，调用方 class 追加在配方之后
//! 因此覆盖配方；条件变体仍按 rank 胜出，不被更晚的基础声明压过。

use zenui::prelude::*;
use zenui::style::StyleList;
use zenui::style::theme::Theme;
use zenui::style::token::ColorToken;
use zenui_presentation::{NodeRef, PresentationSnapshot, SnapshotElement, SnapshotSemantics};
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

fn element(slot: u32, styles: Vec<StyleDeclaration>) -> SnapshotNode {
    SnapshotNode::Element(SnapshotElement::new(
        node(slot),
        "view",
        Vec::new(),
        StyleList::from_vec(styles),
        None,
        SnapshotSemantics::default(),
        Vec::new(),
    ))
}

fn build(styles: Vec<StyleDeclaration>, appearance: Appearance, env: &SceneEnv) -> Scene {
    let snapshot =
        PresentationSnapshot::new(vec![element(1, styles)], None, appearance, Vec::new(), 1);
    Scene::build_with(&snapshot, viewport(), env, &InteractionPaths::default()).expect("scene")
}

fn background(scene: &Scene) -> Option<Color> {
    scene
        .node(node(1))
        .expect("element")
        .resolved_style()
        .background()
}

#[test]
fn a_caller_class_appended_after_the_recipe_wins_the_same_property() {
    let env = SceneEnv::default();
    let recipe_only = build(classes("bg-accent rounded-sm"), Appearance::Light, &env);
    let mut merged = classes("bg-accent rounded-sm");
    merged.extend(classes("bg-surface"));
    let with_caller = build(merged, Appearance::Light, &env);

    assert_eq!(
        background(&with_caller),
        Some(Color::Literal(
            Theme::light().color(ColorToken::Surface).expect("surface")
        )),
        "the later base declaration wins"
    );
    assert_eq!(
        with_caller
            .node(node(1))
            .expect("element")
            .resolved_style()
            .radius(),
        recipe_only
            .node(node(1))
            .expect("element")
            .resolved_style()
            .radius(),
        "调用方没有声明的属性保持配方取值"
    );
}

#[test]
fn a_condition_variant_outranks_a_later_base_declaration() {
    let mut merged = classes("bg-accent dark:bg-surface");
    merged.extend(classes("bg-danger"));

    let light = build(merged.clone(), Appearance::Light, &SceneEnv::default());
    assert_eq!(
        background(&light),
        Some(Color::Literal(
            Theme::light()
                .color(ColorToken::Destructive)
                .expect("destructive")
        )),
        "浅色下两条基础声明按顺序决胜"
    );

    let dark = build(
        merged,
        Appearance::Dark,
        &SceneEnv::default().with_theme(Theme::dark()),
    );
    assert_eq!(
        background(&dark),
        Some(Color::Literal(
            Theme::dark().color(ColorToken::Surface).expect("surface")
        )),
        "深色条件变体的 rank 高于更晚的基础声明"
    );
}
