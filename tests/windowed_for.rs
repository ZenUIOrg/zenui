#![allow(unused_braces)]

use zenui::RuntimeDiagnostic;
use zenui::model::{FieldDef, FieldId, SchemaBuilder};
use zenui::prelude::*;

/// 一个窗口化列表夹具：固定 20 点行高的 `For`，每行一个带标签按钮。
///
/// 行集通过 Seed / Swap / Reverse 按钮在事件阶段修改；测试只通过公开的
/// runtime/窗口接口观察挂载窗口、Node 身份与焦点。
#[component]
fn WindowedList(store: Store) -> MountResult<MountPlan> {
    let rows = memo(move || store.rows(Filter::All));
    let seed = move || {
        let mut transaction = Transaction::new();
        for index in 0..100 {
            transaction = transaction.write(store.insert(format!("r{index}")));
        }
        let _ = transaction.finish();
    };
    let swap = move || {
        let mut ids: Vec<TodoId> = store.keys(Filter::All);
        if ids.len() >= 2 {
            ids.swap(0, 1);
            let _ = Transaction::new().write(store.reorder(&ids)).finish();
        }
    };
    let reverse = move || {
        let ids: Vec<TodoId> = store.keys(Filter::All);
        let reversed: Vec<TodoId> = ids.into_iter().rev().collect();
        let _ = Transaction::new().write(store.reorder(&reversed)).finish();
    };

    view! {
        <view role="main">
            <text aria:label="Header">"windowed"</text>
            <button aria:label="Seed" on:click={move || seed()}>"Seed"</button>
            <button aria:label="Swap" on:click={move || swap()}>"Swap"</button>
            <button aria:label="Reverse" on:click={move || reverse()}>"Reverse"</button>
            <view class="gap-0">
                <For each={rows} store={store} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                    {move |row: RowView<TodoRow>| {
                        let id = row.key();
                        let title = store.title(id).read_once()?;
                        let label = format!("Row {title}");
                        view! {
                            <view style:height={once(px(20.0))}>
                                <button aria:label={once(label)}>"row"</button>
                            </view>
                        }
                    }}
                </For>
            </view>
        </view>
    }
}

fn fixture() -> (Runtime, WindowCtx) {
    let mut app = Runtime::new();
    let store = app.setup(Store::new).expect("application setup");
    app.declare_windows(move |catalog| {
        catalog.window(
            WindowSpec::new("main").primary().sized(900, 700),
            move |_| {
                view! { <WindowedList store={store} /> }
            },
        )
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");
    app.click_label("Seed").expect("seed one hundred rows");
    (app, window)
}

fn band(app: &Runtime, window: WindowCtx) -> SnapshotRowBand {
    app.presentation_of(window)
        .expect("window snapshot")
        .row_bands()[0]
}

fn label_order(app: &Runtime, window: WindowCtx, wanted: &[&str]) -> Vec<String> {
    app.presentation_of(window)
        .expect("window snapshot")
        .elements()
        .filter_map(SnapshotElement::label)
        .filter(|label| wanted.contains(label))
        .map(str::to_owned)
        .collect()
}

#[component]
fn NonWindowedList() -> MountResult<MountPlan> {
    let store = Store::new();
    let rows = memo(move || store.rows(Filter::All));
    view! {
        <view>
            <button aria:label="Seed" on:click={move || -> Result<(), WriteError> {
                let mut transaction = Transaction::new();
                for index in 0..1_001 {
                    transaction = transaction.write(store.insert(format!("r{index}")));
                }
                transaction.finish()
            }}>"Seed"</button>
            <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                {move |row: RowView<TodoRow>| view! {
                    <text>{once(format!("Row {}", row.key().raw()))}</text>
                }}
            </For>
        </view>
    }
}

#[test]
fn a_non_windowed_for_over_the_threshold_reports_one_diagnostic_and_mounts_all() {
    let mut app = Runtime::new();
    app.mount(|| view! { <NonWindowedList /> }).expect("mount");
    app.click_label("Seed").expect("seed the full list");

    let report = app.refresh().expect("refresh");
    assert!(
        report.is_ok(),
        "the full-mount refresh reports no tree failure: {:?}",
        report.errors()
    );
    assert!(
        report
            .diagnostics()
            .contains(&RuntimeDiagnostic::NonWindowedFor { total_rows: 1_001 }),
        "the over-threshold For reports its full-mount cost: {:?}",
        report.diagnostics()
    );
    assert_eq!(
        app.texts()
            .iter()
            .filter(|text| text.starts_with("Row "))
            .count(),
        1_001,
        "the diagnostic does not change the full-mount behavior"
    );
    let report = app.refresh().expect("second refresh");
    assert!(
        report.is_ok(),
        "the second refresh reports no tree failure: {:?}",
        report.errors()
    );
    assert!(
        report.diagnostics().is_empty(),
        "the diagnostic is reported once per For"
    );
}

#[test]
fn take_diagnostics_drains_the_shared_queue_exactly_once() {
    let mut app = Runtime::new();
    app.mount(|| view! { <NonWindowedList /> }).expect("mount");
    app.click_label("Seed").expect("seed the full list");

    assert_eq!(
        app.take_diagnostics(),
        [RuntimeDiagnostic::NonWindowedFor { total_rows: 1_001 }],
        "the explicit drain returns the accumulated runtime diagnostics"
    );
    assert!(
        app.refresh()
            .expect("refresh after the drain")
            .diagnostics()
            .is_empty(),
        "the refresh report and the explicit drain share one queue"
    );
}

#[test]
fn a_windowed_for_mounts_only_the_requested_rows_and_remounts_fresh() {
    let (mut app, window) = fixture();
    let snapshot = app.presentation_of(window).expect("snapshot");
    let band = snapshot.row_bands()[0];
    assert_eq!(band.total_rows(), 100, "the whole list is declared");
    assert_eq!(band.first_row(), 0);
    assert!(
        snapshot.find_label("Header").is_some(),
        "chrome stays mounted"
    );
    assert!(snapshot.find_label("Row r0").is_some());
    assert!(
        snapshot.find_label("Row r40").is_none(),
        "rows outside the default window are not mounted"
    );
    let first = snapshot.find_label("Row r0").expect("row zero").id();
    let first_instance = app.for_items()[0].instance;

    let report = app
        .set_row_window(window, band.key(), 40, 10)
        .expect("apply the window");
    assert!(
        report.is_ok(),
        "a clean scroll reports no tree failure: {:?}",
        report.errors()
    );
    assert!(report.changed(), "the requested window differs");
    let snapshot = app.presentation_of(window).expect("snapshot");
    assert_eq!(snapshot.row_bands()[0].first_row(), 40);
    assert_eq!(snapshot.row_bands()[0].total_rows(), 100);
    assert!(snapshot.find_label("Row r40").is_some());
    assert!(snapshot.find_label("Row r49").is_some());
    assert!(snapshot.find_label("Row r50").is_none());
    assert!(snapshot.find_label("Row r0").is_none());
    assert!(snapshot.find_label("Header").is_some());
    assert_eq!(
        app.node_status(first),
        NodeStatus::Stale,
        "a row outside the window is unmounted"
    );

    let report = app
        .set_row_window(window, band.key(), 0, 10)
        .expect("return to the top");
    assert!(
        report.is_ok(),
        "returning to the top reports no tree failure: {:?}",
        report.errors()
    );
    assert!(report.changed());
    let snapshot = app.presentation_of(window).expect("snapshot");
    assert_eq!(snapshot.row_bands()[0].first_row(), 0);
    let remounted = snapshot
        .find_label("Row r0")
        .expect("row zero is back")
        .id();
    assert_ne!(remounted, first, "a re-entering row gets a fresh NodeId");
    assert!(
        app.for_items()[0].instance > first_instance,
        "a re-entering row mounts a fresh instance"
    );
    assert_eq!(app.node_status(first), NodeStatus::Stale);
    assert_eq!(app.node_status(remounted), NodeStatus::Live);
}

#[test]
fn focus_keeps_a_row_one_outside_the_window_but_drops_it_further() {
    let (mut app, window) = fixture();
    app.focus("Row r0").expect("focus the first row");
    let band = band(&app, window);

    let report = app
        .set_row_window(window, band.key(), 1, 10)
        .expect("scroll one row down");
    assert!(
        report.is_ok(),
        "the grace scroll reports no tree failure: {:?}",
        report.errors()
    );
    assert!(report.changed());
    let snapshot = app.presentation_of(window).expect("snapshot");
    assert_eq!(
        snapshot.row_bands()[0].first_row(),
        0,
        "the grace window expands upward to keep the focused row"
    );
    assert!(snapshot.find_label("Row r0").is_some());
    assert!(snapshot.focus().is_some());
    assert_eq!(
        app.focused().and_then(|info| info.label),
        Some(String::from("Row r0"))
    );

    let report = app
        .set_row_window(window, band.key(), 5, 10)
        .expect("scroll far down");
    assert!(
        report.is_ok(),
        "the far scroll reports no tree failure: {:?}",
        report.errors()
    );
    assert!(report.changed());
    let snapshot = app.presentation_of(window).expect("snapshot");
    assert_eq!(snapshot.row_bands()[0].first_row(), 5);
    assert!(
        snapshot.find_label("Row r0").is_none(),
        "the focused row is unmounted beyond one row of grace"
    );
    assert_eq!(
        snapshot.focus(),
        None,
        "the runtime clears focus instead of settling to a neighbour"
    );
    assert!(app.focused().is_none());
}

#[test]
fn tab_traverses_only_the_mounted_window_and_leaves_at_its_boundary() {
    let (mut app, window) = fixture();
    let band = band(&app, window);
    let report = app
        .set_row_window(window, band.key(), 20, 5)
        .expect("mount rows 20..24");
    assert!(
        report.is_ok(),
        "mounting the tab rows reports no tree failure: {:?}",
        report.errors()
    );

    app.focus("Row r20").expect("focus the first mounted row");
    for expected in ["Row r21", "Row r22", "Row r23", "Row r24"] {
        app.focus_next().expect("traverse the mounted rows");
        assert_eq!(
            app.focused().and_then(|info| info.label),
            Some(String::from(expected)),
            "Tab stays inside the mounted window"
        );
    }
    // 最后一个已挂载行之后，Tab 离开列表去下一个可聚焦元素；
    // 窗口外的行在滚动挂载它们之前不可遍历。
    app.focus_next().expect("leave the list at its boundary");
    assert_eq!(
        app.focused().and_then(|info| info.label),
        Some(String::from("Seed")),
        "Tab leaves the list instead of mounting an off-window row"
    );
}

#[test]
fn a_band_outside_the_tree_is_rejected_as_stale() {
    let (mut app, window) = fixture();
    let band = band(&app, window).key();
    assert!(
        matches!(
            app.set_row_window(window, band.wrapping_add(1), 0, 10),
            Err(WindowError::Stale)
        ),
        "an obsolete band key is rejected instead of mounting rows"
    );
}

#[test]
fn reordering_rows_rewindows_without_duplicating_keys() {
    let (mut app, window) = fixture();
    let band = band(&app, window);
    let report = app
        .set_row_window(window, band.key(), 0, 10)
        .expect("keep the first window");
    assert!(
        report.is_ok(),
        "keeping the first window reports no tree failure: {:?}",
        report.errors()
    );

    app.click_label("Reverse").expect("reverse the model");
    let snapshot = app.presentation_of(window).expect("snapshot");
    let band = snapshot.row_bands()[0];
    assert_eq!(band.total_rows(), 100);
    assert_eq!(band.first_row(), 0);
    assert!(
        snapshot.find_label("Row r99").is_some(),
        "the first window shows the new business order"
    );
    assert!(snapshot.find_label("Row r90").is_some());
    assert!(
        snapshot.find_label("Row r0").is_none(),
        "the old tail is outside the window"
    );
    assert_eq!(
        app.for_items().len(),
        10,
        "the window still mounts ten unique rows"
    );
}

#[test]
fn reorder_keeps_an_in_window_focused_row_and_drops_one_that_leaves() {
    let (mut app, window) = fixture();
    let band = band(&app, window);
    let report = app
        .set_row_window(window, band.key(), 0, 10)
        .expect("keep the first window");
    assert!(
        report.is_ok(),
        "keeping the first window reports no tree failure: {:?}",
        report.errors()
    );

    let snapshot = app.presentation_of(window).expect("snapshot");
    let first = snapshot.find_label("Row r0").expect("row zero").id();
    let focused = snapshot.find_label("Row r1").expect("row one").id();
    app.focus("Row r1").expect("focus the second row");

    app.click_label("Swap").expect("swap the first two rows");
    assert_eq!(
        label_order(&app, window, &["Row r0", "Row r1"]),
        vec![String::from("Row r1"), String::from("Row r0")],
        "a non-reversal reorder really swaps the mounted rows"
    );
    let snapshot = app.presentation_of(window).expect("snapshot");
    assert_eq!(
        snapshot.find_label("Row r1").expect("row one").id(),
        focused,
        "an in-window reorder keeps the row's mounted node"
    );
    assert_eq!(
        snapshot.find_label("Row r0").expect("row zero").id(),
        first,
        "the other swapped row keeps its node too"
    );
    assert_eq!(
        snapshot.focus(),
        Some(focused),
        "focus follows the row identity through an in-window reorder"
    );

    app.click_label("Reverse").expect("reverse the whole model");
    let snapshot = app.presentation_of(window).expect("snapshot");
    assert_eq!(
        app.node_status(focused),
        NodeStatus::Stale,
        "the focused row leaves the window"
    );
    assert_eq!(
        snapshot.focus(),
        None,
        "focus is dropped instead of settling on a stale node"
    );
    assert!(
        snapshot.find_label("Row r99").is_some(),
        "the window rewinds to the new head"
    );
}

#[derive(Clone, Debug, PartialEq)]
struct FactoryNote {
    key: u32,
    text: String,
}

impl Row for FactoryNote {
    type Key = u32;

    fn key(&self) -> u32 {
        self.key
    }
}

const FACTORY_TEXT: FieldId = FieldId::new(0);

fn factory_note_store() -> RowStore<FactoryNote> {
    RowStore::new(
        SchemaBuilder::new()
            .field(FieldDef::comparing(FACTORY_TEXT, |note: &FactoryNote| {
                &note.text
            }))
            .build()
            .expect("factory note schema"),
    )
}

/// 窗口化 `For`：每个 fresh 行的 factory 对同一行做一次等值写入。结构阶段
/// 的工厂写入不是处理器写入，宿主滚动后的 `Runtime::refresh()` 不能把它
/// 当成编辑尝试。
#[component]
fn FactoryWriteList(store: RowStore<FactoryNote>, rows: Signal<RowSet>) -> MountResult<MountPlan> {
    let factory_store = store.clone();
    view! {
        <view>
            <view class="gap-0">
                <For each={rows} store={store} key={|note: &FactoryNote| note.key} row-height={px(20.0)}>
                    {move |row: RowView<FactoryNote>| {
                        let id = row.id();
                        factory_store
                            .update(id, |note| note.text = note.text.clone())
                            .expect("the factory equal write");
                        let text = row.field::<String>(FACTORY_TEXT);
                        view! {
                            <view style:height={once(px(20.0))}>
                                <text-input
                                    aria:label={once(format!("factory editor {}", row.key()))}
                                    value={text}
                                    on:input={move |_value: String| {}}
                                />
                            </view>
                        }
                    }}
                </For>
            </view>
        </view>
    }
}

#[test]
fn factory_equal_writes_in_a_row_window_turn_are_not_handler_attempts() {
    let store = factory_note_store();
    for index in 0..80u32 {
        store
            .insert(FactoryNote {
                key: index,
                text: format!("n{index}"),
            })
            .expect("seed the factory row");
    }
    let mut app = Runtime::new();
    let window = app
        .open_window("main", {
            let store = store.clone();
            move |_| {
                let store = store.clone();
                let rows = signal(store.rowset(store.ids()));
                view! { <FactoryWriteList store={store} rows={rows} /> }
            }
        })
        .expect("open the factory writer window");
    let baseline = app.storage_report().field_write_entries;
    assert!(
        baseline > 0,
        "the mount-time factory writes created attempts"
    );

    let band = band(&app, window);
    app.set_row_window(window, band.key(), 60, 20)
        .expect("move the row window");
    // 结构 turn 直接调用刷新路径；工厂的等值写入带 `in_flush` 记录，后续
    // `refresh()` 的 step 0 只清空尝试切片，不推进编辑器代数。
    app.refresh().expect("the follow-up refresh");
    assert_eq!(
        app.storage_report().field_write_entries,
        0,
        "factory equal writes are not handler attempts: baseline {baseline}"
    );
    assert_eq!(
        store.len(),
        80,
        "the factory writes were equal and changed no row"
    );
}
