//! shadcn 皮肤路径：`zenui::shadcn` 的部件经 facade 的 `view!` 组件标签挂载。
//!
//! 皮肤部件只交出 `PartContext`，调用方渲染自己的元素并合并。这里验证
//! 配方与调用方 class 的顺序、部件属性作为默认值的规则，以及类型化变体
//! 写入的 data 属性。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui::shadcn::{Separator, SeparatorOrientation};
use zenui::style::vocabulary::DataKey;
use zenui::style::{Condition, Property, parse_class_literal};
use zenui::view::{Attr, ClassList, PartContext, data_attr, semantic_label, styled_element};

fn caller_class(text: &'static str) -> ClassList {
    ClassList::from_vec(parse_class_literal(text).expect("registered class tokens"))
}

/// 挂载一个 `Separator` 部件；调用方元素带自己的名称、属性与 class。
fn mount_separator(
    orientation: Option<SeparatorOrientation>,
    caller_attrs: Vec<Attr>,
    caller_classes: &'static str,
) -> Runtime {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let mut attrs = vec![semantic_label("separator")];
            attrs.extend(caller_attrs);
            let part = move |part: PartContext| {
                let node = styled_element(
                    "view",
                    attrs,
                    caller_class(caller_classes),
                    Vec::new(),
                    Vec::new(),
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
    let runtime = mount_separator(Some(SeparatorOrientation::Vertical), Vec::new(), "p-2");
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
fn the_orientation_defaults_to_horizontal() {
    let runtime = mount_separator(None, Vec::new(), "p-2");
    let snapshot = runtime.presentation().expect("snapshot");
    let element = snapshot
        .find_label("separator")
        .expect("the caller element");

    assert_eq!(
        element
            .attr("data-orientation")
            .and_then(SnapshotAttr::as_text),
        Some("horizontal")
    );
}

#[test]
fn the_recipe_class_precedes_the_caller_class() {
    let runtime = mount_separator(Some(SeparatorOrientation::Vertical), Vec::new(), "p-2");
    let snapshot = runtime.presentation().expect("snapshot");
    let element = snapshot
        .find_label("separator")
        .expect("the caller element");
    let declarations = element.styles();

    assert_eq!(
        declarations
            .first()
            .map(|declaration| (declaration.property(), declaration.condition())),
        Some((Property::FlexShrink, Condition::BASE)),
        "配方的基础声明在前"
    );
    assert_eq!(
        declarations
            .last()
            .map(|declaration| declaration.property()),
        Some(Property::PaddingLeft),
        "调用方 class 追加在配方之后"
    );
}

#[test]
fn the_caller_class_overrides_the_recipe_on_the_same_property_and_condition() {
    let runtime = mount_separator(
        Some(SeparatorOrientation::Vertical),
        Vec::new(),
        "data-[orientation=vertical]:self-start",
    );
    let snapshot = runtime.presentation().expect("snapshot");
    let element = snapshot
        .find_label("separator")
        .expect("the caller element");
    let align_self: Vec<_> = element
        .styles()
        .iter()
        .filter(|declaration| declaration.property() == Property::AlignSelf)
        .collect();

    assert_eq!(align_self.len(), 2, "配方与调用方都声明了同属性同条件");
    assert_eq!(
        align_self[1].value(),
        zenui::style::StyleValue::AlignSelf(zenui::style::AlignSelf::Start),
        "同属性同条件按后来者胜，调用方覆盖配方"
    );
}

#[test]
fn a_caller_attribute_wins_over_the_part_default() {
    let runtime = mount_separator(
        Some(SeparatorOrientation::Horizontal),
        vec![data_attr(DataKey::Slot, "toolbar-separator")],
        "p-2",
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
