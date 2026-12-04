//! 文本右键菜单入口：内建命令 id、启用状态与运行时命令结算。

#![allow(dead_code, unused_braces)]

use zenui_macro::{component, view};
use zenui_runtime::prelude::*;

fn node(app: &Runtime, label: &str) -> NodeId {
    app.presentation()
        .expect("snapshot")
        .find_label(label)
        .unwrap_or_else(|| panic!("no element labelled {label}"))
        .id()
}

fn value(app: &Runtime, label: &str) -> String {
    app.presentation()
        .expect("snapshot")
        .find_label(label)
        .unwrap_or_else(|| panic!("no element labelled {label}"))
        .text_value()
        .unwrap_or_default()
        .to_owned()
}

fn selection(app: &Runtime, label: &str) -> Option<(usize, usize)> {
    app.presentation()
        .expect("snapshot")
        .find_label(label)
        .unwrap_or_else(|| panic!("no element labelled {label}"))
        .edit()
        .expect("edit state")
        .selection()
}

fn enabled(menu: &MenuSpec, command: TextMenuCommand) -> bool {
    menu.items()
        .iter()
        .find_map(|item| match item {
            MenuItem::Command(command_item) if command_item.id() == command.id() => {
                Some(command_item.is_enabled())
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("menu has {:?}", command.id()))
}

#[component]
fn MenuTargets() -> MountResult<MountPlan> {
    let editable = signal(String::from("abc def"));
    let locked = signal(String::from("abc"));
    view! {
        <view>
            <text-input
                aria:label="editor"
                value={editable}
                on:input={move |next: String| editable.set(next)}
            />
            <text-input
                aria:label="locked"
                value={locked}
                read-only={true}
                on:input={move |_next: String| {}}
            />
            <text-input
                aria:label="secret"
                value={once(String::from("hunter2"))}
                password={true}
                on:input={move |_next: String| {}}
            />
            <text-input
                aria:label="off"
                value={once(String::from("abc"))}
                disabled={true}
                on:input={move |_next: String| {}}
            />
            <button aria:label="plain">"Plain"</button>
        </view>
    }
}

fn targets() -> (Runtime, NodeId, NodeId, NodeId, NodeId) {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <MenuTargets /> }).expect("mount");
    let editor = node(&app, "editor");
    let locked = node(&app, "locked");
    let secret = node(&app, "secret");
    let off = node(&app, "off");
    (app, editor, locked, secret, off)
}

#[test]
fn text_menu_enables_commands_from_the_committed_editor_state() {
    let (mut app, editor, _, _, _) = targets();
    let menu = app.text_menu(editor).expect("the editor menu");
    assert_eq!(
        menu.items()
            .iter()
            .filter_map(MenuItem::command_id)
            .collect::<Vec<_>>(),
        [
            "zenui.text.undo",
            "zenui.text.redo",
            "zenui.text.cut",
            "zenui.text.copy",
            "zenui.text.paste",
            "zenui.text.select-all",
        ]
    );
    assert!(!enabled(&menu, TextMenuCommand::Undo), "no history yet");
    assert!(!enabled(&menu, TextMenuCommand::Redo));
    assert!(!enabled(&menu, TextMenuCommand::Cut), "nothing selected");
    assert!(!enabled(&menu, TextMenuCommand::Copy));
    assert!(enabled(&menu, TextMenuCommand::Paste));
    assert!(enabled(&menu, TextMenuCommand::SelectAll));

    app.set_selection_node(editor, 0, 3).expect("selection");
    let menu = app.text_menu(editor).expect("the editor menu");
    assert!(enabled(&menu, TextMenuCommand::Cut));
    assert!(enabled(&menu, TextMenuCommand::Copy));

    app.insert_text_node(editor, "x").expect("type");
    let menu = app.text_menu(editor).expect("the editor menu");
    assert!(enabled(&menu, TextMenuCommand::Undo), "an edit is undoable");
    assert!(!enabled(&menu, TextMenuCommand::Redo));
}

#[test]
fn read_only_password_and_disabled_targets_expose_distinct_states() {
    let (mut app, _, locked, secret, off) = targets();

    let menu = app.text_menu(locked).expect("read-only menu");
    assert!(!enabled(&menu, TextMenuCommand::Undo));
    assert!(!enabled(&menu, TextMenuCommand::Redo));
    assert!(!enabled(&menu, TextMenuCommand::Cut));
    assert!(!enabled(&menu, TextMenuCommand::Paste));
    app.set_selection_node(locked, 0, 2).expect("selection");
    let menu = app.text_menu(locked).expect("read-only menu");
    assert!(
        enabled(&menu, TextMenuCommand::Copy),
        "read-only inputs can copy"
    );
    assert!(enabled(&menu, TextMenuCommand::SelectAll));

    app.set_selection_node(secret, 0, 3)
        .expect("password selection");
    let menu = app.text_menu(secret).expect("password menu");
    assert!(
        !enabled(&menu, TextMenuCommand::Cut),
        "password plaintext never reaches the clipboard menu"
    );
    assert!(!enabled(&menu, TextMenuCommand::Copy));
    assert!(enabled(&menu, TextMenuCommand::SelectAll));

    let error = app.text_menu(off).expect_err("disabled has no edit menu");
    assert!(matches!(error, DispatchError::Rejected { .. }));
    let plain = node(&app, "plain");
    let error = app
        .text_menu(plain)
        .expect_err("plain elements have no text menu");
    assert!(matches!(error, DispatchError::WrongKind { .. }));
}

#[test]
fn text_menu_commands_run_editor_primitives_and_reject_clipboard_ids() {
    let (mut app, editor, _, _, _) = targets();
    app.focus("editor").expect("focus");
    let report = app
        .text_menu_command(editor, TextMenuCommand::SelectAll)
        .expect("select all");
    assert!(report.changed());
    assert!(report.reveal().caret_changed());
    assert_eq!(selection(&app, "editor"), Some((0, 7)));

    app.set_caret_node(editor, 7).expect("caret");
    app.insert_text_node(editor, "!").expect("type");
    assert_eq!(value(&app, "editor"), "abc def!");
    app.text_menu_command(editor, TextMenuCommand::Undo)
        .expect("undo");
    assert_eq!(value(&app, "editor"), "abc def");
    app.text_menu_command(editor, TextMenuCommand::Redo)
        .expect("redo");
    assert_eq!(value(&app, "editor"), "abc def!");

    for command in [
        TextMenuCommand::Cut,
        TextMenuCommand::Copy,
        TextMenuCommand::Paste,
    ] {
        let error = app
            .text_menu_command(editor, command)
            .expect_err("clipboard commands are host capabilities");
        assert!(matches!(error, DispatchError::Rejected { .. }));
    }
}
