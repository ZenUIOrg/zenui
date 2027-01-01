//! 表格在公共测试宿主上的场景、指针、键盘、RTL 与 UIA 结构。
//!
//! 用例只经 facade 挂载组件；输入走测试宿主的指针与键盘注入，结构断言读取
//! 从已提交快照与场景派生的中立辅助功能树。

#![allow(unused_braces)]

use std::cell::RefCell;
use std::rc::Rc;

use zenui::model::Store;
use zenui::prelude::*;
use zenui::style::Direction;
use zenui::ui::{Table, TableColumn, TableOptions, TableRow, TableRowKey, TableSelection};
use zenui_test::{ControlType, TestApp, TestWindow};

fn columns() -> Vec<TableColumn> {
    vec![
        TableColumn::new("name", "Name").width(px(140.0)),
        TableColumn::new("team", "Team"),
        TableColumn::new("score", "Score").align(zenui::style::TextAlign::End),
    ]
}

fn sample_store(count: u64) -> Store<TableRow> {
    let store = Store::new(TableRow::schema());
    for index in 0..count {
        store
            .insert(TableRow::new(
                index,
                [
                    format!("Row {index}"),
                    format!("Team {index}"),
                    format!("{}", index * 10),
                ],
            ))
            .expect("insert a table row");
    }
    store
}

fn mount_app(
    store: Store<TableRow>,
    selected: TableSelection,
    options: TableOptions,
    log: Rc<RefCell<Vec<Vec<TableRowKey>>>>,
) -> (TestApp, WindowCtx) {
    let mut app = TestApp::new();
    app.declare_windows(move |catalog| {
        catalog.window(WindowSpec::new("main").primary(), move |_| {
            let store = store.clone();
            let selected = selected.clone();
            let options = options.clone();
            let log = Rc::clone(&log);
            view! {
                <Table
                    store={store}
                    columns={columns()}
                    selected={selected}
                    label="Scores"
                    options={options}
                    on_select={move |keys: Vec<TableRowKey>, _| log.borrow_mut().push(keys)}
                    on_row_activate={move |_key: TableRowKey| {}}
                />
            }
        })?;
        Ok(())
    })
    .expect("declare the table window");
    let window = app.show("main").expect("show the table window");
    (app, window)
}

fn node_id(win: &TestWindow<'_>, label: &str) -> NodeId {
    win.snapshot()
        .expect("snapshot")
        .find_label(label)
        .unwrap_or_else(|| panic!("committed node `{label}`"))
        .id()
}

fn center(win: &mut TestWindow<'_>, label: &str) -> (f32, f32) {
    let id = node_id(win, label);
    let rect = win
        .scene()
        .expect("scene")
        .node(id)
        .expect("scene node")
        .rect();
    (rect.x + rect.width / 2.0, rect.y + rect.height / 2.0)
}

#[test]
fn uia_exposes_table_grid_headers_positions_and_selection() {
    let store = sample_store(20);
    let log = Rc::new(RefCell::new(Vec::new()));
    let (mut app, window) = mount_app(
        store,
        TableSelection::from(vec![1_u64]),
        TableOptions::new(),
        Rc::clone(&log),
    );
    let mut win = app.window(window).expect("window view");
    let tree = win.a11y().expect("accessibility tree");

    let table = tree.find_name("Scores").expect("table node");
    assert_eq!(table.control_type(), ControlType::Table);
    let grid = table.grid().expect("the table exposes Grid");
    assert_eq!(grid.row_count(), 21, "header row plus twenty data rows");
    assert_eq!(grid.column_count(), 3);
    let info = table.table().expect("the table exposes Table");
    assert_eq!(info.row_count(), 21);
    assert_eq!(info.column_count(), 3);

    let header = tree.find_name("Team").expect("Team header cell");
    assert_eq!(header.control_type(), ControlType::HeaderItem);
    let header_item = header.table_item().expect("header cells are table items");
    assert_eq!((header_item.row(), header_item.column()), (0, 1));
    assert!(
        info.column_headers()
            .contains(&header.node_id().expect("header id")),
        "the column header is associated with its column"
    );

    let cell = tree.find_name("Team 1").expect("data cell");
    assert_eq!(cell.control_type(), ControlType::DataItem);
    let item = cell.table_item().expect("data cells are table items");
    assert_eq!(
        (item.row(), item.column()),
        (2, 1),
        "the header row keeps row zero; data rows start at row one"
    );
    assert!(
        item.column_headers()
            .contains(&header.node_id().expect("header id")),
        "the data cell is associated with its column header"
    );

    let row = tree.find_name("Row 1").expect("selected row");
    assert_eq!(row.control_type(), ControlType::DataItem);
    assert_eq!(row.selected(), Some(true), "selection projects to the row");
    assert_eq!(row.position_in_set(), Some(3));
    assert_eq!(row.size_of_set(), Some(21));

    let selection_container = tree
        .iter()
        .find(|node| node.is_selection_container())
        .expect("the body content is the selection container");
    assert_eq!(
        selection_container.control_type(),
        ControlType::Group,
        "the selection container is the body content view"
    );
    let has_rows = tree
        .children(selection_container)
        .any(|child| child.role() == Some(Role::Row));
    assert!(has_rows, "the selection container directly owns rows");

    let body = tree.find_name("Scores rows").expect("body scroll node");
    let scroll = body.scroll_geometry().expect("the body is scrollable");
    assert!(scroll.is_scrollable(), "twenty rows overflow the body");
}

#[test]
fn pointer_clicks_and_keyboard_change_selection_and_focus() {
    let store = sample_store(5);
    let log = Rc::new(RefCell::new(Vec::new()));
    let (mut app, window) = mount_app(
        store,
        TableSelection::none(),
        TableOptions::new().multiple(true),
        Rc::clone(&log),
    );
    let mut win = app.window(window).expect("window view");

    let (x, y) = center(&mut win, "Row 2");
    win.click_at(x, y).expect("click the third row");
    assert_eq!(log.borrow().last().cloned(), Some(vec![2_u64.into()]));
    assert_eq!(
        win.snapshot()
            .expect("snapshot")
            .find_label("Row 2")
            .and_then(|row| row
                .semantics()
                .state(zenui::presentation::SnapshotState::Selected)),
        Some(true)
    );

    win.key(Key::ArrowDown, Modifiers::default())
        .expect("move down");
    let snapshot = win.snapshot().expect("snapshot");
    let focus = snapshot
        .focus()
        .and_then(|id| snapshot.node(id))
        .and_then(|row| row.label().map(str::to_owned));
    assert_eq!(
        focus,
        Some("Row 3".to_owned()),
        "the active row receives roving focus"
    );

    win.key(Key::Space, Modifiers::default())
        .expect("toggle the active row");
    assert_eq!(
        log.borrow().last().cloned(),
        Some(vec![2_u64.into(), 3_u64.into()]),
        "Space toggles the focused row into the selection"
    );
    win.key(Key::Space, Modifiers::default())
        .expect("toggle the active row again");
    assert_eq!(
        log.borrow().last().cloned(),
        Some(vec![2_u64.into()]),
        "Space toggles the focused row out of the selection"
    );

    win.key(Key::Escape, Modifiers::default())
        .expect("unhandled keys are inert");
}

#[test]
fn typeahead_finds_rows_by_cell_text_and_skips_disabled_rows() {
    let store = Store::new(TableRow::schema());
    store
        .insert(TableRow::new(10_u64, ["Alpha", "A"]))
        .expect("insert Alpha");
    store
        .insert(TableRow::new(11_u64, ["Beta", "B"]))
        .expect("insert Beta");
    store
        .insert(TableRow::new(12_u64, ["Gamma", "G"]).disabled(true))
        .expect("insert disabled Gamma");
    store
        .insert(TableRow::new(13_u64, ["Good", "G"]))
        .expect("insert Good");
    let log = Rc::new(RefCell::new(Vec::new()));
    let (mut app, window) = mount_app(
        store,
        TableSelection::none(),
        TableOptions::new(),
        Rc::clone(&log),
    );
    let mut win = app.window(window).expect("window view");
    let (x, y) = center(&mut win, "Alpha");
    win.click_at(x, y).expect("focus the first row");

    win.key(Key::Character('g'), Modifiers::default())
        .expect("typeahead past the disabled row");
    let snapshot = win.snapshot().expect("snapshot");
    let focused = snapshot
        .focus()
        .and_then(|id| snapshot.node(id))
        .and_then(|row| row.label().map(str::to_owned));
    assert_eq!(
        focused,
        Some("Good".to_owned()),
        "typeahead skips disabled Gamma and matches Good"
    );
}

#[test]
fn rtl_mirrors_the_visual_column_order() {
    let store = sample_store(3);
    let log = Rc::new(RefCell::new(Vec::new()));
    let (mut app, window) = mount_app(
        store,
        TableSelection::none(),
        TableOptions::new(),
        Rc::clone(&log),
    );

    let ltr = {
        let mut win = app.window(window).expect("window view");
        let name = node_id(&win, "Name");
        let team = node_id(&win, "Team");
        let score = node_id(&win, "Score");
        let scene = win.scene().expect("scene");
        (
            scene.node(name).expect("name").rect().x,
            scene.node(team).expect("team").rect().x,
            scene.node(score).expect("score").rect().x,
        )
    };
    assert!(
        ltr.0 < ltr.1 && ltr.1 < ltr.2,
        "LTR lays columns out in logical order"
    );

    app.host_mut().set_direction(Direction::Rtl);
    let mut win = app.window(window).expect("window view");
    let rtl = {
        let name = node_id(&win, "Name");
        let team = node_id(&win, "Team");
        let score = node_id(&win, "Score");
        let scene = win.scene().expect("scene");
        (
            scene.node(name).expect("name").rect().x,
            scene.node(team).expect("team").rect().x,
            scene.node(score).expect("score").rect().x,
        )
    };
    assert!(
        rtl.0 > rtl.1 && rtl.1 > rtl.2,
        "RTL mirrors the column order: {rtl:?}"
    );
}

#[test]
fn the_body_reveals_a_focused_row_inside_its_own_scroll_container() {
    let store = sample_store(40);
    let log = Rc::new(RefCell::new(Vec::new()));
    let (mut app, window) = mount_app(
        store,
        TableSelection::none(),
        TableOptions::new().body_max_height(px(120.0)),
        Rc::clone(&log),
    );
    let mut win = app.window(window).expect("window view");
    let (x, y) = center(&mut win, "Row 0");
    win.click_at(x, y).expect("click the first row");
    for _ in 0..5 {
        win.key(Key::ArrowDown, Modifiers::default())
            .expect("move down");
    }
    let body = node_id(&win, "Scores rows");
    let scene = win.scene().expect("scene");
    let offset = scene
        .scroll_container(Some(body))
        .expect("the body is a scroll container")
        .offset();
    assert!(
        offset.y() > 0,
        "focus moving below the visible body scrolls the row into view"
    );
}
