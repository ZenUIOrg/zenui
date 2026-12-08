//! `DataGrid` 的结构、排序、二维导航、列宽/列序与编辑。
//!
//! 用例只经 facade 的 `zenui::ui` 挂载组件；断言读取已提交快照、焦点投影
//! 与行 Store 顺序。场景几何与完整 UIA 结构由公共测试宿主的目标覆盖。

#![allow(unused_braces)]

use std::cell::RefCell;
use std::rc::Rc;

use zenui::model::Store;
use zenui::prelude::*;
use zenui::style::Direction;
use zenui::style::vocabulary::Role;
use zenui::ui::{
    DataGrid, DataGridCellEdit, DataGridColumnWidths, DataGridEditMode, DataGridOptions,
    DataGridSort, DataGridSortKey, TableColumn, TableRow, TableRowKey, TableSelection,
};

fn columns() -> Vec<TableColumn> {
    vec![
        TableColumn::new("name", "Name")
            .width(px(140.0))
            .row_header(true)
            .sortable(true)
            .pin_start(),
        TableColumn::new("team", "Team")
            .width(px(120.0))
            .sortable(true)
            .resizable(true)
            .editable(true),
        TableColumn::new("rank", "Rank")
            .width(px(90.0))
            .sortable(true)
            .resizable(true),
    ]
}

fn store_with(rows: impl IntoIterator<Item = TableRow>) -> Store<TableRow> {
    let store = Store::new(TableRow::schema());
    for row in rows {
        store.insert(row).expect("insert a data grid row");
    }
    store
}

fn sample_store(count: u64) -> Store<TableRow> {
    store_with((0..count).map(|index| {
        TableRow::new(
            index,
            [
                format!("Row {index}"),
                format!("Team {}", index % 3),
                format!("{}", (count - index) * 10),
            ],
        )
    }))
}

type SelectionLog = Rc<RefCell<Vec<Vec<TableRowKey>>>>;
type ActivationLog = Rc<RefCell<Vec<TableRowKey>>>;

struct Harness {
    runtime: Runtime,
    window: WindowCtx,
}

fn mount_grid(
    store: Store<TableRow>,
    selection: TableSelection,
    options: DataGridOptions,
) -> Harness {
    let log: SelectionLog = Rc::new(RefCell::new(Vec::new()));
    let activated: ActivationLog = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    {
        let log = Rc::clone(&log);
        let activated = Rc::clone(&activated);
        runtime
            .declare_windows(move |catalog| {
                catalog.window(WindowSpec::new("main").primary(), move |_| {
                    let store = store.clone();
                    let selection = selection.clone();
                    let options = options.clone();
                    let log = Rc::clone(&log);
                    let activated = Rc::clone(&activated);
                    view! {
                        <DataGrid
                            store={store}
                            columns={columns()}
                            selected={selection}
                            label="Rankings"
                            options={options}
                            on_select={move |keys: Vec<TableRowKey>, _| log.borrow_mut().push(keys)}
                            on_row_activate={move |key: TableRowKey| activated.borrow_mut().push(key)}
                        />
                    }
                })?;
                Ok(())
            })
            .expect("declare the data grid window");
    }
    let window = runtime.show("main").expect("show the data grid window");
    Harness { runtime, window }
}

/// 已提交数据行的标签，按快照顺序排列。
fn row_labels(harness: &Harness) -> Vec<String> {
    harness
        .snapshot()
        .elements()
        .filter(|element| element.semantics().role() == Some(Role::Row))
        .filter_map(|element| element.label().map(str::to_owned))
        .collect()
}

impl Harness {
    fn element_id(&self, label: &str) -> NodeId {
        self.snapshot()
            .find_label(label)
            .unwrap_or_else(|| panic!("committed element `{label}`"))
            .id()
    }

    fn snapshot(&self) -> PresentationSnapshot {
        self.runtime.presentation_of(self.window).expect("snapshot")
    }
}

#[test]
fn the_grid_publishes_pinned_headers_and_windowed_rows() {
    let store = sample_store(40);
    let harness = mount_grid(store, TableSelection::none(), DataGridOptions::new());
    let snapshot = harness.snapshot();
    let grid = snapshot.find_label("Rankings").expect("grid label");
    assert_eq!(grid.semantics().role(), Some(Role::Table));
    let header = snapshot.find_label("Name").expect("Name header");
    assert_eq!(header.semantics().role(), Some(Role::ColumnHeader));
    assert_eq!(
        header.semantics().column_index(),
        Some(0),
        "the pinned first column declares its visual column index"
    );
    assert_eq!(
        grid.semantics().column_count(),
        Some(3),
        "the grid declares its total column count"
    );
    let body = snapshot.find_label("Rankings rows").expect("body");
    assert_eq!(body.semantics().role(), Some(Role::ScrollView));
    assert_eq!(snapshot.row_bands()[0].total_rows(), 40);
    assert!(snapshot.find_label("Row 39").is_none());
}

#[test]
fn a_header_click_sorts_the_store_and_cycles_direction() {
    let store = store_with([
        TableRow::new(0_u64, ["Row 0", "B", "30"]),
        TableRow::new(1_u64, ["Row 1", "A", "10"]),
        TableRow::new(2_u64, ["Row 2", "C", "20"]),
    ]);
    let mut harness = mount_grid(
        store.clone(),
        TableSelection::none(),
        DataGridOptions::new(),
    );
    let header = harness.element_id("Rank");
    harness
        .runtime
        .click_node(header)
        .expect("click the rank header");
    let row_order = |harness: &Harness| {
        harness
            .snapshot()
            .elements()
            .filter(|element| element.semantics().role() == Some(Role::Row))
            .filter_map(|element| element.label().map(str::to_owned))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        row_order(&harness),
        vec!["Row 1".to_owned(), "Row 2".to_owned(), "Row 0".to_owned()],
        "ascending order puts 10, 20, 30 first"
    );
    assert_eq!(
        harness
            .snapshot()
            .find_label("Rank")
            .expect("header")
            .semantics()
            .sort_direction(),
        Some(zenui::presentation::SnapshotSortDirection::Ascending)
    );
    let stored: Vec<TableRowKey> = store.keys();
    assert_eq!(
        stored,
        vec![1_u64.into(), 2_u64.into(), 0_u64.into()],
        "the component writes the sorted order back into the store"
    );

    harness
        .runtime
        .click_node(harness.element_id("Rank"))
        .expect("click again");
    assert_eq!(
        row_order(&harness),
        vec!["Row 0".to_owned(), "Row 2".to_owned(), "Row 1".to_owned()],
        "the second activation flips to descending"
    );
    harness
        .runtime
        .click_node(harness.element_id("Rank"))
        .expect("click a third time");
    assert_eq!(
        row_order(&harness),
        vec!["Row 0".to_owned(), "Row 1".to_owned(), "Row 2".to_owned()],
        "the third activation clears the sort and restores the base order"
    );
}

#[test]
fn an_initial_sort_is_applied_at_mount() {
    let store = store_with([
        TableRow::new(0_u64, ["Row 0", "B", "30"]),
        TableRow::new(1_u64, ["Row 1", "A", "10"]),
        TableRow::new(2_u64, ["Row 2", "C", "20"]),
    ]);
    let harness = mount_grid(
        store,
        TableSelection::none(),
        DataGridOptions::new().sort(DataGridSort::Uncontrolled(vec![
            DataGridSortKey::descending("rank"),
        ])),
    );
    let rows = harness
        .snapshot()
        .elements()
        .filter(|element| element.semantics().role() == Some(Role::Row))
        .filter_map(|element| element.label().map(str::to_owned))
        .collect::<Vec<_>>();
    assert_eq!(
        rows,
        vec!["Row 0".to_owned(), "Row 2".to_owned(), "Row 1".to_owned()],
        "the initial sort is visible in the first committed frame"
    );
}

#[test]
fn arrows_move_the_focus_between_cells_in_two_dimensions() {
    let store = sample_store(6);
    let mut harness = mount_grid(store, TableSelection::none(), DataGridOptions::new());
    let first = harness.element_id("Team 0");
    harness.runtime.focus_node(first).expect("focus Team 0");
    harness
        .runtime
        .keydown_node(first, Key::ArrowDown)
        .expect("move down");
    let focused = harness.runtime.focused().expect("focused element");
    assert_eq!(focused.label.as_deref(), Some("Team 1"));
    harness
        .runtime
        .keydown_node(first, Key::ArrowRight)
        .expect("move right");
    // 焦点元素来自上一步的投影；这里重新读取已提交焦点。
    let snapshot = harness.snapshot();
    let focus = snapshot
        .focus()
        .and_then(|id| snapshot.node(id))
        .and_then(|node| node.label().map(str::to_owned));
    assert_eq!(
        focus,
        Some("50".to_owned()),
        "ArrowRight moves from Team to the rank cell of the active row"
    );
}

#[test]
fn f2_starts_editing_and_the_editor_takes_focus() {
    let store = store_with([
        TableRow::new(0_u64, ["Row 0", "Alpha", "10"]),
        TableRow::new(1_u64, ["Row 1", "Beta", "20"]),
    ]);
    let mut harness = mount_grid(
        store.clone(),
        TableSelection::none(),
        DataGridOptions::new().edit(DataGridEditMode::proposal(|_edit: DataGridCellEdit, _| {})),
    );
    let cell = harness.element_id("Alpha");
    harness.runtime.focus_node(cell).expect("focus the cell");
    harness
        .runtime
        .keydown_node(cell, Key::Function(2))
        .expect("F2 starts editing");
    let focused = harness.runtime.focused().expect("focused element");
    assert_eq!(
        focused.label.as_deref(),
        Some("Edit Team"),
        "the editor takes focus"
    );
}

#[test]
fn shift_click_adds_a_secondary_sort_key_and_a_plain_click_replaces_the_set() {
    let store = store_with([
        TableRow::new(0_u64, ["B", "y", "20"]),
        TableRow::new(1_u64, ["C", "x", "10"]),
        TableRow::new(2_u64, ["D", "y", "20"]),
        TableRow::new(3_u64, ["A", "x", "10"]),
    ]);
    let mut harness = mount_grid(
        store.clone(),
        TableSelection::none(),
        DataGridOptions::new(),
    );
    let shift = Modifiers::new(true, false, false, false);
    fn click(harness: &mut Harness, label: &str, modifiers: Modifiers) {
        let id = harness.element_id(label);
        harness
            .runtime
            .dispatch_intent(Intent::click_detailed(
                id,
                None,
                None,
                1,
                Some(PointerType::Mouse),
                modifiers,
            ))
            .expect("click the header");
    }
    click(&mut harness, "Rank", Modifiers::default());
    assert_eq!(row_labels(&harness), vec!["C", "A", "B", "D"]);
    click(&mut harness, "Name", shift);
    assert_eq!(
        row_labels(&harness),
        vec!["A", "C", "B", "D"],
        "the secondary key breaks rank ties by name"
    );
    assert_eq!(
        store.keys(),
        vec![3_u64.into(), 1_u64.into(), 0_u64.into(), 2_u64.into()],
        "the stable multi-column order is written back to the store"
    );
    {
        let snapshot = harness.snapshot();
        let direction = |label: &str| {
            snapshot
                .find_label(label)
                .expect("header")
                .semantics()
                .sort_direction()
        };
        assert_eq!(
            direction("Rank"),
            Some(zenui::presentation::SnapshotSortDirection::Ascending)
        );
        assert_eq!(
            direction("Name"),
            Some(zenui::presentation::SnapshotSortDirection::Ascending)
        );
    }
    click(&mut harness, "Name", shift);
    assert_eq!(
        row_labels(&harness),
        vec!["C", "A", "D", "B"],
        "a second shift activation flips only the secondary key"
    );
    click(&mut harness, "Name", shift);
    assert_eq!(
        row_labels(&harness),
        vec!["C", "A", "B", "D"],
        "a third shift activation removes the secondary key"
    );
    click(&mut harness, "Team", Modifiers::default());
    let snapshot = harness.snapshot();
    assert_eq!(
        snapshot
            .find_label("Team")
            .expect("header")
            .semantics()
            .sort_direction(),
        Some(zenui::presentation::SnapshotSortDirection::Ascending),
        "a plain activation starts a fresh single-column sort"
    );
    assert_eq!(
        snapshot
            .find_label("Rank")
            .expect("header")
            .semantics()
            .sort_direction(),
        None,
        "the previous sort keys are replaced"
    );
}

#[test]
fn a_custom_comparator_orders_cells_whose_text_sorts_differently() {
    let store = store_with([
        TableRow::new(0_u64, ["Item10", "x", "1"]),
        TableRow::new(1_u64, ["Item2", "x", "2"]),
    ]);
    let mut harness = mount_grid(
        store.clone(),
        TableSelection::none(),
        DataGridOptions::new().compare(|column: &str, left: &TableRow, right: &TableRow| {
            if column != "name" {
                return std::cmp::Ordering::Equal;
            }
            let number = |row: &TableRow| {
                row.cells()[0]
                    .trim_start_matches("Item")
                    .parse::<u64>()
                    .unwrap_or_default()
            };
            number(left).cmp(&number(right))
        }),
    );
    harness
        .runtime
        .click_node(harness.element_id("Name"))
        .expect("sort by name");
    assert_eq!(
        row_labels(&harness),
        vec!["Item2", "Item10"],
        "the comparator decides the order; plain text would put Item10 first"
    );
    assert_eq!(store.keys(), vec![1_u64.into(), 0_u64.into()]);
}

#[component]
fn ControlledSortProbe(
    store: Store<TableRow>,
    accept: bool,
    log: Rc<RefCell<Vec<Vec<DataGridSortKey>>>>,
) -> MountResult<MountPlan> {
    let sort = signal(Vec::<DataGridSortKey>::new());
    let handler_log = Rc::clone(&log);
    view! {
        <DataGrid
            store={store}
            columns={columns()}
            selected={TableSelection::none()}
            label="Rankings"
            options={DataGridOptions::new()
                .sort(sort)
                .on_sort_change(move |keys: Vec<DataGridSortKey>, _| {
                    handler_log.borrow_mut().push(keys.clone());
                    if accept {
                        sort.set(keys);
                    }
                })}
            on_select={move |_keys: Vec<TableRowKey>, _| {}}
            on_row_activate={move |_key: TableRowKey| {}}
        />
    }
}

fn mount_sort_probe(
    store: Store<TableRow>,
    accept: bool,
) -> (Runtime, Rc<RefCell<Vec<Vec<DataGridSortKey>>>>) {
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let log = Rc::clone(&log);
            move || {
                view! { <ControlledSortProbe store={store.clone()} accept={accept} log={log} /> }
            }
        })
        .expect("mount the controlled sort grid");
    (runtime, log)
}

fn sorted_store() -> Store<TableRow> {
    store_with([
        TableRow::new(0_u64, ["B", "y", "20"]),
        TableRow::new(1_u64, ["C", "x", "10"]),
        TableRow::new(2_u64, ["D", "y", "20"]),
        TableRow::new(3_u64, ["A", "x", "10"]),
    ])
}

#[test]
fn a_controlled_sort_only_applies_when_the_parent_accepts_the_proposal() {
    let store = sorted_store();
    let (mut runtime, log) = mount_sort_probe(store, false);
    let rank = runtime
        .presentation()
        .expect("snapshot")
        .find_label("Rank")
        .expect("rank header")
        .id();
    runtime.click_node(rank).expect("click the rank header");
    assert_eq!(
        log.borrow().as_slice(),
        &[vec![DataGridSortKey::ascending("rank")]],
        "the controlled grid reports the proposal to the parent"
    );
    let snapshot = runtime.presentation().expect("snapshot");
    let rows: Vec<String> = snapshot
        .elements()
        .filter(|element| element.semantics().role() == Some(Role::Row))
        .filter_map(|element| element.label().map(str::to_owned))
        .collect();
    assert_eq!(
        rows,
        vec!["B", "C", "D", "A"],
        "without parent acceptance the store order is untouched"
    );
    assert_eq!(
        snapshot
            .find_label("Rank")
            .expect("header")
            .semantics()
            .sort_direction(),
        None,
        "the header does not claim a sort the parent did not accept"
    );
}

#[test]
fn an_accepted_controlled_sort_converges_in_the_same_turn() {
    let store = sorted_store();
    let (mut runtime, log) = mount_sort_probe(store.clone(), true);
    let rank = runtime
        .presentation()
        .expect("snapshot")
        .find_label("Rank")
        .expect("rank header")
        .id();
    runtime.click_node(rank).expect("click the rank header");
    assert_eq!(log.borrow().len(), 1);
    let snapshot = runtime.presentation().expect("snapshot");
    let rows: Vec<String> = snapshot
        .elements()
        .filter(|element| element.semantics().role() == Some(Role::Row))
        .filter_map(|element| element.label().map(str::to_owned))
        .collect();
    assert_eq!(
        rows,
        vec!["C", "A", "B", "D"],
        "the parent signal is the authority and the grid reorders"
    );
    assert_eq!(
        snapshot
            .find_label("Rank")
            .expect("header")
            .semantics()
            .sort_direction(),
        Some(zenui::presentation::SnapshotSortDirection::Ascending)
    );
    assert_eq!(
        store.keys(),
        vec![1_u64.into(), 3_u64.into(), 0_u64.into(), 2_u64.into()]
    );
}

#[component]
fn ControlledOrderProbe(
    store: Store<TableRow>,
    accept: bool,
    log: Rc<RefCell<Vec<Vec<String>>>>,
) -> MountResult<MountPlan> {
    let order = signal(Vec::<String>::new());
    let handler_log = Rc::clone(&log);
    view! {
        <DataGrid
            store={store}
            columns={columns()}
            selected={TableSelection::none()}
            label="Rankings"
            options={DataGridOptions::new()
                .order(order)
                .on_order_change(move |next: Vec<String>, _| {
                    handler_log.borrow_mut().push(next.clone());
                    if accept {
                        order.set(next);
                    }
                })}
            on_select={move |_keys: Vec<TableRowKey>, _| {}}
            on_row_activate={move |_key: TableRowKey| {}}
        />
    }
}

fn mount_order_probe(accept: bool) -> (Runtime, Rc<RefCell<Vec<Vec<String>>>>) {
    let store = sample_store(3);
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let log = Rc::clone(&log);
            move || view! { <ControlledOrderProbe store={store.clone()} accept={accept} log={log} /> }
        })
        .expect("mount the controlled order grid");
    (runtime, log)
}

fn column_index(runtime: &Runtime, label: &str) -> Option<u32> {
    runtime
        .presentation()
        .expect("snapshot")
        .find_label(label)
        .expect("header")
        .semantics()
        .column_index()
}

fn alt_arrow(runtime: &mut Runtime, label: &str, key: Key) {
    let target = runtime
        .presentation()
        .expect("snapshot")
        .find_label(label)
        .expect("header")
        .id();
    runtime.focus_node(target).expect("focus the header");
    runtime
        .dispatch_intent(Intent::keydown(
            target,
            key,
            Modifiers::new(false, false, true, false),
        ))
        .expect("alt+arrow reorders the column");
}

#[test]
fn a_controlled_order_waits_for_the_parent_before_it_moves_columns() {
    let (mut runtime, log) = mount_order_probe(false);
    alt_arrow(&mut runtime, "Team", Key::ArrowRight);
    assert_eq!(
        log.borrow().as_slice(),
        &[vec![
            String::from("name"),
            String::from("rank"),
            String::from("team")
        ]],
        "the controlled grid reports the proposed order"
    );
    assert_eq!(column_index(&runtime, "Team"), Some(1));
    assert_eq!(column_index(&runtime, "Rank"), Some(2));
}

#[test]
fn an_accepted_controlled_order_moves_the_columns() {
    let (mut runtime, log) = mount_order_probe(true);
    alt_arrow(&mut runtime, "Team", Key::ArrowRight);
    assert_eq!(log.borrow().len(), 1);
    assert_eq!(
        column_index(&runtime, "Team"),
        Some(2),
        "the parent signal is the authority and the column moved"
    );
    assert_eq!(column_index(&runtime, "Rank"), Some(1));
}

#[test]
fn rtl_horizontal_navigation_mirrors_the_arrow_keys() {
    let store = sample_store(6);
    let mut harness = mount_grid(
        store,
        TableSelection::none(),
        DataGridOptions::new().direction(Direction::Rtl),
    );
    let team = harness.element_id("Team 0");
    harness.runtime.focus_node(team).expect("focus Team 0");
    harness
        .runtime
        .keydown_node(team, Key::ArrowLeft)
        .expect("move left");
    let focused = harness.runtime.focused().expect("focused element");
    assert_eq!(
        focused.label.as_deref(),
        Some("60"),
        "ArrowLeft advances to the next logical column in RTL"
    );
    let rank = harness.element_id("60");
    harness
        .runtime
        .focus_node(rank)
        .expect("focus the rank cell");
    harness
        .runtime
        .keydown_node(rank, Key::ArrowRight)
        .expect("move right");
    let focused = harness.runtime.focused().expect("focused element");
    assert_eq!(
        focused.label.as_deref(),
        Some("Team 0"),
        "ArrowRight moves back towards the start in RTL"
    );
}

type WidthLog = Rc<RefCell<Vec<(String, zenui::style::Length)>>>;

#[component]
fn ControlledWidthProbe(
    store: Store<TableRow>,
    direction: Direction,
    log: WidthLog,
) -> MountResult<MountPlan> {
    let widths = signal(DataGridColumnWidths::new());
    view! {
        <DataGrid
            store={store}
            columns={columns()}
            selected={TableSelection::none()}
            label="Rankings"
            options={DataGridOptions::new()
                .direction(direction)
                .widths(widths)
                .on_width_change(move |column: &str, width: zenui::style::Length, _| {
                    log.borrow_mut().push((column.to_owned(), width));
                })}
            on_select={move |_keys: Vec<TableRowKey>, _| {}}
            on_row_activate={move |_key: TableRowKey| {}}
        />
    }
}

fn mount_width_probe(direction: Direction) -> (Runtime, WidthLog) {
    let store = sample_store(3);
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let log = Rc::clone(&log);
            move || view! { <ControlledWidthProbe store={store.clone()} direction={direction} log={log} /> }
        })
        .expect("mount the controlled width grid");
    (runtime, log)
}

fn ctrl_arrow(runtime: &mut Runtime, label: &str, key: Key) {
    let target = runtime
        .presentation()
        .expect("snapshot")
        .find_label(label)
        .expect("header")
        .id();
    runtime.focus_node(target).expect("focus the header");
    runtime
        .dispatch_intent(Intent::keydown(
            target,
            key,
            Modifiers::new(false, true, false, false),
        ))
        .expect("ctrl+arrow resizes");
}

#[test]
fn a_controlled_width_proposal_notifies_the_parent() {
    let (mut runtime, log) = mount_width_probe(Direction::Ltr);
    ctrl_arrow(&mut runtime, "Team", Key::ArrowRight);
    assert_eq!(
        log.borrow().last().cloned(),
        Some((String::from("team"), px(136.0))),
        "ctrl+right widens the column by one step in LTR"
    );
}

#[test]
fn rtl_keyboard_resize_uses_the_mirrored_step() {
    let (mut runtime, log) = mount_width_probe(Direction::Rtl);
    ctrl_arrow(&mut runtime, "Team", Key::ArrowRight);
    assert_eq!(
        log.borrow().last().cloned(),
        Some((String::from("team"), px(104.0))),
        "ctrl+right narrows the column in RTL because the visual start edge is on the right"
    );
}

#[test]
fn invalid_column_definitions_are_rejected() {
    for columns in [
        Vec::new(),
        vec![TableColumn::new("name", "Name")],
        vec![TableColumn::new("name", "Name").width(zenui::style::em(4.0))],
        vec![
            TableColumn::new("name", "Name").width(px(80.0)),
            TableColumn::new("name", "Other").width(px(80.0)),
        ],
        vec![
            TableColumn::new("name", "Name")
                .width(px(80.0))
                .min_width(px(120.0))
                .max_width(px(60.0)),
        ],
    ] {
        let store = sample_store(1);
        let mut runtime = Runtime::with_clock(FakeClock::new());
        let mounted = runtime.mount(move || {
            view! {
                <DataGrid
                    store={store}
                    columns={columns}
                    selected={TableSelection::none()}
                    label="Rankings"
                    options={DataGridOptions::new()}
                    on_select={move |_keys: Vec<TableRowKey>, _| {}}
                    on_row_activate={move |_key: TableRowKey| {}}
                />
            }
        });
        assert!(mounted.is_err(), "invalid columns fail at mount");
    }
}

#[test]
fn data_grid_callbacks_deliver_change_details_and_honour_cancel() {
    use std::cell::Cell;
    use zenui::ui::behavior::kernel::{ChangeDetails, ChangeReason, ChangeSource};

    type SortSeen = Rc<RefCell<Vec<(Vec<DataGridSortKey>, ChangeReason, ChangeSource)>>>;
    type WidthSeen = Rc<RefCell<Vec<(String, ChangeReason, ChangeSource)>>>;
    type OrderSeen = Rc<RefCell<Vec<(Vec<String>, ChangeReason, ChangeSource)>>>;
    type EditSeen = Rc<RefCell<Vec<(String, ChangeReason, ChangeSource)>>>;

    let sort_seen: SortSeen = Rc::new(RefCell::new(Vec::new()));
    let width_seen: WidthSeen = Rc::new(RefCell::new(Vec::new()));
    let order_seen: OrderSeen = Rc::new(RefCell::new(Vec::new()));
    let edit_seen: EditSeen = Rc::new(RefCell::new(Vec::new()));
    let cancel_sort = Rc::new(Cell::new(true));
    let cancel_order = Rc::new(Cell::new(true));
    let cancel_edit = Rc::new(Cell::new(true));

    let store = sorted_store();
    let options = DataGridOptions::new()
        .on_sort_change({
            let sort_seen = Rc::clone(&sort_seen);
            let cancel_sort = Rc::clone(&cancel_sort);
            move |keys: Vec<DataGridSortKey>, details: ChangeDetails| {
                sort_seen
                    .borrow_mut()
                    .push((keys, details.reason(), details.source()));
                if cancel_sort.get() {
                    details.cancel();
                }
            }
        })
        .on_width_change({
            let width_seen = Rc::clone(&width_seen);
            move |col: &str, _width: zenui::style::Length, details: ChangeDetails| {
                width_seen
                    .borrow_mut()
                    .push((col.to_owned(), details.reason(), details.source()));
            }
        })
        .on_order_change({
            let order_seen = Rc::clone(&order_seen);
            let cancel_order = Rc::clone(&cancel_order);
            move |order: Vec<String>, details: ChangeDetails| {
                order_seen
                    .borrow_mut()
                    .push((order, details.reason(), details.source()));
                if cancel_order.get() {
                    details.cancel();
                }
            }
        })
        .edit(DataGridEditMode::store({
            let edit_seen = Rc::clone(&edit_seen);
            let cancel_edit = Rc::clone(&cancel_edit);
            move |edit: DataGridCellEdit, details: ChangeDetails| {
                edit_seen.borrow_mut().push((
                    edit.value().to_owned(),
                    details.reason(),
                    details.source(),
                ));
                if cancel_edit.get() {
                    details.cancel();
                }
            }
        }));
    let mut harness = mount_grid(store.clone(), TableSelection::none(), options);
    let before_rows = row_labels(&harness);

    // 1. 排序取消：UIA/点击列头触发 ItemPress + Virtual（click_node 走无障碍调用），cancel() 保持原行序。
    let header = harness.element_id("Name");
    harness.runtime.click_node(header).expect("click sort");
    assert_eq!(
        row_labels(&harness),
        before_rows,
        "canceled sort keeps order"
    );
    assert_eq!(
        sort_seen.borrow().len(),
        1,
        "sort callback ran before commit"
    );
    assert_eq!(sort_seen.borrow()[0].1, ChangeReason::ItemPress);
    assert_eq!(sort_seen.borrow()[0].2, ChangeSource::Virtual);

    // 2. 键盘调整列宽：StepKey + Keyboard。
    ctrl_arrow(&mut harness.runtime, "Team", Key::ArrowRight);
    assert_eq!(
        *width_seen.borrow(),
        vec![(
            String::from("team"),
            ChangeReason::StepKey,
            ChangeSource::Keyboard
        )]
    );

    // 3. 键盘列重排取消：MoveKey + Keyboard，cancel() 保持原列序。
    let team_before = column_index(&harness.runtime, "Team");
    alt_arrow(&mut harness.runtime, "Team", Key::ArrowRight);
    assert_eq!(
        column_index(&harness.runtime, "Team"),
        team_before,
        "canceled reorder keeps column index"
    );
    assert_eq!(order_seen.borrow().len(), 1);
    assert_eq!(order_seen.borrow()[0].1, ChangeReason::MoveKey);
    assert_eq!(order_seen.borrow()[0].2, ChangeSource::Keyboard);

    // 4. 单元格编辑取消：Enter 提交触发 InputCommit + Keyboard，cancel() 不写回 Store。
    let cell = harness.element_id("y");
    harness.runtime.focus_node(cell).expect("focus cell");
    harness
        .runtime
        .keydown_node(cell, Key::Function(2))
        .expect("start edit");
    let editor = harness.element_id("Edit Team");
    harness.runtime.select_all_node(editor).expect("select all");
    harness
        .runtime
        .insert_text_node(editor, "Edited")
        .expect("type edit");
    harness
        .runtime
        .keydown_node(editor, Key::Enter)
        .expect("commit edit");
    assert_eq!(
        *edit_seen.borrow(),
        vec![(
            String::from("Edited"),
            ChangeReason::InputCommit,
            ChangeSource::Keyboard
        )]
    );
    assert!(
        harness.snapshot().find_label("Edited").is_none(),
        "canceled store edit must not overwrite the cell"
    );
}

#[test]
fn data_grid_editor_blur_commit_reports_keyboard_and_mouse_origin() {
    use zenui::ui::behavior::kernel::{ChangeDetails, ChangeReason, ChangeSource};

    type EditSeen = Rc<RefCell<Vec<(String, ChangeReason, ChangeSource)>>>;
    let edit_seen: EditSeen = Rc::new(RefCell::new(Vec::new()));
    let store = sorted_store();
    let options = DataGridOptions::new().edit(DataGridEditMode::store({
        let edit_seen = Rc::clone(&edit_seen);
        move |edit: DataGridCellEdit, details: ChangeDetails| {
            edit_seen.borrow_mut().push((
                edit.value().to_owned(),
                details.reason(),
                details.source(),
            ));
        }
    }));
    let mut harness = mount_grid(store, TableSelection::none(), options);

    // 1. F2 进入编辑，输入后按 Tab 失焦提交 -> InputCommit + Keyboard。
    let cell = harness.element_id("y");
    harness.runtime.focus_node(cell).expect("focus cell");
    harness
        .runtime
        .keydown_node(cell, Key::Function(2))
        .expect("start edit 1");
    let editor = harness.element_id("Edit Team");
    harness.runtime.select_all_node(editor).expect("select all");
    harness
        .runtime
        .insert_text_node(editor, "BlurTab")
        .expect("type tab edit");
    harness.runtime.focus_next().expect("tab away to commit");

    // 2. 再次进入编辑，鼠标按压列头失焦提交 -> InputCommit + Mouse。
    let cell2 = harness.element_id("BlurTab");
    harness.runtime.focus_node(cell2).expect("focus cell 2");
    harness
        .runtime
        .keydown_node(cell2, Key::Function(2))
        .expect("start edit 2");
    let editor2 = harness.element_id("Edit Team");
    harness
        .runtime
        .select_all_node(editor2)
        .expect("select all 2");
    harness
        .runtime
        .insert_text_node(editor2, "BlurMouse")
        .expect("type mouse edit");
    let header = harness.element_id("Name");
    harness
        .runtime
        .dispatch_intent(Intent::press_with_pointer(
            header,
            TextPressHint::default(),
            Modifiers::default(),
            Some(PointerType::Mouse),
        ))
        .expect("mouse press header to blur commit");

    assert_eq!(
        *edit_seen.borrow(),
        vec![
            (
                String::from("BlurTab"),
                ChangeReason::InputCommit,
                ChangeSource::Keyboard,
            ),
            (
                String::from("BlurMouse"),
                ChangeReason::InputCommit,
                ChangeSource::Mouse,
            ),
        ]
    );
}

#[test]
fn data_grid_canceled_cell_click_preserves_previous_active_column() {
    use std::cell::Cell;
    use zenui::ui::behavior::kernel::ChangeDetails;

    let store = sorted_store();
    let cancel_selection = Rc::new(Cell::new(false));
    let mut rt = Runtime::with_clock(FakeClock::new());
    rt.declare_windows({
        let store = store.clone();
        let cancel_selection = Rc::clone(&cancel_selection);
        move |catalog| {
            catalog.window(WindowSpec::new("main").primary(), move |_| {
                let store = store.clone();
                let cancel_selection = Rc::clone(&cancel_selection);
                view! {
                    <DataGrid
                        store={store}
                        columns={columns()}
                        selected={TableSelection::none()}
                        label="CancelColumnGrid"
                        options={DataGridOptions::new()}
                        on_select={move |_keys: Vec<TableRowKey>, details: ChangeDetails| {
                            if cancel_selection.get() {
                                details.cancel();
                            }
                        }}
                        on_row_activate={move |_key: TableRowKey| {}}
                    />
                }
            })?;
            Ok(())
        }
    })
    .expect("declare cancel column grid window");
    let window = rt.show("main").expect("show grid window");

    let cell_id = |rt: &Runtime, win, label: &str| {
        rt.presentation_of(win)
            .expect("snapshot")
            .elements()
            .find(|el| {
                matches!(el.semantics().role(), Some(Role::Cell | Role::RowHeader))
                    && el.label() == Some(label)
            })
            .unwrap_or_else(|| panic!("cell `{label}`"))
            .id()
    };

    // 1. 先点击第一行第 1 列（"B" / Name 列）建立活动列 `name`。
    let name_b_cell = cell_id(&rt, window, "B");
    rt.click_node(name_b_cell).expect("click B cell");
    assert_eq!(
        rt.presentation_of(window).expect("snapshot").focus(),
        Some(name_b_cell)
    );

    // 2. 开启选择取消并点击第二行第 2 列（"x" / Team 列）：取消后活动列必须保持在 `name`，
    //    随后按 ArrowDown 聚焦的应仍是 Name 列（"C"）而非被污染的 Team 列（"x"）。
    cancel_selection.set(true);
    let team_x_cell = cell_id(&rt, window, "x");
    rt.click_node(team_x_cell)
        .expect("canceled click on Team cell");

    cancel_selection.set(false);
    rt.keydown_node(name_b_cell, Key::ArrowDown)
        .expect("arrow down after canceled click");
    let focused_label = rt
        .presentation_of(window)
        .expect("snapshot")
        .focus()
        .and_then(|id| {
            rt.presentation_of(window)
                .expect("snapshot")
                .node(id)
                .and_then(|node| node.label().map(str::to_owned))
        });
    assert_eq!(
        focused_label.as_deref(),
        Some("C"),
        "canceled cell click must restore previous active_column instead of keeping the clicked column"
    );

    // 3. 受控选择模式：在 `on_select` 取消另一列单元格点击时同样不提前改写 `active_column`。
    let store2 = sorted_store();
    let cancel2 = Rc::new(Cell::new(false));
    let mut rt2 = Runtime::with_clock(FakeClock::new());
    rt2.declare_windows({
        let store = store2.clone();
        let cancel2 = Rc::clone(&cancel2);
        move |catalog| {
            catalog.window(WindowSpec::new("main").primary(), move |_| {
                let store = store.clone();
                let cancel2 = Rc::clone(&cancel2);
                let sel_sig = signal(Vec::<TableRowKey>::new());
                view! {
                    <DataGrid
                        store={store}
                        columns={columns()}
                        selected={sel_sig}
                        label="ControlledCancelColumnGrid"
                        options={DataGridOptions::new()}
                        on_select={move |keys: Vec<TableRowKey>, details: ChangeDetails| {
                            if cancel2.get() {
                                details.cancel();
                            } else {
                                sel_sig.set(keys);
                            }
                        }}
                        on_row_activate={move |_key: TableRowKey| {}}
                    />
                }
            })?;
            Ok(())
        }
    })
    .expect("declare controlled cancel column grid");
    let win2 = rt2.show("main").expect("show controlled grid");
    let b2 = cell_id(&rt2, win2, "B");
    rt2.click_node(b2).expect("select B");
    cancel2.set(true);
    let x2 = cell_id(&rt2, win2, "x");
    rt2.click_node(x2).expect("canceled click x");
    cancel2.set(false);
    rt2.keydown_node(b2, Key::ArrowDown)
        .expect("arrow down in controlled grid");
    let focused2 = rt2
        .presentation_of(win2)
        .expect("snapshot")
        .focus()
        .and_then(|id| {
            rt2.presentation_of(win2)
                .expect("snapshot")
                .node(id)
                .and_then(|node| node.label().map(str::to_owned))
        });
    assert_eq!(
        focused2.as_deref(),
        Some("C"),
        "controlled canceled cell click must keep previous active_column aligned"
    );
}
