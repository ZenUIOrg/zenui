//! 指针悬停与完整路径激活：祖先层、已打开父项与更深子菜单的收起顺序。

use zenui_behavior::kernel::{ChangeReason, Command};
use zenui_behavior::menu::{MenuConfig, MenuEvent, MenuItem};
use zenui_view::Key;

use super::support::{apply, nested, opened, start};

fn hover(path: &[usize]) -> MenuEvent<&'static str> {
    MenuEvent::Hover {
        path: path.to_vec(),
    }
}

fn activate_path(path: &[usize]) -> MenuEvent<&'static str> {
    MenuEvent::ActivatePath {
        path: path.to_vec(),
    }
}

#[test]
fn hover_over_a_submenu_item_opens_it_and_focuses_the_first_child() {
    let (behavior, state) = start(MenuConfig::new(), nested());
    let out = opened(&behavior, &state);

    let out = apply(&behavior, &out.state, hover(&[0]));
    assert_eq!(out.state.path(), &[0]);
    assert_eq!(
        out.commands,
        vec![
            Command::Open {
                target: "file-sub",
                reason: ChangeReason::TriggerHover
            },
            Command::Focus("new")
        ]
    );
}

#[test]
fn hover_over_a_sibling_closes_the_open_submenu() {
    let (behavior, state) = start(MenuConfig::new(), nested());
    let out = opened(&behavior, &state);
    let out = apply(&behavior, &out.state, hover(&[0]));

    let out = apply(&behavior, &out.state, hover(&[1]));
    assert!(out.state.path().is_empty());
    assert_eq!(out.state.depth(), 0);
    assert_eq!(
        out.commands,
        vec![
            Command::Close {
                target: "file-sub",
                reason: ChangeReason::SubmenuSwitch
            },
            Command::Focus("help")
        ]
    );
}

#[test]
fn hover_over_the_parent_of_an_open_submenu_keeps_it_open() {
    let (behavior, state) = start(MenuConfig::new(), nested());
    let out = opened(&behavior, &state);
    let out = apply(&behavior, &out.state, hover(&[0]));
    let out = apply(&behavior, &out.state, hover(&[2, 1]));

    // 悬停在祖先父项上：保留 File 子菜单，只关闭更深层。
    let out = apply(&behavior, &out.state, hover(&[0]));
    assert_eq!(out.state.path(), &[0]);
    assert_eq!(out.state.active(), Some(0));
    assert_eq!(out.commands, vec![Command::Focus("file")]);
}

#[test]
fn hover_over_an_ancestor_sibling_closes_nested_levels_deepest_first() {
    let (behavior, state) = start(MenuConfig::new(), nested());
    let out = opened(&behavior, &state);
    let out = apply(&behavior, &out.state, hover(&[0]));
    let out = apply(&behavior, &out.state, hover(&[0, 2]));
    assert_eq!(out.state.path(), &[0, 2]);

    // 指针回到根层的 Help：两层子菜单按最深到浅关闭。
    let out = apply(&behavior, &out.state, hover(&[1]));
    assert!(out.state.path().is_empty());
    assert_eq!(
        out.commands,
        vec![
            Command::Close {
                target: "export-sub",
                reason: ChangeReason::SubmenuSwitch
            },
            Command::Close {
                target: "file-sub",
                reason: ChangeReason::SubmenuSwitch
            },
            Command::Focus("help"),
        ]
    );
}

#[test]
fn hover_over_a_disabled_item_is_ignored() {
    let items = vec![
        MenuItem::submenu("file", "file-sub", "File", [MenuItem::action("new", "New")]),
        MenuItem::action("help", "Help").with_disabled(true),
    ];
    let (behavior, state) = start(MenuConfig::new(), items);
    let out = opened(&behavior, &state);
    let out = apply(&behavior, &out.state, hover(&[0]));

    let out = apply(&behavior, &out.state, hover(&[1]));
    assert_eq!(out.state.path(), &[0]);
    assert!(out.commands.is_empty());
}

#[test]
fn hover_into_a_closed_submenu_is_ignored() {
    let (behavior, state) = start(MenuConfig::new(), nested());
    let out = opened(&behavior, &state);

    let out = apply(&behavior, &out.state, hover(&[0, 1]));
    assert!(!out.changed);
    assert!(out.commands.is_empty());
}

#[test]
fn activate_path_on_an_action_closes_deeper_levels_then_activates() {
    let (behavior, state) = start(MenuConfig::new(), nested());
    let out = opened(&behavior, &state);
    let out = apply(&behavior, &out.state, hover(&[0]));
    let out = apply(&behavior, &out.state, hover(&[0, 2]));

    let out = apply(&behavior, &out.state, activate_path(&[1]));
    assert!(!out.state.is_open());
    assert_eq!(
        out.commands,
        vec![
            Command::Close {
                target: "export-sub",
                reason: ChangeReason::ItemPress
            },
            Command::Close {
                target: "file-sub",
                reason: ChangeReason::ItemPress
            },
            Command::Activate {
                target: "help",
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
fn activate_path_on_the_parent_of_an_open_submenu_keeps_it_open() {
    let (behavior, state) = start(MenuConfig::new(), nested());
    let out = opened(&behavior, &state);
    let out = apply(&behavior, &out.state, hover(&[0]));

    let out = apply(&behavior, &out.state, activate_path(&[0]));
    assert_eq!(out.state.path(), &[0]);
    assert_eq!(out.commands, vec![Command::Focus("file")]);
}

#[test]
fn hover_and_activate_path_agree_with_keyboard_submenu_state() {
    let (behavior, state) = start(MenuConfig::new(), nested());
    let out = opened(&behavior, &state);
    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::ArrowRight));
    assert_eq!(out.state.path(), &[0]);

    // 键盘进入 Export 子菜单后，指针悬停根层 Help 收起两层。
    let out = apply(&behavior, &out.state, hover(&[0, 2]));
    assert_eq!(out.state.path(), &[0, 2]);
    let out = apply(&behavior, &out.state, hover(&[1]));
    assert!(out.state.path().is_empty());
    assert_eq!(out.state.active(), Some(1));
}
