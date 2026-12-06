//! 受控根打开值：请求/同步边界、去重、等待期与子菜单的内部导航。

use zenui_behavior::kernel::{ChangeReason, Command};
use zenui_behavior::menu::{MenuConfig, MenuEvent, MenuItem, MenuOwnership};
use zenui_view::Key;

use super::support::{apply, nested, start};

fn controlled() -> MenuConfig {
    MenuConfig::new().ownership(MenuOwnership::Controlled)
}

#[test]
fn open_request_waits_for_the_parent_sync() {
    let (behavior, state) = start(controlled(), nested());

    let out = apply(&behavior, &state, MenuEvent::Open);
    assert!(!out.state.is_open());
    assert_eq!(out.state.pending_open(), Some(true));
    assert_eq!(
        out.commands,
        vec![Command::Open {
            target: "menu",
            reason: ChangeReason::TriggerPress
        }]
    );

    let out = apply(&behavior, &out.state, MenuEvent::Open);
    assert!(!out.changed, "the same open request is not repeated");

    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::ArrowDown));
    assert!(!out.changed, "navigation is blocked while waiting");

    let out = apply(&behavior, &out.state, MenuEvent::SetOpen(true));
    assert!(out.state.is_open());
    assert_eq!(out.state.pending_open(), None);
    assert_eq!(out.state.active(), Some(0));
    assert_eq!(
        out.commands,
        vec![Command::Focus("file")],
        "the sync opens the surface and issues only the initial focus"
    );
}

#[test]
fn close_request_then_sync_restores_focus_without_a_second_close() {
    let (behavior, state) = start(controlled(), nested());
    let out = apply(&behavior, &state, MenuEvent::SetOpen(true));

    let out = apply(
        &behavior,
        &out.state,
        MenuEvent::Close {
            reason: ChangeReason::EscapeKey,
        },
    );
    assert!(
        out.state.is_open(),
        "the committed value waits for the parent"
    );
    assert_eq!(out.state.pending_open(), Some(false));
    assert_eq!(
        out.commands,
        vec![Command::Close {
            target: "menu",
            reason: ChangeReason::EscapeKey
        }]
    );

    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::ArrowDown));
    assert!(!out.changed);

    let out = apply(&behavior, &out.state, MenuEvent::SetOpen(false));
    assert!(!out.state.is_open());
    assert_eq!(out.state.pending_open(), None);
    assert_eq!(
        out.commands,
        vec![Command::Focus("trigger")],
        "the close command was already issued on the request edge"
    );
}

#[test]
fn toggle_cancels_a_pending_open() {
    let (behavior, state) = start(controlled(), nested());
    let out = apply(&behavior, &state, MenuEvent::Open);
    let out = apply(&behavior, &out.state, MenuEvent::Toggle);
    assert!(!out.state.is_open());
    assert_eq!(out.state.pending_open(), None);
    assert_eq!(
        out.commands,
        vec![Command::Close {
            target: "menu",
            reason: ChangeReason::TriggerPress
        }]
    );
}

#[test]
fn reopen_cancels_a_pending_close() {
    let (behavior, state) = start(controlled(), nested());
    let out = apply(&behavior, &state, MenuEvent::SetOpen(true));
    let out = apply(
        &behavior,
        &out.state,
        MenuEvent::Close {
            reason: ChangeReason::EscapeKey,
        },
    );
    assert_eq!(out.state.pending_open(), Some(false));

    let out = apply(&behavior, &out.state, MenuEvent::Open);
    assert!(out.state.is_open());
    assert_eq!(out.state.pending_open(), Some(true));
    assert_eq!(
        out.commands,
        vec![Command::Open {
            target: "menu",
            reason: ChangeReason::TriggerPress
        }]
    );

    let out = apply(&behavior, &out.state, MenuEvent::SetOpen(true));
    assert_eq!(out.state.pending_open(), None);
    assert!(out.commands.is_empty());
}

#[test]
fn set_open_is_authoritative_even_without_a_request() {
    let (behavior, state) = start(controlled(), nested());
    let out = apply(&behavior, &state, MenuEvent::SetOpen(true));
    assert!(out.state.is_open());
    assert_eq!(out.commands, vec![Command::Focus("file")]);

    let out = apply(&behavior, &out.state, MenuEvent::SetOpen(false));
    assert!(!out.state.is_open());
    assert_eq!(out.commands, vec![Command::Focus("trigger")]);
}

#[test]
fn submenus_stay_internal_while_the_root_is_controlled() {
    let (behavior, state) = start(controlled(), nested());
    let out = apply(&behavior, &state, MenuEvent::SetOpen(true));

    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::ArrowRight));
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

    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::ArrowLeft));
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
fn controlled_open_without_enabled_items_only_opens() {
    let items = vec![MenuItem::action("a", "Alpha").with_disabled(true)];
    let (behavior, state) = start(controlled(), items);
    let out = apply(&behavior, &state, MenuEvent::Open);
    assert_eq!(
        out.commands,
        vec![Command::Open {
            target: "menu",
            reason: ChangeReason::TriggerPress
        }]
    );

    let out = apply(&behavior, &out.state, MenuEvent::SetOpen(true));
    assert!(out.state.is_open());
    assert_eq!(out.state.active(), None);
    assert!(out.commands.is_empty());
}

#[test]
fn reopening_after_a_synced_close_goes_through_a_new_request() {
    let (behavior, state) = start(controlled(), nested());
    let out = apply(&behavior, &state, MenuEvent::SetOpen(true));
    let out = apply(&behavior, &out.state, MenuEvent::SetOpen(false));
    assert!(!out.state.is_open());

    let out = apply(&behavior, &out.state, MenuEvent::Open);
    assert_eq!(out.state.pending_open(), Some(true));
    assert_eq!(
        out.commands,
        vec![Command::Open {
            target: "menu",
            reason: ChangeReason::TriggerPress
        }]
    );

    let out = apply(&behavior, &out.state, MenuEvent::SetOpen(true));
    assert!(out.state.is_open());
    assert_eq!(out.state.active(), Some(0));
}

#[test]
fn closing_a_controlled_menu_with_open_submenus_requests_only_the_root_close() {
    let (behavior, state) = start(controlled(), nested());
    let out = apply(&behavior, &state, MenuEvent::SetOpen(true));
    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::ArrowRight));
    assert_eq!(out.state.path(), &[0]);

    let out = apply(
        &behavior,
        &out.state,
        MenuEvent::Close {
            reason: ChangeReason::EscapeKey,
        },
    );
    assert!(out.state.is_open());
    assert_eq!(
        out.state.path(),
        &[0],
        "navigation state waits for the sync"
    );
    assert_eq!(
        out.commands,
        vec![Command::Close {
            target: "menu",
            reason: ChangeReason::EscapeKey
        }]
    );
    assert_eq!(out.state.pending_open(), Some(false));

    let out = apply(
        &behavior,
        &out.state,
        MenuEvent::Text {
            text: "n".to_owned(),
            now: std::time::Duration::ZERO,
        },
    );
    assert!(!out.changed, "navigation is ignored while closing");

    let out = apply(&behavior, &out.state, MenuEvent::SetOpen(false));
    assert!(!out.state.is_open());
    assert!(out.state.path().is_empty());
    assert_eq!(out.commands, vec![Command::Focus("trigger")]);
}
