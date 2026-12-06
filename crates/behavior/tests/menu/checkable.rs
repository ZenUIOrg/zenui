//! 复选项、单选组、激活后关闭与受控勾选同步。

use zenui_behavior::kernel::{ChangeReason, Command};
use zenui_behavior::menu::{MenuConfig, MenuEvent, MenuItem, MenuOwnership, RadioGroup};

use super::support::{apply, checkable, opened, start};
use zenui_view::Key;

fn keep_open() -> MenuConfig {
    MenuConfig::new().close_on_activate(false)
}

fn controlled() -> MenuConfig {
    MenuConfig::new().ownership(MenuOwnership::Controlled)
}

#[test]
fn a_checkbox_toggles_and_emits_activate() {
    let (behavior, state) = start(keep_open(), checkable());
    let out = opened(&behavior, &state);

    let out = apply(&behavior, &out.state, MenuEvent::Activate(0));
    assert!(out.state.is_checked(&[0]));
    assert_eq!(
        out.commands,
        vec![Command::Activate {
            target: "dark",
            reason: ChangeReason::ItemPress
        }]
    );

    let out = apply(&behavior, &out.state, MenuEvent::Activate(0));
    assert!(!out.state.is_checked(&[0]));
    assert_eq!(
        out.commands,
        vec![Command::Activate {
            target: "dark",
            reason: ChangeReason::ItemPress
        }]
    );
}

#[test]
fn radio_items_are_exclusive_within_their_group() {
    let (behavior, state) = start(keep_open(), checkable());
    let out = opened(&behavior, &state);

    // 初始 Small 已勾选；激活 Large 时同组互斥。
    let out = apply(&behavior, &out.state, MenuEvent::Activate(2));
    assert!(!out.state.is_checked(&[1]));
    assert!(out.state.is_checked(&[2]));
    assert!(!out.state.is_checked(&[3]), "another group is untouched");

    // 第二组独立。
    let out = apply(&behavior, &out.state, MenuEvent::Activate(3));
    assert!(out.state.is_checked(&[2]));
    assert!(out.state.is_checked(&[3]));

    let out = apply(&behavior, &out.state, MenuEvent::Activate(1));
    assert!(out.state.is_checked(&[1]));
    assert!(!out.state.is_checked(&[2]));
    assert!(out.state.is_checked(&[3]));
}

#[test]
fn radio_groups_are_scoped_to_one_level() {
    let items = vec![
        MenuItem::radio("root-small", "Small", RadioGroup::new(1), true),
        MenuItem::submenu(
            "file",
            "file-sub",
            "File",
            vec![
                MenuItem::radio("child-small", "Small", RadioGroup::new(1), true),
                MenuItem::radio("child-large", "Large", RadioGroup::new(1), false),
            ],
        ),
    ];
    let (behavior, state) = start(keep_open(), items);
    let out = opened(&behavior, &state);
    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::End));
    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::Enter));
    assert_eq!(out.state.path(), &[1]);
    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::End));
    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::Enter));
    assert_eq!(out.state.path(), &[1]);
    assert!(out.state.is_checked(&[0]), "the root group is untouched");
    assert!(!out.state.is_checked(&[1, 0]));
    assert!(out.state.is_checked(&[1, 1]));
}

#[test]
fn activation_closes_the_menu_by_default() {
    let (behavior, state) = start(MenuConfig::new(), checkable());
    let out = opened(&behavior, &state);
    let out = apply(&behavior, &out.state, MenuEvent::Activate(0));
    assert!(!out.state.is_open());
    assert!(
        out.state.is_checked(&[0]),
        "the toggle is committed before closing"
    );
    assert_eq!(
        out.commands,
        vec![
            Command::Activate {
                target: "dark",
                reason: ChangeReason::ItemPress
            },
            Command::Close {
                target: "menu",
                reason: ChangeReason::ItemPress
            },
            Command::Focus("trigger"),
        ]
    );
}

#[test]
fn disabled_checkable_items_are_ignored() {
    let items = vec![MenuItem::checkbox("dark", "Dark", false).with_disabled(true)];
    let (behavior, state) = start(keep_open(), items);
    let out = opened(&behavior, &state);
    assert_eq!(out.state.active(), None);

    let out = apply(&behavior, &out.state, MenuEvent::Activate(0));
    assert!(!out.changed);
    assert!(!out.state.is_checked(&[0]));
}

#[test]
fn set_checked_is_authoritative_for_checkboxes_and_radios() {
    let (behavior, state) = start(MenuConfig::new(), checkable());
    let out = opened(&behavior, &state);
    assert!(out.state.is_checked(&[1]));

    let out = apply(
        &behavior,
        &out.state,
        MenuEvent::SetChecked {
            path: vec![0],
            checked: true,
        },
    );
    assert!(out.state.is_checked(&[0]));
    assert!(out.commands.is_empty());

    let out = apply(
        &behavior,
        &out.state,
        MenuEvent::SetChecked {
            path: vec![2],
            checked: true,
        },
    );
    assert!(out.state.is_checked(&[2]));
    assert!(
        !out.state.is_checked(&[1]),
        "radio sync clears the group sibling"
    );
    assert!(out.commands.is_empty());

    let out = apply(
        &behavior,
        &out.state,
        MenuEvent::SetChecked {
            path: vec![4],
            checked: true,
        },
    );
    assert!(!out.changed, "actions are not checkable");
}

#[test]
fn controlled_activation_leaves_values_to_the_parent_and_requests_close() {
    let (behavior, state) = start(controlled(), checkable());
    let out = apply(&behavior, &state, MenuEvent::SetOpen(true));
    assert!(out.state.is_open());
    assert_eq!(out.commands, vec![Command::Focus("dark")]);

    let out = apply(&behavior, &out.state, MenuEvent::Activate(0));
    assert!(out.state.is_open(), "the request waits for the parent");
    assert!(
        !out.state.is_checked(&[0]),
        "controlled checked is parent-owned"
    );
    assert_eq!(out.state.pending_open(), Some(false));
    assert_eq!(
        out.commands,
        vec![
            Command::Activate {
                target: "dark",
                reason: ChangeReason::ItemPress
            },
            Command::Close {
                target: "menu",
                reason: ChangeReason::ItemPress
            }
        ]
    );

    let out = apply(&behavior, &out.state, MenuEvent::SetOpen(false));
    assert!(!out.state.is_open());
    assert_eq!(out.commands, vec![Command::Focus("trigger")]);
}

#[test]
fn controlled_set_checked_syncs_even_disabled_items() {
    let items = vec![MenuItem::checkbox("dark", "Dark", false).with_disabled(true)];
    let (behavior, state) = start(controlled(), items);
    let out = apply(&behavior, &state, MenuEvent::SetOpen(true));
    assert!(out.state.is_open());

    let out = apply(
        &behavior,
        &out.state,
        MenuEvent::SetChecked {
            path: vec![0],
            checked: true,
        },
    );
    assert!(out.state.is_checked(&[0]));
    assert!(out.commands.is_empty());
}

#[test]
fn set_checked_is_ignored_while_the_root_is_closed() {
    let (behavior, state) = start(MenuConfig::new(), checkable());
    let out = apply(
        &behavior,
        &state,
        MenuEvent::SetChecked {
            path: vec![0],
            checked: true,
        },
    );
    assert!(!out.changed);
    assert!(!out.state.is_checked(&[0]));
}

#[test]
fn items_changed_replaces_checked_values_while_closed() {
    let (behavior, state) = start(MenuConfig::new(), checkable());
    let replacement = vec![
        MenuItem::checkbox("dark", "Dark", true),
        MenuItem::radio("small", "Small", RadioGroup::new(1), false),
        MenuItem::radio("large", "Large", RadioGroup::new(1), true),
        MenuItem::radio("fast", "Fast", RadioGroup::new(2), false),
        MenuItem::action("apply", "Apply"),
    ];
    let out = apply(&behavior, &state, MenuEvent::ItemsChanged(replacement));
    assert!(!out.state.is_open());
    assert!(out.state.is_checked(&[0]));
    assert!(!out.state.is_checked(&[1]));
    assert!(out.state.is_checked(&[2]));
    assert!(out.commands.is_empty());
}

#[test]
fn radio_sync_false_only_clears_the_target() {
    let (behavior, state) = start(MenuConfig::new(), checkable());
    let out = opened(&behavior, &state);
    assert!(out.state.is_checked(&[1]));

    let out = apply(
        &behavior,
        &out.state,
        MenuEvent::SetChecked {
            path: vec![1],
            checked: false,
        },
    );
    assert!(!out.state.is_checked(&[1]));
    assert!(!out.state.is_checked(&[2]), "no sibling is auto-checked");
    assert!(out.commands.is_empty());
}
