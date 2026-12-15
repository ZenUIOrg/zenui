//! `css!` 作用域表在快照里的落点：元素带 `StyleSet` 句柄与步骤 1 退役前的
//! `StyleList`。
//!
//! 作用域由 `#[component]` 重写函数体注入：组件自己创建的元素带本组件的表，
//! 子组件的根元素同时带父组件的表，子组件内部的元素不带父组件的表。子组件根上
//! 两张表都在 components 原点，子组件自己的在前、父组件的在后：级联键的其余
//! 部分相同时父作用域胜出。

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

/// 一个组件、两个根：作用域表只有一张，class token 表按内容驻留。
#[component]
fn Twin() -> MountResult<MountPlan> {
    css! { .card { color: red; } }
    view! {
        <view class="card" label="left" />
        <view class="card" label="right" />
    }
}

/// 嵌套 item 里的 `view!` 不属于组件：它等同于写在组件之外的 `view!`。
#[component]
fn Host() -> MountResult<MountPlan> {
    css! { .host { color: red; } }
    fn helper() -> MountResult<MountPlan> {
        view! { <view class="flex" label="helper" /> }
    }
    view! {
        <view class="host" label="host">
            {Children::from(helper)}
        </view>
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
    // class token 表按顺序无关规范化驻留（排序去重）。
    assert_eq!(tokens(&panel), [["group", "panel"]]);

    let label = element(&runtime, "panel label");
    assert_eq!(hooks(&label), [["panel", "label"]]);
    assert_eq!(tokens(&label), [["label"]]);
}

#[test]
fn a_child_root_belongs_to_the_parent_scope_and_its_interior_does_not() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime.mount(|| view! { <Panel /> }).expect("mount");

    let leaf = element(&runtime, "leaf");
    // 子组件根上两张作用域表都在 components 原点：子组件自己的在前，父组件的在后。
    // 级联键的其余部分相同时后写者胜，所以父作用域胜过子组件自己的作用域。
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
fn two_roots_of_one_component_share_one_handle() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime.mount(|| view! { <Twin /> }).expect("mount");

    let left = element(&runtime, "left");
    let right = element(&runtime, "right");
    assert_eq!(left.style_set(), right.style_set());
    assert_eq!(
        left.style_set().parts().components(),
        right.style_set().parts().components(),
    );
    assert_eq!(
        left.style_set().parts().utilities(),
        right.style_set().parts().utilities(),
    );
    assert_eq!(hooks(&left), [["card"]]);
    assert_eq!(tokens(&left), [["card"]]);
}

#[test]
fn a_view_inside_a_nested_fn_is_outside_the_component_scope() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime.mount(|| view! { <Host /> }).expect("mount");

    let host = element(&runtime, "host");
    assert_eq!(hooks(&host), [["host"]]);

    // 嵌套 `fn` 里的 `view!` 拿不到组件的作用域表，等同于组件之外的 `view!`。
    let helper = element(&runtime, "helper");
    assert!(hooks(&helper).is_empty());
    assert_eq!(tokens(&helper), [["flex"]]);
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
}
