//! 命令面板的公共测试宿主场景：模态焦点、键盘、过滤、外部结果与 UIA。
//!
//! 用例只经 facade 挂载组件；输入走测试宿主的指针与键盘注入，语义断言读取
//! 从已提交快照与场景派生的中立辅助功能树。

#![allow(unused_braces)]

use std::cell::RefCell;

use zenui::Modifiers;
use zenui::WindowSpec;
use zenui::prelude::*;
use zenui::presentation::{PresentationSnapshot, SnapshotAttr, SnapshotState};
use zenui::style::vocabulary::Role;
use zenui::ui::{
    CommandEntry, CommandFilter, CommandMatches, CommandPalette, CommandPaletteController,
    CommandPaletteOptions,
};
use zenui_test::{AccessibilitySnapshot, AccessibleNode, ControlType, TestApp, TestWindow};

thread_local! {
    static SELECTS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static QUERIES: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

fn reset_log() {
    SELECTS.with(|log| log.borrow_mut().clear());
    QUERIES.with(|log| log.borrow_mut().clear());
}

fn selects() -> Vec<String> {
    SELECTS.with(|log| log.borrow().clone())
}

fn queries() -> Vec<String> {
    QUERIES.with(|log| log.borrow().clone())
}

fn record_select(key: String, _details: zenui::ui::behavior::kernel::ChangeDetails) {
    SELECTS.with(|log| log.borrow_mut().push(key));
}

fn record_query(query: String) {
    QUERIES.with(|log| log.borrow_mut().push(query));
}

fn mods() -> Modifiers {
    Modifiers::new(false, false, false, false)
}

fn shift() -> Modifiers {
    Modifiers::new(true, false, false, false)
}

fn commands() -> Vec<CommandEntry> {
    vec![
        CommandEntry::new("open-file", "Open file")
            .group("File")
            .shortcut("Ctrl+O")
            .keywords(["load"]),
        CommandEntry::new("close-file", "Close file")
            .group("File")
            .keywords(["dismiss"]),
        CommandEntry::new("new-file", "新建文件")
            .group("File")
            .keywords(["创建"]),
        CommandEntry::new("clear-history", "Clear history")
            .group("History")
            .disabled(true),
        CommandEntry::new("rebuild", "Rebuild project").group("Build"),
        CommandEntry::new("secret", "Secret").hidden(true),
    ]
}

fn palette_window(
    options: CommandPaletteOptions,
) -> impl Fn(WindowCtx) -> MountResult<MountPlan> + 'static {
    move |_| {
        reset_log();
        let controller = CommandPaletteController::new(
            options
                .clone()
                .on_select(record_select)
                .on_query_change(record_query),
        )?;
        let open = controller.clone();
        view! {
            <view class="w-full h-full">
                <button aria:label="Open palette" on:click={move || open.open()}>"Open palette"</button>
                <button aria:label="Behind" on:click={move || {}}>"Behind"</button>
                <CommandPalette label="Commands" commands={commands()} controller={controller} />
            </view>
        }
    }
}

fn shown(options: CommandPaletteOptions) -> (TestApp, WindowCtx) {
    let mut app = TestApp::new();
    let factory = palette_window(options);
    app.declare_windows(move |catalog| {
        catalog.window(WindowSpec::new("main").primary(), factory)?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    (app, window)
}

fn focused_label(win: &TestWindow<'_>) -> Option<String> {
    let snapshot = win.snapshot().expect("snapshot");
    let id = snapshot.focus()?;
    snapshot
        .node(id)
        .and_then(|element| element.label().map(str::to_owned))
}

fn a11y_node<'a>(tree: &'a AccessibilitySnapshot, name: &str) -> &'a AccessibleNode {
    tree.find_name(name)
        .unwrap_or_else(|| panic!("accessible node `{name}`"))
}

fn a11y_control<'a>(
    tree: &'a AccessibilitySnapshot,
    name: &str,
    kind: ControlType,
) -> &'a AccessibleNode {
    tree.iter()
        .find(|node| node.name() == name && node.control_type() == kind)
        .unwrap_or_else(|| panic!("accessible {kind:?} node `{name}`"))
}

fn center(win: &mut TestWindow<'_>, label: &str) -> (f32, f32) {
    let tree = win.a11y().expect("accessibility");
    let node = a11y_node(tree, label);
    let rect = node.rect();
    (rect.x + rect.width / 2.0, rect.y + rect.height / 2.0)
}

fn shown_labels(win: &mut TestWindow<'_>) -> Vec<String> {
    win.a11y()
        .expect("accessibility")
        .iter()
        .filter(|node| node.control_type() == ControlType::ListItem)
        .map(|node| node.name().to_owned())
        .collect()
}

fn highlighted(win: &mut TestWindow<'_>, label: &str) -> Option<bool> {
    let snapshot = win.snapshot().expect("snapshot");
    snapshot
        .elements()
        .find(|element| element.label() == Some(label))
        .and_then(|element| element.semantics().state(SnapshotState::Highlighted))
}

fn overlay_open(win: &mut TestWindow<'_>) -> Option<bool> {
    win.snapshot()
        .expect("snapshot")
        .elements()
        .find(|element| {
            element.tag() == "overlay" && element.semantics().role() == Some(Role::Dialog)
        })
        .and_then(|element| element.attr("open"))
        .and_then(SnapshotAttr::as_bool)
}

fn active_descendant(snapshot: &PresentationSnapshot, label: &str) -> Option<String> {
    let input = snapshot
        .elements()
        .find(|element| element.tag() == "text-input" && element.label() == Some(label))?;
    let target = input
        .semantics()
        .relations()
        .and_then(|relations| relations.active_descendant())?;
    snapshot
        .node(target)
        .and_then(|node| node.label().map(str::to_owned))
}

fn clear_query(win: &mut TestWindow<'_>) {
    win.select("Commands search", 0, 999).expect("select all");
}

#[test]
fn a_trigger_opens_a_modal_palette_with_combobox_list_and_shortcut_names() {
    let (mut app, window) = shown(CommandPaletteOptions::default().recents(vec!["new-file"]));
    let mut win = app.window(window).expect("view");
    win.focus("Open palette").expect("focus the trigger");
    win.click("Open palette").expect("open the palette");

    let tree = win.a11y().expect("accessibility");
    let dialog = a11y_control(tree, "Commands", ControlType::Pane);
    assert_eq!(dialog.modal(), Some(true), "the frame is a modal root");
    let input = a11y_control(tree, "Commands search", ControlType::ComboBox);
    assert_eq!(input.expanded(), Some(true));
    assert_eq!(input.value(), Some(""));
    let list = a11y_control(tree, "Commands results", ControlType::List);
    assert_eq!(list.multi_selectable(), Some(false));
    for label in [
        "Open file",
        "Close file",
        "新建文件",
        "Clear history",
        "Rebuild project",
    ] {
        assert_eq!(
            a11y_node(tree, label).control_type(),
            ControlType::ListItem,
            "{label} is a list item"
        );
    }
    assert!(
        tree.iter().all(|node| node.name() != "Secret"),
        "hidden commands are not exposed"
    );
    assert!(
        !a11y_node(tree, "Clear history").enabled(),
        "disabled commands are visible but disabled"
    );
    assert_eq!(
        a11y_node(tree, "Open file").help_text(),
        Some("Ctrl+O"),
        "the shortcut is the row HelpText"
    );
    assert_eq!(
        focused_label(&win).as_deref(),
        Some("Commands search"),
        "the query input takes the initial focus"
    );

    let snapshot = win.snapshot().expect("snapshot");
    assert_eq!(
        active_descendant(&snapshot, "Commands search").as_deref(),
        Some("新建文件"),
        "the most recent command is the initial active result"
    );
    assert_eq!(highlighted(&mut win, "新建文件"), Some(true));
    assert_eq!(highlighted(&mut win, "Open file"), Some(false));
}

#[test]
fn keyboard_moves_active_skips_disabled_and_enter_executes_once() {
    let (mut app, window) = shown(
        CommandPaletteOptions::default()
            .recents(vec!["new-file"])
            .page_size(2),
    );
    let mut win = app.window(window).expect("view");
    win.focus("Open palette").expect("focus");
    win.click("Open palette").expect("open");

    win.key(Key::ArrowDown, mods()).expect("next");
    assert_eq!(
        highlighted(&mut win, "Rebuild project"),
        Some(true),
        "the disabled command is skipped"
    );
    assert_eq!(highlighted(&mut win, "Clear history"), Some(false));
    win.key(Key::ArrowDown, mods()).expect("boundary");
    assert_eq!(
        highlighted(&mut win, "Rebuild project"),
        Some(true),
        "wrapping is off by default"
    );
    win.key(Key::Home, mods()).expect("home");
    assert_eq!(highlighted(&mut win, "Open file"), Some(true));
    win.key(Key::PageDown, mods()).expect("page down");
    assert_eq!(
        highlighted(&mut win, "新建文件"),
        Some(true),
        "PageDown moves by page_size and skips disabled commands"
    );
    win.key(Key::End, mods()).expect("end");
    assert_eq!(highlighted(&mut win, "Rebuild project"), Some(true));
    win.key(Key::ArrowUp, mods()).expect("previous");
    assert_eq!(highlighted(&mut win, "新建文件"), Some(true));

    win.key(Key::Enter, mods()).expect("execute");
    assert_eq!(selects(), vec![String::from("new-file")]);
    assert_eq!(overlay_open(&mut win), Some(false));
    assert_eq!(
        focused_label(&win).as_deref(),
        Some("Open palette"),
        "execution restores focus to the pre-open element"
    );

    win.key(Key::Enter, mods())
        .expect("activate the trigger again");
    assert_eq!(
        selects(),
        vec![String::from("new-file")],
        "one execution per gesture"
    );
}

#[test]
fn typing_filters_groups_keywords_and_shows_the_empty_state() {
    let (mut app, window) = shown(CommandPaletteOptions::default());
    let mut win = app.window(window).expect("view");
    win.focus("Open palette").expect("focus");
    win.click("Open palette").expect("open");

    win.type_text("Commands search", "history").expect("type");
    assert_eq!(shown_labels(&mut win), vec!["Clear history"]);
    assert_eq!(queries(), vec![String::from("history")]);

    clear_query(&mut win);
    win.type_text("Commands search", "file").expect("type");
    assert_eq!(
        shown_labels(&mut win),
        vec!["Open file", "Close file", "新建文件"],
        "the group name participates in matching"
    );

    clear_query(&mut win);
    win.type_text("Commands search", "dismiss").expect("type");
    assert_eq!(
        shown_labels(&mut win),
        vec!["Close file"],
        "keywords participate in matching"
    );

    clear_query(&mut win);
    win.type_text("Commands search", "创建").expect("type");
    assert_eq!(shown_labels(&mut win), vec!["新建文件"]);

    clear_query(&mut win);
    win.type_text("Commands search", "zzz").expect("type");
    assert!(shown_labels(&mut win).is_empty());
    assert!(
        win.a11y()
            .expect("a11y")
            .iter()
            .any(|node| node.name() == "No commands"),
        "the empty state is visible"
    );
    let snapshot = win.snapshot().expect("snapshot");
    assert_eq!(
        active_descendant(&snapshot, "Commands search"),
        None,
        "no visible command means no active descendant"
    );
    win.key(Key::Enter, mods()).expect("enter");
    assert!(
        selects().is_empty(),
        "Enter with no active command does nothing"
    );
    assert_eq!(overlay_open(&mut win), Some(true));
}

#[test]
fn tab_stays_inside_and_escape_and_backdrop_close_with_focus_restoration() {
    let (mut app, window) = shown(CommandPaletteOptions::default());
    let mut win = app.window(window).expect("view");
    win.focus("Open palette").expect("focus");
    win.click("Open palette").expect("open");

    win.key(Key::Tab, mods()).expect("tab");
    assert_eq!(
        focused_label(&win).as_deref(),
        Some("Commands search"),
        "the input is the only tab stop; Tab wraps inside the modal scope"
    );
    win.key(Key::Tab, shift()).expect("shift-tab");
    assert_eq!(focused_label(&win).as_deref(), Some("Commands search"));
    let error = win
        .click("Behind")
        .expect_err("the background must be inert");
    assert!(
        format!("{error}").contains("inert"),
        "unexpected error: {error}"
    );

    win.key(Key::Escape, mods()).expect("escape");
    assert_eq!(overlay_open(&mut win), Some(false));
    assert_eq!(focused_label(&win).as_deref(), Some("Open palette"));

    win.click("Open palette").expect("reopen");
    win.pointer_down(4.0, 4.0).expect("backdrop press");
    win.pointer_up(4.0, 4.0).expect("backdrop release");
    assert_eq!(overlay_open(&mut win), Some(false));
    assert_eq!(focused_label(&win).as_deref(), Some("Open palette"));
}

#[test]
fn pointer_click_executes_and_disabled_rows_do_nothing() {
    let (mut app, window) = shown(CommandPaletteOptions::default());
    let mut win = app.window(window).expect("view");
    win.focus("Open palette").expect("focus");
    win.click("Open palette").expect("open");

    let (x, y) = center(&mut win, "Rebuild project");
    win.click_at(x, y).expect("click");
    assert_eq!(selects(), vec![String::from("rebuild")]);
    assert_eq!(overlay_open(&mut win), Some(false));

    win.click("Open palette").expect("reopen");
    win.type_text("Commands search", "history").expect("filter");
    let (x, y) = center(&mut win, "Clear history");
    win.click_at(x, y).expect("click disabled");
    assert_eq!(
        selects(),
        vec![String::from("rebuild")],
        "a disabled command never executes"
    );
    assert_eq!(overlay_open(&mut win), Some(true), "the palette stays open");
}

#[test]
fn static_external_matches_drive_pending_loading_and_empty_states() {
    let (mut app, window) = shown(
        CommandPaletteOptions::default()
            .open(true)
            .query("fi")
            .filter(CommandFilter::external(CommandMatches::new(
                "fi",
                ["close-file"],
            ))),
    );
    let mut win = app.window(window).expect("view");
    assert_eq!(shown_labels(&mut win), vec!["Close file"]);

    let (mut app, window) = shown(
        CommandPaletteOptions::default()
            .open(true)
            .query("fi")
            .filter(CommandFilter::external(CommandMatches::new(
                "old",
                ["close-file"],
            )))
            .loading_text("Searching…"),
    );
    let mut win = app.window(window).expect("view");
    assert!(shown_labels(&mut win).is_empty());
    assert!(
        win.a11y()
            .expect("a11y")
            .iter()
            .any(|node| node.name() == "Searching…"),
        "a stale result leaves the current query pending"
    );

    let (mut app, window) = shown(
        CommandPaletteOptions::default()
            .open(true)
            .query("fi")
            .filter(CommandFilter::external(None::<CommandMatches>))
            .loading_text("Searching…"),
    );
    let mut win = app.window(window).expect("view");
    assert!(
        win.a11y()
            .expect("a11y")
            .iter()
            .any(|node| node.name() == "Searching…"),
        "an explicit pending result shows the loading text"
    );

    let (mut app, window) = shown(
        CommandPaletteOptions::default()
            .open(true)
            .query("zzz")
            .empty_text("Nothing found"),
    );
    let mut win = app.window(window).expect("view");
    assert!(
        win.a11y()
            .expect("a11y")
            .iter()
            .any(|node| node.name() == "Nothing found"),
        "no match shows the empty text"
    );

    let (mut app, window) = shown(
        CommandPaletteOptions::default()
            .open(true)
            .query("zzz")
            .loading(true)
            .loading_text("Searching…"),
    );
    let mut win = app.window(window).expect("view");
    assert!(
        win.a11y()
            .expect("a11y")
            .iter()
            .any(|node| node.name() == "Searching…"),
        "a declared loading state wins over the empty text"
    );
}

#[test]
fn a_loading_state_with_visible_commands_keeps_the_results() {
    let (mut app, window) = shown(
        CommandPaletteOptions::default()
            .open(true)
            .loading(true)
            .loading_text("Searching…"),
    );
    let mut win = app.window(window).expect("view");
    assert_eq!(shown_labels(&mut win).len(), 5);
    assert!(
        win.a11y()
            .expect("a11y")
            .iter()
            .all(|node| node.name() != "Searching…"),
        "loading only replaces an empty result set"
    );
}
