//! 组件标签的 `class` 与 `#[optional]` 参数：调用方 class 追加在配方之后。
//!
//! 宏在展开期校验 class 字面量并把它交给组件的 `class` 参数；组件自己决定
//! 配方与调用方 class 的顺序，这里验证默认约定是配方在前、调用方在后。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui::style::token::{ColorToken, TokenId};
use zenui::style::{Property, StyleValue};
use zenui::view::{ClassList, semantic_label, styled_element};
use zenui::{component, view};

/// 配方与调用方 class 合并后挂载一个具名容器。
#[component]
fn Probe(label: impl Into<String>, #[optional] class: ClassList) -> MountResult<MountPlan> {
    let label = label.into();
    let mut classes = ClassList::from_vec(
        zenui::style::parse_class_literal("bg-accent rounded-sm").expect("recipe"),
    );
    classes.extend(class);
    Ok(MountPlan::new(vec![styled_element(
        "view",
        vec![semantic_label(Read::Static(label))],
        classes,
        Vec::new(),
        Vec::new(),
    )]))
}

fn styles_of(runtime: &Runtime, label: &str) -> Vec<(Property, StyleValue)> {
    let snapshot = runtime.presentation().expect("snapshot");
    snapshot
        .find_label(label)
        .unwrap_or_else(|| panic!("no element labelled {label:?}"))
        .styles()
        .iter()
        .map(|declaration| (declaration.property(), declaration.value()))
        .collect()
}

#[test]
fn a_component_appends_the_caller_class_after_its_recipe() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| view! { <Probe label="Probe" class="bg-surface" /> })
        .expect("mount");
    let styles = styles_of(&runtime, "Probe");

    assert_eq!(
        styles.first(),
        Some(&(
            Property::Background,
            StyleValue::Token(TokenId::Color(ColorToken::Primary))
        )),
        "配方声明在前"
    );
    assert_eq!(
        styles.last(),
        Some(&(
            Property::Background,
            StyleValue::Token(TokenId::Color(ColorToken::Surface))
        )),
        "调用方 class 追加在配方之后"
    );
}

#[test]
fn a_component_mounts_without_a_caller_class() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| view! { <Probe label="Probe" /> })
        .expect("mount");
    let styles = styles_of(&runtime, "Probe");

    assert_eq!(styles.len(), 2, "只有配方声明");
    assert_eq!(
        styles[0],
        (
            Property::Background,
            StyleValue::Token(TokenId::Color(ColorToken::Primary))
        )
    );
}
