//! combobox 与 autocomplete 在公共测试宿主上的交互、受控值、过滤与辅助技术。
//!
//! 用例只经 facade 挂载组件；输入走测试宿主的指针与键盘注入，语义断言读取
//! 从已提交快照与场景派生的中立辅助功能树。

#![allow(unused_braces)]

use std::cell::RefCell;

use zenui::prelude::*;
use zenui::presentation::SnapshotState;
use zenui::ui::autocomplete::{Autocomplete, AutocompleteHandle, AutocompleteOptions};
use zenui::ui::combobox::{
    Combobox, ComboboxFilter, ComboboxHandle, ComboboxInputHandler, ComboboxMatches,
    ComboboxOptions, ComboboxText,
};
use zenui::ui::{ListEntry, ListOption};
use zenui_test::{AccessibilitySnapshot, AccessibleNode, ControlType, TestApp, TestWindow};

thread_local! {
    static CHANGES: RefCell<Vec<Option<String>>> = const { RefCell::new(Vec::new()) };
    static SELECTS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static INPUTS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static OPENS: RefCell<Vec<bool>> = const { RefCell::new(Vec::new()) };
    static SUBMITS: RefCell<usize> = const { RefCell::new(0) };
    static HANDLE: RefCell<Option<ComboboxHandle>> = const { RefCell::new(None) };
}

fn reset_log() {
    CHANGES.with(|log| log.borrow_mut().clear());
    SELECTS.with(|log| log.borrow_mut().clear());
    INPUTS.with(|log| log.borrow_mut().clear());
    OPENS.with(|log| log.borrow_mut().clear());
    SUBMITS.with(|log| *log.borrow_mut() = 0);
    HANDLE.with(|slot| *slot.borrow_mut() = None);
}

fn changes() -> Vec<Option<String>> {
    CHANGES.with(|log| log.borrow().clone())
}

fn last_change() -> Option<Option<String>> {
    CHANGES.with(|log| log.borrow().last().cloned())
}

fn selects() -> Vec<String> {
    SELECTS.with(|log| log.borrow().clone())
}

fn inputs() -> Vec<String> {
    INPUTS.with(|log| log.borrow().clone())
}

fn opens() -> Vec<bool> {
    OPENS.with(|log| log.borrow().clone())
}

fn submits() -> usize {
    SUBMITS.with(|log| *log.borrow())
}

fn record_change(key: Option<String>, _details: zenui::ui::behavior::kernel::ChangeDetails) {
    CHANGES.with(|log| log.borrow_mut().push(key));
}

fn record_select(key: String, _details: zenui::ui::behavior::kernel::ChangeDetails) {
    SELECTS.with(|log| log.borrow_mut().push(key));
}

fn record_input(text: String) {
    INPUTS.with(|log| log.borrow_mut().push(text));
}

fn record_open(open: bool, _details: zenui::ui::behavior::kernel::ChangeDetails) {
    OPENS.with(|log| log.borrow_mut().push(open));
}

fn record_submit() {
    SUBMITS.with(|log| *log.borrow_mut() += 1);
}

fn handle() -> ComboboxHandle {
    HANDLE.with(|slot| slot.borrow().clone().expect("combobox handle"))
}

fn mods() -> Modifiers {
    Modifiers::new(false, false, false, false)
}

fn shift() -> Modifiers {
    Modifiers::new(true, false, false, false)
}

fn alt() -> Modifiers {
    Modifiers::new(false, false, true, false)
}

fn ctrl() -> Modifiers {
    Modifiers::new(false, true, false, false)
}

fn entries() -> Vec<ListEntry> {
    vec![
        ListEntry::option(ListOption::new("alpha", "Alpha")),
        ListEntry::option(ListOption::new("apricot", "Apricot")),
        ListEntry::option(ListOption::new("beta", "Beta").disabled(true)),
        ListEntry::option(ListOption::new("gamma", "Gamma")),
        ListEntry::separator(),
        ListEntry::group(zenui::ui::ListGroup::new(
            "CJK",
            [
                ListOption::new("xin", "新建"),
                ListOption::new("kai", "开始"),
            ],
        )),
        ListEntry::option(ListOption::new("delta", "Delta")),
    ]
}

fn focused_label(win: &TestWindow) -> Option<String> {
    let snapshot = win.snapshot().ok()?;
    let id = snapshot.focus()?;
    snapshot.node(id)?.label().map(str::to_owned)
}

fn a11y_node<'a>(tree: &'a AccessibilitySnapshot, name: &str) -> &'a AccessibleNode {
    tree.iter()
        .find(|node| node.name() == name)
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

fn center(win: &mut TestWindow, label: &str) -> (f32, f32) {
    let tree = win.a11y().expect("accessibility");
    let node = a11y_node(tree, label);
    let rect = node.rect();
    (rect.x + rect.width / 2.0, rect.y + rect.height / 2.0)
}

fn highlighted(win: &mut TestWindow, label: &str) -> Option<bool> {
    let snapshot = win.snapshot().expect("snapshot");
    snapshot
        .elements()
        .find(|element| element.label() == Some(label))
        .and_then(|element| element.semantics().state(SnapshotState::Highlighted))
}

fn shown_labels(win: &mut TestWindow) -> Vec<String> {
    win.a11y()
        .expect("accessibility")
        .iter()
        .filter(|node| node.control_type() == ControlType::ListItem)
        .map(|node| node.name().to_owned())
        .collect()
}

fn window_of(
    factory: impl Fn(WindowCtx) -> MountResult<MountPlan> + 'static,
) -> (TestApp, WindowCtx) {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), factory)?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    (app, window)
}

fn shown(factory: impl Fn(WindowCtx) -> MountResult<MountPlan> + 'static) -> (TestApp, WindowCtx) {
    window_of(factory)
}

// ---- 基本投影与打开 ----

#[component]
fn ComboboxProbe() -> MountResult<MountPlan> {
    reset_log();
    let handle = ComboboxHandle::new();
    HANDLE.with(|slot| *slot.borrow_mut() = Some(handle.clone()));
    let outside = handle.clone();
    let focus_left = handle.clone();
    let hidden = handle.clone();
    let closed = handle.clone();
    view! {
        <view class="flex-col gap-2">
            <Combobox
                label="Fruit"
                value={ComboboxText::Uncontrolled(String::new())}
                selected={Vec::<String>::new()}
                items={entries()}
                on_input={record_input}
                on_select={record_change}
                options={ComboboxOptions::new()
                    .placeholder("Pick a fruit")
                    .access_key('f')
                    .page_size(2)
                    .on_open_change(record_open)}
                handle={handle}
            />
            <button
                aria:label="Outside"
                on:click={move |event: &mut ClickEvent| {
                    event.consume();
                    outside.outside_press();
                }}
            >"Outside"</button>
            <button
                aria:label="Focus left"
                on:click={move |event: &mut ClickEvent| {
                    event.consume();
                    focus_left.focus_left();
                }}
            >"Focus left"</button>
            <button
                aria:label="Hide anchor"
                on:click={move |event: &mut ClickEvent| {
                    event.consume();
                    hidden.anchor_visibility(false);
                }}
            >"Hide anchor"</button>
            <button
                aria:label="Hide window"
                on:click={move |event: &mut ClickEvent| {
                    event.consume();
                    closed.window_hidden();
                }}
            >"Hide window"</button>
        </view>
    }
}

#[test]
fn a_combobox_publishes_combobox_and_list_semantics_and_opens_on_click() {
    let (mut app, window) = shown(|_| view! { <ComboboxProbe /> });
    let mut win = app.window(window).expect("view");
    let tree = win.a11y().expect("accessibility");
    let input = a11y_control(tree, "Fruit", ControlType::ComboBox);
    assert_eq!(input.expanded(), Some(false));
    assert_eq!(input.value(), Some(""));
    assert!(input.focusable());
    let input_rect = input.rect();
    assert_eq!(
        win.value("Fruit").expect("value"),
        Some(String::new()),
        "the placeholder is not committed text"
    );

    win.click_at(
        input_rect.x + input_rect.width / 2.0,
        input_rect.y + input_rect.height / 2.0,
    )
    .expect("open the combobox");
    assert_eq!(opens(), vec![true]);
    let tree = win.a11y().expect("accessibility");
    assert_eq!(
        a11y_control(tree, "Fruit", ControlType::ComboBox).expanded(),
        Some(true)
    );
    let list = a11y_control(tree, "Fruit options", ControlType::List);
    assert_eq!(list.multi_selectable(), Some(false));
    for label in ["Alpha", "Gamma", "新建", "开始", "Delta"] {
        assert_eq!(
            a11y_node(tree, label).control_type(),
            ControlType::ListItem,
            "{label} is a list item"
        );
    }
    assert!(
        !a11y_node(tree, "Beta").enabled(),
        "disabled options stay visible but disabled"
    );
    assert_eq!(
        focused_label(&win).as_deref(),
        Some("Fruit"),
        "the input keeps focus"
    );
    assert_eq!(highlighted(&mut win, "Alpha"), Some(true));

    let snapshot = win.snapshot().expect("snapshot");
    let input = snapshot
        .elements()
        .find(|element| element.label() == Some("Fruit"))
        .expect("input");
    let active = snapshot
        .elements()
        .find(|element| element.label() == Some("Alpha"))
        .expect("active row");
    assert_eq!(
        input
            .semantics()
            .relations()
            .and_then(|relations| relations.active_descendant()),
        Some(active.id()),
        "the active option is the dynamic active descendant"
    );
}

#[test]
fn keyboard_moves_active_and_enter_commits_the_option() {
    let (mut app, window) = shown(|_| view! { <ComboboxProbe /> });
    let mut win = app.window(window).expect("view");
    win.focus("Fruit").expect("focus");
    win.key(Key::ArrowDown, mods()).expect("open");
    assert_eq!(highlighted(&mut win, "Alpha"), Some(true));

    win.key(Key::ArrowDown, mods()).expect("next");
    assert_eq!(highlighted(&mut win, "Apricot"), Some(true));
    win.key(Key::ArrowDown, mods()).expect("next");
    assert_eq!(highlighted(&mut win, "Gamma"), Some(true));
    win.key(Key::End, mods()).expect("end");
    assert_eq!(highlighted(&mut win, "Delta"), Some(true));
    win.key(Key::Home, mods()).expect("home");
    assert_eq!(highlighted(&mut win, "Alpha"), Some(true));
    win.key(Key::PageDown, mods()).expect("page down");
    assert_eq!(
        highlighted(&mut win, "Gamma"),
        Some(true),
        "PageDown walks the enabled visible options"
    );
    win.key(Key::PageUp, mods()).expect("page up");
    assert_eq!(highlighted(&mut win, "Alpha"), Some(true));

    win.key(Key::ArrowDown, mods()).expect("next");
    win.key(Key::ArrowDown, mods()).expect("next");
    win.key(Key::Enter, mods()).expect("commit");
    assert_eq!(last_change(), Some(Some(String::from("gamma"))));
    assert_eq!(opens(), vec![true, false]);
    assert_eq!(
        win.value("Fruit").expect("value"),
        Some(String::from("Gamma"))
    );
    let tree = win.a11y().expect("accessibility");
    assert_eq!(
        a11y_control(tree, "Fruit", ControlType::ComboBox).expanded(),
        Some(false)
    );
    assert_eq!(
        handle().selected_keys(),
        vec![String::from("gamma")],
        "the committed selection survives the closed list"
    );
    assert_eq!(focused_label(&win).as_deref(), Some("Fruit"));

    // 关闭状态的 ArrowUp 打开弹层并把 active 移到已提交选项的前一个。
    win.key(Key::ArrowUp, mods()).expect("open up");
    assert_eq!(highlighted(&mut win, "Apricot"), Some(true));
}

#[test]
fn shift_and_ctrl_arrows_do_not_change_the_committed_selection() {
    let (mut app, window) = shown(|_| view! { <ComboboxProbe /> });
    let mut win = app.window(window).expect("view");
    win.focus("Fruit").expect("focus");
    win.key(Key::ArrowDown, mods()).expect("open");
    win.key(Key::ArrowDown, shift()).expect("shift next");
    win.key(Key::ArrowDown, ctrl()).expect("ctrl next");
    assert!(changes().is_empty(), "active movement is not a selection");
    assert_eq!(
        highlighted(&mut win, "Apricot"),
        Some(true),
        "Ctrl+Arrow is left to the editor, Shift+Arrow navigates"
    );
}

// ---- 过滤与文本/选择分离 ----

#[test]
fn typing_filters_and_typing_after_selection_keeps_the_committed_value() {
    let (mut app, window) = shown(|_| view! { <ComboboxProbe /> });
    let mut win = app.window(window).expect("view");
    win.focus("Fruit").expect("focus");
    win.type_text("Fruit", "ap").expect("type");
    assert_eq!(inputs(), vec![String::from("ap")]);
    assert_eq!(opens(), vec![true]);
    assert_eq!(shown_labels(&mut win), vec!["Apricot"]);
    assert!(changes().is_empty(), "typing does not commit a selection");

    win.key(Key::Enter, mods()).expect("commit apricot");
    assert_eq!(last_change(), Some(Some(String::from("apricot"))));
    assert_eq!(
        win.value("Fruit").expect("value"),
        Some(String::from("Apricot"))
    );

    // 选择后继续键入：文本与已提交选择分离，选择保持不变。
    win.select("Fruit", 0, 7)
        .expect("select the committed label");
    win.type_text("Fruit", "ga").expect("type after selection");
    assert_eq!(win.value("Fruit").expect("value"), Some(String::from("ga")));
    assert_eq!(shown_labels(&mut win), vec!["Gamma"]);
    assert_eq!(
        handle().selected_keys(),
        vec![String::from("apricot")],
        "typing does not clear the committed selection"
    );
    assert_eq!(changes().len(), 1);

    // Escape 取消未提交文本并恢复已提交标签。
    win.key(Key::Escape, mods()).expect("escape");
    assert_eq!(
        win.value("Fruit").expect("value"),
        Some(String::from("Apricot"))
    );
    assert_eq!(focused_label(&win).as_deref(), Some("Fruit"));
    assert_eq!(opens(), vec![true, false, true, false]);
}

#[test]
fn escape_cancels_the_pending_text_and_focus_loss_does_not_restore() {
    let (mut app, window) = shown(|_| view! { <ComboboxProbe /> });
    let mut win = app.window(window).expect("view");
    win.focus("Fruit").expect("focus");
    win.type_text("Fruit", "x").expect("type");
    assert_eq!(shown_labels(&mut win), Vec::<String>::new());
    let outside = center(&mut win, "Outside");
    win.click_at(outside.0, outside.1).expect("outside press");
    assert_eq!(
        win.value("Fruit").expect("value"),
        Some(String::new()),
        "an outside press cancels uncommitted text"
    );
    assert_eq!(
        focused_label(&win).as_deref(),
        Some("Outside"),
        "an outside press does not restore focus"
    );
    assert_eq!(opens(), vec![true, false]);
}

#[test]
fn tab_closes_without_committing_and_keeps_traversal() {
    #[component]
    fn AfterProbe() -> MountResult<MountPlan> {
        reset_log();
        view! {
            <view class="flex-col gap-2">
                <Combobox
                    label="Fruit"
                    value={ComboboxText::Uncontrolled(String::new())}
                    selected={Vec::<String>::new()}
                    items={entries()}
                    on_input={record_input}
                    on_select={record_change}
                    options={ComboboxOptions::new().on_open_change(record_open)}
                    handle={ComboboxHandle::new()}
                />
                <button aria:label="After">"After"</button>
            </view>
        }
    }
    let (mut app, window) = shown(|_| view! { <AfterProbe /> });
    let mut win = app.window(window).expect("view");
    win.focus("Fruit").expect("focus");
    win.type_text("Fruit", "ga").expect("type");
    win.key(Key::Tab, mods()).expect("tab");
    assert_eq!(opens(), vec![true, false]);
    assert_eq!(focused_label(&win).as_deref(), Some("After"));
    assert_eq!(
        win.value("Fruit").expect("value"),
        Some(String::new()),
        "Tab cancels uncommitted text without committing"
    );
    assert!(changes().is_empty());
}

#[test]
fn a_disabled_option_is_skipped_by_navigation() {
    let (mut app, window) = shown(|_| view! { <ComboboxProbe /> });
    let mut win = app.window(window).expect("view");
    win.focus("Fruit").expect("focus");
    win.key(Key::ArrowDown, mods()).expect("open");
    win.key(Key::ArrowDown, mods()).expect("next");
    assert_eq!(highlighted(&mut win, "Apricot"), Some(true));
    win.key(Key::ArrowDown, mods()).expect("next");
    assert_eq!(highlighted(&mut win, "Gamma"), Some(true));
    win.key(Key::ArrowUp, mods()).expect("previous");
    assert_eq!(highlighted(&mut win, "Apricot"), Some(true));
}

#[test]
fn min_length_gates_the_automatic_open() {
    #[component]
    fn MinProbe() -> MountResult<MountPlan> {
        reset_log();
        view! {
            <Combobox
                label="Fruit"
                value={ComboboxText::Uncontrolled(String::new())}
                selected={Vec::<String>::new()}
                items={entries()}
                on_input={record_input}
                on_select={record_change}
                options={ComboboxOptions::new().min_length(2)}
                handle={ComboboxHandle::new()}
            />
        }
    }
    let (mut app, window) = shown(|_| view! { <MinProbe /> });
    let mut win = app.window(window).expect("view");
    win.focus("Fruit").expect("focus");
    win.type_text("Fruit", "a").expect("one character");
    assert!(
        win.a11y()
            .expect("accessibility")
            .iter()
            .all(|node| node.control_type() != ControlType::List),
        "one character does not open the popup"
    );
    win.type_text("Fruit", "l").expect("second character");
    assert_eq!(shown_labels(&mut win), vec!["Alpha"]);
}

#[test]
fn contains_none_and_prefix_modes_change_the_visible_set() {
    #[component]
    fn ModeProbe(filter: ComboboxFilter) -> MountResult<MountPlan> {
        reset_log();
        view! {
            <Combobox
                label="Fruit"
                value={ComboboxText::Uncontrolled(String::new())}
                selected={Vec::<String>::new()}
                items={entries()}
                on_input={record_input}
                on_select={record_change}
                options={ComboboxOptions::new().filter(filter)}
                handle={ComboboxHandle::new()}
            />
        }
    }

    let (mut app, window) = shown(|_| view! { <ModeProbe filter={ComboboxFilter::Contains} /> });
    let mut win = app.window(window).expect("view");
    win.focus("Fruit").expect("focus");
    win.type_text("Fruit", "l").expect("type");
    assert_eq!(
        shown_labels(&mut win),
        vec!["Alpha", "Delta"],
        "Contains matches labels in the middle"
    );

    let (mut app, window) = shown(|_| view! { <ModeProbe filter={ComboboxFilter::Prefix} /> });
    let mut win = app.window(window).expect("view");
    win.focus("Fruit").expect("focus");
    win.type_text("Fruit", "l").expect("type");
    assert_eq!(
        shown_labels(&mut win),
        Vec::<String>::new(),
        "Prefix matches only the beginning"
    );

    let (mut app, window) = shown(|_| view! { <ModeProbe filter={ComboboxFilter::None} /> });
    let mut win = app.window(window).expect("view");
    win.focus("Fruit").expect("focus");
    win.type_text("Fruit", "zzz").expect("type");
    assert_eq!(
        shown_labels(&mut win),
        vec!["Alpha", "Apricot", "Beta", "Gamma", "新建", "开始", "Delta"],
        "None leaves local filtering to the caller"
    );
}

#[test]
fn custom_value_policies_control_enter_and_cancel() {
    #[component]
    fn StrictProbe() -> MountResult<MountPlan> {
        reset_log();
        view! {
            <Combobox
                label="Fruit"
                value={ComboboxText::Uncontrolled(String::new())}
                selected={Vec::<String>::new()}
                items={entries()}
                on_input={record_input}
                on_select={record_change}
                options={ComboboxOptions::new()}
                handle={ComboboxHandle::new()}
            />
        }
    }
    let (mut app, window) = shown(|_| view! { <StrictProbe /> });
    let mut win = app.window(window).expect("view");
    win.focus("Fruit").expect("focus");
    win.type_text("Fruit", "zzz").expect("type");
    assert_eq!(shown_labels(&mut win), Vec::<String>::new());
    win.key(Key::Enter, mods()).expect("enter");
    assert_eq!(
        win.value("Fruit").expect("value"),
        Some(String::new()),
        "a strict combobox rejects custom text"
    );
    assert!(changes().is_empty());

    #[component]
    fn CustomProbe() -> MountResult<MountPlan> {
        reset_log();
        view! {
            <Combobox
                label="Fruit"
                value={ComboboxText::Uncontrolled(String::new())}
                selected={Vec::<String>::new()}
                items={entries()}
                on_input={record_input}
                on_select={record_change}
                options={ComboboxOptions::new()
                    .allow_custom_value(true)
                    .on_open_change(record_open)}
                handle={ComboboxHandle::new()}
            />
        }
    }
    let (mut app, window) = shown(|_| view! { <CustomProbe /> });
    let mut win = app.window(window).expect("view");
    win.focus("Fruit").expect("focus");
    win.type_text("Fruit", "zzz").expect("type");
    win.key(Key::Enter, mods()).expect("enter");
    assert_eq!(
        win.value("Fruit").expect("value"),
        Some(String::from("zzz")),
        "a custom-value combobox commits free text"
    );
    assert_eq!(opens(), vec![true, false]);
    assert!(changes().is_empty(), "free text is not an option key");
}

// ---- 指针选择 ----

#[test]
fn pointer_selection_commits_and_refocuses_the_input() {
    let (mut app, window) = shown(|_| view! { <ComboboxProbe /> });
    let mut win = app.window(window).expect("view");
    win.focus("Fruit").expect("focus");
    win.key(Key::ArrowDown, mods()).expect("open");
    let center = center(&mut win, "Gamma");
    win.click_at(center.0, center.1).expect("click gamma");
    assert_eq!(last_change(), Some(Some(String::from("gamma"))));
    assert_eq!(opens(), vec![true, false]);
    assert_eq!(
        win.value("Fruit").expect("value"),
        Some(String::from("Gamma"))
    );
    assert_eq!(
        focused_label(&win).as_deref(),
        Some("Fruit"),
        "committing restores the input focus"
    );
}

#[test]
fn the_chevron_and_clear_affordances_toggle_and_clear() {
    let (mut app, window) = shown(|_| view! { <ComboboxProbe /> });
    let mut win = app.window(window).expect("view");
    win.focus("Fruit").expect("focus");
    win.click("Show options").expect("open with the chevron");
    assert_eq!(
        win.a11y()
            .expect("a11y")
            .iter()
            .filter(|node| node.control_type() == ControlType::List)
            .count(),
        1
    );
    win.click("Hide options").expect("close with the chevron");
    assert!(
        win.a11y()
            .expect("a11y")
            .iter()
            .all(|node| node.control_type() != ControlType::List)
    );

    win.focus("Fruit").expect("focus");
    win.type_text("Fruit", "ap").expect("type");
    win.key(Key::Enter, mods()).expect("commit");
    assert_eq!(
        win.value("Fruit").expect("value"),
        Some(String::from("Apricot"))
    );
    win.click("Clear value").expect("clear");
    assert_eq!(win.value("Fruit").expect("value"), Some(String::new()));
    assert_eq!(last_change(), Some(None), "clearing reports no selection");
    assert_eq!(handle().selected_keys(), Vec::<String>::new());
    assert_eq!(focused_label(&win).as_deref(), Some("Fruit"));
}

// ---- 空/加载与外部过滤 ----

#[component]
fn AsyncProbe() -> MountResult<MountPlan> {
    reset_log();
    let text = signal(String::new());
    let matches = signal(None::<ComboboxMatches>);
    let results_r = matches;
    let results_ru = matches;
    let pending = matches;
    let write = text;
    view! {
        <view class="flex-col gap-2">
            <Combobox
                label="Fruit"
                value={text}
                selected={Vec::<String>::new()}
                items={entries()}
                on_input={ComboboxInputHandler::new(move |next: String| {
                    record_input(next.clone());
                    write.set(next);
                })}
                on_select={record_change}
                options={ComboboxOptions::new()
                    .filter(ComboboxFilter::external(matches))
                    .min_length(1)
                    .loading_text("Searching…")
                    .empty_text("Nothing found")}
                handle={ComboboxHandle::new()}
            />
            <button
                aria:label="Results R"
                on:click={move |event: &mut ClickEvent| {
                    event.consume();
                    results_r.set(Some(ComboboxMatches::new("r", ["alpha", "gamma"])));
                }}
            >"R"</button>
            <button
                aria:label="Results RU"
                on:click={move |event: &mut ClickEvent| {
                    event.consume();
                    results_ru.set(Some(ComboboxMatches::new("ru", ["gamma"])));
                }}
            >"RU"</button>
            <button
                aria:label="Pending"
                on:click={move |event: &mut ClickEvent| {
                    event.consume();
                    pending.set(None);
                }}
            >"Pending"</button>
        </view>
    }
}

#[test]
fn external_matches_are_reactive_and_stale_results_are_ignored() {
    let (mut app, window) = shown(|_| view! { <AsyncProbe /> });
    let mut win = app.window(window).expect("view");
    win.focus("Fruit").expect("focus");
    win.type_text("Fruit", "r").expect("type");
    assert!(
        win.a11y()
            .expect("a11y")
            .iter()
            .any(|node| node.name() == "Searching…"),
        "a missing result for the current query shows the loading state"
    );
    assert_eq!(shown_labels(&mut win), Vec::<String>::new());

    win.click("Results RU").expect("a result for another query");
    assert!(
        win.a11y()
            .expect("a11y")
            .iter()
            .any(|node| node.name() == "Searching…"),
        "a result tagged with another query is stale"
    );
    assert_eq!(shown_labels(&mut win), Vec::<String>::new());

    win.focus("Fruit").expect("focus");
    win.type_text("Fruit", "u").expect("complete the query");
    assert_eq!(shown_labels(&mut win), vec!["Gamma"]);

    win.click("Results R").expect("late stale result");
    assert_eq!(
        shown_labels(&mut win),
        vec!["Gamma"],
        "a late result for an older query does not replace the current one"
    );

    win.click("Pending").expect("pending again");
    assert!(
        win.a11y()
            .expect("a11y")
            .iter()
            .any(|node| node.name() == "Searching…")
    );
    win.focus("Fruit").expect("focus");
    win.key(Key::Enter, mods()).expect("enter while pending");
    assert!(
        changes().is_empty(),
        "Enter with no active option does not commit"
    );
}

#[test]
fn loading_without_matches_shows_the_loading_text_and_empty_matches_show_the_empty_text() {
    #[component]
    fn LoadingProbe() -> MountResult<MountPlan> {
        reset_log();
        let loading = signal(true);
        view! {
            <Combobox
                label="Fruit"
                value={ComboboxText::Uncontrolled(String::from("zzz"))}
                selected={Vec::<String>::new()}
                items={entries()}
                on_input={record_input}
                on_select={record_change}
                options={ComboboxOptions::new()
                    .min_length(0)
                    .loading(loading)
                    .loading_text("Loading fruit")
                    .empty_text("No fruit")}
                handle={ComboboxHandle::new()}
            />
        }
    }
    let (mut app, window) = shown(|_| view! { <LoadingProbe /> });
    let mut win = app.window(window).expect("view");
    win.focus("Fruit").expect("focus");
    win.key(Key::ArrowDown, mods()).expect("open");
    assert!(
        win.a11y()
            .expect("a11y")
            .iter()
            .any(|node| node.name() == "Loading fruit")
    );

    #[component]
    fn EmptyProbe() -> MountResult<MountPlan> {
        reset_log();
        view! {
            <Combobox
                label="Fruit"
                value={ComboboxText::Uncontrolled(String::from("zzz"))}
                selected={Vec::<String>::new()}
                items={entries()}
                on_input={record_input}
                on_select={record_change}
                options={ComboboxOptions::new().min_length(0).empty_text("No fruit")}
                handle={ComboboxHandle::new()}
            />
        }
    }
    let (mut app, window) = shown(|_| view! { <EmptyProbe /> });
    let mut win = app.window(window).expect("view");
    win.focus("Fruit").expect("focus");
    win.key(Key::ArrowDown, mods()).expect("open");
    assert!(
        win.a11y()
            .expect("a11y")
            .iter()
            .any(|node| node.name() == "No fruit")
    );
}

// ---- 受控值 ----

#[component]
fn ControlledTextProbe(accept: bool) -> MountResult<MountPlan> {
    reset_log();
    let text = signal(String::new());
    view! {
        <Combobox
            label="Fruit"
            value={text}
            selected={Vec::<String>::new()}
            items={entries()}
            on_input={move |next: String| {
                record_input(next.clone());
                if accept {
                    text.set(next);
                }
            }}
            on_select={record_change}
            options={ComboboxOptions::new()}
            handle={ComboboxHandle::new()}
        />
    }
}

#[test]
fn controlled_text_accepts_or_reverts_typed_proposals() {
    let (mut app, window) = shown(|_| view! { <ControlledTextProbe accept={true} /> });
    let mut win = app.window(window).expect("view");
    win.focus("Fruit").expect("focus");
    win.type_text("Fruit", "ap").expect("type");
    assert_eq!(win.value("Fruit").expect("value"), Some(String::from("ap")));
    assert_eq!(shown_labels(&mut win), vec!["Apricot"]);

    #[component]
    fn RefuseProbe() -> MountResult<MountPlan> {
        reset_log();
        let text = signal(String::new());
        view! {
            <Combobox
                label="Fruit"
                value={text}
                selected={Vec::<String>::new()}
                items={entries()}
                on_input={move |next: String| record_input(next)}
                on_select={record_change}
                options={ComboboxOptions::new()}
                handle={ComboboxHandle::new()}
            />
        }
    }
    let (mut app, window) = shown(|_| view! { <RefuseProbe /> });
    let mut win = app.window(window).expect("view");
    win.focus("Fruit").expect("focus");
    win.type_text("Fruit", "ap").expect("type");
    assert_eq!(
        inputs(),
        vec![String::from("ap")],
        "the proposal is reported"
    );
    assert_eq!(
        win.value("Fruit").expect("value"),
        Some(String::from("ap")),
        "the local edit stays until a value write settles it"
    );
    assert!(
        win.a11y()
            .expect("a11y")
            .iter()
            .all(|node| node.control_type() != ControlType::List),
        "unsettled text does not filter or open the popup"
    );
}

#[component]
fn ControlledSelectionProbe(accept: bool) -> MountResult<MountPlan> {
    reset_log();
    let selected = signal(vec![String::from("alpha")]);
    let handle = ComboboxHandle::new();
    HANDLE.with(|slot| *slot.borrow_mut() = Some(handle.clone()));
    view! {
        <Combobox
            label="Fruit"
            value={ComboboxText::Uncontrolled(String::new())}
            selected={selected}
            items={entries()}
            on_input={record_input}
            on_select={move |key: Option<String>, details| {
                record_change(key.clone(), details);
                if accept {
                    selected.set(key.into_iter().collect());
                }
            }}
            options={ComboboxOptions::new()}
            handle={handle}
        />
    }
}

#[test]
fn controlled_selection_converges_or_keeps_the_parent_value() {
    let (mut app, window) = shown(|_| view! { <ControlledSelectionProbe accept={true} /> });
    let mut win = app.window(window).expect("view");
    assert_eq!(
        win.value("Fruit").expect("value"),
        Some(String::from("Alpha")),
        "the empty initial text derives the selected label"
    );
    win.focus("Fruit").expect("focus");
    win.key(Key::ArrowDown, mods()).expect("open");
    win.key(Key::ArrowDown, mods()).expect("next");
    win.key(Key::ArrowDown, mods()).expect("next");
    win.key(Key::Enter, mods()).expect("commit gamma");
    assert_eq!(last_change(), Some(Some(String::from("gamma"))));
    assert_eq!(
        win.value("Fruit").expect("value"),
        Some(String::from("Gamma"))
    );
    assert_eq!(handle().selected_keys(), vec![String::from("gamma")]);

    #[component]
    fn RefuseSelectionProbe() -> MountResult<MountPlan> {
        reset_log();
        let selected = signal(vec![String::from("alpha")]);
        view! {
            <Combobox
                label="Fruit"
                value={ComboboxText::Uncontrolled(String::new())}
                selected={selected}
                items={entries()}
                on_input={record_input}
                on_select={record_change}
                options={ComboboxOptions::new()}
                handle={ComboboxHandle::new()}
            />
        }
    }
    let (mut app, window) = shown(|_| view! { <RefuseSelectionProbe /> });
    let mut win = app.window(window).expect("view");
    win.focus("Fruit").expect("focus");
    win.key(Key::ArrowDown, mods()).expect("open");
    win.key(Key::ArrowDown, mods()).expect("next");
    win.key(Key::ArrowDown, mods()).expect("next");
    win.key(Key::Enter, mods()).expect("refused commit");
    assert_eq!(last_change(), Some(Some(String::from("gamma"))));
    assert_eq!(
        win.value("Fruit").expect("value"),
        Some(String::from("Alpha")),
        "a rejected selection keeps the committed label"
    );
}

#[component]
fn ControlledOpenProbe(accept: bool) -> MountResult<MountPlan> {
    reset_log();
    let open = signal(false);
    view! {
        <Combobox
            label="Fruit"
            value={ComboboxText::Uncontrolled(String::new())}
            selected={Vec::<String>::new()}
            items={entries()}
            on_input={record_input}
            on_select={record_change}
            options={ComboboxOptions::new()
                .open(open)
                .on_open_change(move |value: bool, details| {
                    record_open(value, details);
                    if accept {
                        open.set(value);
                    }
                })}
            handle={ComboboxHandle::new()}
        />
    }
}

#[test]
fn a_controlled_open_value_converges_and_can_refuse() {
    let (mut app, window) = shown(|_| view! { <ControlledOpenProbe accept={true} /> });
    let mut win = app.window(window).expect("view");
    win.focus("Fruit").expect("focus");
    win.key(Key::ArrowDown, mods()).expect("open");
    assert_eq!(opens(), vec![true]);
    assert_eq!(
        a11y_control(win.a11y().expect("a11y"), "Fruit", ControlType::ComboBox).expanded(),
        Some(true)
    );
    win.key(Key::Escape, mods()).expect("escape");
    assert_eq!(opens(), vec![true, false]);

    #[component]
    fn RefuseOpenProbe() -> MountResult<MountPlan> {
        reset_log();
        let open = signal(false);
        view! {
            <Combobox
                label="Fruit"
                value={ComboboxText::Uncontrolled(String::new())}
                selected={Vec::<String>::new()}
                items={entries()}
                on_input={record_input}
                on_select={record_change}
                options={ComboboxOptions::new()
                    .open(open)
                    .on_open_change(record_open)}
                handle={ComboboxHandle::new()}
            />
        }
    }
    let (mut app, window) = shown(|_| view! { <RefuseOpenProbe /> });
    let mut win = app.window(window).expect("view");
    win.focus("Fruit").expect("focus");
    win.key(Key::ArrowDown, mods()).expect("request open");
    assert_eq!(opens(), vec![true]);
    assert!(
        win.a11y()
            .expect("a11y")
            .iter()
            .all(|node| node.control_type() != ControlType::List),
        "the refused request never opens the popup"
    );
}

// ---- dismiss 路由 ----

#[test]
fn dismiss_sources_close_the_popup_and_only_escape_restores_focus() {
    let (mut app, window) = shown(|_| view! { <ComboboxProbe /> });
    let mut win = app.window(window).expect("view");
    win.focus("Fruit").expect("focus");
    win.key(Key::ArrowDown, mods()).expect("open");
    win.key(Key::Escape, mods()).expect("escape");
    assert_eq!(opens(), vec![true, false]);
    assert_eq!(focused_label(&win).as_deref(), Some("Fruit"));

    win.key(Key::ArrowDown, mods()).expect("reopen");
    let focus_left = center(&mut win, "Focus left");
    win.click_at(focus_left.0, focus_left.1)
        .expect("focus left");
    assert!(
        win.a11y()
            .expect("a11y")
            .iter()
            .all(|node| node.control_type() != ControlType::List)
    );
    assert_eq!(focused_label(&win).as_deref(), Some("Focus left"));

    win.focus("Fruit").expect("focus");
    win.key(Key::ArrowDown, mods()).expect("reopen");
    let hidden = center(&mut win, "Hide anchor");
    win.click_at(hidden.0, hidden.1).expect("hide the anchor");
    assert!(
        win.a11y()
            .expect("a11y")
            .iter()
            .all(|node| node.control_type() != ControlType::List)
    );

    win.focus("Fruit").expect("focus");
    win.key(Key::ArrowDown, mods()).expect("reopen");
    let closed = center(&mut win, "Hide window");
    win.click_at(closed.0, closed.1).expect("hide the window");
    assert!(
        win.a11y()
            .expect("a11y")
            .iter()
            .all(|node| node.control_type() != ControlType::List)
    );
}

// ---- 助记符与状态 ----

#[test]
fn an_access_key_opens_the_popup() {
    let (mut app, window) = shown(|_| view! { <ComboboxProbe /> });
    let mut win = app.window(window).expect("view");
    win.key(Key::Character('f'), alt()).expect("alt+f");
    assert_eq!(opens(), vec![true]);
    assert_eq!(
        a11y_control(win.a11y().expect("a11y"), "Fruit", ControlType::ComboBox).expanded(),
        Some(true)
    );
}

#[test]
fn disabled_and_read_only_reject_changes() {
    #[component]
    fn DisabledProbe() -> MountResult<MountPlan> {
        reset_log();
        view! {
            <Combobox
                label="Fruit"
                value={ComboboxText::Uncontrolled(String::new())}
                selected={Vec::<String>::new()}
                items={entries()}
                on_input={record_input}
                on_select={record_change}
                options={ComboboxOptions::new().disabled(true)}
                handle={ComboboxHandle::new()}
            />
        }
    }
    let (mut app, window) = shown(|_| view! { <DisabledProbe /> });
    let mut win = app.window(window).expect("view");
    let tree = win.a11y().expect("a11y");
    let input = a11y_control(tree, "Fruit", ControlType::ComboBox);
    assert!(!input.enabled());
    win.key(Key::ArrowDown, mods()).expect("keydown");
    assert!(
        win.a11y()
            .expect("a11y")
            .iter()
            .all(|node| node.control_type() != ControlType::List),
        "a disabled combobox never opens"
    );

    #[component]
    fn ReadOnlyProbe() -> MountResult<MountPlan> {
        reset_log();
        view! {
            <Combobox
                label="Fruit"
                value={ComboboxText::Uncontrolled(String::new())}
                selected={Vec::<String>::new()}
                items={entries()}
                on_input={record_input}
                on_select={record_change}
                options={ComboboxOptions::new().read_only(true)}
                handle={ComboboxHandle::new()}
            />
        }
    }
    let (mut app, window) = shown(|_| view! { <ReadOnlyProbe /> });
    let mut win = app.window(window).expect("view");
    win.focus("Fruit").expect("focus");
    win.key(Key::ArrowDown, mods()).expect("open");
    win.key(Key::ArrowDown, mods()).expect("move");
    win.key(Key::Enter, mods()).expect("enter");
    assert!(
        changes().is_empty(),
        "a read-only combobox does not commit a selection"
    );
    assert_eq!(
        win.value("Fruit").expect("value"),
        Some(String::new()),
        "a read-only combobox does not change text"
    );
}

// ---- 自动完成 ----

#[component]
fn AutocompleteProbe() -> MountResult<MountPlan> {
    reset_log();
    let text = signal(String::new());
    let write = text;
    view! {
        <view class="flex-col gap-2">
            <Autocomplete
                label="Search"
                value={text}
                items={entries()}
                on_input={ComboboxInputHandler::new(move |next: String| {
                    record_input(next.clone());
                    write.set(next);
                })}
                on_select={move |key: String, details| record_select(key, details)}
                options={AutocompleteOptions::new()}
                handle={AutocompleteHandle::new()}
            />
            <button aria:label="After">"After"</button>
        </view>
    }
}

#[test]
fn autocomplete_commits_a_suggestion_and_never_forces_selection() {
    let (mut app, window) = shown(|_| view! { <AutocompleteProbe /> });
    let mut win = app.window(window).expect("view");
    win.focus("Search").expect("focus");
    win.type_text("Search", "ap").expect("type");
    assert_eq!(shown_labels(&mut win), vec!["Apricot"]);
    assert!(changes().is_empty());
    win.key(Key::Enter, mods()).expect("commit the suggestion");
    assert_eq!(selects(), vec![String::from("apricot")]);
    assert_eq!(
        win.value("Search").expect("value"),
        Some(String::from("Apricot"))
    );
    let tree = win.a11y().expect("a11y");
    assert!(
        tree.iter()
            .all(|node| node.selected().is_none() || node.selected() == Some(false)),
        "an autocomplete publishes no committed selection"
    );
    assert_eq!(focused_label(&win).as_deref(), Some("Search"));

    // Escape 只关闭建议列表，不改变自由文本。
    win.focus("Search").expect("focus");
    win.key(Key::End, mods()).expect("caret to end");
    win.type_text("Search", "zzz").expect("free text");
    win.key(Key::Escape, mods()).expect("escape");
    assert_eq!(
        win.value("Search").expect("value"),
        Some(String::from("Apricotzzz"))
    );
    assert!(
        win.a11y()
            .expect("a11y")
            .iter()
            .all(|node| node.control_type() != ControlType::List)
    );
}

#[test]
fn enter_without_a_suggestion_keeps_free_text_and_prevents_submit() {
    #[component]
    fn AutoFormProbe() -> MountResult<MountPlan> {
        reset_log();
        view! {
            <Autocomplete
                label="Search"
                value={ComboboxText::Uncontrolled(String::new())}
                items={entries()}
                on_input={record_input}
                on_select={record_select}
                options={AutocompleteOptions::new().on_submit(record_submit)}
                handle={AutocompleteHandle::new()}
            />
        }
    }
    let (mut app, window) = shown(|_| view! { <AutoFormProbe /> });
    let mut win = app.window(window).expect("view");
    win.focus("Search").expect("focus");
    win.type_text("Search", "zzz").expect("free text");
    win.key(Key::Enter, mods()).expect("enter while open");
    assert_eq!(submits(), 0, "an open suggestion list owns Enter");
    assert_eq!(
        win.value("Search").expect("value"),
        Some(String::from("zzz"))
    );
    win.key(Key::Enter, mods()).expect("enter while closed");
    assert_eq!(submits(), 1, "a closed list leaves Enter to the form");
}

// ---- 表单提交 ----

#[component]
fn FormProbe() -> MountResult<MountPlan> {
    reset_log();
    view! {
        <Combobox
            label="Fruit"
            value={ComboboxText::Uncontrolled(String::new())}
            selected={Vec::<String>::new()}
            items={entries()}
            on_input={record_input}
            on_select={record_change}
            options={ComboboxOptions::new().on_submit(record_submit)}
            handle={ComboboxHandle::new()}
        />
    }
}

#[test]
fn an_open_list_owns_enter_and_a_closed_one_submits() {
    let (mut app, window) = shown(|_| view! { <FormProbe /> });
    let mut win = app.window(window).expect("view");
    win.focus("Fruit").expect("focus");
    win.key(Key::ArrowDown, mods()).expect("open");
    win.key(Key::Enter, mods()).expect("commit");
    assert_eq!(submits(), 0, "Enter commits instead of submitting");
    win.key(Key::Enter, mods()).expect("submit");
    assert_eq!(submits(), 1);
}

// ---- 滚动、方向与翻转 ----

#[component]
fn LongProbe() -> MountResult<MountPlan> {
    reset_log();
    let items: Vec<ListEntry> = (0..100)
        .map(|index| {
            ListEntry::option(ListOption::new(
                format!("item-{index}"),
                format!("Item {index}"),
            ))
        })
        .collect();
    view! {
        <Combobox
            label="Long"
            value={ComboboxText::Uncontrolled(String::new())}
            selected={vec![String::from("item-90")]}
            items={items}
            on_input={record_input}
            on_select={record_change}
            options={ComboboxOptions::new().max_height(px(120.0))}
            handle={ComboboxHandle::new()}
        />
    }
}

fn panel_scroll(win: &mut TestWindow) -> i32 {
    let snapshot = win.snapshot().expect("snapshot");
    let id = snapshot
        .elements()
        .find(|element| element.semantics().role() == Some(Role::List))
        .expect("the popup list")
        .id();
    let scene = win.scene().expect("scene");
    scene
        .scroll_container(Some(id))
        .map_or(0, |container| container.offset().y())
}

#[test]
fn a_long_list_reveals_the_selected_option() {
    let (mut app, window) = shown(|_| view! { <LongProbe /> });
    let mut win = app.window(window).expect("view");
    win.focus("Long").expect("focus");
    win.key(Key::ArrowDown, mods()).expect("open");
    assert_eq!(highlighted(&mut win, "Item 90"), Some(true));
    let scrolled = panel_scroll(&mut win);
    assert!(scrolled > 0, "the selected option is revealed: {scrolled}");
    win.key(Key::Home, mods()).expect("home");
    assert_eq!(highlighted(&mut win, "Item 0"), Some(true));
    assert!(panel_scroll(&mut win) < scrolled);
}

#[test]
fn rtl_places_the_popup_on_the_logical_start_side() {
    #[component]
    fn RtlProbe() -> MountResult<MountPlan> {
        reset_log();
        view! {
            <view class="p-8" style:width={once(px(320.0))}>
                <Combobox
                    label="RTL choice"
                    value={ComboboxText::Uncontrolled(String::new())}
                    selected={Vec::<String>::new()}
                    items={entries()}
                    on_input={record_input}
                    on_select={record_change}
                    options={ComboboxOptions::new()
                        .direction(zenui::ui::behavior::roving::RovingDirection::Rtl)}
                    handle={ComboboxHandle::new()}
                />
            </view>
        }
    }
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <RtlProbe /> }
        })?;
        Ok(())
    })
    .expect("catalog");
    app.host_mut().set_direction(Direction::Rtl);
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");
    win.focus("RTL choice").expect("focus");
    win.key(Key::ArrowDown, mods()).expect("open");
    let snapshot = win.snapshot().expect("snapshot");
    let overlay = snapshot
        .elements()
        .find(|element| element.tag() == "overlay")
        .expect("the popup overlay")
        .id();
    let scene = win.scene().expect("scene");
    let placement = scene.placement(overlay).expect("resolved placement");
    assert_eq!(
        placement.align(),
        zenui::style::vocabulary::PlacementAlign::Start,
        "Combobox passes logical Start so overlay::place mirrors it once in RTL"
    );
    let anchor = placement.anchor_rect().expect("anchor rect");
    let overlay_rect = scene.node(overlay).expect("overlay node").rect();
    assert!(
        ((overlay_rect.x + overlay_rect.width) - (anchor.x + anchor.width)).abs() < 1.0,
        "RTL window aligns Combobox popup right edge to input right edge (logical start): overlay={overlay_rect:?} anchor={anchor:?}"
    );
}

#[test]
fn placement_flips_above_an_input_near_the_bottom_edge() {
    #[component]
    fn BottomProbe() -> MountResult<MountPlan> {
        reset_log();
        view! {
            <view class="flex-col">
                <view style:height={once(px(640.0))} />
                <Combobox
                    label="Bottom choice"
                    value={ComboboxText::Uncontrolled(String::new())}
                    selected={Vec::<String>::new()}
                    items={entries()}
                    on_input={record_input}
                    on_select={record_change}
                    options={ComboboxOptions::new()}
                    handle={ComboboxHandle::new()}
                />
            </view>
        }
    }
    let (mut app, window) = shown(|_| view! { <BottomProbe /> });
    let mut win = app.window(window).expect("view");
    win.focus("Bottom choice").expect("focus");
    win.key(Key::ArrowDown, mods()).expect("open");
    let snapshot = win.snapshot().expect("snapshot");
    let overlay = snapshot
        .elements()
        .find(|element| element.tag() == "overlay")
        .expect("the popup overlay")
        .id();
    let scene = win.scene().expect("scene");
    let placement = scene.placement(overlay).expect("resolved placement");
    assert_eq!(
        placement.side(),
        zenui::style::vocabulary::PlacementSide::Top,
        "the popup flips above the input"
    );
}

// ---- 挂载校验 ----

#[test]
fn mount_validation_rejects_empty_labels_duplicate_keys_and_multiple_selection() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    let empty_label = runtime.mount(|| {
        view! {
            <Combobox
                label=" "
                value={ComboboxText::Uncontrolled(String::new())}
                selected={Vec::<String>::new()}
                items={entries()}
                on_input={record_input}
                on_select={record_change}
                options={ComboboxOptions::new()}
                handle={ComboboxHandle::new()}
            />
        }
    });
    assert!(empty_label.is_err(), "an empty label is rejected");

    let mut runtime = Runtime::with_clock(FakeClock::new());
    let duplicate = runtime.mount(|| {
        view! {
            <Combobox
                label="Fruit"
                value={ComboboxText::Uncontrolled(String::new())}
                selected={Vec::<String>::new()}
                items={vec![
                    ListEntry::option(ListOption::new("dup", "One")),
                    ListEntry::option(ListOption::new("dup", "Two")),
                ]}
                on_input={record_input}
                on_select={record_change}
                options={ComboboxOptions::new()}
                handle={ComboboxHandle::new()}
            />
        }
    });
    assert!(duplicate.is_err(), "duplicate keys are rejected");

    let mut runtime = Runtime::with_clock(FakeClock::new());
    let multiple = runtime.mount(|| {
        view! {
            <Combobox
                label="Fruit"
                value={ComboboxText::Uncontrolled(String::new())}
                selected={vec![String::from("alpha"), String::from("gamma")]}
                items={entries()}
                on_input={record_input}
                on_select={record_change}
                options={ComboboxOptions::new()}
                handle={ComboboxHandle::new()}
            />
        }
    });
    assert!(multiple.is_err(), "a single combobox accepts one key");
}
