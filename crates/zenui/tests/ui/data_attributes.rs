//! 部件写入的 `data-*` 属性进入快照，class 的数据属性条件读同一份属性。
//!
//! 键来自封闭词表；未登记的键在场景侧同样被拒绝。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui::style::vocabulary::DataKey;
use zenui::view::{data_attr, semantic_label, styled_element};
use zenui::{component, view};

/// 发布两个 data 属性并声明一条读它们的数据属性条件。
#[component]
fn Probe(label: impl Into<String>) -> MountResult<MountPlan> {
    let label = label.into();
    let classes = zenui::style::parse_class_literal("bg-accent data-[variant=outline]:bg-surface")
        .expect("recipe");
    Ok(MountPlan::new(vec![styled_element(
        "view",
        vec![
            semantic_label(Read::Static(label)),
            data_attr(DataKey::Variant, "outline"),
            data_attr(DataKey::Slot, Read::Static(String::from("card-header"))),
        ],
        classes,
        Vec::new(),
        Vec::new(),
    )]))
}

#[test]
fn a_component_publishes_its_data_attributes() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| view! { <Probe label="Probe" /> })
        .expect("mount");
    let snapshot = runtime.presentation().expect("snapshot");
    let element = snapshot.find_label("Probe").expect("the probe element");

    assert_eq!(
        element.attr("data-variant").and_then(SnapshotAttr::as_text),
        Some("outline")
    );
    assert_eq!(
        element.attr("data-slot").and_then(SnapshotAttr::as_text),
        Some("card-header")
    );
    assert!(
        element
            .styles()
            .iter()
            .any(|declaration| declaration.condition()
                == zenui::style::Condition::Attr {
                    key: DataKey::Variant,
                    value: Some("outline"),
                }),
        "class 的数据属性条件与属性同源"
    );
}
