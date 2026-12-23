//! 组件标签的 `class` 与 `#[optional]` 参数：调用方 class 追加在配方之后。
//!
//! 宏在展开期把 `class="..."` 编为静态 Tailwind `Sheet` 并通过 `ClassInput`
//! 交给组件；组件把配方放入 `components` 原点、把调用方 class 放入 `utilities`
//! 原点，由真实 Cascade 引擎按声明序与原点决胜。

#![allow(unused_braces)]

use std::sync::Arc;

use zenui::prelude::*;
use zenui::style::cascade::{
    ComputedStyle, Environment, Facts, Inherited, NodeFacts, Resolve, ResolveInput, ThemeGeneration,
};
use zenui::style::theme::Theme;
use zenui::style::token::ColorToken;
use zenui::view::{ClassInput, PartContext};
use zenui::{component, recipe, view};

/// 配方与调用方 class 合并后挂载一个具名容器。
#[component]
fn Probe(label: impl Into<String>, #[optional] class: ClassInput) -> MountResult<MountPlan> {
    let label = Read::Static(label.into());
    let part = PartContext::new()
        .sheet(recipe!("bg-primary rounded-sm"))
        .class_input(class);
    view! {
        <view aria:label={label} part={part} />
    }
}

fn resolve_label(runtime: &Runtime, label: &str) -> ComputedStyle {
    let snapshot = runtime.presentation().expect("snapshot");
    let element = snapshot
        .find_label(label)
        .unwrap_or_else(|| panic!("no element labelled {label:?}"));
    let set = element.style_set();
    let facts = set.with_parts(|parts| {
        let mut facts = NodeFacts::new(element.tag());
        for sheet in parts
            .base()
            .iter()
            .chain(parts.components())
            .chain(parts.utilities())
        {
            for &tok in sheet.sheet().tokens().unwrap_or(&[]) {
                facts = facts.with_class(tok);
            }
        }
        facts
    });
    let facts = Facts::standalone(facts);
    let mut env = Environment::new();
    env.theme_vars = Arc::new(Theme::light().to_cascade_theme_vars());
    let inherited = Inherited::root(&env);
    Resolve::run_with_written(ResolveInput::new(
        set,
        &facts,
        &inherited,
        &env,
        ThemeGeneration::INITIAL,
    ))
    .expect("resolve style")
    .style
}

fn color_rgba(style: &ComputedStyle) -> Option<[u8; 4]> {
    let rgba = style.paint.background_color.0;
    (rgba[3] != 0).then_some(rgba)
}

#[test]
fn a_component_appends_the_caller_class_after_its_recipe() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| view! { <Probe label="Probe" class="bg-surface" /> })
        .expect("mount");

    let style = resolve_label(&runtime, "Probe");
    assert_eq!(
        color_rgba(&style),
        Some(Theme::light().color(ColorToken::Surface).expect("surface")),
        "调用方 class 追加在配方之后，级联中 utilities 覆盖 components 配方"
    );
}

#[test]
fn a_component_mounts_without_a_caller_class() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| view! { <Probe label="Probe" /> })
        .expect("mount");

    let style = resolve_label(&runtime, "Probe");
    assert_eq!(
        color_rgba(&style),
        Some(Theme::light().color(ColorToken::Primary).expect("primary")),
        "省略调用方 class 时使用组件配方"
    );
}
