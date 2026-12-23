//! 部件写入的 `data-*` 属性进入快照，Tailwind `data-[…]:` 条件读同一份属性。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui::style::token::ColorToken;
use zenui::view::{PartContext, attr, semantic_label};
use zenui::{component, recipe, view};

/// 发布两个 data 属性并声明一条读它们的数据属性条件。
#[component]
fn Probe(label: impl Into<String>) -> MountResult<MountPlan> {
    let label = label.into();
    let part = PartContext::new()
        .attr(semantic_label(Read::Static(label)))
        .attr(attr("data-variant", "outline"))
        .attr(attr("data-slot", Read::Static(String::from("card-header"))))
        .sheet(recipe!("bg-primary data-[variant=outline]:bg-surface"));
    view! {
        <view part={part} />
    }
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
    let resolved = crate::cascade_probe::resolve(element);
    assert_eq!(
        resolved.paint.background_color.0,
        crate::cascade_probe::token_rgba(ColorToken::Surface),
        "class 的数据属性条件与属性同源并在真实 Cascade 引擎下生效"
    );
}
