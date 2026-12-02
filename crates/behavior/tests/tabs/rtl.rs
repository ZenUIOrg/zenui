//! RTL 下水平方向键交换、Home/End 与循环保持不变。

use zenui_behavior::roving::RovingDirection;
use zenui_behavior::tabs::{TabsConfig, TabsEvent};
use zenui_view::Key;

use super::support::{apply, items, start};

fn rtl() -> TabsConfig {
    TabsConfig::automatic().direction(RovingDirection::Rtl)
}

#[test]
fn rtl_swaps_left_and_right() {
    let (behavior, state) = start(rtl(), items(&["a", "b", "c"]));
    let out = apply(&behavior, &state, TabsEvent::Focus(1));

    let out = apply(&behavior, &out.state, TabsEvent::Key(Key::ArrowLeft));
    assert_eq!(out.state.active(), Some(2), "left is the next tab in RTL");
    assert_eq!(out.state.selected(), Some(2));

    let out = apply(&behavior, &out.state, TabsEvent::Key(Key::ArrowRight));
    assert_eq!(
        out.state.active(),
        Some(1),
        "right is the previous tab in RTL"
    );
    assert_eq!(out.state.selected(), Some(1));
}

#[test]
fn rtl_home_and_end_still_point_at_logical_edges() {
    let (behavior, state) = start(rtl(), items(&["a", "b", "c"]));
    let out = apply(&behavior, &state, TabsEvent::Focus(1));

    let out = apply(&behavior, &out.state, TabsEvent::Key(Key::Home));
    assert_eq!(out.state.active(), Some(0));
    let out = apply(&behavior, &out.state, TabsEvent::Key(Key::End));
    assert_eq!(out.state.active(), Some(2));
}

#[test]
fn rtl_wraps_at_the_logical_edges() {
    let (behavior, state) = start(rtl(), items(&["a", "b", "c"]));
    let out = apply(&behavior, &state, TabsEvent::Focus(0));

    let out = apply(&behavior, &out.state, TabsEvent::Key(Key::ArrowRight));
    assert_eq!(out.state.active(), Some(2), "previous from the first wraps");
    let out = apply(&behavior, &out.state, TabsEvent::Key(Key::ArrowLeft));
    assert_eq!(out.state.active(), Some(0), "next from the last wraps");
}

#[test]
fn rtl_uses_the_same_vertical_filter() {
    let (behavior, state) = start(rtl(), items(&["a", "b"]));
    let out = apply(&behavior, &state, TabsEvent::Focus(0));
    let out = apply(&behavior, &out.state, TabsEvent::Key(Key::ArrowDown));
    assert!(!out.changed);
    assert!(out.commands.is_empty());
}
