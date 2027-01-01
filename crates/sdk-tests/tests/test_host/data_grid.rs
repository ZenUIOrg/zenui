//! 数据网格在公共测试宿主上的场景几何、列窗口、固定列、UIA 与编辑。
//!
//! 用例只经 facade 挂载组件；输入走测试宿主的指针、滚轮与键盘注入，几何
//! 断言读取已提交场景，结构断言读取从快照与场景派生的中立辅助功能树。

#![allow(unused_braces)]

use std::cell::RefCell;
use std::rc::Rc;

use zenui::model::Store;
use zenui::prelude::*;
use zenui::style::vocabulary::Role;
use zenui::style::{Direction, Length, TextAlign};
use zenui::ui::{
    DataGrid, DataGridCellEdit, DataGridEditMode, DataGridOptions, TableColumn, TableRow,
    TableRowKey, TableSelection,
};
use zenui_render::ScrollOffset;
use zenui_test::{ControlType, TestApp, TestWindow};

fn columns() -> Vec<TableColumn> {
    vec![
        TableColumn::new("id", "ID").width(px(100.0)).pin_start(),
        TableColumn::new("name", "Name")
            .width(px(160.0))
            .sortable(true)
            .resizable(true),
        TableColumn::new("team", "Team")
            .width(px(120.0))
            .resizable(true)
            .editable(true)
            .min_width(px(100.0))
            .max_width(px(180.0)),
        TableColumn::new("score", "Score")
            .width(px(90.0))
            .align(TextAlign::End)
            .sortable(true),
        TableColumn::new("note", "Note").width(px(140.0)),
    ]
}

fn sample_store(count: u64) -> Store<TableRow> {
    let store = Store::new(TableRow::schema());
    for index in 0..count {
        store
            .insert(TableRow::new(
                index,
                [
                    format!("ID {index}"),
                    format!("Name {index}"),
                    format!("Team {index}"),
                    format!("S{}", index * 10),
                    format!("Note {index}"),
                ],
            ))
            .expect("insert a data grid row");
    }
    store
}

#[derive(Default)]
struct Logs {
    selections: Vec<Vec<TableRowKey>>,
    activations: Vec<TableRowKey>,
    edits: Vec<DataGridCellEdit>,
    widths: Vec<(String, Length)>,
    sorts: Vec<Vec<zenui::ui::DataGridSortKey>>,
    orders: Vec<Vec<String>>,
}

type SharedLogs = Rc<RefCell<Logs>>;

fn mount_app(
    store: Store<TableRow>,
    selected: TableSelection,
    options: DataGridOptions,
    logs: SharedLogs,
) -> (TestApp, WindowCtx) {
    let mut app = TestApp::new();
    app.declare_windows(move |catalog| {
        catalog.window(WindowSpec::new("main").primary(), move |_| {
            let store = store.clone();
            let selected = selected.clone();
            let logs = Rc::clone(&logs);
            let select_logs = Rc::clone(&logs);
            let activate_logs = Rc::clone(&logs);
            let width_logs = Rc::clone(&logs);
            let sort_logs = Rc::clone(&logs);
            let order_logs = Rc::clone(&logs);
            let options = options
                .clone()
                .on_width_change(move |column: &str, width: Length, _| {
                    width_logs
                        .borrow_mut()
                        .widths
                        .push((column.to_owned(), width));
                })
                .on_sort_change(move |keys: Vec<zenui::ui::DataGridSortKey>, _| {
                    sort_logs.borrow_mut().sorts.push(keys);
                })
                .on_order_change(move |order: Vec<String>, _| {
                    order_logs.borrow_mut().orders.push(order);
                });
            view! {
                <DataGrid
                    store={store}
                    columns={columns()}
                    selected={selected}
                    label="Scores"
                    options={options}
                    on_select={move |keys: Vec<TableRowKey>, _| select_logs.borrow_mut().selections.push(keys)}
                    on_row_activate={move |key: TableRowKey| activate_logs.borrow_mut().activations.push(key)}
                />
            }
        })?;
        Ok(())
    })
    .expect("declare the data grid window");
    let window = app.show("main").expect("show the data grid window");
    (app, window)
}

fn node_id(win: &TestWindow<'_>, label: &str) -> NodeId {
    win.snapshot()
        .expect("snapshot")
        .find_label(label)
        .unwrap_or_else(|| panic!("committed node `{label}`"))
        .id()
}

fn rect(win: &mut TestWindow<'_>, label: &str) -> zenui_render::Rect {
    let id = node_id(win, label);
    win.scene()
        .expect("scene")
        .node(id)
        .expect("scene node")
        .rect()
}

fn center(win: &mut TestWindow<'_>, label: &str) -> (f32, f32) {
    let rect = rect(win, label);
    (rect.x + rect.width / 2.0, rect.y + rect.height / 2.0)
}

fn assert_aligned(win: &mut TestWindow<'_>, header: &str, cell: &str) {
    let header = rect(win, header);
    let cell = rect(win, cell);
    assert!(
        (header.x - cell.x).abs() < 0.5 && (header.width - cell.width).abs() < 0.5,
        "`{header:?}` and `{cell:?}` must share the same column geometry"
    );
}

fn cell_id(win: &TestWindow<'_>, label: &str, role: Role) -> NodeId {
    win.snapshot()
        .expect("snapshot")
        .elements()
        .find(|element| element.label() == Some(label) && element.semantics().role() == Some(role))
        .unwrap_or_else(|| panic!("committed `{label}` cell with role {role:?}"))
        .id()
}

fn cell_rect(win: &mut TestWindow<'_>, label: &str, role: Role) -> zenui_render::Rect {
    let id = cell_id(win, label, role);
    win.scene()
        .expect("scene")
        .node(id)
        .expect("scene node")
        .rect()
}

fn mounted(win: &TestWindow<'_>, label: &str) -> bool {
    win.snapshot()
        .expect("snapshot")
        .find_label(label)
        .is_some()
}

#[test]
fn header_and_body_cells_share_geometry_and_pins_sit_at_the_start_edge() {
    let (mut app, window) = mount_app(
        sample_store(6),
        TableSelection::none(),
        DataGridOptions::new(),
        Rc::new(RefCell::new(Logs::default())),
    );
    let mut win = app.window(window).expect("window view");
    assert_aligned(&mut win, "Name", "Name 0");
    assert_aligned(&mut win, "Team", "Team 0");
    assert_aligned(&mut win, "Score", "S0");
    let id_cell = cell_rect(&mut win, "ID 0", Role::Cell);
    assert!(
        (rect(&mut win, "ID").x - id_cell.x).abs() < 0.5
            && (rect(&mut win, "ID").width - id_cell.width).abs() < 0.5,
        "the pinned header and its body cell share geometry"
    );
    let id = rect(&mut win, "ID");
    let name = rect(&mut win, "Name");
    assert!(
        id.x < name.x,
        "the pinned start column is the first visual column"
    );
}

#[test]
fn dragging_a_separator_resizes_the_column_and_clamps_to_bounds() {
    let logs = Rc::new(RefCell::new(Logs::default()));
    let (mut app, window) = mount_app(
        sample_store(3),
        TableSelection::none(),
        DataGridOptions::new(),
        Rc::clone(&logs),
    );
    let mut win = app.window(window).expect("window view");
    let before = rect(&mut win, "Team").width;
    let (x, y) = center(&mut win, "Resize Team");
    win.pointer_down(x, y).expect("press the separator");
    win.pointer_move(x + 40.0, y).expect("drag right");
    win.pointer_up(x + 40.0, y).expect("release");
    let after = rect(&mut win, "Team").width;
    assert!(
        (after - before - 40.0).abs() < 1.0,
        "dragging the separator by 40 logical points widens the column: {before} -> {after}"
    );
    assert_aligned(&mut win, "Team", "Team 0");

    let (x, y) = center(&mut win, "Resize Team");
    win.pointer_down(x, y).expect("press again");
    win.pointer_move(x + 200.0, y).expect("drag far right");
    win.pointer_up(x + 200.0, y).expect("release");
    assert!(
        (rect(&mut win, "Team").width - 180.0).abs() < 1.0,
        "the explicit maximum width clamps the drag"
    );

    let (x, y) = center(&mut win, "Resize Team");
    win.pointer_down(x, y).expect("press again");
    win.pointer_move(x - 200.0, y).expect("drag far left");
    win.pointer_up(x - 200.0, y).expect("release");
    assert!(
        (rect(&mut win, "Team").width - 100.0).abs() < 1.0,
        "the explicit minimum width clamps the drag"
    );

    let (x, y) = center(&mut win, "Resize Team");
    win.pointer_down(x, y).expect("press for a cancelled drag");
    win.pointer_move(x + 30.0, y).expect("drag right");
    win.pointer_cancel(x + 30.0, y).expect("cancel the drag");
    assert!(
        (rect(&mut win, "Team").width - 100.0).abs() < 1.0,
        "a cancelled resize restores the press-time width"
    );
    assert!(
        !logs.borrow().widths.is_empty(),
        "every applied width is reported to the parent"
    );
    win.focus("Team").expect("focus the team header");
    win.key(Key::ArrowRight, Modifiers::new(false, true, false, false))
        .expect("ctrl+right widens the column");
    assert!(
        (rect(&mut win, "Team").width - 116.0).abs() < 1.0,
        "keyboard resize adds one 16px step"
    );
    win.key(Key::ArrowLeft, Modifiers::new(false, true, false, false))
        .expect("ctrl+left narrows the column");
    assert!(
        (rect(&mut win, "Team").width - 100.0).abs() < 1.0,
        "keyboard resize clamps at the minimum width"
    );
}

#[test]
fn dragging_a_header_reorders_columns_without_sorting() {
    let (mut app, window) = mount_app(
        sample_store(4),
        TableSelection::none(),
        DataGridOptions::new(),
        Rc::new(RefCell::new(Logs::default())),
    );
    let mut win = app.window(window).expect("window view");
    let (from_x, y) = center(&mut win, "Name");
    let (to_x, _) = center(&mut win, "Score");
    win.pointer_down(from_x, y).expect("press the header");
    win.pointer_move(to_x, y).expect("drag to the score column");
    win.pointer_up(to_x, y).expect("release");
    let name = rect(&mut win, "Name");
    let team = rect(&mut win, "Team");
    let score = rect(&mut win, "Score");
    assert!(
        team.x < score.x && score.x < name.x,
        "Name moved after Score: team={team:?} score={score:?} name={name:?}"
    );
    assert_aligned(&mut win, "Name", "Name 0");
    assert_aligned(&mut win, "Score", "S0");
    let header = win.snapshot().expect("snapshot");
    assert_eq!(
        header
            .find_label("Name")
            .expect("name header")
            .semantics()
            .sort_direction(),
        None,
        "a committed column drag does not also sort"
    );

    // 跨固定组的目标被夹取：把 Name 拖到固定的 ID 上只回到未固定组首列。
    let (from_x, y) = center(&mut win, "Name");
    let (to_x, _) = center(&mut win, "ID");
    win.pointer_down(from_x, y).expect("press Name");
    win.pointer_move(to_x, y)
        .expect("drag over the pinned column");
    win.pointer_up(to_x, y).expect("release");
    let id = rect(&mut win, "ID");
    let name = rect(&mut win, "Name");
    let team = rect(&mut win, "Team");
    assert!(
        id.x < name.x && name.x < team.x,
        "pinned columns never leave their group: id={id:?} name={name:?} team={team:?}"
    );
}

#[test]
fn horizontal_wheel_moves_the_column_window_while_pins_stay_put() {
    let (mut app, window) = mount_app(
        sample_store(3),
        TableSelection::none(),
        DataGridOptions::new().column_window(2),
        Rc::new(RefCell::new(Logs::default())),
    );
    let mut win = app.window(window).expect("window view");
    assert!(mounted(&win, "Name"), "the first window mounts Name");
    assert!(mounted(&win, "Team"), "the first window mounts Team");
    assert!(
        !mounted(&win, "Note"),
        "the first window does not mount the far column"
    );
    let pinned = rect(&mut win, "ID");
    let flow_start = rect(&mut win, "Name").x;

    let (x, y) = center(&mut win, "Name 0");
    win.wheel_delta(x, y, 1.0, 0.0, Modifiers::default())
        .expect("horizontal wheel");
    assert!(
        mounted(&win, "Note"),
        "the buffered window mounts the next column"
    );
    assert!(
        (rect(&mut win, "Team").x - flow_start).abs() < 1.0,
        "the visible window starts at Team after one column of scroll"
    );
    assert!(
        (rect(&mut win, "ID").x - pinned.x).abs() < 0.5,
        "the pinned column stays at the edge while the window scrolls"
    );

    win.wheel_delta(x, y, 1.0, 0.0, Modifiers::default())
        .expect("horizontal wheel again");
    assert!(
        !mounted(&win, "Name"),
        "the window unmounts the column left of the buffer"
    );
    assert!(
        (rect(&mut win, "Score").x - flow_start).abs() < 1.0,
        "the visible window starts at Score after two columns of scroll"
    );
    assert!(
        (rect(&mut win, "ID").x - pinned.x).abs() < 0.5,
        "the pinned column never moves"
    );
}

#[test]
fn an_rtl_grid_pins_the_start_column_to_the_right_edge_and_mirrors_navigation() {
    let (mut app, window) = mount_app(
        sample_store(3),
        TableSelection::none(),
        DataGridOptions::new()
            .direction(Direction::Rtl)
            .column_window(2),
        Rc::new(RefCell::new(Logs::default())),
    );
    let mut win = app.window(window).expect("window view");
    let id = rect(&mut win, "ID");
    let name = rect(&mut win, "Name");
    assert!(
        id.x > name.x,
        "the pinned start column sits on the physical right edge: id={id:?} name={name:?}"
    );
    let grid = rect(&mut win, "Scores");
    assert!(
        (id.right() - grid.right()).abs() <= 1.0,
        "the start pin touches the grid's right edge"
    );
    let (x, y) = center(&mut win, "Team 1");
    win.click_at(x, y).expect("focus Team 1");
    win.key(Key::ArrowLeft, Modifiers::default())
        .expect("move left");
    let snapshot = win.snapshot().expect("snapshot");
    let focus = snapshot
        .focus()
        .and_then(|id| snapshot.node(id))
        .and_then(|node| node.label().map(str::to_owned));
    assert_eq!(
        focus.as_deref(),
        Some("S10"),
        "ArrowLeft advances to the next logical column in RTL"
    );

    // RTL 下水平滚轮方向镜像：物理向左的增量推进窗口。
    let (wheel_x, wheel_y) = center(&mut win, "S10");
    win.wheel_delta(wheel_x, wheel_y, -1.0, 0.0, Modifiers::default())
        .expect("wheel left");
    assert!(mounted(&win, "Note"), "the window advances in RTL");
    assert!(
        !mounted(&win, "Name"),
        "the leading column leaves the window"
    );
    assert!(
        (rect(&mut win, "ID").right() - rect(&mut win, "Scores").right()).abs() <= 1.0,
        "the pinned column stays on the right edge while the window scrolls"
    );
    let (body_x, body_y) = center(&mut win, "Scores rows");
    win.wheel_delta(body_x, body_y, 1.0, 0.0, Modifiers::default())
        .expect("wheel right");
    assert!(
        mounted(&win, "Team"),
        "the mirrored increment moves the window back"
    );
}

#[test]
fn row_windowing_mounts_only_the_visible_band_and_scrolls_it() {
    let (mut app, window) = mount_app(
        sample_store(1000),
        TableSelection::none(),
        DataGridOptions::new().body_max_height(px(96.0)),
        Rc::new(RefCell::new(Logs::default())),
    );
    let mut win = app.window(window).expect("window view");
    let row_count = |win: &TestWindow<'_>| {
        win.snapshot()
            .expect("snapshot")
            .elements()
            .filter(|element| element.semantics().role() == Some(Role::Row))
            .filter(|element| element.label().is_some())
            .count()
    };
    let body = node_id(&win, "Scores rows");
    // 宿主在每个滚动帧按场景行带更新挂载窗口；显式同步一次模拟首帧布局。
    win.scroll_container_to(body, ScrollOffset::new(0, 0))
        .expect("initial row window sync");
    let mounted_rows = row_count(&win);
    assert!(
        mounted_rows > 0 && mounted_rows <= 8,
        "only the visible band mounts: {mounted_rows} rows"
    );
    assert_eq!(
        win.snapshot().expect("snapshot").row_bands()[0].total_rows(),
        1000,
        "the row band reports the declared total"
    );
    assert!(mounted(&win, "ID 0"));
    win.scroll_container_to(body, ScrollOffset::new(0, 300))
        .expect("scroll down");
    assert!(
        !mounted(&win, "ID 0"),
        "the first row leaves the mounted window after scrolling"
    );
    assert!(
        row_count(&win) <= 8,
        "the mounted band stays bounded while scrolling"
    );
}

#[test]
fn keyboard_reveals_a_far_column_and_shifts_the_window_with_focus() {
    let (mut app, window) = mount_app(
        sample_store(3),
        TableSelection::none(),
        DataGridOptions::new().column_window(2),
        Rc::new(RefCell::new(Logs::default())),
    );
    let mut win = app.window(window).expect("window view");
    let team = center(&mut win, "Team 1");
    win.click_at(team.0, team.1).expect("focus Team 1");
    for _ in 0..2 {
        win.key(Key::ArrowRight, Modifiers::default())
            .expect("move right");
    }
    let snapshot = win.snapshot().expect("snapshot");
    let focus = snapshot
        .focus()
        .and_then(|id| snapshot.node(id))
        .and_then(|node| node.label().map(str::to_owned));
    assert_eq!(
        focus,
        Some("Note 1".to_owned()),
        "the focused cell follows the reveal into the far column"
    );
    assert!(mounted(&win, "Note 1"), "the far column is mounted");
    assert!(
        !mounted(&win, "Name"),
        "the first column left the window after revealing the far one"
    );
}

#[test]
fn uia_reports_full_column_counts_and_logical_indices() {
    let (mut app, window) = mount_app(
        sample_store(6),
        TableSelection::from(vec![2_u64]),
        DataGridOptions::new()
            .column_window(2)
            .body_max_height(px(120.0)),
        Rc::new(RefCell::new(Logs::default())),
    );
    let mut win = app.window(window).expect("window view");
    let tree = win.a11y().expect("accessibility tree");
    let grid = tree.find_name("Scores").expect("grid node");
    assert_eq!(grid.control_type(), ControlType::Table);
    let info = grid.grid().expect("grid pattern");
    assert_eq!(info.row_count(), 7, "header row plus six data rows");
    assert_eq!(
        info.column_count(),
        5,
        "the declared column count covers unmounted columns"
    );
    let score = tree.find_name("Score").expect("score header");
    assert_eq!(
        score.grid_item().expect("header item").column(),
        3,
        "the buffered header keeps its logical column index"
    );
    let team = tree.find_name("Team").expect("team header");
    assert_eq!(team.grid_item().expect("header item").column(), 2);
    let cell = tree.find_name("Team 1").expect("team cell");
    assert_eq!(
        cell.grid_item().expect("grid item").column(),
        2,
        "data cells use the same logical columns as their headers"
    );
    let table = grid.table().expect("table pattern");
    assert!(
        table
            .column_headers()
            .contains(&team.node_id().expect("team id")),
        "the table associates the mounted header with its column"
    );
    let rows: Vec<_> = tree
        .iter()
        .filter(|node| node.role() == Some(Role::Row) && node.position_in_set().is_some())
        .collect();
    assert_eq!(rows.len(), 7, "all mounted rows participate in the set");
    let selected_row = tree
        .iter()
        .find(|node| node.role() == Some(Role::Row) && node.selected() == Some(true))
        .expect("the selected row projects to a selection item");
    assert!(selected_row.is_selection_item());
    let selection_container = tree
        .iter()
        .find(|node| node.is_selection_container())
        .expect("the body content view is the selection container");
    assert!(
        selection_container.is_selection_container(),
        "rows declare selected state, so their container exposes Selection"
    );
    let body = tree.find_name("Scores rows").expect("body scroll node");
    let scroll = body.scroll_geometry().expect("the body is scrollable");
    assert!(scroll.is_scrollable(), "six rows overflow the fixed body");

    let (x, y) = center(&mut win, "Score");
    win.click_at(x, y).expect("sort by score");
    let tree = win.a11y().expect("accessibility tree");
    assert_eq!(
        tree.find_name("Score")
            .expect("score header")
            .sort_direction(),
        Some(zenui::presentation::SnapshotSortDirection::Ascending),
        "the sorted header publishes its direction through the neutral accessibility tree"
    );
}

fn edit_store_options(logs: &SharedLogs) -> DataGridOptions {
    let logs = Rc::clone(logs);
    DataGridOptions::new().edit(DataGridEditMode::store(move |edit: DataGridCellEdit, _| {
        logs.borrow_mut().edits.push(edit);
    }))
}

fn start_editing(win: &mut TestWindow<'_>, label: &str) {
    let (x, y) = center(win, label);
    win.click_at(x, y).expect("first click activates the cell");
    win.click_at(x, y).expect("second click starts editing");
    let snapshot = win.snapshot().expect("snapshot");
    let focus = snapshot
        .focus()
        .and_then(|id| snapshot.node(id))
        .and_then(|node| node.label().map(str::to_owned));
    assert_eq!(
        focus.as_deref(),
        Some("Edit Team"),
        "the editor takes focus"
    );
}

#[test]
fn double_click_editing_commits_with_enter_and_writes_the_store() {
    let store = sample_store(3);
    let logs = Rc::new(RefCell::new(Logs::default()));
    let options = edit_store_options(&logs);
    let (mut app, window) = mount_app(
        store.clone(),
        TableSelection::none(),
        options,
        Rc::clone(&logs),
    );
    let mut win = app.window(window).expect("window view");
    start_editing(&mut win, "Team 1");
    win.select("Edit Team", 0, 999)
        .expect("select the editor text");
    win.type_text("Edit Team", "Done")
        .expect("replace the text");
    win.key(Key::Enter, Modifiers::default()).expect("commit");
    let edit = logs.borrow().edits.last().cloned().expect("one commit");
    assert_eq!(edit.row(), 1_u64.into());
    assert_eq!(edit.column(), "team");
    assert_eq!(edit.previous(), "Team 1");
    assert_eq!(edit.value(), "Done");
    let row = store
        .get(store.id_of_key(1_u64.into()).expect("row id"))
        .expect("row");
    assert_eq!(row.cells()[2], "Done", "the store cell is updated");
    let snapshot = win.snapshot().expect("snapshot");
    let focus = snapshot
        .focus()
        .and_then(|id| snapshot.node(id))
        .and_then(|node| node.label().map(str::to_owned));
    assert_eq!(
        focus.as_deref(),
        Some("Done"),
        "the committed text is published and the cell regains the focus"
    );
}

#[test]
fn escape_cancels_editing_and_restores_the_cell_focus() {
    let store = sample_store(3);
    let logs = Rc::new(RefCell::new(Logs::default()));
    let options = edit_store_options(&logs);
    let (mut app, window) = mount_app(
        store.clone(),
        TableSelection::none(),
        options,
        Rc::clone(&logs),
    );
    let mut win = app.window(window).expect("window view");
    start_editing(&mut win, "Team 1");
    win.select("Edit Team", 0, 999)
        .expect("select the editor text");
    win.type_text("Edit Team", "Discarded")
        .expect("replace the text");
    win.key(Key::Escape, Modifiers::default())
        .expect("cancel the edit");
    assert!(logs.borrow().edits.is_empty(), "cancel does not commit");
    let row = store
        .get(store.id_of_key(1_u64.into()).expect("row id"))
        .expect("row");
    assert_eq!(row.cells()[2], "Team 1", "the store is unchanged");
    let snapshot = win.snapshot().expect("snapshot");
    let focus = snapshot
        .focus()
        .and_then(|id| snapshot.node(id))
        .and_then(|node| node.label().map(str::to_owned));
    assert_eq!(
        focus.as_deref(),
        Some("Team 1"),
        "focus returns to the edited cell"
    );
}

#[test]
fn blur_commits_the_edit_and_a_click_on_another_cell_moves_focus() {
    let store = sample_store(3);
    let logs = Rc::new(RefCell::new(Logs::default()));
    let options = edit_store_options(&logs);
    let (mut app, window) = mount_app(
        store.clone(),
        TableSelection::none(),
        options,
        Rc::clone(&logs),
    );
    let mut win = app.window(window).expect("window view");
    start_editing(&mut win, "Team 1");
    win.select("Edit Team", 0, 999)
        .expect("select the editor text");
    win.type_text("Edit Team", "Blurred")
        .expect("replace the text");
    let (x, y) = center(&mut win, "S10");
    win.click_at(x, y).expect("click another cell");
    assert_eq!(
        logs.borrow().edits.last().map(DataGridCellEdit::value),
        Some("Blurred"),
        "blur commits the edit"
    );
    let row = store
        .get(store.id_of_key(1_u64.into()).expect("row id"))
        .expect("row");
    assert_eq!(row.cells()[2], "Blurred");
    let snapshot = win.snapshot().expect("snapshot");
    let focus = snapshot
        .focus()
        .and_then(|id| snapshot.node(id))
        .and_then(|node| node.label().map(str::to_owned));
    assert_eq!(
        focus.as_deref(),
        Some("S10"),
        "the clicked cell keeps the focus after the blur commit"
    );
}

#[test]
fn sorting_while_editing_commits_the_cell_first() {
    let store = sample_store(3);
    let logs = Rc::new(RefCell::new(Logs::default()));
    let options = edit_store_options(&logs);
    let (mut app, window) = mount_app(
        store.clone(),
        TableSelection::none(),
        options,
        Rc::clone(&logs),
    );
    let mut win = app.window(window).expect("window view");
    start_editing(&mut win, "Team 1");
    win.select("Edit Team", 0, 999)
        .expect("select the editor text");
    win.type_text("Edit Team", "Committed").expect("replace");
    let (x, y) = center(&mut win, "Score");
    win.click_at(x, y).expect("click the sortable header");
    assert_eq!(
        logs.borrow().edits.last().map(DataGridCellEdit::value),
        Some("Committed"),
        "the header gesture commits the active edit before sorting"
    );
    assert!(
        !logs.borrow().sorts.is_empty(),
        "the header click still sorts after committing"
    );
    let row = store
        .get(store.id_of_key(1_u64.into()).expect("row id"))
        .expect("row");
    assert_eq!(row.cells()[2], "Committed");
    let snapshot = win.snapshot().expect("snapshot");
    let focus = snapshot
        .focus()
        .and_then(|id| snapshot.node(id))
        .and_then(|node| node.label().map(str::to_owned));
    assert_eq!(
        focus.as_deref(),
        Some("Score"),
        "focus follows the pressed header; the idle editor never keeps it"
    );
}

#[test]
fn a_horizontal_wheel_commits_the_edit_and_returns_focus_to_the_cell() {
    let store = sample_store(3);
    let logs = Rc::new(RefCell::new(Logs::default()));
    let options = edit_store_options(&logs).column_window(2);
    let (mut app, window) = mount_app(
        store.clone(),
        TableSelection::none(),
        options,
        Rc::clone(&logs),
    );
    let mut win = app.window(window).expect("window view");
    start_editing(&mut win, "Team 1");
    win.select("Edit Team", 0, 999)
        .expect("select the editor text");
    win.type_text("Edit Team", "Wheeled")
        .expect("replace the text");
    let (x, y) = center(&mut win, "Name 0");
    win.wheel_delta(x, y, 1.0, 0.0, Modifiers::default())
        .expect("horizontal wheel");
    assert_eq!(
        logs.borrow().edits.last().map(DataGridCellEdit::value),
        Some("Wheeled"),
        "the wheel gesture commits the active edit"
    );
    let snapshot = win.snapshot().expect("snapshot");
    let focus = snapshot
        .focus()
        .and_then(|id| snapshot.node(id))
        .and_then(|node| node.label().map(str::to_owned));
    assert_eq!(
        focus.as_deref(),
        Some("Wheeled"),
        "the edited cell regains focus instead of leaving the idle editor focused"
    );
}

#[test]
fn a_proposal_edit_reports_but_does_not_write_the_store() {
    let store = sample_store(3);
    let logs = Rc::new(RefCell::new(Logs::default()));
    let edit_logs = Rc::clone(&logs);
    let options = DataGridOptions::new().edit(DataGridEditMode::proposal(
        move |edit: DataGridCellEdit, _| edit_logs.borrow_mut().edits.push(edit),
    ));
    let (mut app, window) = mount_app(
        store.clone(),
        TableSelection::none(),
        options,
        Rc::clone(&logs),
    );
    let mut win = app.window(window).expect("window view");
    start_editing(&mut win, "Team 1");
    win.select("Edit Team", 0, 999)
        .expect("select the editor text");
    win.type_text("Edit Team", "Proposed").expect("replace");
    win.key(Key::Enter, Modifiers::default()).expect("commit");
    assert_eq!(
        logs.borrow().edits.last().map(DataGridCellEdit::value),
        Some("Proposed")
    );
    let row = store
        .get(store.id_of_key(1_u64.into()).expect("row id"))
        .expect("row");
    assert_eq!(
        row.cells()[2],
        "Team 1",
        "the proposal mode leaves the store to the application"
    );
}

#[test]
fn a_read_only_grid_refuses_to_start_editing() {
    let (mut app, window) = mount_app(
        sample_store(3),
        TableSelection::none(),
        edit_store_options(&Rc::new(RefCell::new(Logs::default()))).read_only(true),
        Rc::new(RefCell::new(Logs::default())),
    );
    let mut win = app.window(window).expect("window view");
    let (x, y) = center(&mut win, "Team 1");
    win.click_at(x, y).expect("first click");
    win.click_at(x, y).expect("second click");
    assert!(
        !mounted(&win, "Edit Team"),
        "a read-only grid never mounts an active editor"
    );
}
