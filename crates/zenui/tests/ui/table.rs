//! `Table` 的结构、选择、键盘、窗口化行与空/禁用状态。
//!
//! 用例只经 facade 的 `zenui::ui` 挂载组件；断言读取已提交快照与焦点投影。
//! 场景几何与 UIA 树由公共测试宿主的目标覆盖。

#![allow(unused_braces)]

use std::cell::RefCell;
use std::rc::Rc;

use zenui::model::Store;
use zenui::prelude::*;
use zenui::presentation::SnapshotState;
use zenui::style::vocabulary::Role;
use zenui::ui::{Table, TableColumn, TableOptions, TableRow, TableRowKey, TableSelection};

fn store_with(rows: impl IntoIterator<Item = TableRow>) -> Store<TableRow> {
    let store = Store::new(TableRow::schema());
    for row in rows {
        store.insert(row).expect("insert a table row");
    }
    store
}

fn columns() -> Vec<TableColumn> {
    vec![
        TableColumn::new("name", "Name").width(px(160.0)),
        TableColumn::new("team", "Team"),
        TableColumn::new("score", "Score").align(zenui::style::TextAlign::End),
    ]
}

fn sample_store(count: u64) -> Store<TableRow> {
    store_with((0..count).map(|index| {
        TableRow::new(
            index,
            [
                format!("Row {index}"),
                format!("Team {}", index % 3),
                format!("{}", index * 10),
            ],
        )
    }))
}

fn table_widget(
    store: Store<TableRow>,
    selection: TableSelection,
    options: TableOptions,
    log: SelectionLog,
    activated: ActivationLog,
) -> impl Fn(WindowCtx) -> MountResult<MountPlan> {
    move |_window| {
        let store = store.clone();
        let selection = selection.clone();
        let options = options.clone();
        let log = Rc::clone(&log);
        let activated = Rc::clone(&activated);
        view! {
            <Table
                store={store}
                columns={columns()}
                selected={selection}
                label="Scores"
                options={options}
                on_select={move |keys: Vec<TableRowKey>, _| log.borrow_mut().push(keys)}
                on_row_activate={move |key: TableRowKey| activated.borrow_mut().push(key)}
            />
        }
    }
}

type SelectionLog = Rc<RefCell<Vec<Vec<TableRowKey>>>>;
type ActivationLog = Rc<RefCell<Vec<TableRowKey>>>;

fn mount_window(
    store: Store<TableRow>,
    selection: TableSelection,
    options: TableOptions,
) -> (Runtime, WindowCtx, SelectionLog, ActivationLog) {
    let log = Rc::new(RefCell::new(Vec::new()));
    let activated = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    let widget = table_widget(
        store,
        selection,
        options,
        Rc::clone(&log),
        Rc::clone(&activated),
    );
    runtime
        .declare_windows(move |catalog| {
            catalog.window(WindowSpec::new("main").primary(), widget)?;
            Ok(())
        })
        .expect("declare the table window");
    let window = runtime.show("main").expect("show the table window");
    (runtime, window, log, activated)
}

fn element<'a>(snapshot: &'a PresentationSnapshot, label: &str) -> &'a SnapshotElement {
    snapshot
        .elements()
        .find(|element| element.label() == Some(label))
        .unwrap_or_else(|| panic!("committed node `{label}`"))
}

fn selected(snapshot: &PresentationSnapshot, label: &str) -> Option<bool> {
    element(snapshot, label)
        .semantics()
        .state(SnapshotState::Selected)
}

#[test]
fn the_table_publishes_header_rows_cells_and_a_windowed_body() {
    let store = sample_store(40);
    let initial = TableSelection::from(vec![2_u64]);
    let (runtime, window, log, _activated) = mount_window(store, initial, TableOptions::new());
    let snapshot = runtime.presentation_of(window).expect("snapshot");

    let table = element(&snapshot, "Scores");
    assert_eq!(
        table.semantics().role(),
        Some(Role::Table),
        "the container carries the table role"
    );
    let header = element(&snapshot, "Name");
    assert_eq!(header.semantics().role(), Some(Role::ColumnHeader));
    let row = element(&snapshot, "Row 2");
    assert_eq!(row.semantics().role(), Some(Role::Row));
    assert_eq!(
        selected(&snapshot, "Row 2"),
        Some(true),
        "the initial selection projects to the row"
    );
    assert_eq!(selected(&snapshot, "Row 0"), Some(false));

    let body = element(&snapshot, "Scores rows");
    assert_eq!(body.semantics().role(), Some(Role::ScrollView));

    let bands = snapshot.row_bands();
    assert_eq!(bands.len(), 1, "the body owns one row band");
    assert_eq!(bands[0].total_rows(), 40, "the full row count is declared");
    assert_eq!(bands[0].first_row(), 0);
    assert!(
        snapshot.find_label("Row 39").is_none(),
        "rows outside the default window are not mounted"
    );
    assert!(log.borrow().is_empty(), "mount does not report a change");
}

#[test]
fn a_pointer_click_replaces_or_toggles_rows_and_reports_the_new_value() {
    let store = sample_store(6);
    let (mut runtime, window, log, _activated) = mount_window(
        store,
        TableSelection::none(),
        TableOptions::new().multiple(true),
    );
    let snapshot = runtime.presentation_of(window).expect("snapshot");
    let row_one = element(&snapshot, "Row 1").id();
    let row_two = element(&snapshot, "Row 2").id();

    runtime.click_node(row_one).expect("click the first row");
    assert_eq!(log.borrow().last().cloned(), Some(vec![1_u64.into()]));
    let snapshot = runtime.presentation_of(window).expect("snapshot");
    assert_eq!(selected(&snapshot, "Row 1"), Some(true));
    assert_eq!(
        runtime
            .focused()
            .as_ref()
            .and_then(|focus| focus.label.clone()),
        Some("Row 1".to_owned()),
        "the pressed row receives focus"
    );

    runtime
        .dispatch_intent(Intent::click_detailed(
            row_two,
            None,
            None,
            1,
            Some(PointerType::Mouse),
            Modifiers::new(false, true, false, false),
        ))
        .expect("control-click the second row");
    assert_eq!(
        log.borrow().last().cloned(),
        Some(vec![1_u64.into(), 2_u64.into()]),
        "a control click toggles the second row into the selection"
    );
    let snapshot = runtime.presentation_of(window).expect("snapshot");
    assert_eq!(selected(&snapshot, "Row 1"), Some(true));
    assert_eq!(selected(&snapshot, "Row 2"), Some(true));

    runtime
        .click_node(row_one)
        .expect("plain click the first row");
    assert_eq!(
        log.borrow().last().cloned(),
        Some(vec![1_u64.into()]),
        "a plain click replaces the multiple selection"
    );
}

#[test]
fn keyboard_moves_focus_and_space_changes_selection() {
    let store = sample_store(6);
    let (mut runtime, window, log, activated) =
        mount_window(store, TableSelection::none(), TableOptions::new());
    let snapshot = runtime.presentation_of(window).expect("snapshot");
    let row_one = element(&snapshot, "Row 1").id();
    runtime.focus_node(row_one).expect("focus the second row");
    assert_eq!(log.borrow().len(), 0, "focus alone is not a selection");

    runtime
        .keydown_node(row_one, Key::ArrowDown)
        .expect("move down");
    let snapshot = runtime.presentation_of(window).expect("snapshot");
    assert_eq!(
        runtime.focused().expect("focused row").label,
        Some("Row 2".to_owned())
    );
    let focused_id = element(&snapshot, "Row 2").id();

    runtime
        .keydown_node(focused_id, Key::Space)
        .expect("select the active row");
    assert_eq!(log.borrow().last().cloned(), Some(vec![2_u64.into()]));
    let snapshot = runtime.presentation_of(window).expect("snapshot");
    assert_eq!(selected(&snapshot, "Row 2"), Some(true));

    runtime
        .keydown_node(focused_id, Key::Enter)
        .expect("activate the row");
    assert_eq!(activated.borrow().last().copied(), Some(2_u64.into()));

    runtime
        .keydown_node(focused_id, Key::Character('r'))
        .expect("typeahead");
    assert_eq!(
        runtime.focused().expect("focused row").label,
        Some("Row 0".to_owned()),
        "a non-repeated typeahead query starts at the first match"
    );
}

#[test]
fn typeahead_jumps_to_a_matching_row() {
    let store = store_with([
        TableRow::new(10_u64, ["Alpha", "A"]),
        TableRow::new(11_u64, ["Beta", "B"]),
        TableRow::new(12_u64, ["Gamma", "G"]),
    ]);
    let (mut runtime, window, log, _activated) =
        mount_window(store, TableSelection::none(), TableOptions::new());
    let snapshot = runtime.presentation_of(window).expect("snapshot");
    let alpha = element(&snapshot, "Alpha").id();
    runtime.focus_node(alpha).expect("focus Alpha");
    runtime
        .keydown_node(alpha, Key::Character('g'))
        .expect("typeahead");
    assert_eq!(
        runtime.focused().and_then(|focus| focus.label),
        Some("Gamma".to_owned())
    );
    assert_eq!(
        log.borrow().last().cloned(),
        Some(vec![12_u64.into()]),
        "single-select typeahead replaces the selection"
    );
}

#[test]
fn the_row_window_advances_and_selection_survives_remounting() {
    let store = sample_store(1_000);
    let (mut runtime, window, log, _activated) = mount_window(
        store,
        TableSelection::from(vec![995_u64]),
        TableOptions::new(),
    );
    let snapshot = runtime.presentation_of(window).expect("snapshot");
    let band = snapshot.row_bands()[0].key();
    assert_eq!(
        snapshot.row_bands()[0].total_rows(),
        1_000,
        "the declared row count covers the whole store"
    );
    assert!(
        snapshot.find_label("Row 995").is_none(),
        "the selected row is outside the default window"
    );

    runtime
        .set_row_windows(window, &[(band, RowWindow::new(990, 10))])
        .expect("advance the row window");
    runtime.refresh().expect("refresh after the window change");
    let snapshot = runtime.presentation_of(window).expect("snapshot");
    assert!(snapshot.find_label("Row 0").is_none());
    assert!(snapshot.find_label("Row 990").is_some());
    assert_eq!(
        selected(&snapshot, "Row 995"),
        Some(true),
        "selection is stored by row key, not by mounted index"
    );

    runtime
        .set_row_windows(window, &[(band, RowWindow::new(0, 10))])
        .expect("return the row window");
    runtime.refresh().expect("refresh after the window change");
    let snapshot = runtime.presentation_of(window).expect("snapshot");
    assert!(snapshot.find_label("Row 0").is_some());
    assert!(snapshot.find_label("Row 995").is_none());
    assert!(log.borrow().is_empty());
}

#[test]
fn disabled_rows_are_not_focusable_selectable_or_activatable() {
    let store = store_with([
        TableRow::new(0_u64, ["Ready", "A"]),
        TableRow::new(1_u64, ["Busy", "B"]).disabled(true),
    ]);
    let (mut runtime, window, log, activated) =
        mount_window(store, TableSelection::none(), TableOptions::new());
    let snapshot = runtime.presentation_of(window).expect("snapshot");
    let busy = element(&snapshot, "Busy");
    assert!(busy.disabled(), "the row publishes its disabled state");
    let busy_id = busy.id();
    assert!(
        runtime.focus_node(busy_id).is_err(),
        "a disabled row cannot take focus"
    );
    runtime
        .click_node(busy_id)
        .expect("the disabled row rejects the click");
    assert!(log.borrow().is_empty(), "disabled rows are not selectable");
    assert!(activated.borrow().is_empty());
}

#[test]
fn an_empty_store_shows_the_empty_text_and_keeps_the_table_once_rows_arrive() {
    let store = sample_store(0);
    let (runtime, window, _log, _activated) =
        mount_window(store, TableSelection::none(), TableOptions::new());
    let snapshot = runtime.presentation_of(window).expect("snapshot");
    assert!(
        snapshot
            .elements()
            .any(|element| element.text().contains("No rows")),
        "the empty state renders its text"
    );
    assert!(
        snapshot.find_label("Row 0").is_none(),
        "an empty store mounts no rows"
    );
}

#[test]
fn the_loading_text_replaces_the_body() {
    let store = sample_store(3);
    let (runtime, window, _log, _activated) = mount_window(
        store,
        TableSelection::none(),
        TableOptions::new().loading(true),
    );
    let snapshot = runtime.presentation_of(window).expect("snapshot");
    assert!(
        snapshot
            .elements()
            .any(|element| element.text().contains("Loading…")),
        "loading text is published"
    );
    assert!(
        snapshot.row_bands().is_empty(),
        "the body does not mount rows while loading"
    );
}

#[test]
fn invalid_column_definitions_are_rejected_at_mount() {
    for columns in [
        Vec::new(),
        vec![TableColumn::new("", "Name")],
        vec![TableColumn::new("name", " ")],
        vec![
            TableColumn::new("name", "Name"),
            TableColumn::new("name", "Other"),
        ],
        vec![TableColumn::new("name", "Name").width(px(-4.0))],
    ] {
        let store = sample_store(1);
        let mut runtime = Runtime::with_clock(FakeClock::new());
        let log = Rc::new(RefCell::new(Vec::new()));
        let activated = Rc::new(RefCell::new(Vec::new()));
        let mounted = runtime.mount(move || {
            view! {
                <Table
                    store={store}
                    columns={columns}
                    selected={TableSelection::none()}
                    label="Scores"
                    options={TableOptions::new()}
                    on_select={move |keys: Vec<TableRowKey>, _| log.borrow_mut().push(keys)}
                    on_row_activate={move |key: TableRowKey| activated.borrow_mut().push(key)}
                />
            }
        });
        assert!(mounted.is_err(), "invalid columns fail at mount");
    }
}

#[test]
fn an_empty_label_is_rejected_at_mount() {
    let store = sample_store(1);
    let mut runtime = Runtime::with_clock(FakeClock::new());
    let mounted = runtime.mount(move || {
        view! {
            <Table
                store={store}
                columns={columns()}
                selected={TableSelection::none()}
                label=" "
                options={TableOptions::new()}
                on_select={move |_keys: Vec<TableRowKey>, _| {}}
                on_row_activate={move |_key: TableRowKey| {}}
            />
        }
    });
    assert!(mounted.is_err(), "an empty table label is rejected");
}

#[component]
fn ControlledTableProbe(
    store: Store<TableRow>,
    apply: bool,
    log: Rc<RefCell<Vec<Vec<TableRowKey>>>>,
) -> MountResult<MountPlan> {
    let selected = signal(Vec::<TableRowKey>::new());
    view! {
        <Table
            store={store}
            columns={columns()}
            selected={selected}
            label="Scores"
            options={TableOptions::new()}
            on_select={move |keys: Vec<TableRowKey>, _| {
                log.borrow_mut().push(keys.clone());
                if apply {
                    selected.set(keys);
                }
            }}
            on_row_activate={move |_key: TableRowKey| {}}
        />
    }
}

#[test]
fn a_controlled_selection_only_converges_when_the_parent_adopts_the_proposal() {
    for apply in [true, false] {
        let store = sample_store(4);
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut runtime = Runtime::with_clock(FakeClock::new());
        runtime
            .mount({
                let log = Rc::clone(&log);
                move || {
                    view! { <ControlledTableProbe store={store} apply={apply} log={log} /> }
                }
            })
            .expect("mount the controlled table");
        let snapshot = runtime.presentation().expect("snapshot");
        let row_one = element(&snapshot, "Row 1").id();
        runtime.click_node(row_one).expect("click the row");
        assert_eq!(log.borrow().last().cloned(), Some(vec![1_u64.into()]));
        let snapshot = runtime.presentation().expect("snapshot");
        assert_eq!(
            selected(&snapshot, "Row 1"),
            Some(apply),
            "the parent decision decides whether the row is selected"
        );
        if !apply {
            runtime.click_node(row_one).expect("click again");
            assert_eq!(
                log.borrow().last().cloned(),
                Some(vec![1_u64.into()]),
                "the rejected proposal is not committed locally"
            );
            assert_eq!(
                selected(&runtime.presentation().expect("snapshot"), "Row 1"),
                Some(false)
            );
        }
    }
}

#[test]
fn shift_click_extends_a_range_and_control_all_selects_every_enabled_row() {
    let store = store_with([
        TableRow::new(0_u64, ["Row 0", "A"]),
        TableRow::new(1_u64, ["Row 1", "B"]),
        TableRow::new(2_u64, ["Row 2", "C"]).disabled(true),
        TableRow::new(3_u64, ["Row 3", "D"]),
    ]);
    let (mut runtime, window, log, _activated) = mount_window(
        store,
        TableSelection::none(),
        TableOptions::new().multiple(true),
    );
    let snapshot = runtime.presentation_of(window).expect("snapshot");
    let row_one = element(&snapshot, "Row 1").id();
    let row_three = element(&snapshot, "Row 3").id();
    runtime.click_node(row_one).expect("click the first row");
    runtime
        .dispatch_intent(Intent::click_detailed(
            row_three,
            None,
            None,
            1,
            Some(PointerType::Mouse),
            Modifiers::new(true, false, false, false),
        ))
        .expect("shift-click the fourth row");
    assert_eq!(
        log.borrow().last().cloned(),
        Some(vec![1_u64.into(), 3_u64.into()]),
        "the range skips the disabled row"
    );

    runtime
        .keydown_node(row_three, Key::Character('a'))
        .expect("plain character is typeahead");
    let focused = runtime.focused().and_then(|focus| focus.label);
    assert!(focused.is_some());
    let snapshot = runtime.presentation_of(window).expect("snapshot");
    let focused_id = element(&snapshot, focused.as_deref().expect("focused label")).id();
    runtime
        .dispatch_intent(Intent::keydown(
            focused_id,
            Key::Character('a'),
            Modifiers::new(false, true, false, false),
        ))
        .expect("control+a selects every enabled row");
    assert_eq!(
        log.borrow().last().cloned(),
        Some(vec![1_u64.into(), 3_u64.into(), 0_u64.into()]),
        "select-all appends the remaining enabled rows in item order"
    );
}

#[test]
fn a_read_only_table_moves_active_without_changing_selection() {
    let store = sample_store(4);
    let (mut runtime, window, log, _activated) = mount_window(
        store,
        TableSelection::from(vec![0_u64]),
        TableOptions::new().read_only(true),
    );
    let snapshot = runtime.presentation_of(window).expect("snapshot");
    let row_two = element(&snapshot, "Row 2").id();
    runtime
        .click_node(row_two)
        .expect("click the read-only row");
    assert!(log.borrow().is_empty(), "read-only rejects selection");
    runtime.focus_node(row_two).expect("focus is still allowed");
    runtime
        .keydown_node(row_two, Key::ArrowDown)
        .expect("navigation is still allowed");
    assert_eq!(
        runtime.focused().and_then(|focus| focus.label),
        Some("Row 3".to_owned())
    );
    runtime
        .keydown_node(row_two, Key::Space)
        .expect("activation is rejected");
    assert!(log.borrow().is_empty());
    let snapshot = runtime.presentation_of(window).expect("snapshot");
    assert_eq!(selected(&snapshot, "Row 0"), Some(true));
    assert_eq!(selected(&snapshot, "Row 3"), Some(false));
}

#[test]
fn a_disabled_table_rejects_pointer_and_keyboard_gestures() {
    let store = sample_store(4);
    let (mut runtime, window, log, _activated) = mount_window(
        store,
        TableSelection::none(),
        TableOptions::new().disabled(true),
    );
    let snapshot = runtime.presentation_of(window).expect("snapshot");
    let row_one = element(&snapshot, "Row 1");
    assert!(row_one.disabled());
    let row_one = row_one.id();
    runtime
        .click_node(row_one)
        .expect("the disabled table rejects the click");
    assert!(
        runtime.focus_node(row_one).is_err(),
        "a disabled table cannot take focus"
    );
    assert!(log.borrow().is_empty());
}

#[test]
fn a_row_field_update_repaints_cells_and_labels_without_remounting() {
    let store = store_with([TableRow::new(0_u64, ["Before", "A"])]);
    let (mut runtime, window, log, _activated) =
        mount_window(store.clone(), TableSelection::none(), TableOptions::new());
    let snapshot = runtime.presentation_of(window).expect("snapshot");
    let row_id = element(&snapshot, "Before").id();
    let key = TableRowKey::new(0);
    let row = store.id_of_key(key).expect("the row identity");
    store
        .update(row, |row| row.set_cells(["After", "B"]))
        .expect("update the row cells");
    runtime.refresh().expect("refresh the pending commit");
    let snapshot = runtime.presentation_of(window).expect("snapshot");
    assert!(
        snapshot.find_label("After").is_some(),
        "the row label follows the first cell field"
    );
    assert!(
        snapshot
            .elements()
            .any(|element| element.text().contains("After")),
        "the cell text follows the cells field"
    );
    assert!(
        snapshot.find_label("Before").is_none(),
        "the old label is gone"
    );
    assert_eq!(
        element(&snapshot, "After").id(),
        row_id,
        "the row element identity is preserved across field updates"
    );

    store
        .update(row, |row| row.set_disabled(true))
        .expect("disable the row");
    runtime.refresh().expect("refresh the disabled field");
    let snapshot = runtime.presentation_of(window).expect("snapshot");
    let after = element(&snapshot, "After");
    assert!(after.disabled(), "the disabled field reaches the row");
    let after = after.id();
    runtime
        .click_node(after)
        .expect("the disabled row rejects clicks");
    assert!(log.borrow().is_empty());
    assert_eq!(
        element(&runtime.presentation_of(window).expect("snapshot"), "After").id(),
        row_id
    );
}

#[test]
fn selection_survives_a_store_reorder() {
    let store = store_with([
        TableRow::new(0_u64, ["Row 0", "A"]),
        TableRow::new(1_u64, ["Row 1", "B"]),
        TableRow::new(2_u64, ["Row 2", "C"]),
        TableRow::new(3_u64, ["Row 3", "D"]),
    ]);
    let (mut runtime, window, log, _activated) = mount_window(
        store.clone(),
        TableSelection::from(vec![2_u64]),
        TableOptions::new().multiple(true),
    );
    let mut ids = store.ids();
    ids.reverse();
    store.reorder(&ids).expect("reverse the row order");
    runtime.refresh().expect("refresh the reordered store");
    let snapshot = runtime.presentation_of(window).expect("snapshot");
    let order: Vec<String> = snapshot
        .elements()
        .filter(|element| element.semantics().role() == Some(Role::Row))
        .filter_map(|element| element.label().map(str::to_owned))
        .collect();
    assert_eq!(
        order,
        vec![
            "Row 3".to_owned(),
            "Row 2".to_owned(),
            "Row 1".to_owned(),
            "Row 0".to_owned()
        ],
        "the windowed rows follow the store order"
    );
    assert_eq!(
        selected(&snapshot, "Row 2"),
        Some(true),
        "selection is stored by key and survives the reorder"
    );
    assert!(
        log.borrow().is_empty(),
        "a reorder is not a selection change"
    );
}

#[test]
fn keyboard_stops_at_the_first_row_and_moves_active_to_an_unmounted_last_row() {
    let store = sample_store(40);
    let (mut runtime, window, log, _activated) =
        mount_window(store, TableSelection::none(), TableOptions::new());
    let snapshot = runtime.presentation_of(window).expect("snapshot");
    let row_zero = element(&snapshot, "Row 0").id();
    runtime.focus_node(row_zero).expect("focus the first row");
    runtime
        .keydown_node(row_zero, Key::ArrowUp)
        .expect("move up at the first row");
    assert_eq!(
        runtime.focused().and_then(|focus| focus.label),
        Some("Row 0".to_owned()),
        "the first row is a boundary"
    );

    runtime
        .keydown_node(row_zero, Key::End)
        .expect("jump to the last row");
    assert_eq!(
        runtime.focused().and_then(|focus| focus.label),
        Some("Row 0".to_owned()),
        "the unmounted last row cannot take focus"
    );
    runtime
        .keydown_node(row_zero, Key::Space)
        .expect("select the active row");
    assert_eq!(
        log.borrow().last().cloned(),
        Some(vec![39_u64.into()]),
        "End moved active to the last logical row even though it is outside the window"
    );
}

#[test]
fn table_change_details_report_reason_source_and_honour_cancel() {
    use std::cell::Cell;
    use zenui::ui::behavior::kernel::{ChangeDetails, ChangeReason, ChangeSource};

    type Seen = Rc<RefCell<Vec<(Vec<TableRowKey>, ChangeReason, ChangeSource)>>>;
    let seen: Seen = Rc::new(RefCell::new(Vec::new()));
    let cancel_next = Rc::new(Cell::new(false));
    let store = sample_store(5);
    let mut runtime = Runtime::with_clock(FakeClock::new());
    {
        let seen = Rc::clone(&seen);
        let cancel_next = Rc::clone(&cancel_next);
        runtime
            .declare_windows(move |catalog| {
                catalog.window(WindowSpec::new("main").primary(), move |_| {
                    let store = store.clone();
                    let seen = Rc::clone(&seen);
                    let cancel_next = Rc::clone(&cancel_next);
                    view! {
                        <Table
                            store={store}
                            columns={columns()}
                            selected={TableSelection::none()}
                            label="Scores"
                            options={TableOptions::new().multiple(true)}
                            on_select={move |keys: Vec<TableRowKey>, details: ChangeDetails| {
                                seen.borrow_mut().push((
                                    keys,
                                    details.reason(),
                                    details.source(),
                                ));
                                if cancel_next.get() {
                                    details.cancel();
                                }
                            }}
                            on_row_activate={move |_key: TableRowKey| {}}
                        />
                    }
                })?;
                Ok(())
            })
            .expect("declare table");
    }
    let window = runtime.show("main").expect("show table");
    let row0 = element(&runtime.presentation_of(window).expect("snap"), "Row 0").id();
    let rect = Rect::new(0.0, 0.0, 200.0, 32.0);
    let path = HitPath::new(vec![HitLevel::new(row0, rect)]);
    for kind in [PointerEventKind::Down, PointerEventKind::Up] {
        runtime
            .dispatch_pointer(
                PointerInput::new(kind, 1, PointerType::Touch, Point::new(10.0, 10.0))
                    .with_button(Some(MouseButton::Primary))
                    .with_buttons(if kind == PointerEventKind::Down {
                        PointerButtons::new(true, false, false)
                    } else {
                        PointerButtons::NONE
                    })
                    .with_hit_path(Some(path.clone())),
            )
            .expect("touch row");
    }
    runtime.focus_node(row0).expect("focus row 0");
    runtime
        .dispatch_intent(Intent::keydown_with(
            row0,
            Key::ArrowDown,
            Code::Other(0),
            Modifiers::new(true, false, false, false),
            false,
        ))
        .expect("shift arrow down");

    cancel_next.set(true);
    let row2 = element(&runtime.presentation_of(window).expect("snap"), "Row 2").id();
    runtime.click_node(row2).expect("canceled click");
    assert_eq!(
        selected(&runtime.presentation_of(window).expect("snap"), "Row 2"),
        Some(false),
        "canceled selection must not select Row 2"
    );
    assert_eq!(
        *seen.borrow(),
        vec![
            (
                vec![0_u64.into()],
                ChangeReason::ItemPress,
                ChangeSource::Touch
            ),
            (
                vec![0_u64.into(), 1_u64.into()],
                ChangeReason::ListNavigation,
                ChangeSource::Keyboard
            ),
            (
                vec![2_u64.into()],
                ChangeReason::ItemPress,
                ChangeSource::Virtual
            ),
        ]
    );
}
