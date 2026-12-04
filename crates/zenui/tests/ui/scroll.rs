//! `ScrollView` 的公共组件路径：语义、焦点、选项与拒绝路径。
//!
//! 场景几何、滚动条、UIA Scroll 与显露在 `zenui-test` 的 test-host 目标里
//! 用同一份公共组件挂载验证；这里只经 facade 的 `zenui::ui` 与宏根观察
//! 已提交快照。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui::style::Overflow;
use zenui::style::token::{ScrollbarWidthToken, TokenId};
use zenui::style::vocabulary::Role;
use zenui::style::{Property, StyleValue};
use zenui::ui::{ScrollView, ScrollViewAxes, ScrollViewOptions, ScrollViewScrollbar};

fn scroller_styles(runtime: &Runtime, label: &str) -> Vec<StyleValue> {
    let snapshot = runtime.presentation().expect("snapshot");
    snapshot
        .find_label(label)
        .unwrap_or_else(|| panic!("no element labelled {label:?}"))
        .styles()
        .iter()
        .map(|declaration| declaration.value())
        .collect()
}

fn style_of(runtime: &Runtime, label: &str, property: Property) -> Option<StyleValue> {
    let snapshot = runtime.presentation().expect("snapshot");
    snapshot
        .find_label(label)
        .unwrap_or_else(|| panic!("no element labelled {label:?}"))
        .styles()
        .iter()
        .find(|declaration| declaration.property() == property)
        .map(|declaration| declaration.value())
}

#[test]
fn a_scroll_view_publishes_a_named_role_and_mounts_its_children() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <ScrollView label="Scroller" options={ScrollViewOptions::default()}>
                    <text>"content"</text>
                </ScrollView>
            }
        })
        .expect("mount");

    let snapshot = runtime.presentation().expect("snapshot");
    let scroller = snapshot.find_label("Scroller").expect("the scroll view");
    assert_eq!(scroller.semantics().role(), Some(Role::ScrollView));
    assert!(
        scroller.semantics().focusable(),
        "the viewport is keyboard reachable by default"
    );
    assert_eq!(runtime.texts(), vec!["content"]);
}

#[test]
fn the_viewport_can_be_focused_and_the_option_removes_the_tab_stop() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <ScrollView label="Scroller" options={ScrollViewOptions::default()}>
                    <view />
                </ScrollView>
            }
        })
        .expect("mount");
    runtime.focus("Scroller").expect("focus the viewport");
    let snapshot = runtime.presentation().expect("snapshot");
    assert_eq!(
        snapshot.focus(),
        snapshot.find_label("Scroller").map(|element| element.id())
    );

    let mut unfocusable = Runtime::with_clock(FakeClock::new());
    unfocusable
        .mount(|| {
            view! {
                <ScrollView
                    label="Scroller"
                    options={ScrollViewOptions::default().focusable(false)}
                >
                    <view />
                </ScrollView>
            }
        })
        .expect("mount");
    let snapshot = unfocusable.presentation().expect("snapshot");
    assert!(
        !snapshot
            .find_label("Scroller")
            .expect("the scroll view")
            .semantics()
            .focusable(),
        "focusable(false) removes the extra tab stop"
    );
    assert!(unfocusable.focus("Scroller").is_err());
}

#[test]
fn a_control_reference_focuses_the_viewport_from_a_handler() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            let control = element_ref();
            view! {
                <view>
                    <ScrollView
                        label="Scroller"
                        options={ScrollViewOptions::default().control(control)}
                    >
                        <text>"content"</text>
                    </ScrollView>
                    <button
                        aria:label="Focus"
                        on:click={move || {
                            let _ = control.focus();
                        }}
                    >"Focus"</button>
                </view>
            }
        })
        .expect("mount");

    runtime.click_label("Focus").expect("click");
    let snapshot = runtime.presentation().expect("snapshot");
    assert_eq!(
        snapshot.focus(),
        snapshot.find_label("Scroller").map(|element| element.id()),
        "the control reference resolves to the viewport container"
    );
}

#[test]
fn the_axis_option_maps_to_per_axis_overflow() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <view>
                    <ScrollView label="Vertical" options={ScrollViewOptions::default()}>
                        <view />
                    </ScrollView>
                    <ScrollView
                        label="Horizontal"
                        options={ScrollViewOptions::default().axes(ScrollViewAxes::Horizontal)}
                    >
                        <view />
                    </ScrollView>
                    <ScrollView
                        label="Both"
                        options={ScrollViewOptions::default().axes(ScrollViewAxes::Both)}
                    >
                        <view />
                    </ScrollView>
                </view>
            }
        })
        .expect("mount");

    let overflow = |property| Some(StyleValue::Overflow(property));
    assert_eq!(
        style_of(&runtime, "Vertical", Property::OverflowX),
        overflow(Overflow::Hidden)
    );
    assert_eq!(
        style_of(&runtime, "Vertical", Property::OverflowY),
        overflow(Overflow::Auto)
    );
    assert_eq!(
        style_of(&runtime, "Horizontal", Property::OverflowX),
        overflow(Overflow::Auto)
    );
    assert_eq!(
        style_of(&runtime, "Horizontal", Property::OverflowY),
        overflow(Overflow::Hidden)
    );
    assert_eq!(
        style_of(&runtime, "Horizontal", Property::FlexDirection),
        Some(StyleValue::Row)
    );
    assert_eq!(
        style_of(&runtime, "Both", Property::OverflowX),
        overflow(Overflow::Auto)
    );
    assert_eq!(
        style_of(&runtime, "Both", Property::OverflowY),
        overflow(Overflow::Auto)
    );
}

#[test]
fn scrollbar_and_size_options_reach_the_committed_styles() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <ScrollView
                    label="Scroller"
                    options={ScrollViewOptions::default()
                        .scrollbar(ScrollViewScrollbar::Thin)
                        .height(px(120.0))
                        .max_height(px(240.0))
                        .width(px(80.0))
                        .max_width(px(160.0))}
                >
                    <view />
                </ScrollView>
            }
        })
        .expect("mount");

    assert_eq!(
        style_of(&runtime, "Scroller", Property::ScrollbarWidth),
        Some(StyleValue::Token(TokenId::ScrollbarWidth(
            ScrollbarWidthToken::Thin
        )))
    );
    let lengths = scroller_styles(&runtime, "Scroller");
    assert!(lengths.contains(&StyleValue::Length(px(120.0))));
    assert!(lengths.contains(&StyleValue::Length(px(240.0))));
    assert!(lengths.contains(&StyleValue::Length(px(80.0))));
    assert!(lengths.contains(&StyleValue::Length(px(160.0))));
}

#[test]
fn an_empty_label_is_rejected_at_mount() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    let result = runtime.mount(|| {
        view! {
            <ScrollView label="  " options={ScrollViewOptions::default()}>
                <view />
            </ScrollView>
        }
    });
    assert!(result.is_err(), "an empty accessible name is rejected");
}

#[test]
fn a_negative_size_is_rejected_at_mount() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    let result = runtime.mount(|| {
        view! {
            <ScrollView
                label="Scroller"
                options={ScrollViewOptions::default().max_height(px(-1.0))}
            >
                <view />
            </ScrollView>
        }
    });
    assert!(result.is_err());
}
