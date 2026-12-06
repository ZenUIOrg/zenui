//! 子菜单：左右开合、嵌套、Escape 顺序、关闭命令顺序与成员变化。

use zenui_behavior::kernel::{ChangeReason, Command};
use zenui_behavior::menu::{MenuConfig, MenuEvent, MenuItem};
use zenui_view::Key;

use super::support::{apply, nested, opened, start};

fn open_export(
    behavior: &super::support::TestBehavior,
    state: &super::support::TestState,
) -> super::support::Outcome {
    let out = opened(behavior, state);
    let out = apply(behavior, &out.state, MenuEvent::Key(Key::ArrowRight));
    let out = apply(behavior, &out.state, MenuEvent::Key(Key::ArrowDown));
    let out = apply(behavior, &out.state, MenuEvent::Key(Key::ArrowDown));
    let out = apply(behavior, &out.state, MenuEvent::Key(Key::ArrowRight));
    assert_eq!(out.state.path(), &[0, 2]);
    out
}

#[test]
fn right_opens_the_submenu_and_focuses_its_first_item() {
    let (behavior, state) = start(MenuConfig::new(), nested());
    let out = opened(&behavior, &state);
    assert_eq!(out.state.active(), Some(0));

    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::ArrowRight));
    assert_eq!(out.state.path(), &[0]);
    assert_eq!(out.state.depth(), 1);
    assert_eq!(out.state.active(), Some(0));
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
}

#[test]
fn nested_submenus_stack_and_close_one_level_at_a_time() {
    let (behavior, state) = start(MenuConfig::new(), nested());
    let out = open_export(&behavior, &state);
    assert_eq!(out.state.active(), Some(0), "PDF is the first export item");
    assert_eq!(
        out.commands,
        vec![
            Command::Open {
                target: "export-sub",
                reason: ChangeReason::TriggerPress
            },
            Command::Focus("pdf")
        ]
    );

    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::ArrowLeft));
    assert_eq!(out.state.path(), &[0]);
    assert_eq!(out.state.active(), Some(2), "focus returns to Export");
    assert_eq!(
        out.commands,
        vec![
            Command::Close {
                target: "export-sub",
                reason: ChangeReason::EscapeKey
            },
            Command::Focus("export")
        ]
    );

    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::ArrowLeft));
    assert!(out.state.path().is_empty());
    assert_eq!(out.state.active(), Some(0), "focus returns to File");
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
fn escape_closes_from_the_deepest_level_to_the_root() {
    let (behavior, state) = start(MenuConfig::new(), nested());
    let out = open_export(&behavior, &state);

    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::Escape));
    assert_eq!(out.state.path(), &[0]);
    assert!(out.state.is_open());
    assert_eq!(
        out.commands,
        vec![
            Command::Close {
                target: "export-sub",
                reason: ChangeReason::EscapeKey
            },
            Command::Focus("export")
        ]
    );

    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::Escape));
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

    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::Escape));
    assert!(!out.state.is_open());
    assert_eq!(
        out.commands,
        vec![
            Command::Close {
                target: "menu",
                reason: ChangeReason::EscapeKey
            },
            Command::Focus("trigger")
        ]
    );

    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::Escape));
    assert!(!out.changed);
    assert!(out.commands.is_empty());
}

#[test]
fn an_anchor_fact_closes_only_the_submenus_at_or_below_the_reported_path() {
    let (behavior, state) = start(MenuConfig::new(), nested());
    let out = open_export(&behavior, &state);

    let out = apply(
        &behavior,
        &out.state,
        MenuEvent::CloseSubmenuPath {
            path: vec![0, 2],
            reason: ChangeReason::Imperative,
        },
    );
    assert_eq!(out.state.path(), &[0], "only Export closes");
    assert!(out.state.is_open(), "the root menu stays open");
    assert_eq!(
        out.commands,
        vec![Command::Close {
            target: "export-sub",
            reason: ChangeReason::Imperative
        }]
    );

    let mut out = apply(
        &behavior,
        &out.state,
        MenuEvent::CloseSubmenuPath {
            path: vec![0, 2],
            reason: ChangeReason::Imperative,
        },
    );
    assert!(!out.changed, "a path that is no longer open is stale");
    assert!(out.commands.is_empty());

    out = apply(
        &behavior,
        &out.state,
        MenuEvent::CloseSubmenuPath {
            path: vec![],
            reason: ChangeReason::Imperative,
        },
    );
    assert_eq!(out.state.path(), &[]);
    assert!(out.state.is_open(), "closing all submenus keeps the root");
    assert_eq!(
        out.commands,
        vec![Command::Close {
            target: "file-sub",
            reason: ChangeReason::Imperative
        }]
    );
}

#[test]
fn an_empty_submenu_path_keeps_the_root_menu_and_closes_deepest_first() {
    let (behavior, state) = start(MenuConfig::new(), nested());
    let out = open_export(&behavior, &state);
    let out = apply(
        &behavior,
        &out.state,
        MenuEvent::CloseSubmenuPath {
            path: vec![],
            reason: ChangeReason::Imperative,
        },
    );
    assert!(out.state.is_open());
    assert!(out.state.path().is_empty());
    assert_eq!(
        out.commands,
        vec![
            Command::Close {
                target: "export-sub",
                reason: ChangeReason::Imperative
            },
            Command::Close {
                target: "file-sub",
                reason: ChangeReason::Imperative
            }
        ],
        "the root menu is not a submenu and is not closed by this fact"
    );
}

#[test]
fn closing_the_root_with_nested_submenus_closes_deepest_first() {
    let (behavior, state) = start(MenuConfig::new(), nested());
    let out = open_export(&behavior, &state);
    let out = apply(
        &behavior,
        &out.state,
        MenuEvent::Close {
            reason: ChangeReason::EscapeKey,
        },
    );
    assert!(!out.state.is_open());
    assert!(out.state.path().is_empty());
    assert_eq!(
        out.commands,
        vec![
            Command::Close {
                target: "export-sub",
                reason: ChangeReason::ParentClose
            },
            Command::Close {
                target: "file-sub",
                reason: ChangeReason::ParentClose
            },
            Command::Close {
                target: "menu",
                reason: ChangeReason::EscapeKey
            },
            Command::Focus("trigger"),
        ]
    );
}

#[test]
fn arrows_navigate_within_an_open_submenu() {
    let (behavior, state) = start(MenuConfig::new(), nested());
    let out = opened(&behavior, &state);
    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::ArrowRight));

    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::ArrowDown));
    assert_eq!(out.state.active(), Some(1));
    assert_eq!(out.commands, vec![Command::Focus("open")]);

    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::End));
    assert_eq!(out.state.active(), Some(2));
    assert_eq!(out.commands, vec![Command::Focus("export")]);

    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::Home));
    assert_eq!(out.state.active(), Some(0));
    assert_eq!(out.commands, vec![Command::Focus("new")]);
}

#[test]
fn right_on_an_action_item_and_left_at_the_root_are_no_ops() {
    let (behavior, state) = start(MenuConfig::new(), nested());
    let out = opened(&behavior, &state);
    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::ArrowRight));
    // 活动项 New 没有子菜单。
    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::ArrowRight));
    assert!(!out.changed);
    assert!(out.commands.is_empty());

    let (behavior, state) = start(MenuConfig::new(), nested());
    let out = opened(&behavior, &state);
    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::ArrowLeft));
    assert!(!out.changed);
    assert!(out.commands.is_empty());
}

#[test]
fn a_disabled_submenu_is_skipped_and_cannot_be_opened() {
    let items = vec![
        MenuItem::action("before", "Before"),
        MenuItem::submenu(
            "locked",
            "locked-sub",
            "Locked",
            vec![MenuItem::action("inside", "Inside")],
        )
        .with_disabled(true),
        MenuItem::action("after", "After"),
    ];
    let (behavior, state) = start(MenuConfig::new(), items);
    let out = opened(&behavior, &state);
    assert_eq!(out.state.active(), Some(0));

    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::ArrowDown));
    assert_eq!(
        out.state.active(),
        Some(2),
        "navigation skips the disabled submenu"
    );

    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::ArrowUp));
    assert_eq!(out.state.active(), Some(0));
    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::ArrowRight));
    assert!(!out.changed);
    assert!(out.commands.is_empty());

    let out = apply(&behavior, &out.state, super::support::text("l", 0));
    assert_eq!(
        out.state.active(),
        Some(0),
        "typeahead never targets a disabled item"
    );
    assert!(out.commands.is_empty(), "no focus command is emitted");
}

#[test]
fn an_empty_submenu_opens_without_a_focus_command() {
    let items = vec![MenuItem::submenu("file", "file-sub", "File", Vec::new())];
    let (behavior, state) = start(MenuConfig::new(), items);
    let out = opened(&behavior, &state);
    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::ArrowRight));
    assert_eq!(out.state.path(), &[0]);
    assert_eq!(out.state.active(), None);
    assert_eq!(
        out.commands,
        vec![Command::Open {
            target: "file-sub",
            reason: ChangeReason::TriggerPress
        }]
    );

    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::ArrowDown));
    assert!(!out.changed);
    assert!(out.commands.is_empty());
}

#[test]
fn opening_a_submenu_clears_the_parent_typeahead() {
    let items = vec![
        MenuItem::action("alpha", "Alpha"),
        MenuItem::submenu(
            "file",
            "file-sub",
            "File",
            vec![MenuItem::action("new", "New")],
        ),
    ];
    let (behavior, state) = start(MenuConfig::new(), items);
    let out = opened(&behavior, &state);
    let out = apply(&behavior, &out.state, super::support::text("f", 0));
    assert_eq!(out.state.active(), Some(1));
    assert_eq!(out.state.typeahead_buffer(), "f");

    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::ArrowRight));
    assert_eq!(out.state.path(), &[1]);
    assert_eq!(out.state.typeahead_buffer(), "");

    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::ArrowLeft));
    assert_eq!(out.state.typeahead_buffer(), "");
    assert_eq!(out.state.active(), Some(1));
}

#[test]
fn items_changed_truncates_an_invalid_open_path_and_closes_its_overlays() {
    let (behavior, state) = start(MenuConfig::new(), nested());
    let out = open_export(&behavior, &state);

    let replacement = vec![
        MenuItem::action("file", "File"),
        MenuItem::action("help", "Help"),
    ];
    let out = apply(&behavior, &out.state, MenuEvent::ItemsChanged(replacement));
    assert!(out.state.path().is_empty());
    assert!(out.state.is_open());
    assert_eq!(out.state.active(), Some(0));
    assert_eq!(
        out.commands,
        vec![
            Command::Close {
                target: "export-sub",
                reason: ChangeReason::Imperative
            },
            Command::Close {
                target: "file-sub",
                reason: ChangeReason::Imperative
            }
        ]
    );
}

#[test]
fn items_changed_preserves_a_still_valid_path() {
    let (behavior, state) = start(MenuConfig::new(), nested());
    let out = opened(&behavior, &state);
    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::ArrowRight));
    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::ArrowDown));
    assert_eq!(out.state.active(), Some(1));

    let mut replacement = nested();
    replacement[0] = MenuItem::submenu(
        "file",
        "file-sub",
        "Files",
        vec![
            MenuItem::action("new", "Create"),
            MenuItem::action("open", "Load"),
            MenuItem::submenu(
                "export",
                "export-sub",
                "Export",
                vec![MenuItem::action("pdf", "PDF")],
            ),
        ],
    );
    let out = apply(&behavior, &out.state, MenuEvent::ItemsChanged(replacement));
    assert_eq!(out.state.path(), &[0]);
    assert_eq!(out.state.active(), Some(1));
    assert!(out.commands.is_empty());
}

#[test]
fn activating_inside_a_nested_submenu_closes_deepest_first() {
    let (behavior, state) = start(MenuConfig::new(), nested());
    let out = open_export(&behavior, &state);
    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::Enter));
    assert!(!out.state.is_open());
    assert_eq!(
        out.commands,
        vec![
            Command::Activate {
                target: "pdf",
                reason: ChangeReason::ItemPress
            },
            Command::Close {
                target: "export-sub",
                reason: ChangeReason::ParentClose
            },
            Command::Close {
                target: "file-sub",
                reason: ChangeReason::ParentClose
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
fn typeahead_in_an_open_submenu_matches_child_labels() {
    let (behavior, state) = start(MenuConfig::new(), nested());
    let out = open_export(&behavior, &state);
    assert_eq!(out.state.active(), Some(0));

    let out = apply(&behavior, &out.state, super::support::text("s", 0));
    assert_eq!(out.state.active(), Some(1));
    assert_eq!(out.commands, vec![Command::Focus("svg")]);
    assert_eq!(out.state.path(), &[0, 2], "the level stays open");
}

#[test]
fn focus_return_can_be_left_to_the_popup_stack() {
    let config = MenuConfig::new().focus_return(false);
    let (behavior, state) = start(config, nested());
    let out = opened(&behavior, &state);
    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::ArrowRight));

    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::ArrowLeft));
    assert_eq!(
        out.commands,
        vec![Command::Close {
            target: "file-sub",
            reason: ChangeReason::EscapeKey
        }]
    );
    assert_eq!(
        out.state.active(),
        Some(0),
        "the navigation memory still returns to the parent item"
    );
}

#[test]
fn popup_focus_restore_can_own_the_submenu_restore() {
    use zenui_behavior::popup::{FocusRestore, PopupConfig, PopupEvent, PopupStack};

    let config = MenuConfig::new().focus_return(false);
    let (behavior, state) = start(config, nested());
    let out = opened(&behavior, &state);
    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::ArrowRight));
    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::ArrowLeft));
    assert_eq!(
        out.commands,
        vec![Command::Close {
            target: "file-sub",
            reason: ChangeReason::EscapeKey
        }],
        "the menu leaves focus return to its popup"
    );

    let mut popups = PopupStack::new();
    let id = popups
        .register(
            PopupConfig::new("file-sub")
                .with_trigger("file")
                .with_focus_restore(FocusRestore::Trigger),
        )
        .expect("register");
    popups.apply(PopupEvent::RequestOpen {
        id,
        reason: ChangeReason::TriggerPress,
    });
    let update = popups.apply(PopupEvent::RequestClose {
        id,
        reason: ChangeReason::Imperative,
    });
    assert_eq!(
        update.commands(),
        &[
            Command::Close {
                target: "file-sub",
                reason: ChangeReason::Imperative
            },
            Command::Focus("file")
        ],
        "the popup is the single owner of the restore edge"
    );
}
