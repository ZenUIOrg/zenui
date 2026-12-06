//! RTL 交换左右开合语义，上下与 Home/End 保持不变。

use zenui_behavior::kernel::{ChangeReason, Command};
use zenui_behavior::menu::{MenuConfig, MenuEvent};
use zenui_behavior::roving::RovingDirection;
use zenui_view::Key;

use super::support::{apply, nested, opened, start};

fn rtl() -> MenuConfig {
    MenuConfig::new().direction(RovingDirection::Rtl)
}

#[test]
fn rtl_left_opens_the_submenu_and_right_closes_it() {
    let (behavior, state) = start(rtl(), nested());
    let out = opened(&behavior, &state);
    assert_eq!(out.state.active(), Some(0));

    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::ArrowLeft));
    assert_eq!(out.state.path(), &[0]);
    assert_eq!(
        out.commands,
        vec![
            Command::Open {
                target: "file-sub",
                reason: ChangeReason::TriggerPress
            },
            Command::Focus("new")
        ]
    );

    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::ArrowRight));
    assert!(out.state.path().is_empty());
    assert_eq!(
        out.commands,
        vec![
            Command::Close {
                target: "file-sub",
                reason: ChangeReason::EscapeKey
            },
            Command::Focus("file")
        ]
    );
}

#[test]
fn rtl_keeps_vertical_navigation_and_home_end() {
    let (behavior, state) = start(rtl(), nested());
    let out = opened(&behavior, &state);

    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::ArrowDown));
    assert_eq!(
        out.state.active(),
        Some(1),
        "down is next in both directions"
    );

    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::ArrowUp));
    assert_eq!(
        out.state.active(),
        Some(0),
        "up is previous in both directions"
    );

    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::End));
    assert_eq!(out.state.active(), Some(1));
    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::Home));
    assert_eq!(out.state.active(), Some(0));
}

#[test]
fn ltr_right_opens_and_left_closes() {
    let (behavior, state) = start(MenuConfig::new(), nested());
    let out = opened(&behavior, &state);
    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::ArrowRight));
    assert_eq!(out.state.path(), &[0]);
    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::ArrowLeft));
    assert!(out.state.path().is_empty());
}
