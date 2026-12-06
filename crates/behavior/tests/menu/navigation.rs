//! 根开合、层内方向键、Home/End、循环、禁用、typeahead 与激活。

use zenui_behavior::kernel::{Behavior, ChangeReason, Command};
use zenui_behavior::menu::{MenuConfig, MenuEvent, MenuItem};
use zenui_view::Key;

use super::support::{apply, opened, start, start_without_trigger, text};

fn actions() -> Vec<MenuItem<&'static str>> {
    vec![
        MenuItem::action("a", "Alpha"),
        MenuItem::action("b", "Beta"),
        MenuItem::action("c", "Gamma"),
    ]
}

fn disabled_middle() -> Vec<MenuItem<&'static str>> {
    vec![
        MenuItem::action("a", "Alpha"),
        MenuItem::action("b", "Beta").with_disabled(true),
        MenuItem::action("c", "Gamma"),
    ]
}

#[test]
fn open_focuses_the_first_item() {
    let (behavior, state) = start(MenuConfig::new(), actions());
    let out = apply(&behavior, &state, MenuEvent::Open);
    assert!(out.state.is_open());
    assert_eq!(out.state.active(), Some(0));
    assert_eq!(
        out.commands,
        vec![
            Command::Open {
                target: "menu",
                reason: ChangeReason::TriggerPress
            },
            Command::Focus("a")
        ]
    );
}

#[test]
fn open_skips_a_disabled_first_item() {
    let items = vec![
        MenuItem::action("a", "Alpha").with_disabled(true),
        MenuItem::action("b", "Beta"),
    ];
    let (behavior, state) = start(MenuConfig::new(), items);
    let out = apply(&behavior, &state, MenuEvent::Open);
    assert_eq!(out.state.active(), Some(1));
    assert_eq!(
        out.commands,
        vec![
            Command::Open {
                target: "menu",
                reason: ChangeReason::TriggerPress
            },
            Command::Focus("b")
        ]
    );
}

#[test]
fn open_without_enabled_items_does_not_focus() {
    let items = vec![MenuItem::action("a", "Alpha").with_disabled(true)];
    let (behavior, state) = start(MenuConfig::new(), items);
    let out = apply(&behavior, &state, MenuEvent::Open);
    assert!(out.state.is_open());
    assert_eq!(out.state.active(), None);
    assert_eq!(
        out.commands,
        vec![Command::Open {
            target: "menu",
            reason: ChangeReason::TriggerPress
        }]
    );

    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::ArrowDown));
    assert!(!out.changed);
    assert!(out.commands.is_empty());
}

#[test]
fn arrows_move_wrap_and_skip_disabled_items() {
    let (behavior, state) = start(MenuConfig::new(), disabled_middle());
    let out = opened(&behavior, &state);
    assert_eq!(out.state.active(), Some(0));

    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::ArrowDown));
    assert_eq!(out.state.active(), Some(2), "the disabled item is skipped");
    assert_eq!(out.commands, vec![Command::Focus("c")]);

    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::ArrowDown));
    assert_eq!(out.state.active(), Some(0), "the last item wraps");
    assert_eq!(out.commands, vec![Command::Focus("a")]);

    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::ArrowUp));
    assert_eq!(
        out.state.active(),
        Some(2),
        "the first item wraps backwards"
    );
    assert_eq!(out.commands, vec![Command::Focus("c")]);
}

#[test]
fn clamped_navigation_stops_at_the_edges() {
    let config = MenuConfig::new().wrap(false);
    let (behavior, state) = start(config, actions());
    let out = opened(&behavior, &state);

    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::ArrowUp));
    assert!(!out.changed);
    assert!(out.commands.is_empty());
    assert_eq!(out.state.active(), Some(0));

    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::End));
    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::ArrowDown));
    assert!(!out.changed);
    assert!(out.commands.is_empty());
    assert_eq!(out.state.active(), Some(2));
}

#[test]
fn home_and_end_select_the_logical_edges() {
    let (behavior, state) = start(MenuConfig::new(), actions());
    let out = opened(&behavior, &state);

    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::End));
    assert_eq!(out.state.active(), Some(2));
    assert_eq!(out.commands, vec![Command::Focus("c")]);

    let out = apply(&behavior, &out.state, MenuEvent::Key(Key::Home));
    assert_eq!(out.state.active(), Some(0));
    assert_eq!(out.commands, vec![Command::Focus("a")]);
}

#[test]
fn navigation_and_activation_are_ignored_while_closed() {
    let (behavior, state) = start(MenuConfig::new(), actions());
    for event in [
        MenuEvent::Key(Key::ArrowDown),
        MenuEvent::Key(Key::Enter),
        MenuEvent::Key(Key::Escape),
        MenuEvent::Activate(0),
        text("a", 0),
    ] {
        let out = apply(&behavior, &state, event);
        assert!(!out.changed);
        assert!(out.commands.is_empty());
    }
}

#[test]
fn open_and_close_are_idempotent() {
    let (behavior, state) = start(MenuConfig::new(), actions());
    let out = opened(&behavior, &state);
    let out = apply(&behavior, &out.state, MenuEvent::Open);
    assert!(!out.changed);
    assert!(out.commands.is_empty());

    let out = apply(
        &behavior,
        &out.state,
        MenuEvent::Close {
            reason: ChangeReason::EscapeKey,
        },
    );
    assert!(!out.state.is_open());
    let out = apply(
        &behavior,
        &out.state,
        MenuEvent::Close {
            reason: ChangeReason::EscapeKey,
        },
    );
    assert!(!out.changed);
    assert!(out.commands.is_empty());
}

#[test]
fn close_returns_focus_to_the_trigger() {
    let (behavior, state) = start(MenuConfig::new(), actions());
    let out = opened(&behavior, &state);
    let out = apply(
        &behavior,
        &out.state,
        MenuEvent::Close {
            reason: ChangeReason::EscapeKey,
        },
    );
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
}

#[test]
fn close_without_trigger_omits_the_focus_command() {
    let (behavior, state) = start_without_trigger(MenuConfig::new(), actions());
    let out = opened(&behavior, &state);
    let out = apply(
        &behavior,
        &out.state,
        MenuEvent::Close {
            reason: ChangeReason::EscapeKey,
        },
    );
    assert_eq!(
        out.commands,
        vec![Command::Close {
            target: "menu",
            reason: ChangeReason::EscapeKey
        }]
    );
}

#[test]
fn focus_return_can_be_disabled() {
    let config = MenuConfig::new().focus_return(false);
    let (behavior, state) = start(config, actions());
    let out = opened(&behavior, &state);
    let out = apply(
        &behavior,
        &out.state,
        MenuEvent::Close {
            reason: ChangeReason::EscapeKey,
        },
    );
    assert_eq!(
        out.commands,
        vec![Command::Close {
            target: "menu",
            reason: ChangeReason::EscapeKey
        }]
    );
}

#[test]
fn toggle_opens_and_closes() {
    let (behavior, state) = start(MenuConfig::new(), actions());
    let out = apply(&behavior, &state, MenuEvent::Toggle);
    assert!(out.state.is_open());
    let out = apply(&behavior, &out.state, MenuEvent::Toggle);
    assert!(!out.state.is_open());
    assert_eq!(
        out.commands,
        vec![
            Command::Close {
                target: "menu",
                reason: ChangeReason::TriggerPress
            },
            Command::Focus("trigger")
        ]
    );
}

#[test]
fn typeahead_moves_focus_within_the_level() {
    let (behavior, state) = start(MenuConfig::new(), actions());
    let out = opened(&behavior, &state);

    let out = apply(&behavior, &out.state, text("b", 0));
    assert_eq!(out.state.active(), Some(1));
    assert_eq!(out.state.typeahead_buffer(), "b");
    assert_eq!(out.commands, vec![Command::Focus("b")]);

    let out = apply(&behavior, &out.state, text("b", 100));
    assert_eq!(out.state.active(), Some(1), "only one b-prefixed item");
}

#[test]
fn typeahead_cycles_repeated_characters_and_resets_after_timeout() {
    let items = vec![
        MenuItem::action("a", "Alpha"),
        MenuItem::action("b", "Beta"),
        MenuItem::action("c", "Bravo"),
    ];
    let (behavior, state) = start(MenuConfig::new(), items);
    let out = opened(&behavior, &state);

    let out = apply(&behavior, &out.state, text("b", 0));
    assert_eq!(out.state.active(), Some(1));
    let out = apply(&behavior, &out.state, text("b", 100));
    assert_eq!(out.state.active(), Some(2));
    let out = apply(&behavior, &out.state, text("b", 200));
    assert_eq!(out.state.active(), Some(1));

    let out = apply(&behavior, &out.state, text("b", 900));
    assert_eq!(
        out.state.active(),
        Some(1),
        "the timeout restarts the query"
    );
    assert_eq!(out.state.typeahead_buffer(), "b");
}

#[test]
fn focus_lost_clears_typeahead_only() {
    let (behavior, state) = start(MenuConfig::new(), actions());
    let out = opened(&behavior, &state);
    let out = apply(&behavior, &out.state, text("b", 0));
    assert_eq!(out.state.typeahead_buffer(), "b");
    assert_eq!(out.state.active(), Some(1));

    let out = apply(&behavior, &out.state, MenuEvent::FocusLost);
    assert_eq!(out.state.typeahead_buffer(), "");
    assert_eq!(out.state.active(), Some(1));
    assert!(out.state.is_open());
}

#[test]
fn pointer_activation_activates_and_closes_by_default() {
    let (behavior, state) = start(MenuConfig::new(), actions());
    let out = opened(&behavior, &state);
    let out = apply(&behavior, &out.state, MenuEvent::Activate(2));
    assert!(!out.state.is_open());
    assert_eq!(
        out.commands,
        vec![
            Command::Activate {
                target: "c",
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
fn activation_can_keep_the_menu_open() {
    let config = MenuConfig::new().close_on_activate(false);
    let (behavior, state) = start(config, actions());
    let out = opened(&behavior, &state);
    let out = apply(&behavior, &out.state, MenuEvent::Activate(2));
    assert!(out.state.is_open());
    assert_eq!(out.state.active(), Some(2));
    assert_eq!(
        out.commands,
        vec![Command::Activate {
            target: "c",
            reason: ChangeReason::ItemPress
        }]
    );
}

#[test]
fn an_initially_open_menu_builds_its_root_level_without_commands() {
    let (behavior, _) = start(MenuConfig::new().initially_open(true), disabled_middle());
    let state = behavior.initial();
    assert!(state.is_open());
    assert_eq!(state.depth(), 0);
    assert_eq!(state.active(), Some(0), "the first enabled item is active");

    let out = apply(&behavior, &state, MenuEvent::Open);
    assert!(!out.changed, "the existing open state is not re-opened");
    assert!(out.commands.is_empty());

    let out = apply(
        &behavior,
        &state,
        MenuEvent::Close {
            reason: ChangeReason::EscapeKey,
        },
    );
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
}
