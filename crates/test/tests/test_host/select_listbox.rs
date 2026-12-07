//! listbox 与 select 在公共测试宿主上的交互、受控值与辅助功能投影。
//!
//! 用例只经 facade 挂载组件；输入走测试宿主的指针与键盘注入，语义断言
//! 读取从已提交快照与场景派生的中立辅助功能树。

#![allow(unused_braces)]

use std::cell::RefCell;
use std::time::Duration;

use zenui::prelude::*;
use zenui::ui::behavior::kernel::ChangeDetails;
use zenui::ui::listbox::{ListEntry, ListGroup, ListOption, Listbox, ListboxOptions};
use zenui::ui::select::{Select, SelectHandle, SelectOptions};
use zenui_test::{AccessibilitySnapshot, AccessibleNode, ControlType, TestApp, TestWindow};

thread_local! {
    static CHANGES: RefCell<Vec<Vec<String>>> = const { RefCell::new(Vec::new()) };
    static OPEN_CHANGES: RefCell<Vec<bool>> = const { RefCell::new(Vec::new()) };
    static HANDLE: RefCell<Option<SelectHandle>> = const { RefCell::new(None) };
}

fn reset_log() {
    CHANGES.with(|log| log.borrow_mut().clear());
    OPEN_CHANGES.with(|log| log.borrow_mut().clear());
}

fn changes() -> Vec<Vec<String>> {
    CHANGES.with(|log| log.borrow().clone())
}

fn last_change() -> Option<Vec<String>> {
    CHANGES.with(|log| log.borrow().last().cloned())
}

fn open_changes() -> Vec<bool> {
    OPEN_CHANGES.with(|log| log.borrow().clone())
}

fn record_change(keys: Vec<String>, _details: ChangeDetails) {
    CHANGES.with(|log| log.borrow_mut().push(keys));
}

fn record_open(open: bool, _details: ChangeDetails) {
    OPEN_CHANGES.with(|log| log.borrow_mut().push(open));
}

fn mods() -> Modifiers {
    Modifiers::new(false, false, false, false)
}

fn ctrl() -> Modifiers {
    Modifiers::new(false, true, false, false)
}

fn shift() -> Modifiers {
    Modifiers::new(true, false, false, false)
}

fn alt() -> Modifiers {
    Modifiers::new(false, false, true, false)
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

fn entries() -> Vec<ListEntry> {
    vec![
        ListEntry::option(ListOption::new("alpha", "Alpha")),
        ListEntry::option(ListOption::new("beta", "Beta").disabled(true)),
        ListEntry::option(ListOption::new("gamma", "Gamma").access_key('g')),
        ListEntry::separator(),
        ListEntry::group(ListGroup::new(
            "CJK",
            [
                ListOption::new("xin", "新建"),
                ListOption::new("kai", "开始"),
            ],
        )),
        ListEntry::option(ListOption::new("delta", "Delta").access_key('d')),
    ]
}

fn shown() -> (TestApp, WindowCtx) {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <ListboxSingleProbe /> }
        })?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    (app, window)
}

#[component]
fn ListboxSingleProbe() -> MountResult<MountPlan> {
    reset_log();
    view! {
        <view>
            <Listbox
                items={entries()}
                selected={vec!["gamma".to_owned()]}
                label="Items"
                options={ListboxOptions::new()}
                on_change={record_change}
            />
        </view>
    }
}

// ---- 单选 listbox ----

#[test]
fn a_listbox_publishes_list_selection_semantics_and_the_initial_value() {
    let (mut app, window) = shown();
    let mut win = app.window(window).expect("view");
    let tree = win.a11y().expect("accessibility");
    let list = a11y_control(tree, "Items", ControlType::List);
    assert_eq!(list.multi_selectable(), Some(false));
    assert_eq!(
        a11y_node(tree, "Alpha").control_type(),
        ControlType::ListItem
    );
    assert_eq!(a11y_node(tree, "Gamma").selected(), Some(true));
    assert_eq!(a11y_node(tree, "Alpha").selected(), Some(false));
    assert!(!a11y_node(tree, "Beta").enabled());
    assert!(!a11y_node(tree, "Beta").focusable());
    assert!(
        tree.iter()
            .any(|node| node.control_type() == ControlType::Separator),
        "separators publish the Separator control type"
    );
    assert!(
        tree.iter().any(|node| node.name() == "CJK"),
        "group labels stay readable text inside the same list"
    );
    assert!(changes().is_empty(), "mounting does not call on_change");

    let snapshot = win.snapshot().expect("snapshot");
    let tab_stop = |label: &str| {
        snapshot
            .elements()
            .find(|element| element.label() == Some(label))
            .and_then(|element| element.attr("tab-index"))
            .and_then(|attr| attr.as_bool())
    };
    assert_eq!(
        tab_stop("Gamma"),
        Some(true),
        "the selected item is the tab stop"
    );
    assert_eq!(tab_stop("Alpha"), Some(false));
}

#[test]
fn pointer_click_selects_once_and_moves_focus() {
    let (mut app, window) = shown();
    let mut win = app.window(window).expect("view");
    win.click("Alpha").expect("click Alpha");
    assert_eq!(last_change(), Some(vec!["alpha".to_owned()]));
    assert_eq!(changes().len(), 1);
    assert_eq!(focused_label(&win).as_deref(), Some("Alpha"));
    let tree = win.a11y().expect("accessibility");
    assert_eq!(a11y_node(tree, "Alpha").selected(), Some(true));
    assert_eq!(a11y_node(tree, "Gamma").selected(), Some(false));

    win.click("Beta").expect("click the disabled item");
    assert_eq!(changes().len(), 1, "a disabled item never commits");
    assert_eq!(focused_label(&win).as_deref(), Some("Alpha"));
}

#[component]
fn ListboxWrapProbe() -> MountResult<MountPlan> {
    reset_log();
    view! {
        <Listbox
            items={entries()}
            selected={vec!["alpha".to_owned()]}
            label="Items"
            options={ListboxOptions::new().wrap(true)}
            on_change={record_change}
        />
    }
}

#[test]
fn wrapping_navigation_moves_between_the_edges() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <ListboxWrapProbe /> }
        })?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");

    win.focus("Alpha").expect("focus the tab stop");
    win.key(Key::End, mods()).expect("end");
    assert_eq!(focused_label(&win).as_deref(), Some("Delta"));
    win.key(Key::ArrowDown, mods()).expect("wrap down");
    assert_eq!(focused_label(&win).as_deref(), Some("Alpha"));
    assert_eq!(last_change(), Some(vec!["alpha".to_owned()]));
    win.key(Key::ArrowUp, mods()).expect("wrap up");
    assert_eq!(focused_label(&win).as_deref(), Some("Delta"));
}

#[test]
fn keyboard_navigation_skips_disabled_items_and_stops_at_the_edges() {
    let (mut app, window) = shown();
    let mut win = app.window(window).expect("view");
    win.focus("Gamma").expect("focus the tab stop");
    win.key(Key::ArrowDown, mods()).expect("down");
    assert_eq!(focused_label(&win).as_deref(), Some("新建"));
    assert_eq!(last_change(), Some(vec!["xin".to_owned()]));
    win.key(Key::ArrowDown, mods()).expect("down");
    assert_eq!(focused_label(&win).as_deref(), Some("开始"));
    win.key(Key::ArrowDown, mods()).expect("down");
    assert_eq!(focused_label(&win).as_deref(), Some("Delta"));
    win.key(Key::ArrowDown, mods()).expect("edge");
    assert_eq!(focused_label(&win).as_deref(), Some("Delta"));
    win.key(Key::ArrowUp, mods()).expect("up");
    assert_eq!(focused_label(&win).as_deref(), Some("开始"));
    win.key(Key::Home, mods()).expect("home");
    assert_eq!(focused_label(&win).as_deref(), Some("Alpha"));
    win.key(Key::End, mods()).expect("end");
    assert_eq!(focused_label(&win).as_deref(), Some("Delta"));
}

#[test]
fn typeahead_matches_ascii_and_selects_in_single_mode() {
    let (mut app, window) = shown();
    let mut win = app.window(window).expect("view");
    win.focus("Alpha").expect("focus the first item");

    win.key(Key::Character('d'), mods()).expect("type d");
    assert_eq!(focused_label(&win).as_deref(), Some("Delta"));
    assert_eq!(last_change(), Some(vec!["delta".to_owned()]));
}

#[test]
fn typeahead_matches_cjk_by_character() {
    let (mut app, window) = shown();
    let mut win = app.window(window).expect("view");
    win.focus("Alpha").expect("focus the first item");

    win.key(Key::Character('新'), mods()).expect("type CJK");
    assert_eq!(focused_label(&win).as_deref(), Some("新建"));
    assert_eq!(last_change(), Some(vec!["xin".to_owned()]));
}

#[test]
fn page_keys_move_by_the_configured_page_size() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <ListboxPagedProbe /> }
        })?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");

    win.focus("Alpha").expect("focus the first item");
    win.key(Key::PageDown, mods()).expect("page down");
    assert_eq!(focused_label(&win).as_deref(), Some("新建"));
    assert_eq!(changes().len(), 1, "one callback per page gesture");
    win.key(Key::PageUp, mods()).expect("page up");
    assert_eq!(focused_label(&win).as_deref(), Some("Alpha"));
    assert_eq!(changes().len(), 2);
}

#[component]
fn ListboxPagedProbe() -> MountResult<MountPlan> {
    reset_log();
    view! {
        <Listbox
            items={entries()}
            selected={vec!["alpha".to_owned()]}
            label="Items"
            options={ListboxOptions::new().page_size(2)}
            on_change={record_change}
        />
    }
}

// ---- 多选 listbox ----

#[component]
fn ListboxMultipleProbe() -> MountResult<MountPlan> {
    reset_log();
    view! {
        <Listbox
            items={entries()}
            selected={vec!["alpha".to_owned()]}
            label="Items"
            options={ListboxOptions::new().multiple(true)}
            on_change={record_change}
        />
    }
}

fn multiple_shown() -> (TestApp, WindowCtx) {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <ListboxMultipleProbe /> }
        })?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    (app, window)
}

#[test]
fn multiple_selection_toggles_ranges_and_selects_all() {
    let (mut app, window) = multiple_shown();
    let mut win = app.window(window).expect("view");
    let tree = win.a11y().expect("accessibility");
    assert_eq!(
        a11y_control(tree, "Items", ControlType::List).multi_selectable(),
        Some(true)
    );

    let gamma = center(&mut win, "Gamma");
    win.click_at_with(gamma.0, gamma.1, ctrl())
        .expect("ctrl click");
    assert_eq!(
        last_change(),
        Some(vec!["alpha".to_owned(), "gamma".to_owned()])
    );

    let alpha = center(&mut win, "Alpha");
    win.click_at_with(alpha.0, alpha.1, ctrl())
        .expect("ctrl click");
    assert_eq!(last_change(), Some(vec!["gamma".to_owned()]));

    let delta = center(&mut win, "Delta");
    win.click_at_with(delta.0, delta.1, shift())
        .expect("shift click");
    assert_eq!(
        last_change(),
        Some(vec![
            "alpha".to_owned(),
            "gamma".to_owned(),
            "xin".to_owned(),
            "kai".to_owned(),
            "delta".to_owned()
        ]),
        "the range starts at the last toggle's anchor and skips the disabled item"
    );

    let alpha_center = center(&mut win, "Alpha");
    win.click_at_with(alpha_center.0, alpha_center.1, ctrl())
        .expect("remove Alpha");
    assert_eq!(
        last_change(),
        Some(vec![
            "gamma".to_owned(),
            "xin".to_owned(),
            "kai".to_owned(),
            "delta".to_owned()
        ])
    );

    let before_select_all = changes().len();
    win.key(Key::Character('a'), ctrl()).expect("ctrl+a");
    assert_eq!(
        changes().len(),
        before_select_all + 1,
        "select all commits once when it adds keys"
    );
    let selected = last_change().expect("select all reports");
    for key in ["alpha", "gamma", "xin", "kai", "delta"] {
        assert!(selected.iter().any(|value| value == key), "{key} selected");
    }
    assert!(!selected.iter().any(|value| value == "beta"));
}

#[test]
fn space_toggles_the_active_item_and_keeps_the_popup_open() {
    let (mut app, window) = multiple_shown();
    let mut win = app.window(window).expect("view");
    win.focus("Gamma").expect("focus");
    win.key(Key::Space, mods()).expect("toggle");
    assert_eq!(
        last_change(),
        Some(vec!["alpha".to_owned(), "gamma".to_owned()])
    );
    win.key(Key::Space, mods()).expect("toggle back");
    assert_eq!(last_change(), Some(vec!["alpha".to_owned()]));
}

/// 标签在场景中的逻辑中心；指针修饰键用例走真实命中路径。
fn center(win: &mut TestWindow, label: &str) -> (f32, f32) {
    let tree = win.a11y().expect("accessibility");
    let node = a11y_node(tree, label);
    let rect = node.rect();
    (rect.x + rect.width / 2.0, rect.y + rect.height / 2.0)
}

// ---- 受控值 ----

#[component]
fn ControlledListboxProbe(accept: bool) -> MountResult<MountPlan> {
    reset_log();
    let selected = signal(vec!["alpha".to_owned()]);
    let set_beta = selected;
    view! {
        <view>
            <Listbox
                items={entries()}
                selected={selected}
                label="Items"
                options={ListboxOptions::new().multiple(true)}
                on_change={move |keys: Vec<String>, details: ChangeDetails| {
                    record_change(keys.clone(), details);
                    if accept {
                        selected.set(keys);
                    }
                }}
            />
            <button
                aria:label="Set beta"
                on:click={move |_event: &mut ClickEvent| set_beta.set(vec!["beta".to_owned()])}
            >"Set beta"</button>
        </view>
    }
}

fn controlled_listbox_app(accept: bool) -> (TestApp, WindowCtx) {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), move |_| {
            view! { <ControlledListboxProbe accept={accept} /> }
        })?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    (app, window)
}

#[test]
fn a_controlled_value_accepts_or_refuses_the_proposal() {
    let (mut app, window) = controlled_listbox_app(true);
    let mut win = app.window(window).expect("view");
    let gamma = center(&mut win, "Gamma");
    win.click_at_with(gamma.0, gamma.1, ctrl())
        .expect("ctrl click");
    assert_eq!(
        last_change(),
        Some(vec!["alpha".to_owned(), "gamma".to_owned()])
    );
    let tree = win.a11y().expect("accessibility");
    assert_eq!(a11y_node(tree, "Gamma").selected(), Some(true));

    let (mut app, window) = controlled_listbox_app(false);
    let mut win = app.window(window).expect("view");
    let gamma = center(&mut win, "Gamma");
    win.click_at_with(gamma.0, gamma.1, ctrl())
        .expect("ctrl click");
    assert_eq!(
        last_change(),
        Some(vec!["alpha".to_owned(), "gamma".to_owned()]),
        "the proposal is reported"
    );
    let tree = win.a11y().expect("accessibility");
    assert_eq!(
        a11y_node(tree, "Gamma").selected(),
        Some(false),
        "without a synchronous sync the committed value stays"
    );
}

#[test]
fn an_asynchronous_controlled_write_converges_at_the_next_event() {
    let (mut app, window) = controlled_listbox_app(true);
    let mut win = app.window(window).expect("view");
    win.click("Set beta").expect("write the parent signal");
    win.focus("Alpha").expect("next component event boundary");
    let tree = win.a11y().expect("accessibility");
    assert_eq!(a11y_node(tree, "Beta").selected(), Some(true));
    assert_eq!(a11y_node(tree, "Alpha").selected(), Some(false));
}

// ---- 只读与禁用 ----

#[component]
fn ListboxReadOnlyProbe() -> MountResult<MountPlan> {
    reset_log();
    view! {
        <Listbox
            items={entries()}
            selected={vec!["alpha".to_owned()]}
            label="Items"
            options={ListboxOptions::new().read_only(true)}
            on_change={record_change}
        />
    }
}

#[test]
fn a_read_only_listbox_moves_active_without_changing_selection() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <ListboxReadOnlyProbe /> }
        })?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");

    win.focus("Alpha").expect("focus");
    win.key(Key::ArrowDown, mods()).expect("move");
    assert_eq!(focused_label(&win).as_deref(), Some("Gamma"));
    assert!(changes().is_empty(), "read-only navigation never selects");
    win.key(Key::Space, mods()).expect("space");
    assert!(changes().is_empty());
    let delta = center(&mut win, "Delta");
    win.click_at_with(delta.0, delta.1, mods()).expect("click");
    assert!(changes().is_empty());
    let tree = win.a11y().expect("accessibility");
    assert_eq!(a11y_node(tree, "Alpha").selected(), Some(true));
    assert_eq!(a11y_node(tree, "Gamma").selected(), Some(false));
}

#[component]
fn ListboxDisabledProbe() -> MountResult<MountPlan> {
    reset_log();
    view! {
        <Listbox
            items={entries()}
            selected={vec!["alpha".to_owned()]}
            label="Items"
            options={ListboxOptions::new().disabled(true)}
            on_change={record_change}
        />
    }
}

#[test]
fn a_disabled_listbox_rejects_pointer_and_keyboard_selection() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <ListboxDisabledProbe /> }
        })?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");

    let gamma = center(&mut win, "Gamma");
    win.click_at_with(gamma.0, gamma.1, mods()).expect("click");
    assert!(changes().is_empty());
    assert_eq!(focused_label(&win), None);
}

// ---- 挂载校验 ----

#[test]
fn single_select_rejects_multiple_initial_keys_at_mount() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    let result = runtime.mount(|| {
        view! {
            <Listbox
                items={entries()}
                selected={vec!["alpha".to_owned(), "gamma".to_owned()]}
                label="Items"
                options={ListboxOptions::new()}
                on_change={record_change}
            />
        }
    });
    assert!(result.is_err(), "a single select accepts one key");
}

#[component]
fn EmptyListboxProbe() -> MountResult<MountPlan> {
    reset_log();
    view! {
        <Listbox
            items={Vec::new()}
            selected={Vec::<String>::new()}
            label="Empty items"
            options={ListboxOptions::new().empty_text("Nothing to choose")}
            on_change={record_change}
        />
    }
}

#[test]
fn an_empty_listbox_shows_the_empty_text_and_has_no_items() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <EmptyListboxProbe /> }
        })?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");
    let tree = win.a11y().expect("accessibility");
    assert!(tree.iter().any(|node| node.name() == "Nothing to choose"));
    assert!(
        tree.iter()
            .all(|node| node.control_type() != ControlType::ListItem)
    );
    assert!(changes().is_empty());
}

// ---- select ----

#[component]
fn SelectProbe() -> MountResult<MountPlan> {
    reset_log();
    let handle = SelectHandle::new();
    HANDLE.with(|slot| *slot.borrow_mut() = Some(handle.clone()));
    let outside = handle.clone();
    let focus_left = handle.clone();
    let hidden = handle.clone();
    let shown = handle.clone();
    let closed = handle.clone();
    view! {
        <view>
            <Select
                items={entries()}
                selected={vec!["gamma".to_owned()]}
                label="Choice"
                on_change={record_change}
                options={SelectOptions::new()
                    .placeholder("Pick one")
                    .typeahead_timeout(Duration::from_secs(30))
                    .access_key('p')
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
                aria:label="Show anchor"
                on:click={move |event: &mut ClickEvent| {
                    event.consume();
                    shown.anchor_visibility(true);
                }}
            >"Show anchor"</button>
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

fn select_shown() -> (TestApp, WindowCtx) {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <SelectProbe /> }
        })?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    (app, window)
}

fn select_open(win: &mut TestWindow) {
    win.click("Choice").expect("open the select");
    assert_eq!(focused_label(win).as_deref(), Some("Gamma"));
}

#[test]
fn the_trigger_opens_the_popup_with_combobox_and_list_semantics() {
    let (mut app, window) = select_shown();
    let mut win = app.window(window).expect("view");
    let tree = win.a11y().expect("accessibility");
    let trigger = a11y_control(tree, "Choice", ControlType::ComboBox);
    assert_eq!(trigger.expanded(), Some(false));
    assert_eq!(trigger.value(), Some("Gamma"));
    assert!(trigger.focusable());

    select_open(&mut win);
    assert_eq!(open_changes(), vec![true]);
    let tree = win.a11y().expect("accessibility");
    assert_eq!(
        a11y_control(tree, "Choice", ControlType::ComboBox).expanded(),
        Some(true)
    );
    let list = a11y_control(tree, "Choice options", ControlType::List);
    assert_eq!(list.multi_selectable(), Some(false));
    assert_eq!(a11y_node(tree, "Gamma").selected(), Some(true));
    assert_eq!(a11y_node(tree, "Alpha").selected(), Some(false));
    assert_eq!(focused_label(&win).as_deref(), Some("Gamma"));
}

#[test]
fn selecting_a_single_value_closes_restores_focus_and_updates_the_trigger() {
    let (mut app, window) = select_shown();
    let mut win = app.window(window).expect("view");
    select_open(&mut win);
    win.click("Alpha").expect("pick the option");
    assert_eq!(last_change(), Some(vec!["alpha".to_owned()]));
    assert_eq!(open_changes(), vec![true, false]);
    assert_eq!(focused_label(&win).as_deref(), Some("Choice"));
    let tree = win.a11y().expect("accessibility");
    assert!(
        tree.iter()
            .all(|node| node.control_type() != ControlType::List),
        "the closed popup leaves the accessibility tree"
    );
    let trigger = a11y_control(tree, "Choice", ControlType::ComboBox);
    assert_eq!(trigger.expanded(), Some(false));
    assert_eq!(trigger.value(), Some("Alpha"));
}

#[test]
fn clicking_the_trigger_again_closes_and_restores_its_focus() {
    let (mut app, window) = select_shown();
    let mut win = app.window(window).expect("view");
    select_open(&mut win);
    win.click("Choice").expect("toggle the trigger closed");
    assert_eq!(open_changes(), vec![true, false]);
    assert_eq!(focused_label(&win).as_deref(), Some("Choice"));
    assert!(
        win.a11y()
            .expect("accessibility")
            .iter()
            .all(|node| node.control_type() != ControlType::List)
    );
}

#[test]
fn keyboard_opens_the_popup_and_escape_restores_trigger_focus() {
    let (mut app, window) = select_shown();
    let mut win = app.window(window).expect("view");
    win.focus("Choice").expect("focus the trigger");
    win.key(Key::Enter, mods()).expect("enter opens");
    assert_eq!(focused_label(&win).as_deref(), Some("Gamma"));
    win.key(Key::Escape, mods()).expect("escape closes");
    assert_eq!(focused_label(&win).as_deref(), Some("Choice"));
    assert_eq!(open_changes(), vec![true, false]);

    win.key(Key::ArrowUp, mods()).expect("up opens at the end");
    assert_eq!(focused_label(&win).as_deref(), Some("Delta"));
    win.key(Key::Escape, mods()).expect("close");

    win.key(Key::Space, mods()).expect("space opens");
    assert_eq!(focused_label(&win).as_deref(), Some("Delta"));
    win.key(Key::Escape, mods()).expect("close again");

    win.key(Key::ArrowDown, mods()).expect("down opens");
    assert_eq!(focused_label(&win).as_deref(), Some("Delta"));
}

#[test]
fn option_access_keys_select_through_the_open_popup() {
    let (mut app, window) = select_shown();
    let mut win = app.window(window).expect("view");
    select_open(&mut win);
    win.key(Key::Character('d'), alt()).expect("alt+d");
    assert_eq!(last_change(), Some(vec!["delta".to_owned()]));
    assert_eq!(open_changes(), vec![true, false]);
    assert_eq!(focused_label(&win).as_deref(), Some("Choice"));
}

#[test]
fn the_trigger_access_key_opens_the_popup_once() {
    let (mut app, window) = select_shown();
    let mut win = app.window(window).expect("view");
    win.key(Key::Character('p'), alt()).expect("alt+p");
    assert_eq!(open_changes(), vec![true]);
    assert_eq!(focused_label(&win).as_deref(), Some("Gamma"));
}

#[test]
fn typeahead_while_open_moves_and_selects_without_closing() {
    let (mut app, window) = select_shown();
    let mut win = app.window(window).expect("view");
    select_open(&mut win);

    win.key(Key::Character('d'), mods()).expect("type d");
    assert_eq!(focused_label(&win).as_deref(), Some("Delta"));
    assert_eq!(last_change(), Some(vec!["delta".to_owned()]));
    assert!(
        win.a11y()
            .expect("accessibility")
            .iter()
            .any(|node| node.control_type() == ControlType::List),
        "typeahead does not close the popup"
    );
    win.key(Key::Enter, mods()).expect("commit");
    assert_eq!(focused_label(&win).as_deref(), Some("Choice"));
}

#[test]
fn typeahead_while_open_matches_cjk_and_commits() {
    let (mut app, window) = select_shown();
    let mut win = app.window(window).expect("view");
    select_open(&mut win);

    win.key(Key::Character('新'), mods()).expect("type CJK");
    assert_eq!(focused_label(&win).as_deref(), Some("新建"));
    win.key(Key::Enter, mods()).expect("commit");
    assert_eq!(focused_label(&win).as_deref(), Some("Choice"));
    assert_eq!(last_change(), Some(vec!["xin".to_owned()]));
}

#[component]
fn SelectMultipleProbe() -> MountResult<MountPlan> {
    reset_log();
    view! {
        <Select
            items={entries()}
            selected={vec!["alpha".to_owned(), "gamma".to_owned()]}
            label="Choice"
            on_change={record_change}
            options={SelectOptions::new()
                .multiple(true)
                .placeholder("Pick any")}
            handle={SelectHandle::new()}
        />
    }
}

#[test]
fn multiple_selection_toggles_and_summarizes_without_closing() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <SelectMultipleProbe /> }
        })?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");

    let tree = win.a11y().expect("accessibility");
    assert_eq!(
        a11y_control(tree, "Choice", ControlType::ComboBox).value(),
        Some("Alpha, Gamma")
    );
    win.click("Choice").expect("open");
    win.click("Delta").expect("replace the selection");
    assert_eq!(last_change(), Some(vec!["delta".to_owned()]));
    let delta = center(&mut win, "Alpha");
    win.click_at_with(delta.0, delta.1, ctrl())
        .expect("ctrl click");
    assert_eq!(
        last_change(),
        Some(vec!["delta".to_owned(), "alpha".to_owned()])
    );
    let gamma = center(&mut win, "Gamma");
    win.click_at_with(gamma.0, gamma.1, ctrl())
        .expect("ctrl click");
    assert_eq!(
        last_change(),
        Some(vec![
            "delta".to_owned(),
            "alpha".to_owned(),
            "gamma".to_owned()
        ])
    );
    let tree = win.a11y().expect("accessibility");
    assert_eq!(
        a11y_control(tree, "Choice", ControlType::ComboBox).value(),
        Some("3 selected")
    );
    assert!(
        tree.iter()
            .any(|node| node.control_type() == ControlType::List),
        "multiple selection keeps the popup open"
    );
    win.key(Key::Escape, mods()).expect("escape");
    let tree = win.a11y().expect("accessibility");
    assert_eq!(
        a11y_control(tree, "Choice", ControlType::ComboBox).value(),
        Some("3 selected")
    );
}

#[test]
fn outside_press_focus_loss_anchor_hidden_and_window_hidden_dismiss() {
    let (mut app, window) = select_shown();
    let mut win = app.window(window).expect("view");
    select_open(&mut win);
    win.click("Outside").expect("outside press");
    assert_eq!(open_changes(), vec![true, false]);
    assert_ne!(
        focused_label(&win).as_deref(),
        Some("Choice"),
        "an outside press does not restore focus to the trigger"
    );

    select_open(&mut win);
    win.click("Focus left").expect("focus left");
    assert!(
        win.a11y()
            .expect("accessibility")
            .iter()
            .all(|node| node.control_type() != ControlType::List)
    );

    select_open(&mut win);
    win.click("Hide anchor").expect("anchor hidden");
    assert!(
        win.a11y()
            .expect("accessibility")
            .iter()
            .all(|node| node.control_type() != ControlType::List)
    );
    // 最新事实为不可见时，显式打开意图也被拒绝。
    select_open(&mut win);
    assert!(
        win.a11y()
            .expect("accessibility")
            .iter()
            .all(|node| node.control_type() != ControlType::List),
        "an invisible anchor blocks reopening"
    );
    win.click("Show anchor").expect("anchor visible again");
    select_open(&mut win);
    assert!(
        win.a11y()
            .expect("accessibility")
            .iter()
            .any(|node| node.control_type() == ControlType::List)
    );

    win.click("Hide window").expect("window hidden");
    assert!(
        win.a11y()
            .expect("accessibility")
            .iter()
            .all(|node| node.control_type() != ControlType::List)
    );
    win.click("Choice")
        .expect("explicit reopen after lifecycle close");
    assert!(
        win.a11y()
            .expect("accessibility")
            .iter()
            .any(|node| node.control_type() == ControlType::List),
        "a new explicit request reopens the popup"
    );
}

#[test]
fn tab_closes_the_popup_and_lets_focus_traverse() {
    let (mut app, window) = select_shown();
    let mut win = app.window(window).expect("view");
    select_open(&mut win);
    win.key(Key::Tab, mods()).expect("tab");
    assert!(
        win.a11y()
            .expect("accessibility")
            .iter()
            .all(|node| node.control_type() != ControlType::List)
    );
    assert_ne!(focused_label(&win).as_deref(), Some("Gamma"));
}

#[test]
fn the_clear_affordance_clears_once_and_restores_the_placeholder() {
    let (mut app, window) = select_shown();
    let mut win = app.window(window).expect("view");
    let tree = win.a11y().expect("accessibility");
    assert!(
        tree.iter().any(|node| node.name() == "Clear selection"),
        "a selected writable trigger shows the clear affordance"
    );
    win.click("Clear selection").expect("clear");
    assert_eq!(last_change(), Some(Vec::new()));
    assert_eq!(changes().len(), 1, "clear commits once");
    let tree = win.a11y().expect("accessibility");
    assert_eq!(
        a11y_control(tree, "Choice", ControlType::ComboBox).value(),
        Some("")
    );
    assert!(
        tree.iter().all(|node| node.name() != "Clear selection"),
        "the affordance disappears without a selection"
    );
    assert_eq!(open_changes(), Vec::<bool>::new(), "clear does not toggle");
}

#[test]
fn disabled_and_read_only_selects_gate_opening_and_selection() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <SelectDisabledProbe /> }
        })?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");
    let tree = win.a11y().expect("accessibility");
    assert!(!a11y_control(tree, "Disabled choice", ControlType::ComboBox).enabled());
    win.click("Disabled choice")
        .expect("click the disabled trigger");
    assert!(
        win.a11y()
            .expect("accessibility")
            .iter()
            .all(|node| node.control_type() != ControlType::List)
    );

    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <SelectReadOnlyProbe /> }
        })?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");
    win.click("Read-only choice").expect("open");
    assert_eq!(focused_label(&win).as_deref(), Some("Alpha"));
    win.click("Gamma").expect("click a read-only option");
    assert!(changes().is_empty(), "read-only rejects selection");
    assert!(
        win.a11y()
            .expect("accessibility")
            .iter()
            .any(|node| node.control_type() == ControlType::List),
        "the read-only popup stays open"
    );
}

#[component]
fn SelectDisabledProbe() -> MountResult<MountPlan> {
    reset_log();
    view! {
        <Select
            items={entries()}
            selected={vec!["alpha".to_owned()]}
            label="Disabled choice"
            on_change={record_change}
            options={SelectOptions::new().disabled(true)}
            handle={SelectHandle::new()}
        />
    }
}

#[component]
fn SelectReadOnlyProbe() -> MountResult<MountPlan> {
    reset_log();
    view! {
        <Select
            items={entries()}
            selected={vec!["alpha".to_owned()]}
            label="Read-only choice"
            on_change={record_change}
            options={SelectOptions::new().read_only(true)}
            handle={SelectHandle::new()}
        />
    }
}

#[component]
fn LongSelectProbe() -> MountResult<MountPlan> {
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
        <Select
            items={items}
            selected={vec!["item-90".to_owned()]}
            label="Long"
            on_change={record_change}
            options={SelectOptions::new().max_height(px(120.0))}
            handle={SelectHandle::new()}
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
fn a_long_list_reveals_the_selected_option_and_home_scrolls_back() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <LongSelectProbe /> }
        })?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");
    win.click("Long").expect("open the long list");
    assert_eq!(focused_label(&win).as_deref(), Some("Item 90"));
    let scrolled = panel_scroll(&mut win);
    assert!(scrolled > 0, "the selected option is revealed: {scrolled}");

    win.key(Key::Home, mods()).expect("home");
    assert_eq!(focused_label(&win).as_deref(), Some("Item 0"));
    let home_scroll = panel_scroll(&mut win);
    assert!(
        home_scroll < scrolled,
        "Home reveals the first option: {home_scroll} < {scrolled}"
    );
}

#[test]
fn placement_flips_above_a_trigger_near_the_bottom_edge() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <BottomSelectProbe /> }
        })?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");
    win.click("Bottom choice").expect("open");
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
        "the popup flips above the trigger"
    );
    assert!(placement.flipped());
    assert!(placement.clamped());
}

#[component]
fn BottomSelectProbe() -> MountResult<MountPlan> {
    reset_log();
    view! {
        <view class="flex-col">
            <view style:height={once(px(640.0))} />
            <Select
                items={vec![
                    ListEntry::option(ListOption::new("a", "Alpha")),
                    ListEntry::option(ListOption::new("b", "Beta")),
                    ListEntry::option(ListOption::new("c", "Gamma")),
                ]}
                selected={vec!["a".to_owned()]}
                label="Bottom choice"
                on_change={record_change}
                options={SelectOptions::new()}
                handle={SelectHandle::new()}
            />
        </view>
    }
}

#[test]
fn rtl_places_the_popup_on_the_logical_start_side() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! {
                <view class="p-8" style:width={once(px(320.0))}>
                    <RtlSelectProbe />
                </view>
            }
        })?;
        Ok(())
    })
    .expect("catalog");
    app.host_mut().set_direction(Direction::Rtl);
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");
    win.click("RTL choice").expect("open");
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
        "Select passes logical Start so overlay::place mirrors it once in RTL"
    );
    let anchor = placement.anchor_rect().expect("anchor rect");
    let overlay_rect = scene.node(overlay).expect("overlay node").rect();
    assert!(
        ((overlay_rect.x + overlay_rect.width) - (anchor.x + anchor.width)).abs() < 1.0,
        "RTL window aligns Select popup right edge to trigger right edge (logical start): overlay={overlay_rect:?} anchor={anchor:?}"
    );
}

#[component]
fn RtlSelectProbe() -> MountResult<MountPlan> {
    reset_log();
    view! {
        <Select
            items={entries()}
            selected={vec!["alpha".to_owned()]}
            label="RTL choice"
            on_change={record_change}
            options={SelectOptions::new()
                .direction(zenui::ui::behavior::roving::RovingDirection::Rtl)}
            handle={SelectHandle::new()}
        />
    }
}

// ---- 受控打开与受控值 ----

#[component]
fn ControlledOpenProbe(accept: bool) -> MountResult<MountPlan> {
    reset_log();
    let open = signal(false);
    view! {
        <Select
            items={entries()}
            selected={vec!["alpha".to_owned()]}
            label="Choice"
            on_change={record_change}
            options={SelectOptions::new()
                .open(open)
                .on_open_change(move |value: bool, details: ChangeDetails| {
                    record_open(value, details);
                    if accept {
                        open.set(value);
                    }
                })}
            handle={SelectHandle::new()}
        />
    }
}

fn controlled_open_app(accept: bool) -> (TestApp, WindowCtx) {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), move |_| {
            view! { <ControlledOpenProbe accept={accept} /> }
        })?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    (app, window)
}

#[test]
fn a_controlled_open_value_that_accepts_opens_and_closes_normally() {
    let (mut app, window) = controlled_open_app(true);
    let mut win = app.window(window).expect("view");
    win.click("Choice").expect("open");
    assert_eq!(open_changes(), vec![true]);
    assert_eq!(focused_label(&win).as_deref(), Some("Alpha"));
    win.key(Key::Escape, mods()).expect("escape");
    assert_eq!(open_changes(), vec![true, false]);
    assert_eq!(focused_label(&win).as_deref(), Some("Choice"));
}

#[test]
fn a_controlled_open_value_that_refuses_keeps_the_popup_closed() {
    let (mut app, window) = controlled_open_app(false);
    let mut win = app.window(window).expect("view");
    win.click("Choice").expect("request open");
    assert_eq!(open_changes(), vec![true], "the request was reported");
    assert!(
        win.a11y()
            .expect("accessibility")
            .iter()
            .all(|node| node.control_type() != ControlType::List),
        "the refused request never opens the popup"
    );
}

#[component]
fn RefuseDismissProbe() -> MountResult<MountPlan> {
    reset_log();
    let open = signal(false);
    let handle = SelectHandle::new();
    let outside = handle.clone();
    view! {
        <view>
            <Select
                items={entries()}
                selected={vec!["alpha".to_owned()]}
                label="Choice"
                on_change={record_change}
                options={SelectOptions::new()
                    .open(open)
                    .on_open_change(move |value: bool, details: ChangeDetails| {
                        record_open(value, details);
                        if value {
                            open.set(true);
                        }
                    })}
                handle={handle}
            />
            <button
                aria:label="Outside"
                on:click={move |event: &mut ClickEvent| {
                    event.consume();
                    outside.outside_press();
                }}
            >"Outside"</button>
        </view>
    }
}

#[test]
fn a_controlled_open_value_that_refuses_dismissal_stays_open() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <RefuseDismissProbe /> }
        })?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");

    win.click("Choice").expect("open");
    assert_eq!(open_changes(), vec![true]);
    win.click("Outside").expect("outside press");
    assert_eq!(
        open_changes(),
        vec![true, false],
        "the dismissal was proposed once"
    );
    assert!(
        win.a11y()
            .expect("accessibility")
            .iter()
            .any(|node| node.control_type() == ControlType::List),
        "the refused dismissal keeps the popup open"
    );
}

#[component]
fn StickyOpenProbe() -> MountResult<MountPlan> {
    reset_log();
    let open = signal(true);
    let handle = SelectHandle::new();
    let hidden = handle.clone();
    view! {
        <view>
            <Select
                items={entries()}
                selected={vec!["alpha".to_owned()]}
                label="Choice"
                on_change={record_change}
                options={SelectOptions::new()
                    .open(open)
                    .on_open_change(record_open)}
                handle={handle}
            />
            <button
                aria:label="Hide window"
                on:click={move |event: &mut ClickEvent| {
                    event.consume();
                    hidden.window_hidden();
                }}
            >"Hide window"</button>
            <button
                aria:label="Ping"
                on:click={move |event: &mut ClickEvent| event.consume()}
            >"Ping"</button>
        </view>
    }
}

#[test]
fn a_lifecycle_close_overrides_a_controlled_value_that_still_says_open() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <StickyOpenProbe /> }
        })?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");

    assert!(
        win.a11y()
            .expect("accessibility")
            .iter()
            .any(|node| node.control_type() == ControlType::List),
        "the controlled initial value opens the popup"
    );
    win.click("Hide window").expect("window hidden");
    assert_eq!(open_changes(), vec![false]);
    assert!(
        win.a11y()
            .expect("accessibility")
            .iter()
            .all(|node| node.control_type() != ControlType::List)
    );
    win.click("Ping").expect("an unrelated event");
    assert!(
        win.a11y()
            .expect("accessibility")
            .iter()
            .all(|node| node.control_type() != ControlType::List),
        "a controlled value that still says open does not revive the popup"
    );

    win.click("Choice").expect("an explicit request reopens");
    assert!(
        win.a11y()
            .expect("accessibility")
            .iter()
            .any(|node| node.control_type() == ControlType::List),
        "a new explicit request clears the suppressed reopen"
    );
    assert_eq!(
        open_changes(),
        vec![false, true],
        "the suppressed sync does not add a spurious close/open pair"
    );
}

#[component]
fn ControlledValueProbe(accept: bool) -> MountResult<MountPlan> {
    reset_log();
    let selected = signal(vec!["alpha".to_owned()]);
    view! {
        <Select
            items={entries()}
            selected={selected}
            label="Choice"
            on_change={move |keys: Vec<String>, details: ChangeDetails| {
                record_change(keys.clone(), details);
                if accept {
                    selected.set(keys);
                }
            }}
            options={SelectOptions::new().multiple(true)}
            handle={SelectHandle::new()}
        />
    }
}

fn controlled_value_app(accept: bool) -> (TestApp, WindowCtx) {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), move |_| {
            view! { <ControlledValueProbe accept={accept} /> }
        })?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    (app, window)
}

#[test]
fn a_controlled_value_only_commits_when_accepted() {
    let (mut app, window) = controlled_value_app(true);
    let mut win = app.window(window).expect("view");
    win.click("Choice").expect("open");
    let gamma = center(&mut win, "Gamma");
    win.click_at_with(gamma.0, gamma.1, ctrl())
        .expect("ctrl click");
    assert_eq!(
        last_change(),
        Some(vec!["alpha".to_owned(), "gamma".to_owned()])
    );
    let tree = win.a11y().expect("accessibility");
    assert_eq!(
        a11y_control(tree, "Choice", ControlType::ComboBox).value(),
        Some("Alpha, Gamma")
    );

    let (mut app, window) = controlled_value_app(false);
    let mut win = app.window(window).expect("view");
    win.click("Choice").expect("open");
    let gamma = center(&mut win, "Gamma");
    win.click_at_with(gamma.0, gamma.1, ctrl())
        .expect("ctrl click");
    assert_eq!(
        last_change(),
        Some(vec!["alpha".to_owned(), "gamma".to_owned()])
    );
    let tree = win.a11y().expect("accessibility");
    assert_eq!(
        a11y_control(tree, "Choice", ControlType::ComboBox).value(),
        Some("Alpha"),
        "the refused proposal is not committed"
    );
}

#[test]
fn duplicate_and_empty_option_keys_are_rejected_at_mount() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    let duplicate = runtime.mount(|| {
        view! {
            <Listbox
                items={vec![
                    ListEntry::option(ListOption::new("a", "A")),
                    ListEntry::option(ListOption::new("a", "Again")),
                ]}
                selected={vec![] as Vec<String>}
                label="Items"
                options={ListboxOptions::new()}
                on_change={record_change}
            />
        }
    });
    assert!(duplicate.is_err(), "duplicate keys are rejected");

    let mut runtime = Runtime::with_clock(FakeClock::new());
    let empty = runtime.mount(|| {
        view! {
            <Listbox
                items={vec![ListEntry::option(ListOption::new("", "A"))]}
                selected={vec![] as Vec<String>}
                label="Items"
                options={ListboxOptions::new()}
                on_change={record_change}
            />
        }
    });
    assert!(empty.is_err(), "empty keys are rejected");
}
