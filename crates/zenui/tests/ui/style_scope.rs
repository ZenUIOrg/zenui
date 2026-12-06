//! `css!` 作用域表在快照里的落点：元素只带 `StyleSet` 句柄。
//!
//! 作用域由 `#[component]` 重写函数体注入：组件自己创建的元素带本组件的表，
//! 子组件的根元素同时带父组件的表，子组件内部的元素不带父组件的表。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui::style::cascade::StyleSet;

#[component]
fn Panel() -> MountResult<MountPlan> {
    css! {
        .panel { color: red; }
        .panel .label { color: blue; }
    }
    view! {
        <view class="panel group" label="panel">
            <text class="label" label="panel label">"panel label"</text>
            <Leaf />
            <Gate />
        </view>
    }
}

#[component]
fn Leaf() -> MountResult<MountPlan> {
    css! {
        .leaf { color: green; }
        .leaf-text { color: black; }
    }
    view! {
        <view class="leaf" label="leaf">
            <text class="leaf-text" label="leaf text">"leaf"</text>
        </view>
    }
}

/// 根本身是结构节点的组件：分支里的顶层元素是它的根。
#[component]
fn Gate() -> MountResult<MountPlan> {
    css! { .gate { color: gray; } }
    view! {
        <Show when={true}>
            <view class="gate" label="gate" />
        </Show>
    }
}

fn element(runtime: &Runtime, label: &str) -> SnapshotElement {
    runtime
        .presentation()
        .expect("snapshot")
        .find_label(label)
        .unwrap_or_else(|| panic!("no element labelled {label:?}"))
        .clone()
}

/// components 原点的每张作用域表声明的 hook。
fn hooks(element: &SnapshotElement) -> Vec<Vec<&'static str>> {
    element
        .style_set()
        .parts()
        .components()
        .iter()
        .map(|sheet| sheet.sheet().hooks().to_vec())
        .collect()
}

/// utilities 原点的每张 class 表里的 token。
fn tokens(element: &SnapshotElement) -> Vec<Vec<&'static str>> {
    element
        .style_set()
        .parts()
        .utilities()
        .iter()
        .map(|sheet| {
            sheet
                .sheet()
                .tokens()
                .expect("a utilities sheet is a class token sheet")
                .to_vec()
        })
        .collect()
}

#[test]
fn a_scope_sheet_reaches_the_elements_its_component_creates() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime.mount(|| view! { <Panel /> }).expect("mount");

    let panel = element(&runtime, "panel");
    assert_eq!(hooks(&panel), [["panel", "label"]]);
    assert_eq!(tokens(&panel), [["panel", "group"]]);

    let label = element(&runtime, "panel label");
    assert_eq!(hooks(&label), [["panel", "label"]]);
    assert_eq!(tokens(&label), [["label"]]);
}

#[test]
fn a_child_root_belongs_to_the_parent_scope_and_its_interior_does_not() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime.mount(|| view! { <Panel /> }).expect("mount");

    let leaf = element(&runtime, "leaf");
    assert_eq!(hooks(&leaf), [["leaf", "leaf-text"], ["panel", "label"]]);
    assert_eq!(tokens(&leaf), [["leaf"]]);

    let inner = element(&runtime, "leaf text");
    assert_eq!(hooks(&inner), [["leaf", "leaf-text"]]);
    assert_eq!(tokens(&inner), [["leaf-text"]]);
}

#[test]
fn a_structural_root_carries_the_parent_scope_into_its_branch() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime.mount(|| view! { <Panel /> }).expect("mount");

    let gate = element(&runtime, "gate");
    assert_eq!(hooks(&gate), vec![vec!["gate"], vec!["panel", "label"]]);
    assert_eq!(tokens(&gate), [["gate"]]);
}

#[test]
fn equal_style_sets_share_one_handle() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <view>
                    <Panel />
                    <Panel />
                </view>
            }
        })
        .expect("mount");
    let snapshot = runtime.presentation().expect("snapshot");
    let panels: Vec<StyleSet> = snapshot
        .elements()
        .filter(|element| element.label() == Some("panel"))
        .map(SnapshotElement::style_set)
        .collect();
    assert_eq!(panels.len(), 2);
    assert_eq!(panels[0], panels[1]);
}

#[test]
fn an_element_outside_any_scope_carries_only_its_class_tokens() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| view! { <view class="flex" label="plain" /> })
        .expect("mount");

    let plain = element(&runtime, "plain");
    assert!(hooks(&plain).is_empty());
    assert_eq!(tokens(&plain), [["flex"]]);
    assert!(plain.style_set().parts().inline().is_empty());
}
