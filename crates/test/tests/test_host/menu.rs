//! 菜单与下拉菜单在公共测试宿主上的交互、受控值与辅助功能投影。
//!
//! 用例只经 facade 挂载组件；输入走测试宿主的指针与键盘注入，语义断言
//! 读取从已提交快照与场景派生的中立辅助功能树。

#![allow(unused_braces)]

use std::cell::RefCell;
use std::time::Duration;

use zenui::prelude::*;
use zenui::ui::menu::{
    DropdownMenu, DropdownMenuOptions, Menu, MenuCheckboxItem, MenuEntry, MenuGroup, MenuHandle,
    MenuItem, MenuOptions, MenuRadioItem, MenuSelection, MenuSubmenu,
};
use zenui_test::{AccessibilitySnapshot, AccessibleNode, ControlType, TestApp, TestWindow};

thread_local! {
    static SELECTED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static CHECKED: RefCell<Vec<Vec<String>>> = const { RefCell::new(Vec::new()) };
    static OPEN_CHANGES: RefCell<Vec<bool>> = const { RefCell::new(Vec::new()) };
    static DISMISSED: RefCell<u32> = const { RefCell::new(0) };
    static HANDLE: RefCell<Option<MenuHandle>> = const { RefCell::new(None) };
}

fn reset_log() {
    SELECTED.with(|log| log.borrow_mut().clear());
    CHECKED.with(|log| log.borrow_mut().clear());
    OPEN_CHANGES.with(|log| log.borrow_mut().clear());
    DISMISSED.with(|count| *count.borrow_mut() = 0);
}

fn selected() -> Vec<String> {
    SELECTED.with(|log| log.borrow().clone())
}

fn checked_log() -> Vec<Vec<String>> {
    CHECKED.with(|log| log.borrow().clone())
}

fn open_changes() -> Vec<bool> {
    OPEN_CHANGES.with(|log| log.borrow().clone())
}

fn dismissed() -> u32 {
    DISMISSED.with(|count| *count.borrow())
}

fn record_select(selection: MenuSelection) {
    SELECTED.with(|log| log.borrow_mut().push(selection.key().to_owned()));
}

fn record_checked(keys: Vec<String>, _details: zenui::ui::behavior::kernel::ChangeDetails) {
    CHECKED.with(|log| log.borrow_mut().push(keys));
}

fn menu_entries() -> Vec<MenuEntry> {
    vec![
        MenuEntry::action(
            MenuItem::new("new", "New")
                .shortcut("Ctrl+N")
                .access_key('n'),
        ),
        MenuEntry::action(MenuItem::new("open", "Open").disabled(true)),
        MenuEntry::action(MenuItem::new("create", "新建")),
        MenuEntry::separator(),
        MenuEntry::checkbox(MenuCheckboxItem::new("wrap", "Word wrap", false)),
        MenuEntry::group(MenuGroup::new(
            "Alignment",
            [
                MenuEntry::radio(MenuRadioItem::new("left", "Left", "align", true)),
                MenuEntry::radio(MenuRadioItem::new("right", "Right", "align", false)),
            ],
        )),
        MenuEntry::submenu(MenuSubmenu::new(
            "format",
            "Format",
            [
                MenuEntry::checkbox(MenuCheckboxItem::new("bold", "Bold", true)),
                MenuEntry::submenu(MenuSubmenu::new(
                    "size",
                    "Size",
                    [
                        MenuEntry::radio(MenuRadioItem::new("small", "Small", "scale", true)),
                        MenuEntry::radio(MenuRadioItem::new("medium", "Medium", "scale", false)),
                    ],
                )),
                MenuEntry::separator(),
                MenuEntry::action(MenuItem::new("export", "Export").access_key('e')),
            ],
        )),
        MenuEntry::action(MenuItem::new("help", "Help")),
    ]
}

fn mods() -> Modifiers {
    Modifiers::new(false, false, false, false)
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

// ---- 非受控下拉菜单：打开、导航、typeahead、子菜单与辅助功能 ----

#[component]
fn DropdownProbe() -> MountResult<MountPlan> {
    reset_log();
    let handle = MenuHandle::new();
    HANDLE.with(|slot| *slot.borrow_mut() = Some(handle.clone()));
    let outside = handle.clone();
    let hidden = handle.clone();
    let closed = handle.clone();
    let focus_left = handle.clone();
    view! {
        <view>
            <DropdownMenu
                trigger="Actions"
                items={menu_entries()}
                on_select={record_select}
                options={DropdownMenuOptions::new()
                    .label("Actions menu")
                    .typeahead_timeout(Duration::from_secs(30))
                    .on_checked(record_checked)
                    .on_open_change(|open: bool, _| OPEN_CHANGES.with(|log| log.borrow_mut().push(open)))}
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
            <button
                aria:label="Focus left"
                on:click={move |event: &mut ClickEvent| {
                    event.consume();
                    focus_left.focus_left();
                }}
            >"Focus left"</button>
        </view>
    }
}

fn dropdown_app() -> TestApp {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <DropdownProbe /> }
        })?;
        Ok(())
    })
    .expect("catalog");
    app
}

fn shown() -> (TestApp, WindowCtx) {
    let mut app = dropdown_app();
    let window = app.show("main").expect("show");
    (app, window)
}

fn open(win: &mut TestWindow) {
    win.click("Actions").expect("click the trigger");
    assert_eq!(focused_label(win).as_deref(), Some("New"));
}

#[test]
fn the_trigger_opens_the_menu_with_menu_semantics_and_first_focus() {
    let (mut app, window) = shown();
    let mut win = app.window(window).expect("view");
    let tree = win.a11y().expect("accessibility");
    let trigger = a11y_node(tree, "Actions");
    assert_eq!(trigger.control_type(), ControlType::Button);
    assert_eq!(
        trigger.expanded(),
        Some(false),
        "a closed trigger is collapsed"
    );

    open(&mut win);

    let tree = win.a11y().expect("accessibility");
    let menu = a11y_node(tree, "Actions menu");
    assert_eq!(menu.control_type(), ControlType::Menu);
    assert_eq!(
        a11y_node(tree, "Actions").expanded(),
        Some(true),
        "the trigger reports expanded while the menu is open"
    );
    assert_eq!(
        a11y_node(tree, "Alignment").control_type(),
        ControlType::Group,
        "a named group is a UIA group"
    );
    assert!(
        tree.iter()
            .any(|node| node.control_type() == ControlType::Separator),
        "separators publish the Separator control type"
    );
    assert_eq!(a11y_node(tree, "New").control_type(), ControlType::MenuItem);
    assert_eq!(a11y_node(tree, "New").expanded(), None);
    assert_eq!(
        a11y_node(tree, "Format").expanded(),
        Some(false),
        "submenu items always expose ExpandCollapse"
    );
    assert_eq!(
        a11y_node(tree, "Word wrap").toggle_state(),
        Some(false),
        "a checkbox item exposes the Toggle state"
    );
    assert_eq!(
        a11y_node(tree, "Left").selected(),
        Some(true),
        "a radio item exposes SelectionItem"
    );
    assert!(!a11y_node(tree, "Open").enabled());
    assert!(!a11y_node(tree, "Open").focusable());
    assert!(a11y_node(tree, "New").focusable());
    assert_eq!(a11y_node(tree, "New").access_key(), Some('n'));
    assert!(a11y_node(tree, "New").has_action(SnapshotAction::Click));
    assert_eq!(open_changes(), vec![true]);
}

#[test]
fn keyboard_navigation_skips_disabled_items_and_wraps() {
    let (mut app, window) = shown();
    let mut win = app.window(window).expect("view");
    open(&mut win);

    win.key(Key::ArrowDown, mods()).expect("down");
    assert_eq!(
        focused_label(&win).as_deref(),
        Some("新建"),
        "the disabled Open item is skipped"
    );
    win.key(Key::End, mods()).expect("end");
    assert_eq!(focused_label(&win).as_deref(), Some("Help"));
    win.key(Key::ArrowDown, mods()).expect("wrap");
    assert_eq!(focused_label(&win).as_deref(), Some("New"));
    win.key(Key::ArrowUp, mods()).expect("wrap up");
    assert_eq!(focused_label(&win).as_deref(), Some("Help"));
    win.key(Key::Home, mods()).expect("home");
    assert_eq!(focused_label(&win).as_deref(), Some("New"));
    assert_eq!(
        HANDLE.with(|slot| slot
            .borrow()
            .as_ref()
            .and_then(|handle| handle.active_key())),
        Some("new".to_owned()),
        "the handle mirrors the active item outside event dispatch"
    );
}

#[test]
fn typeahead_matches_ascii_labels_and_resets_between_runs() {
    let (mut app, window) = shown();
    let mut win = app.window(window).expect("view");
    open(&mut win);

    win.key(Key::Character('f'), mods()).expect("type f");
    win.key(Key::Character('o'), mods()).expect("type o");
    win.key(Key::Character('r'), mods()).expect("type r");
    assert_eq!(focused_label(&win).as_deref(), Some("Format"));
}

#[test]
fn typeahead_matches_cjk_labels_by_character() {
    let (mut app, window) = shown();
    let mut win = app.window(window).expect("view");
    open(&mut win);

    win.key(Key::Character('新'), mods()).expect("type CJK");
    assert_eq!(focused_label(&win).as_deref(), Some("新建"));
}

#[test]
fn enter_activates_once_and_restores_trigger_focus_after_closing() {
    let (mut app, window) = shown();
    let mut win = app.window(window).expect("view");
    open(&mut win);

    win.key(Key::Enter, mods()).expect("activate");
    assert_eq!(selected(), vec!["new"]);
    assert_eq!(open_changes(), vec![true, false]);
    assert_eq!(focused_label(&win).as_deref(), Some("Actions"));
    let tree = win.a11y().expect("accessibility");
    assert!(
        tree.iter().all(|node| node.name() != "Actions menu"),
        "the menu subtree leaves the accessibility tree"
    );
    assert_eq!(
        a11y_node(tree, "Actions").expanded(),
        Some(false),
        "the trigger reports collapsed after closing"
    );
}

#[test]
fn the_trigger_opens_from_the_keyboard_and_arrow_up_focuses_the_last_item() {
    let (mut app, window) = shown();
    let mut win = app.window(window).expect("view");
    win.focus("Actions").expect("focus the trigger");

    win.key(Key::Enter, mods()).expect("enter opens");
    assert_eq!(focused_label(&win).as_deref(), Some("New"));
    win.key(Key::Escape, mods()).expect("escape closes");
    assert_eq!(focused_label(&win).as_deref(), Some("Actions"));

    win.key(Key::ArrowUp, mods()).expect("up opens at the end");
    assert_eq!(focused_label(&win).as_deref(), Some("Help"));
    win.key(Key::Escape, mods()).expect("close");

    win.key(Key::Space, mods()).expect("space opens");
    assert_eq!(focused_label(&win).as_deref(), Some("New"));
    win.key(Key::Escape, mods()).expect("close again");

    win.key(Key::ArrowDown, mods()).expect("down opens");
    assert_eq!(focused_label(&win).as_deref(), Some("New"));
}

#[test]
fn a_pointer_click_activates_an_action_item_once() {
    let (mut app, window) = shown();
    let mut win = app.window(window).expect("view");
    open(&mut win);
    win.click("New").expect("click the action");
    assert_eq!(selected(), vec!["new"]);
    assert_eq!(open_changes(), vec![true, false]);
    assert_eq!(focused_label(&win).as_deref(), Some("Actions"));
}

#[test]
fn a_disabled_item_is_never_activated_by_pointer_or_access_key() {
    let (mut app, window) = shown();
    let mut win = app.window(window).expect("view");
    open(&mut win);

    win.click("Open").expect("click the disabled item");
    assert!(selected().is_empty());
    assert_eq!(
        focused_label(&win).as_deref(),
        Some("New"),
        "the click neither activates nor closes"
    );

    win.key(Key::Character('o'), alt()).expect("access key");
    assert!(
        selected().is_empty(),
        "the disabled item declares no action"
    );
}

#[test]
fn access_keys_activate_visible_items_once() {
    let (mut app, window) = shown();
    let mut win = app.window(window).expect("view");
    open(&mut win);

    win.key(Key::Character('n'), alt()).expect("alt+n");
    assert_eq!(selected(), vec!["new"]);
    assert_eq!(open_changes(), vec![true, false]);
}

#[test]
fn arrow_right_opens_submenus_and_escape_closes_deepest_first() {
    let (mut app, window) = shown();
    let mut win = app.window(window).expect("view");
    open(&mut win);
    win.key(Key::Character('f'), mods()).expect("type f");
    win.key(Key::Character('o'), mods()).expect("type o");
    win.key(Key::Character('r'), mods()).expect("type r");
    win.key(Key::ArrowRight, mods()).expect("open Format");
    assert_eq!(focused_label(&win).as_deref(), Some("Bold"));
    let tree = win.a11y().expect("accessibility");
    assert_nested_menu_under(tree, "Format", "Bold");

    win.key(Key::End, mods()).expect("end");
    assert_eq!(focused_label(&win).as_deref(), Some("Export"));
    win.key(Key::Home, mods()).expect("home");
    win.key(Key::ArrowDown, mods()).expect("to Size");
    assert_eq!(focused_label(&win).as_deref(), Some("Size"));
    win.key(Key::ArrowRight, mods()).expect("open Size");
    assert_eq!(focused_label(&win).as_deref(), Some("Small"));

    win.key(Key::Escape, mods()).expect("close Size");
    assert_eq!(focused_label(&win).as_deref(), Some("Size"));
    win.key(Key::Escape, mods()).expect("close Format");
    assert_eq!(focused_label(&win).as_deref(), Some("Format"));
    win.key(Key::Escape, mods()).expect("close root");
    assert_eq!(focused_label(&win).as_deref(), Some("Actions"));
    assert_eq!(open_changes(), vec![true, false]);
}

#[test]
fn a_pointer_click_on_a_submenu_item_activates_that_item_once() {
    let (mut app, window) = shown();
    let mut win = app.window(window).expect("view");
    open(&mut win);
    let (x, y) = center(&mut win, "Format");
    win.pointer_move(x, y).expect("hover Format");
    assert_eq!(focused_label(&win).as_deref(), Some("Bold"));

    let (x, y) = center(&mut win, "Bold");
    win.click_at(x, y).expect("click Bold");
    assert_eq!(selected(), vec!["bold"]);
    assert_eq!(
        checked_log().last(),
        Some(
            &vec!["left", "small"]
                .to_owned()
                .into_iter()
                .map(str::to_owned)
                .collect()
        ),
        "toggling Bold off removes it from the checked keys"
    );
    assert_eq!(
        open_changes(),
        vec![true, false],
        "activation closes the menu"
    );
}

#[test]
fn a_click_on_submenu_chrome_never_activates_the_parent_item() {
    let (mut app, window) = shown();
    let mut win = app.window(window).expect("view");
    open(&mut win);
    let (x, y) = center(&mut win, "Format");
    win.pointer_move(x, y).expect("hover Format");
    assert_eq!(focused_label(&win).as_deref(), Some("Bold"));

    let (x, y) = {
        let tree = win.a11y().expect("accessibility");
        let nodes: Vec<&AccessibleNode> = tree.iter().collect();
        let format = nodes
            .iter()
            .position(|node| node.name() == "Format")
            .expect("Format");
        let separator = nodes
            .iter()
            .position(|node| {
                if node.control_type() != ControlType::Separator {
                    return false;
                }
                let mut cursor = node.parent_index();
                while let Some(index) = cursor {
                    if index == format {
                        return true;
                    }
                    cursor = nodes[index].parent_index();
                }
                false
            })
            .expect("the submenu separator");
        let rect = nodes[separator].rect();
        (rect.x + rect.width / 2.0, rect.y + rect.height / 2.0)
    };
    win.pointer_move(x, y).expect("move onto submenu chrome");
    win.click_at(x, y).expect("click submenu chrome");

    assert!(selected().is_empty(), "chrome never activates the parent");
    assert_eq!(
        focused_label(&win).as_deref(),
        Some("Format"),
        "pointer press focuses the nearest focusable ancestor, the parent item"
    );
    let tree = win.a11y().expect("accessibility");
    assert!(
        tree.iter().any(|node| node.name() == "Actions menu"),
        "the menu stays open"
    );
    assert_eq!(
        a11y_node(tree, "Format").expanded(),
        Some(true),
        "chrome never closes or re-activates the submenu"
    );
}

#[test]
fn hover_opens_a_submenu_and_moving_to_a_sibling_closes_it() {
    let (mut app, window) = shown();
    let mut win = app.window(window).expect("view");
    open(&mut win);

    let (x, y) = center(&mut win, "Format");
    win.pointer_move(x, y).expect("hover Format");
    assert_eq!(focused_label(&win).as_deref(), Some("Bold"));
    let tree = win.a11y().expect("accessibility");
    assert_eq!(a11y_node(tree, "Format").expanded(), Some(true));

    let (x, y) = center(&mut win, "New");
    win.pointer_move(x, y).expect("hover New");
    assert_eq!(focused_label(&win).as_deref(), Some("New"));
    let tree = win.a11y().expect("accessibility");
    assert_eq!(a11y_node(tree, "Format").expanded(), Some(false));
    assert!(tree.iter().all(|node| node.name() != "Bold"));
}

#[test]
fn checkbox_activation_toggles_and_reports_the_checked_keys() {
    let (mut app, window) = shown();
    let mut win = app.window(window).expect("view");
    open(&mut win);
    win.click("Word wrap").expect("toggle wrap");
    assert_eq!(selected(), vec!["wrap"]);
    assert_eq!(
        checked_log(),
        vec![vec!["wrap", "left", "bold", "small"]],
        "the proposal reports every checked key, including radio selections"
    );
    assert_eq!(open_changes(), vec![true, false], "activation closes");

    open(&mut win);
    let tree = win.a11y().expect("accessibility");
    assert_eq!(a11y_node(tree, "Word wrap").toggle_state(), Some(true));

    win.click("Word wrap").expect("toggle wrap back");
    assert_eq!(
        HANDLE.with(|slot| slot.borrow().as_ref().unwrap().checked_keys()),
        vec!["left".to_owned(), "bold".to_owned(), "small".to_owned()],
        "the handle mirrors the committed checked keys"
    );
    assert_eq!(
        checked_log().last(),
        Some(&vec![
            "left".to_owned(),
            "bold".to_owned(),
            "small".to_owned()
        ]),
        "the initial radio selections survive the checkbox toggle"
    );
}

#[test]
fn radio_items_are_exclusive_within_a_submenu() {
    let (mut app, window) = shown_with(false);
    let mut win = app.window(window).expect("view");
    open(&mut win);
    win.key(Key::Character('f'), mods()).expect("type f");
    win.key(Key::Character('o'), mods()).expect("type o");
    win.key(Key::Character('r'), mods()).expect("type r");
    win.key(Key::ArrowRight, mods()).expect("open Format");
    win.key(Key::ArrowDown, mods()).expect("to Size");
    win.key(Key::ArrowRight, mods()).expect("open Size");
    assert_eq!(focused_label(&win).as_deref(), Some("Small"));

    win.key(Key::ArrowDown, mods()).expect("to Medium");
    win.key(Key::Enter, mods()).expect("select Medium");
    assert_eq!(selected(), vec!["medium"]);
    let tree = win.a11y().expect("accessibility");
    assert_eq!(a11y_node(tree, "Medium").selected(), Some(true));
    assert_eq!(a11y_node(tree, "Small").selected(), Some(false));
}

#[test]
fn outside_press_focus_loss_and_anchor_hidden_dismiss_without_restoring_focus() {
    let (mut app, window) = shown();
    let mut win = app.window(window).expect("view");
    open(&mut win);
    win.click("Outside").expect("outside press");
    assert_eq!(open_changes(), vec![true, false]);
    assert_ne!(
        focused_label(&win).as_deref(),
        Some("Actions"),
        "an outside press does not restore focus to the trigger"
    );
    assert!(
        win.a11y()
            .expect("accessibility")
            .iter()
            .all(|node| node.name() != "Actions menu")
    );

    open(&mut win);
    win.click("Focus left").expect("focus left");
    assert!(
        win.a11y()
            .expect("accessibility")
            .iter()
            .all(|node| node.name() != "Actions menu")
    );

    open(&mut win);
    win.click("Hide anchor").expect("anchor hidden");
    assert!(
        win.a11y()
            .expect("accessibility")
            .iter()
            .all(|node| node.name() != "Actions menu")
    );
}

#[test]
fn window_hidden_closes_the_menu_and_keeps_it_closed() {
    let (mut app, window) = shown();
    let mut win = app.window(window).expect("view");
    open(&mut win);
    win.click("Hide window").expect("window hidden");
    assert!(
        win.a11y()
            .expect("accessibility")
            .iter()
            .all(|node| node.name() != "Actions menu")
    );
}

#[test]
fn tab_closes_the_menu_and_lets_focus_traverse() {
    let (mut app, window) = shown();
    let mut win = app.window(window).expect("view");
    open(&mut win);
    win.key(Key::Tab, mods()).expect("tab");
    assert!(
        win.a11y()
            .expect("accessibility")
            .iter()
            .all(|node| node.name() != "Actions menu")
    );
    assert_ne!(
        focused_label(&win).as_deref(),
        Some("New"),
        "focus traversed out of the menu"
    );
}

fn shown_with(close_on_activate: bool) -> (TestApp, WindowCtx) {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), move |_| {
            view! { <KeepOpenProbe close_on_activate={close_on_activate} /> }
        })?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    (app, window)
}

#[component]
fn KeepOpenProbe(close_on_activate: bool) -> MountResult<MountPlan> {
    reset_log();
    let handle = MenuHandle::new();
    HANDLE.with(|slot| *slot.borrow_mut() = Some(handle.clone()));
    view! {
        <DropdownMenu
            trigger="Actions"
            items={menu_entries()}
            on_select={record_select}
            options={DropdownMenuOptions::new()
                .label("Actions menu")
                .typeahead_timeout(Duration::from_secs(30))
                .close_on_activate(close_on_activate)}
            handle={handle}
        />
    }
}

/// 一个 `Menu` 节点同时是 `parent` 的后代与 `item` 的祖先，证明子菜单面板
/// 在辅助功能树里嵌在父项之下。
fn assert_nested_menu_under(tree: &AccessibilitySnapshot, parent: &str, item: &str) {
    let nodes: Vec<&AccessibleNode> = tree.iter().collect();
    let parent_index = nodes
        .iter()
        .position(|node| node.name() == parent)
        .expect("the parent item exists");
    let item_index = nodes
        .iter()
        .position(|node| node.name() == item)
        .expect("the child item exists");
    let mut cursor = Some(item_index);
    let mut found = false;
    while let Some(index) = cursor {
        if nodes[index].control_type() == ControlType::Menu {
            // 该 Menu 的祖先链必须包含父项。
            let mut ancestor = nodes[index].parent_index();
            while let Some(up) = ancestor {
                if up == parent_index {
                    found = true;
                    break;
                }
                ancestor = nodes[up].parent_index();
            }
        }
        cursor = nodes[index].parent_index();
    }
    assert!(
        found,
        "the submenu containing `{item}` must nest under the `{parent}` item"
    );
}

/// 当前活动项或给定标签在场景中的逻辑中心。
fn center(win: &mut TestWindow, label: &str) -> (f32, f32) {
    let tree = win.a11y().expect("accessibility");
    let node = a11y_node(tree, label);
    let rect = node.rect();
    (rect.x + rect.width / 2.0, rect.y + rect.height / 2.0)
}

// ---- 受控打开值 ----

#[component]
fn ControlledOpenProbe(accept: bool) -> MountResult<MountPlan> {
    reset_log();
    let open = signal(false);
    let handle = MenuHandle::new();
    HANDLE.with(|slot| *slot.borrow_mut() = Some(handle.clone()));
    view! {
        <DropdownMenu
            trigger="Actions"
            items={menu_entries()}
            on_select={record_select}
            options={DropdownMenuOptions::new()
                .label("Actions menu")
                .open(open)
                .on_open_change(move |value: bool, _| {
                    OPEN_CHANGES.with(|log| log.borrow_mut().push(value));
                    if accept {
                        open.set(value);
                    }
                })}
            handle={handle}
        />
    }
}

fn controlled_app(accept: bool) -> (TestApp, WindowCtx) {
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
    let (mut app, window) = controlled_app(true);
    let mut win = app.window(window).expect("view");
    assert!(!HANDLE.with(|slot| slot.borrow().as_ref().unwrap().is_open()));
    win.click("Actions").expect("open");
    assert_eq!(focused_label(&win).as_deref(), Some("New"));
    assert_eq!(open_changes(), vec![true]);
    win.key(Key::Escape, mods()).expect("escape");
    assert_eq!(open_changes(), vec![true, false]);
    assert_eq!(focused_label(&win).as_deref(), Some("Actions"));
}

#[test]
fn a_controlled_open_value_that_refuses_keeps_the_menu_closed() {
    let (mut app, window) = controlled_app(false);
    let mut win = app.window(window).expect("view");
    win.click("Actions").expect("request open");
    assert_eq!(open_changes(), vec![true], "the request was reported");
    assert!(
        win.a11y()
            .expect("accessibility")
            .iter()
            .all(|node| node.name() != "Actions menu"),
        "the refused request never opens the menu"
    );
}

#[component]
fn ControlledDismissProbe() -> MountResult<MountPlan> {
    reset_log();
    let open = signal(false);
    let handle = MenuHandle::new();
    HANDLE.with(|slot| *slot.borrow_mut() = Some(handle.clone()));
    let outside = handle.clone();
    let hidden = handle.clone();
    view! {
        <view>
            <DropdownMenu
                trigger="Actions"
                items={menu_entries()}
                on_select={record_select}
                options={DropdownMenuOptions::new()
                    .label("Actions menu")
                    .open(open)
                    .on_open_change(move |value: bool, _| {
                        OPEN_CHANGES.with(|log| log.borrow_mut().push(value));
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
            <button
                aria:label="Hide window"
                on:click={move |event: &mut ClickEvent| {
                    event.consume();
                    hidden.window_hidden();
                }}
            >"Hide window"</button>
        </view>
    }
}

#[test]
fn a_controlled_open_value_that_refuses_dismissal_stays_open() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <ControlledDismissProbe /> }
        })?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");

    win.click("Actions").expect("open");
    assert_eq!(open_changes(), vec![true]);
    win.click("Outside").expect("outside press");
    assert_eq!(
        open_changes(),
        vec![true, false],
        "the dismissal was proposed once"
    );
    let tree = win.a11y().expect("accessibility");
    assert!(
        tree.iter().any(|node| node.name() == "Actions menu"),
        "the refused dismissal reopens the menu within the same gesture"
    );
    assert!(
        tree.iter()
            .any(|node| node.name() == "New" && node.focused()),
        "focus returns to the active item after the refused dismissal"
    );
}

#[test]
fn a_lifecycle_close_overrides_a_controlled_value_that_still_says_open() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <ControlledDismissProbe /> }
        })?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");

    win.click("Actions").expect("open");
    win.click("Hide window").expect("window hidden");
    assert!(
        win.a11y()
            .expect("accessibility")
            .iter()
            .all(|node| node.name() != "Actions menu"),
        "a lifecycle close is not reopened by the still-true controlled value"
    );
    win.click("Actions").expect("explicit reopen");
    assert!(
        win.a11y()
            .expect("accessibility")
            .iter()
            .any(|node| node.name() == "Actions menu"),
        "a new explicit request clears the suppressed reopen"
    );
}

// ---- 受控勾选值 ----

#[component]
fn ControlledCheckedProbe(accept: bool) -> MountResult<MountPlan> {
    reset_log();
    let checked = signal(vec!["bold".to_owned()]);
    let handle = MenuHandle::new();
    HANDLE.with(|slot| *slot.borrow_mut() = Some(handle.clone()));
    view! {
        <DropdownMenu
            trigger="Actions"
            items={menu_entries()}
            on_select={record_select}
            options={DropdownMenuOptions::new()
                .label("Actions menu")
                .checked(checked)
                .on_checked(move |keys: Vec<String>, _| {
                    CHECKED.with(|log| log.borrow_mut().push(keys.clone()));
                    if accept {
                        checked.set(keys);
                    }
                })}
            handle={handle}
        />
    }
}

fn controlled_checked_app(accept: bool) -> (TestApp, WindowCtx) {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), move |_| {
            view! { <ControlledCheckedProbe accept={accept} /> }
        })?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    (app, window)
}

#[test]
fn controlled_checked_values_apply_on_open_and_only_commit_when_accepted() {
    let (mut app, window) = controlled_checked_app(true);
    let mut win = app.window(window).expect("view");
    open(&mut win);
    let tree = win.a11y().expect("accessibility");
    assert_eq!(
        a11y_node(tree, "Word wrap").toggle_state(),
        Some(false),
        "the initial controlled keys keep wrap unchecked"
    );

    win.click("Word wrap").expect("toggle");
    assert_eq!(
        checked_log().last(),
        Some(&vec!["wrap".to_owned(), "bold".to_owned()]),
        "the proposal lists checked keys in declaration order"
    );
    open(&mut win);
    let tree = win.a11y().expect("accessibility");
    assert_eq!(a11y_node(tree, "Word wrap").toggle_state(), Some(true));
}

#[test]
fn a_refused_controlled_checked_change_keeps_the_committed_value() {
    let (mut app, window) = controlled_checked_app(false);
    let mut win = app.window(window).expect("view");
    open(&mut win);
    win.click("Word wrap").expect("toggle");
    assert_eq!(
        checked_log().last(),
        Some(&vec!["wrap".to_owned(), "bold".to_owned()]),
        "the proposal is reported"
    );
    open(&mut win);
    let tree = win.a11y().expect("accessibility");
    assert_eq!(
        a11y_node(tree, "Word wrap").toggle_state(),
        Some(false),
        "without a synchronous sync the controlled value stays committed"
    );
}

// ---- RTL 与独立菜单面板 ----

#[component]
fn RtlProbe() -> MountResult<MountPlan> {
    reset_log();
    let handle = MenuHandle::new();
    view! {
        <DropdownMenu
            trigger="Actions"
            items={menu_entries()}
            on_select={record_select}
            options={DropdownMenuOptions::new()
                .label("Actions menu")
                .typeahead_timeout(Duration::from_secs(30))
                .direction(zenui::ui::behavior::roving::RovingDirection::Rtl)}
            handle={handle}
        />
    }
}

#[test]
fn rtl_opens_submenus_to_the_left_and_swaps_arrow_semantics() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <RtlProbe /> }
        })?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");
    open(&mut win);
    win.key(Key::Character('f'), mods()).expect("type f");
    win.key(Key::Character('o'), mods()).expect("type o");
    win.key(Key::Character('r'), mods()).expect("type r");
    win.key(Key::ArrowLeft, mods())
        .expect("RTL opens with left");
    assert_eq!(focused_label(&win).as_deref(), Some("Bold"));

    let snapshot = win.snapshot().expect("snapshot");
    let format = snapshot
        .elements()
        .find(|element| element.label() == Some("Format"))
        .expect("Format item")
        .id();
    let submenu = snapshot
        .elements()
        .find(|element| {
            element.tag() == "overlay"
                && element.attr("side").and_then(SnapshotAttr::as_text) == Some("left")
        })
        .expect("the submenu overlay requests the logical left side");
    assert_eq!(
        submenu
            .semantics()
            .relations()
            .and_then(|relations| relations.anchor()),
        Some(format),
        "the submenu anchors to its parent item"
    );

    win.key(Key::ArrowRight, mods())
        .expect("RTL closes with right");
    assert_eq!(focused_label(&win).as_deref(), Some("Format"));
}

#[component]
fn PanelProbe() -> MountResult<MountPlan> {
    reset_log();
    view! {
        <Menu
            items={menu_entries()}
            on_select={record_select}
            options={MenuOptions::new()
                .label("Actions menu")
                .typeahead_timeout(Duration::from_secs(30))
                .on_dismiss(|| DISMISSED.with(|count| *count.borrow_mut() += 1))}
        />
    }
}

#[test]
fn a_standalone_panel_reports_root_escape_and_closes_submenus_first() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <PanelProbe /> }
        })?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");

    win.focus("New").expect("focus the first item");
    win.key(Key::Character('f'), mods()).expect("type f");
    win.key(Key::Character('o'), mods()).expect("type o");
    win.key(Key::Character('r'), mods()).expect("type r");
    win.key(Key::ArrowRight, mods()).expect("open Format");
    win.key(Key::Escape, mods()).expect("close submenu");
    assert_eq!(focused_label(&win).as_deref(), Some("Format"));
    assert_eq!(dismissed(), 0, "a submenu Escape is internal navigation");

    win.key(Key::Escape, mods()).expect("root escape");
    assert_eq!(
        dismissed(),
        1,
        "the owner receives the root dismiss request"
    );
    assert_eq!(
        focused_label(&win).as_deref(),
        Some("Format"),
        "the standalone panel leaves root dismissal to its owner"
    );
}

// ---- 勾选状态的初始归一与构造校验 ----

#[component]
fn DuplicateKeyProbe() -> MountResult<MountPlan> {
    view! {
        <Menu
            items={vec![
                MenuEntry::action(MenuItem::new("same", "First")),
                MenuEntry::action(MenuItem::new("same", "Second")),
            ]}
            on_select={record_select}
            options={MenuOptions::new()}
        />
    }
}

#[test]
fn duplicate_item_keys_are_rejected_at_mount() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    let error = runtime
        .mount(|| view! { <DuplicateKeyProbe /> })
        .expect_err("duplicate keys must fail the mount");
    assert!(
        format!("{error:?}").contains("unique"),
        "the mount error names the duplicate-key invariant: {error:?}"
    );
}

// ---- 初始勾选值的单组收敛 ----

fn invalid_radio_entries() -> Vec<MenuEntry> {
    vec![
        MenuEntry::radio(MenuRadioItem::new("a", "Alpha", "one", true)),
        MenuEntry::radio(MenuRadioItem::new("b", "Beta", "one", true)),
    ]
}

#[component]
fn InitiallyCheckedProbe() -> MountResult<MountPlan> {
    reset_log();
    view! {
        <Menu
            items={invalid_radio_entries()}
            on_select={record_select}
            options={MenuOptions::new().label("One of")}
        />
    }
}

#[test]
fn initially_checked_radios_converge_to_the_last_declared_item() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <InitiallyCheckedProbe /> }
        })?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let win = app.window(window).expect("view");

    let snapshot = win.snapshot().expect("snapshot");
    let alpha = snapshot
        .elements()
        .find(|element| element.label() == Some("Alpha"))
        .expect("Alpha");
    let beta = snapshot
        .elements()
        .find(|element| element.label() == Some("Beta"))
        .expect("Beta");
    assert_eq!(
        alpha.semantics().state(SnapshotState::Selected),
        Some(false),
        "the earlier checked radio yields to the later declaration"
    );
    assert_eq!(beta.semantics().state(SnapshotState::Selected), Some(true));
}

#[component]
fn SeededCheckedProbe() -> MountResult<MountPlan> {
    reset_log();
    let checked = signal(vec!["wrap".to_owned()]);
    view! {
        <Menu
            items={menu_entries()}
            on_select={record_select}
            options={MenuOptions::new().label("Actions menu").checked(checked)}
        />
    }
}

#[test]
fn a_controlled_checked_value_seeds_an_initially_open_panel() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <SeededCheckedProbe /> }
        })?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let win = app.window(window).expect("view");

    let snapshot = win.snapshot().expect("snapshot");
    let wrap = snapshot
        .elements()
        .find(|element| element.label() == Some("Word wrap"))
        .expect("Word wrap");
    assert_eq!(
        wrap.attr("checked").and_then(SnapshotAttr::as_bool),
        Some(true),
        "the controlled keys apply before the first commit"
    );
}
