//! shadcn 皮肤路径：`zenui::shadcn` 的部件经 facade 的 `view!` 组件标签挂载。
//!
//! 皮肤部件既可直接挂载，也可经 `render={|part| ...}` 交出 `PartContext`，
//! 由调用方渲染自己的元素并合并。这里验证：
//! - 配方与调用方 `Sheet` 在真实 Cascade 引擎中的覆盖顺序（调用方覆盖配方）；
//! - 部件属性作为默认值，调用方同名属性优先；
//! - 类型化变体写入 `data-slot` 与 `data-orientation`。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui::shadcn::Separator;
use zenui::style::cascade::{
    ComputedStyle, Environment, Facts, FixedPx, Inherited, LengthPercentage,
    LengthPercentageOrAuto, NodeFacts, Resolve, ResolveInput, SizeValue, ThemeGeneration,
};
use zenui::ui::SeparatorOrientation;
use zenui::view::{Attr, PartContext, attr, semantic_label};

/// 把快照元素对应的 `style_set` 与 `data-*` 属性喂给真实 Cascade 引擎计算。
fn resolve_element(element: &SnapshotElement) -> ComputedStyle {
    let set = element.style_set();
    let mut facts = set.with_parts(|parts| {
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
    for a in element.attrs() {
        if let Some(text) = a.as_text() {
            facts = facts.with_attr(a.name(), text);
        }
    }
    let facts = Facts::standalone(facts);
    let env = Environment::new();
    let inherited = Inherited::root(&env);
    let out = Resolve::run_with_written(ResolveInput::new(
        set,
        &facts,
        &inherited,
        &env,
        ThemeGeneration::INITIAL,
    ))
    .expect("resolve style");
    out.style
}

/// 通过 `render` 回调与 `part={part}` 挂载一个 `Separator` 部件。
fn mount_separator_with_render(
    orientation: Option<SeparatorOrientation>,
    caller_attrs: Vec<Attr>,
    caller_sheet: &'static Sheet,
) -> Runtime {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let mut attrs = vec![semantic_label("separator")];
            attrs.extend(caller_attrs);
            let part = move |part: PartContext| {
                let node = zenui::view::PlanNode::with_caller_sheet(
                    zenui::view::element("view", attrs, Vec::new()),
                    caller_sheet,
                );
                Ok(MountPlan::new(vec![part.apply_to(node)?]))
            };
            match orientation {
                Some(orientation) => view! {
                    <Separator orientation={orientation} render={part} />
                },
                None => view! {
                    <Separator render={part} />
                },
            }
        })
        .expect("mount");
    runtime
}

#[test]
fn the_skin_part_publishes_its_slot_and_orientation() {
    let runtime = mount_separator_with_render(
        Some(SeparatorOrientation::Vertical),
        Vec::new(),
        recipe! { "p-2" },
    );
    let snapshot = runtime.presentation().expect("snapshot");
    let element = snapshot
        .find_label("separator")
        .expect("the caller element");

    assert_eq!(
        element.attr("data-slot").and_then(SnapshotAttr::as_text),
        Some("separator")
    );
    assert_eq!(
        element
            .attr("data-orientation")
            .and_then(SnapshotAttr::as_text),
        Some("vertical")
    );
}

#[test]
fn the_orientation_defaults_to_horizontal_and_mounts_directly_without_render() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| view! { <Separator class="my-4" /> })
        .expect("direct Separator mount without render");
    let snapshot = runtime.presentation().expect("snapshot");
    let element = snapshot
        .elements()
        .find(|el| el.attr("data-slot").and_then(SnapshotAttr::as_text) == Some("separator"))
        .expect("separator element");

    assert_eq!(
        element
            .attr("data-orientation")
            .and_then(SnapshotAttr::as_text),
        Some("horizontal")
    );
    assert!(
        !element.style_set().is_empty(),
        "recipe sheet and caller sheet should both attach to Separator"
    );
    let computed = resolve_element(element);
    assert_eq!(
        computed.layout.height,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(1))),
        "horizontal separator recipe sets h-px"
    );
    assert_eq!(
        computed.layout.margin.top,
        LengthPercentageOrAuto::Value(LengthPercentage::Px(FixedPx::from_px_i32(16))),
        "caller my-4 sets margin-top: 16px"
    );
}

#[test]
fn the_recipe_sheet_precedes_the_caller_sheet_in_cascade() {
    let runtime = mount_separator_with_render(
        Some(SeparatorOrientation::Vertical),
        Vec::new(),
        recipe! { "p-2" },
    );
    let snapshot = runtime.presentation().expect("snapshot");
    let element = snapshot
        .find_label("separator")
        .expect("the caller element");
    element.style_set().with_parts(|parts| {
        assert!(
            !parts.components().is_empty() && !parts.utilities().is_empty(),
            "recipe lands in components origin and caller lands in utilities origin"
        );
    });

    let computed = resolve_element(element);
    assert_eq!(
        computed.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(1))),
        "vertical separator recipe sets w-px"
    );
    assert_eq!(
        computed.layout.padding.left,
        LengthPercentage::Px(FixedPx::from_px_i32(8)),
        "caller p-2 sets padding-left: 8px"
    );
}

#[test]
fn the_caller_class_overrides_the_recipe_on_the_same_property_and_condition() {
    let runtime = mount_separator_with_render(
        Some(SeparatorOrientation::Vertical),
        Vec::new(),
        recipe! { "data-[orientation=vertical]:w-4" },
    );
    let snapshot = runtime.presentation().expect("snapshot");
    let element = snapshot
        .find_label("separator")
        .expect("the caller element");
    let computed = resolve_element(element);

    assert_eq!(
        computed.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(16))),
        "caller `data-[orientation=vertical]:w-4` (16px) must override recipe `w-px` (1px)"
    );
}

#[test]
fn a_caller_attribute_wins_over_the_part_default() {
    let runtime = mount_separator_with_render(
        Some(SeparatorOrientation::Horizontal),
        vec![attr("data-slot", "toolbar-separator")],
        recipe! { "p-2" },
    );
    let snapshot = runtime.presentation().expect("snapshot");
    let element = snapshot
        .find_label("separator")
        .expect("the caller element");

    assert_eq!(
        element.attr("data-slot").and_then(SnapshotAttr::as_text),
        Some("toolbar-separator"),
        "部件属性是默认值，调用方同名声明优先"
    );
    assert_eq!(
        element
            .attr("data-orientation")
            .and_then(SnapshotAttr::as_text),
        Some("horizontal"),
        "调用方没有声明的属性仍由部件补上"
    );
}
