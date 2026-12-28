//! 固定负载：每条负载给出计数、时间与硬上限。
//!
//! 计数是确定性的；上限写进基线文件后按 turn 检查。时间只在与基线相同
//! 的 runner/指纹上强制，见 [`crate::baseline`]。

#![allow(unused_braces)]

use std::collections::BTreeMap;
use std::time::Instant;

use zenui_macro::{component, view};
use zenui_render::{ScrollOffset, Viewport};
use zenui_ui::{
    DataGrid, DataGridOptions, TableColumn, TableRow, TableRowKey, TableSelection, TableStore,
    Tree, TreeExpansion, TreeNode, TreeOptions, TreeSelection,
};

use crate::baseline::Timing;
use crate::harness::{
    Counters, MultiWindowHarness, PerfResult, SampleSet, WindowHarness, duration_ns, fail, put,
    refresh_clean, repeat, turn_clean,
};
use crate::zenui::prelude::*;

const ROWS: usize = 10_000;
const WINDOW_ROWS: usize = 32;
const ROW_HEIGHT_PX: f32 = 20.0;

const TREE_ROOTS: usize = 1_000;
const TREE_ROW_HEIGHT_PX: f32 = 20.0;
const TREE_VIEWPORT_PX: f32 = 640.0;

const GRID_ROWS: usize = 10_000;
const GRID_COLUMNS: usize = 20;
const GRID_COLUMN_WIDTH_PX: f32 = 80.0;
const GRID_ROW_HEIGHT_PX: f32 = 20.0;
const GRID_ROW_WINDOW: usize = 8;
const GRID_VIEWPORT_PX: f32 = 160.0;
const GRID_COLUMN_WINDOW: usize = 4;

/// 一条负载的完整测量结果。
pub struct Measurement {
    /// 每个 turn 的最坏计数；状态类 counter 是最终值。
    pub counters: Counters,
    /// 基线记录并检查的硬上限；只能由 `record` 写入基线。
    pub limits: BTreeMap<String, u64>,
    /// 正式样本的耗时，纳秒；空表示只记录计数与状态（soak）。
    pub times_ns: Vec<u64>,
    /// 记录到基线文件附近的人类可读说明。
    pub notes: Vec<String>,
    /// 每个时间样本包含的连续 turn 数。
    pub repeats: usize,
    /// 本次测量后的时钟校准值。
    pub clock_ns: u64,
}

impl Measurement {
    /// 样本耗时统计；没有样本时全为 0。
    pub fn timing(&self) -> Timing {
        Timing::from_samples(&self.times_ns, self.repeats)
    }

    /// 基线缺失时用于打印的空测量；不参与比较。
    pub fn empty() -> Self {
        Self {
            counters: BTreeMap::new(),
            limits: BTreeMap::new(),
            times_ns: Vec::new(),
            notes: Vec::new(),
            repeats: 0,
            clock_ns: 0,
        }
    }
}

/// 一条可执行负载。
pub struct Workload {
    pub name: &'static str,
    pub run: fn() -> PerfResult<Measurement>,
}

/// 门禁注册表；顺序即输出顺序。
pub const WORKLOADS: &[Workload] = &[
    Workload {
        name: "intent_noop",
        run: intent_noop,
    },
    Workload {
        name: "signal_equal_write",
        run: signal_equal_write,
    },
    Workload {
        name: "toggle_row_10k",
        run: toggle_row_10k,
    },
    Workload {
        name: "typing_10k",
        run: typing_10k,
    },
    Workload {
        name: "scroll_10k_within_row",
        run: scroll_10k_within_row,
    },
    Workload {
        name: "scroll_10k_cross_row",
        run: scroll_10k_cross_row,
    },
    Workload {
        name: "scroll_10k_nested",
        run: scroll_10k_nested,
    },
    Workload {
        name: "theme_switch",
        run: theme_switch,
    },
    Workload {
        name: "multi_window_3",
        run: multi_window_3,
    },
    Workload {
        name: "tree_2k",
        run: tree_2k,
    },
    Workload {
        name: "data_grid_10k_20col",
        run: data_grid_10k_20col,
    },
    Workload {
        name: "hover_1k",
        run: hover_1k,
    },
    Workload {
        name: "resize_60f",
        run: resize_60f,
    },
    Workload {
        name: "spinner_tier1c_60f",
        run: spinner_tier1c_60f,
    },
    Workload {
        name: "memory_soak",
        run: memory_soak,
    },
    Workload {
        name: "memo_clean_chain_1k",
        run: crate::reactive_workloads::memo_clean_chain_1k,
    },
    Workload {
        name: "diamond_early_cutoff_1k",
        run: crate::reactive_workloads::diamond_early_cutoff_1k,
    },
    Workload {
        name: "slider_drag_120hz",
        run: crate::reactive_workloads::slider_drag_120hz,
    },
    Workload {
        name: "shared_signal_10k_churn",
        run: crate::reactive_workloads::shared_signal_10k_churn,
    },
];

#[component]
fn BenchWindow(store: Store, rows: usize) -> MountResult<MountPlan> {
    let draft = signal(String::new());
    let filter = signal(Filter::All);
    let visible = memo(move || store.rows(filter.get()));

    view! {
        <view>
            <text-input
                aria:label="draft"
                value={draft}
                on:input={move |value: String| draft.set(value)}
            />
            <button
                aria:label="seed"
                on:click={move || {
                    let mut transaction = Transaction::new();
                    for index in 0..rows {
                        transaction = transaction.write(store.insert(format!("row {index:05}")));
                    }
                    let _ = transaction.finish();
                }}
            >"Seed"</button>
            <button
                aria:label="noop"
                on:click={move || {
                    let _ = Transaction::new().finish();
                }}
            >"Noop"</button>
            <button
                aria:label="mutate"
                on:click={move || {
                    let keys = store.keys(Filter::All);
                    let mut transaction = Transaction::new();
                    if let Some(first) = keys.first() {
                        transaction = transaction.write(store.remove(*first));
                    }
                    transaction = transaction.write(store.insert("churn"));
                    let _ = transaction.finish();
                }}
            >"Mutate"</button>
            <button
                aria:label="filter"
                on:click={move || {
                    filter.set(if filter.get() == Filter::All {
                        Filter::Active
                    } else {
                        Filter::All
                    });
                }}
            >"Filter"</button>
            <view>
                <For
                    each={visible}
                    store={store}
                    key={|row: &TodoRow| row.id}
                    row-height={px(ROW_HEIGHT_PX)}
                >
                    {move |row: RowView<TodoRow>| {
                        let id = row.key();
                        let completed = store.completed(id);
                        view! {
                            <view>
                                <text>{once(row.get().title.clone())}</text>
                                <checkbox
                                    aria:label={once(format!("done {}", row.get().title))}
                                    checked={completed}
                                    on:change={move |done: bool| {
                                        let _ = Transaction::new()
                                            .write(store.set_completed(id, done))
                                            .finish();
                                    }}
                                />
                            </view>
                        }
                    }}
                </For>
            </view>
        </view>
    }
}

/// 与 [`BenchWindow`] 相同的 10k 行窗口化列表，放在固定高度的滚动容器里。
///
/// 行带所属容器是列表本身；`gap-0` 内容视图保持两段 spacer 的声明高度，
/// 因此内容范围恒为 `10k × 行高`，与挂载窗口无关。
#[component]
fn NestedBenchWindow(store: Store, rows: usize) -> MountResult<MountPlan> {
    let visible = memo(move || store.rows(Filter::All));

    view! {
        <view>
            <button
                aria:label="seed"
                on:click={move || {
                    let mut transaction = Transaction::new();
                    for index in 0..rows {
                        transaction = transaction.write(store.insert(format!("row {index:05}")));
                    }
                    let _ = transaction.finish();
                }}
            >"Seed"</button>
            <view
                aria:label="list"
                class="overflow-y-auto"
                style:height={once(px(320.0))}
            >
                <view class="gap-0">
                    <For
                        each={visible}
                        store={store}
                        key={|row: &TodoRow| row.id}
                        row-height={px(ROW_HEIGHT_PX)}
                    >
                        {move |row: RowView<TodoRow>| {
                            let completed = store.completed(row.key());
                            view! {
                                <view style:height={once(px(ROW_HEIGHT_PX))}>
                                    <text>{once(row.get().title.clone())}</text>
                                    <checkbox checked={completed} />
                                </view>
                            }
                        }}
                    </For>
                </view>
            </view>
        </view>
    }
}

#[component]
fn DirectRows(store: Store, rows: usize, shared: Signal<String>) -> MountResult<MountPlan> {
    let visible = memo(move || store.rows(Filter::All));

    view! {
        <view>
            <button
                aria:label="seed"
                on:click={move || {
                    let mut transaction = Transaction::new();
                    for index in 0..rows {
                        transaction = transaction.write(store.insert(format!("row {index:05}")));
                    }
                    let _ = transaction.finish();
                }}
            >"Seed"</button>
            <button
                aria:label="equal"
                on:click={move || shared.set(shared.get())}
            >"Equal"</button>
            <For each={visible} store={store} key={|row: &TodoRow| row.id} row-height={px(ROW_HEIGHT_PX)}>
                {move |_row: RowView<TodoRow>| {
                    let value = shared;
                    view! { <view><text>{value}</text></view> }
                }}
            </For>
        </view>
    }
}

#[component]
fn TreeBench(nodes: Vec<TreeNode>) -> MountResult<MountPlan> {
    view! {
        <view class="w-full">
            <Tree
                nodes={nodes}
                expanded={TreeExpansion::Uncontrolled(Vec::new())}
                selected={TreeSelection::none()}
                label="Large tree"
                options={TreeOptions::new()
                    .row_height(px(TREE_ROW_HEIGHT_PX))
                    .max_height(px(TREE_VIEWPORT_PX))}
                on_expand={|_: &[String], _| {}}
                on_select={|_: Vec<String>, _| {}}
            />
        </view>
    }
}

#[component]
fn DataGridBench(
    store: TableStore,
    columns: Vec<TableColumn>,
    options: DataGridOptions,
) -> MountResult<MountPlan> {
    view! {
        <DataGrid
            store={store}
            columns={columns}
            selected={TableSelection::none()}
            label="Large grid"
            options={options}
            on_select={|_: Vec<TableRowKey>, _| {}}
            on_row_activate={|_: TableRowKey| {}}
        />
    }
}

#[component]
fn MultiPane(detail: Signal<u64>, show_detail: bool) -> MountResult<MountPlan> {
    let shown = memo(move || format!("detail {}", detail.get()));

    view! {
        <view>
            <button
                aria:label="bump"
                on:click={move || detail.set(detail.get().wrapping_add(1))}
            >"Bump"</button>
            <Show when={once(show_detail)}><text>{shown}</text></Show>
            <text class="dark:text-muted">{once("summary")}</text>
        </view>
    }
}

fn single(rows: usize) -> PerfResult<(Runtime, WindowCtx)> {
    let mut app = Runtime::new();
    let store = app
        .setup(Store::new)
        .map_err(|error| fail(error.to_string()))?;
    let window = app
        .open_window("main", move |_| {
            view! { <BenchWindow store={store} rows={rows} /> }
        })
        .map_err(|error| fail(error.to_string()))?;
    app.click_label("seed")
        .map_err(|error| fail(error.to_string()))?;
    Ok((app, window))
}

fn nested(rows: usize) -> PerfResult<(Runtime, WindowCtx)> {
    let mut app = Runtime::new();
    let store = app
        .setup(Store::new)
        .map_err(|error| fail(error.to_string()))?;
    let window = app
        .open_window("main", move |_| {
            view! { <NestedBenchWindow store={store} rows={rows} /> }
        })
        .map_err(|error| fail(error.to_string()))?;
    app.click_label("seed")
        .map_err(|error| fail(error.to_string()))?;
    Ok((app, window))
}

fn direct(rows: usize) -> PerfResult<(Runtime, WindowCtx)> {
    let mut app = Runtime::new();
    let (store, shared) = app
        .setup(|| (Store::new(), signal(String::from("shared"))))
        .map_err(|error| fail(error.to_string()))?;
    let window = app
        .open_window("main", move |_| {
            view! { <DirectRows store={store} rows={rows} shared={shared} /> }
        })
        .map_err(|error| fail(error.to_string()))?;
    app.click_label("seed")
        .map_err(|error| fail(error.to_string()))?;
    let band = row_band(&app, window)?;
    turn_clean(app.set_row_window(window, band, 0, rows))?;
    Ok((app, window))
}

fn tree_fixture() -> PerfResult<(Runtime, WindowCtx)> {
    let nodes: Vec<TreeNode> = (0..TREE_ROOTS)
        .map(|index| {
            TreeNode::new(format!("root{index}"), format!("Root {index}")).child(TreeNode::new(
                format!("child{index}"),
                format!("Child {index}"),
            ))
        })
        .collect();
    let nodes = std::rc::Rc::new(nodes);
    let mut app = Runtime::new();
    let window = app
        .open_window("main", move |_| {
            let nodes = (*nodes).clone();
            view! { <TreeBench nodes={nodes} /> }
        })
        .map_err(|error| fail(error.to_string()))?;
    refresh_clean(&mut app)?;
    // 焦点是测量前的宿主准备：每次首次展开都从同一个已聚焦、折叠的根开始。
    check_turn(
        app.focus("Root 0")
            .map_err(|error| fail(error.to_string()))?,
    )?;
    Ok((app, window))
}

fn grid_store() -> TableStore {
    let store = TableStore::new(TableRow::schema());
    for index in 0..GRID_ROWS {
        let cells = (0..GRID_COLUMNS)
            .map(|column| format!("R{index:05} C{column:02}"))
            .collect::<Vec<_>>();
        store
            .insert(TableRow::new(index as u64, cells))
            .expect("the fixture row keys are unique");
    }
    store
}

fn grid_columns() -> Vec<TableColumn> {
    (0..GRID_COLUMNS)
        .map(|index| {
            let label = format!("C{index:02}");
            let column = TableColumn::new(label.clone(), label)
                .width(px(GRID_COLUMN_WIDTH_PX))
                .sortable(true);
            match index {
                0 => column.pin_start(),
                index if index + 1 == GRID_COLUMNS => column.pin_end(),
                _ => column,
            }
        })
        .collect()
}

fn grid_fixture() -> PerfResult<(Runtime, WindowCtx, NodeId, u64)> {
    let store = grid_store();
    let columns = std::rc::Rc::new(grid_columns());
    let options = DataGridOptions::new()
        .row_height(px(GRID_ROW_HEIGHT_PX))
        .body_max_height(px(GRID_VIEWPORT_PX))
        .column_window(GRID_COLUMN_WINDOW);
    let options = std::rc::Rc::new(options);
    let mut app = Runtime::new();
    let window = app
        .open_window("main", move |_| {
            let store = store.clone();
            let columns = (*columns).clone();
            let options = (*options).clone();
            view! {
                <DataGridBench store={store} columns={columns} options={options} />
            }
        })
        .map_err(|error| fail(error.to_string()))?;
    refresh_clean(&mut app)?;
    let band = row_band(&app, window)?;
    check_turn(turn_clean(app.set_row_window(
        window,
        band,
        0,
        GRID_ROW_WINDOW,
    ))?)?;
    refresh_clean(&mut app)?;
    let body = app
        .presentation_of(window)
        .map_err(|error| fail(error.to_string()))?
        .find_label("Large grid rows")
        .map(SnapshotElement::id)
        .ok_or_else(|| fail("the fixture must mount the data grid body"))?;
    Ok((app, window, body, band))
}

fn check_turn(report: TurnReport) -> PerfResult<TurnReport> {
    if report.is_ok() {
        Ok(report)
    } else {
        Err(fail(format!(
            "turn reported failed trees: {:?}",
            report.errors()
        )))
    }
}

fn three_windows_with(
    mut app: Runtime,
    detail: Signal<u64>,
) -> PerfResult<(Runtime, Vec<WindowCtx>)> {
    app.declare_windows(move |catalog| {
        for (key, primary, show_detail) in
            [("a", true, true), ("b", false, false), ("c", false, false)]
        {
            let mut spec = WindowSpec::new(key);
            if primary {
                spec = spec.primary();
            }
            catalog.window(spec, move |_| {
                view! { <MultiPane detail={detail} show_detail={show_detail} /> }
            })?;
        }
        Ok(())
    })
    .map_err(|error| fail(error.to_string()))?;
    let mut windows = Vec::with_capacity(3);
    for key in ["a", "b", "c"] {
        windows.push(app.show(key).map_err(|error| fail(error.to_string()))?);
    }
    Ok((app, windows))
}

fn row_band(app: &Runtime, window: WindowCtx) -> PerfResult<u64> {
    app.presentation_of(window)
        .map_err(|error| fail(error.to_string()))?
        .row_bands()
        .first()
        .map(|band| band.key())
        .ok_or_else(|| fail("the fixture must mount a windowed For"))
}

fn limits(entries: &[(&str, u64)]) -> BTreeMap<String, u64> {
    entries
        .iter()
        .map(|(name, value)| ((*name).to_owned(), *value))
        .collect()
}

fn intent_noop() -> PerfResult<Measurement> {
    let (app, window) = single(ROWS)?;
    let mut harness = WindowHarness::new(app, window, true)?;
    let samples = SampleSet::run(|| {
        repeat(128, || {
            harness.measure(|app| {
                app.click_label("noop")
                    .map_err(|error| fail(error.to_string()))?;
                Ok(())
            })
        })
    })?;
    Ok(Measurement {
        counters: samples.max,
        limits: limits(&[
            ("bindings_evaluated", 0),
            ("memo_recomputed", 0),
            ("snapshot_roots_built", 0),
            ("snapshot_nodes_rebuilt", 0),
            ("delta_full_roots", 0),
            ("layout_roots", 0),
            ("scene_builds", 0),
            ("changed_turns", 0),
            ("revision_advanced", 0),
            ("mounted_nodes_growth", 0),
            ("snapshot_nodes_copied", 0),
            ("layout_nodes_recomputed", 0),
            ("layout_full_rebuilds", 0),
            ("paint_elements_rebuilt", 0),
            ("damage_elements", 0),
            ("damage_area", 0),
            ("allocations", 192),
        ]),
        times_ns: samples.times_ns,
        repeats: 128,
        clock_ns: samples.clock_ns,
        notes: vec![String::from(
            "empty handler plus an empty Store transaction; fixed per-turn scratch may allocate",
        )],
    })
}

fn signal_equal_write() -> PerfResult<Measurement> {
    let (app, window) = direct(ROWS)?;
    let mut harness = WindowHarness::new(app, window, false)?;
    let samples = SampleSet::run(|| {
        repeat(4, || {
            harness.measure(|app| {
                app.click_label("equal")
                    .map_err(|error| fail(error.to_string()))?;
                Ok(())
            })
        })
    })?;
    Ok(Measurement {
        counters: samples.max,
        limits: limits(&[
            ("bindings_evaluated", 1),
            ("memo_recomputed", 0),
            ("snapshot_roots_built", 0),
            ("snapshot_nodes_rebuilt", 0),
            ("delta_full_roots", 0),
            ("scene_builds", 0),
            ("changed_turns", 0),
            ("revision_advanced", 0),
            ("mounted_nodes_growth", 0),
            ("snapshot_nodes_copied", 0),
            ("layout_nodes_recomputed", 0),
            ("layout_full_rebuilds", 0),
            ("paint_elements_rebuilt", 0),
            ("damage_elements", 0),
            ("damage_area", 0),
            ("allocations", 1000),
        ]),
        times_ns: samples.times_ns,
        repeats: 4,
        clock_ns: samples.clock_ns,
        notes: vec![format!(
            "{ROWS} mounted rows read one shared Signal directly; an equal write must not evaluate them"
        )],
    })
}

fn toggle_row_10k() -> PerfResult<Measurement> {
    let (app, window) = single(ROWS)?;
    let mut harness = WindowHarness::new(app, window, true)?;
    let checkbox = harness.labeled_node("done row 00000")?;
    let mut done = false;
    let samples = SampleSet::run(|| {
        repeat(16, || {
            done = !done;
            harness.measure(|app| {
                // 宿主 checkbox 的用户改变；click 只派发 click，不改变受控状态。
                app.change_node(checkbox, done)
                    .map_err(|error| fail(error.to_string()))?;
                Ok(())
            })
        })
    })?;
    Ok(Measurement {
        counters: samples.max,
        limits: limits(&[
            ("bindings_evaluated", 8),
            ("memo_recomputed", 0),
            ("snapshot_roots_built", 1),
            ("snapshot_nodes_rebuilt", 32),
            ("delta_full_roots", 0),
            ("layout_roots", 1),
            ("scene_builds", 1),
            ("changed_turns", 1),
            ("revision_advanced", 1),
            ("mounted_nodes_growth", 0),
            ("scene_elements", 128),
            ("snapshot_nodes_copied", 16),
            // 该行子树（view + text 元素 + 文本 leaf + checkbox）加祖先路径。
            ("layout_nodes_recomputed", 6),
            ("layout_full_rebuilds", 0),
            // 只有 checkbox 的视觉变化；damage 覆盖其边框盒与相交祖先。
            ("paint_elements_rebuilt", 1),
            ("damage_elements", 8),
            ("damage_area", 1024),
            ("allocations", 3600),
        ]),
        times_ns: samples.times_ns,
        repeats: 16,
        clock_ns: samples.clock_ns,
        notes: vec![String::from(
            "alternating completion on the first visible row of a 32-row window over 10k rows",
        )],
    })
}

fn typing_10k() -> PerfResult<Measurement> {
    let (app, window) = single(ROWS)?;
    let mut harness = WindowHarness::new(app, window, true)?;
    let editor = harness.labeled_node("draft")?;
    let samples = SampleSet::run(|| {
        repeat(32, || {
            let sample = harness.measure(|app| {
                app.type_text_node(editor, "x")
                    .map_err(|error| fail(error.to_string()))?;
                Ok(())
            })?;
            // 计时区外撤销这个字符；输入长度保持常量，布局成本不随样本增长。
            harness
                .app
                .backspace_node(editor)
                .map_err(|error| fail(error.to_string()))?;
            harness.resync()?;
            Ok(sample)
        })
    })?;
    Ok(Measurement {
        counters: samples.max,
        limits: limits(&[
            ("bindings_evaluated", 4),
            ("memo_recomputed", 0),
            ("snapshot_roots_built", 1),
            ("snapshot_nodes_rebuilt", 4),
            ("delta_full_roots", 0),
            ("layout_roots", 1),
            ("scene_builds", 1),
            ("changed_turns", 1),
            ("revision_advanced", 1),
            ("mounted_nodes_growth", 0),
            ("scene_elements", 128),
            ("snapshot_nodes_copied", 8),
            // 编辑器 leaf 加祖先路径。
            ("layout_nodes_recomputed", 2),
            ("layout_full_rebuilds", 0),
            // 编辑器一行的记录重建；damage 覆盖编辑器与相交祖先。
            ("paint_elements_rebuilt", 1),
            ("damage_elements", 8),
            ("damage_area", 57_600),
            ("allocations", 2000),
        ]),
        times_ns: samples.times_ns,
        repeats: 32,
        clock_ns: samples.clock_ns,
        notes: vec![String::from(
            "one inserted character per turn in an editor beside a 10k-row windowed list",
        )],
    })
}

fn scroll_10k_within_row() -> PerfResult<Measurement> {
    let (app, window) = single(ROWS)?;
    let mut harness = WindowHarness::new(app, window, true)?;
    let mut offset = 0_i32;
    let samples = SampleSet::run(|| {
        repeat(64, || {
            offset = if offset == 0 { 5 } else { 0 };
            harness.set_scroll_offset(offset);
            harness.measure_scene()
        })
    })?;
    Ok(Measurement {
        counters: samples.max,
        limits: limits(&[
            ("changed_turns", 0),
            ("snapshot_roots_built", 0),
            ("snapshot_nodes_rebuilt", 0),
            ("bindings_evaluated", 0),
            ("memo_recomputed", 0),
            ("scene_builds", 1),
            ("scene_elements", 128),
            ("snapshot_nodes_copied", 0),
            ("layout_nodes_recomputed", 0),
            ("layout_full_rebuilds", 0),
            // 纯滚动：整视口重绘，但记录按内容坐标复用（滚动条覆盖层除外）。
            ("paint_elements_rebuilt", 128),
            ("damage_elements", 128),
            ("damage_area", 900 * 700),
            ("allocations", 1200),
        ]),
        times_ns: samples.times_ns,
        repeats: 64,
        clock_ns: samples.clock_ns,
        notes: vec![String::from(
            "5 px offset changes inside a 20 px row: scene-only, no runtime turn",
        )],
    })
}

fn scroll_10k_cross_row() -> PerfResult<Measurement> {
    let (app, window) = single(ROWS)?;
    let mut harness = WindowHarness::new(app, window, true)?;
    let band = row_band(&harness.app, harness.window)?;
    let window = harness.window;
    let mut first = 0_usize;
    let samples = SampleSet::run(|| {
        repeat(32, || {
            first = if first == 0 { 1 } else { 0 };
            harness.measure(|app| {
                turn_clean(app.set_row_window(window, band, first, WINDOW_ROWS))?;
                Ok(())
            })
        })
    })?;
    Ok(Measurement {
        counters: samples.max,
        limits: limits(&[
            ("changed_turns", 1),
            ("bindings_evaluated", 8),
            ("memo_recomputed", 0),
            ("snapshot_roots_built", 1),
            ("snapshot_nodes_rebuilt", 32),
            ("delta_full_roots", 0),
            ("layout_roots", 1),
            ("scene_builds", 2),
            ("revision_advanced", 1),
            ("scene_elements", 128),
            ("snapshot_nodes_copied", 16),
            // For 子树（挂载行与 spacer）加祖先路径。
            ("layout_nodes_recomputed", 132),
            ("layout_full_rebuilds", 0),
            // 进入/离开窗口的行连同被推动的兄弟重建记录；damage 只到视口。
            ("paint_elements_rebuilt", 128),
            ("damage_elements", 128),
            ("damage_area", 900 * 700),
            ("allocations", 1900),
        ]),
        times_ns: samples.times_ns,
        repeats: 32,
        clock_ns: samples.clock_ns,
        notes: vec![String::from(
            "crossing one row mounts/unmounts one row; at most one structure turn and one scene build",
        )],
    })
}

/// 行窗口由元素滚动容器的偏移驱动：容器滚到第 250 行，跨一行移动窗口。
///
/// 场景元素数、布局重算与 damage 都必须只随挂载窗口变化，与 10k 行总数
/// 和容器偏移大小无关。
fn scroll_10k_nested() -> PerfResult<Measurement> {
    let (app, window) = nested(ROWS)?;
    let mut harness = WindowHarness::new(app, window, true)?;
    let list = harness.labeled_node("list")?;
    let band = row_band(&harness.app, harness.window)?;
    let first_row = 250_i32;
    harness.set_container_scroll(list, ScrollOffset::new(0, first_row * ROW_HEIGHT_PX as i32));
    let mut first = first_row as usize;
    let samples = SampleSet::run(|| {
        repeat(32, || {
            first = if first == first_row as usize {
                first_row as usize + 1
            } else {
                first_row as usize
            };
            harness.measure(|app| {
                turn_clean(app.set_row_window(window, band, first, WINDOW_ROWS))?;
                Ok(())
            })
        })
    })?;
    Ok(Measurement {
        counters: samples.max,
        limits: limits(&[
            ("changed_turns", 1),
            ("bindings_evaluated", 8),
            ("memo_recomputed", 0),
            ("snapshot_roots_built", 1),
            ("snapshot_nodes_rebuilt", 32),
            ("delta_full_roots", 0),
            ("layout_roots", 1),
            ("scene_builds", 2),
            ("revision_advanced", 1),
            ("scene_elements", 160),
            ("snapshot_nodes_copied", 32),
            // For 子树（挂载行与 spacer）加祖先路径。
            ("layout_nodes_recomputed", 200),
            ("layout_full_rebuilds", 0),
            ("paint_elements_rebuilt", 160),
            ("damage_elements", 160),
            ("damage_area", 630_000),
            ("allocations", 2_500),
        ]),
        times_ns: samples.times_ns,
        repeats: 32,
        clock_ns: samples.clock_ns,
        notes: vec![String::from(
            "a 10k-row windowed list inside a 320-point scroll container; one row crosses the window",
        )],
    })
}

/// 当前列窗口中最后一个已挂载的未固定单元格标签。
///
/// 从缓冲列再按一次右键就会显露下一列并推进列窗口；固定列始终挂载，
/// 因此跳过首尾两列。
fn rightmost_cell_label(app: &Runtime, window: WindowCtx, first: usize) -> PerfResult<String> {
    let snapshot = app
        .presentation_of(window)
        .map_err(|error| fail(error.to_string()))?;
    (1..GRID_COLUMNS - 1)
        .rev()
        .map(|column| format!("R{first:05} C{column:02}"))
        .find(|label| snapshot.find_label(label).is_some())
        .ok_or_else(|| fail("the data grid fixture must mount a middle cell"))
}

fn tree_2k() -> PerfResult<Measurement> {
    let (app, window) = tree_fixture()?;
    let mut harness = WindowHarness::new(app, window, true)?;
    let mut step = 0_usize;
    let samples = SampleSet::run(|| {
        step = 0;
        repeat(4, || {
            let current = step;
            step += 1;
            harness.measure(|app| {
                match current {
                    0 => check_turn(
                        app.keydown("Root 0", Key::ArrowRight)
                            .map_err(|error| fail(error.to_string()))?,
                    )?,
                    1 => check_turn(
                        app.keydown("Root 0", Key::ArrowLeft)
                            .map_err(|error| fail(error.to_string()))?,
                    )?,
                    2 => check_turn(
                        app.click_label("Root 999")
                            .map_err(|error| fail(error.to_string()))?,
                    )?,
                    _ => check_turn(
                        app.focus("Root 0")
                            .map_err(|error| fail(error.to_string()))?,
                    )?,
                };
                Ok(())
            })
        })
    })?;
    Ok(Measurement {
        counters: samples.max,
        limits: limits(&[
            ("allocations", 50_000),
            ("bindings_evaluated", 8),
            ("changed_turns", 1),
            ("damage_area", 630_000),
            ("damage_elements", 128),
            ("delta_full_roots", 0),
            ("layout_full_rebuilds", 0),
            ("layout_nodes_recomputed", 8),
            ("layout_roots", 1),
            ("memo_recomputed", 5_000),
            ("mounted_nodes_growth", 4),
            ("paint_elements_rebuilt", 128),
            ("revision_advanced", 1),
            ("row_bands_changed_turns", 0),
            ("scene_builds", 1),
            ("scene_elements", 2_048),
            ("snapshot_nodes_changed", 8),
            ("snapshot_nodes_copied", 16),
            ("snapshot_nodes_inserted", 8),
            ("snapshot_nodes_rebuilt", 16),
            ("snapshot_nodes_removed", 8),
            ("snapshot_roots_built", 1),
        ]),
        times_ns: samples.times_ns,
        repeats: 4,
        clock_ns: samples.clock_ns,
        notes: vec![String::from(
            "2,000 nodes over 1,000 collapsed roots; one sample expands and collapses root 0, selects root 999, then restores focus",
        )],
    })
}

fn data_grid_10k_20col() -> PerfResult<Measurement> {
    let (app, window, body, band) = grid_fixture()?;
    let mut harness = WindowHarness::new(app, window, true)?;
    let mut vertical = false;
    let mut first = 0_usize;
    let samples = SampleSet::run(|| {
        vertical = false;
        repeat(2, || {
            vertical = !vertical;
            if vertical {
                first = if first == 0 { 5_000 } else { 0 };
                let offset = (first * GRID_ROW_HEIGHT_PX as usize) as i32;
                harness.set_container_scroll(body, ScrollOffset::new(0, offset));
                harness.measure(|app| {
                    check_turn(turn_clean(app.set_row_window(
                        window,
                        band,
                        first,
                        GRID_ROW_WINDOW,
                    ))?)?;
                    Ok(())
                })
            } else {
                // 计时区外把焦点放回列窗口的最后一列；下一次右键必须显露
                // 下一列并推进窗口。
                let label = rightmost_cell_label(&harness.app, window, first)?;
                check_turn(
                    harness
                        .app
                        .click_label(&label)
                        .map_err(|error| fail(error.to_string()))?,
                )?;
                harness.resync()?;
                let cell = harness.labeled_node(&label)?;
                harness.measure(|app| {
                    check_turn(
                        app.keydown_node(cell, Key::ArrowRight)
                            .map_err(|error| fail(error.to_string()))?,
                    )?;
                    Ok(())
                })
            }
        })
    })?;
    Ok(Measurement {
        counters: samples.max,
        limits: limits(&[
            ("allocations", 50_000),
            ("bindings_evaluated", 1_024),
            ("changed_turns", 1),
            ("damage_area", 160_000),
            ("damage_elements", 256),
            ("delta_full_roots", 0),
            ("layout_full_rebuilds", 0),
            ("layout_nodes_recomputed", 320),
            ("layout_roots", 1),
            ("memo_recomputed", 1_200),
            ("mounted_nodes_growth", 0),
            ("paint_elements_rebuilt", 256),
            ("revision_advanced", 1),
            ("row_bands_changed_turns", 1),
            ("scene_builds", 1),
            ("scene_elements", 256),
            ("snapshot_nodes_changed", 224),
            ("snapshot_nodes_copied", 320),
            ("snapshot_nodes_inserted", 320),
            ("snapshot_nodes_rebuilt", 320),
            ("snapshot_nodes_removed", 320),
            ("snapshot_roots_built", 1),
        ]),
        times_ns: samples.times_ns,
        repeats: 2,
        clock_ns: samples.clock_ns,
        notes: vec![String::from(
            "10,000 rows × 20 columns; each sample jumps an 8-row band to row 5,000 and advances the column window once from its mounted buffer column",
        )],
    })
}

fn theme_switch() -> PerfResult<Measurement> {
    let mut app = Runtime::new();
    let detail = app
        .setup(|| signal(0_u64))
        .map_err(|error| fail(error.to_string()))?;
    let (app, windows) = three_windows_with(app, detail)?;
    let mut harness = MultiWindowHarness::new(app, windows, true)?;
    let mut dark = false;
    let samples = SampleSet::run(|| {
        repeat(128, || {
            dark = !dark;
            harness.measure(|app| {
                let report = app
                    .set_appearance(if dark {
                        Appearance::Dark
                    } else {
                        Appearance::Light
                    })
                    .map_err(|error| fail(error.to_string()))?;
                if !report.is_ok() {
                    return Err(fail(format!(
                        "appearance turn reported failed trees: {:?}",
                        report.errors()
                    )));
                }
                Ok(())
            })
        })
    })?;
    Ok(Measurement {
        counters: samples.max,
        limits: limits(&[
            ("windows_revised", 3),
            ("windows_unchanged", 0),
            ("unchanged_window_snapshot_builds", 0),
            ("snapshot_roots_built", 3),
            ("snapshot_nodes_rebuilt", 0),
            ("delta_full_roots", 0),
            ("appearance_changed_turns", 3),
            ("revision_advanced", 1),
            ("scene_builds", 3),
            ("snapshot_nodes_changed", 0),
            ("bindings_evaluated", 0),
            ("memo_recomputed", 0),
            ("scene_elements", 32),
            ("snapshot_nodes_copied", 0),
            ("layout_nodes_recomputed", 0),
            ("layout_full_rebuilds", 0),
            // 调色板变化按整客户区回退：每个窗口的可见记录全部重建。
            ("paint_elements_rebuilt", 32),
            ("damage_elements", 16),
            ("damage_area", 3 * 900 * 700),
            ("allocations", 450),
        ]),
        times_ns: samples.times_ns,
        repeats: 128,
        clock_ns: samples.clock_ns,
        notes: vec![String::from(
            "all three windows take a new revision; nodes are unchanged, scenes rebuild",
        )],
    })
}

fn multi_window_3() -> PerfResult<Measurement> {
    let mut app = Runtime::new();
    let detail = app
        .setup(|| signal(0_u64))
        .map_err(|error| fail(error.to_string()))?;
    let (app, windows) = three_windows_with(app, detail)?;
    let mut harness = MultiWindowHarness::new(app, windows, true)?;
    // 焦点路由是测量前的宿主准备；click 本身不会切换窗口。
    harness
        .app
        .show("a")
        .map_err(|error| fail(error.to_string()))?;
    let samples = SampleSet::run(|| {
        repeat(128, || {
            harness.measure(|app| {
                app.click_label("bump")
                    .map_err(|error| fail(error.to_string()))?;
                Ok(())
            })
        })
    })?;
    Ok(Measurement {
        counters: samples.max,
        limits: limits(&[
            ("windows_revised", 1),
            ("windows_unchanged", 2),
            ("unchanged_window_snapshot_builds", 0),
            ("snapshot_roots_built", 1),
            ("snapshot_nodes_rebuilt", 8),
            ("delta_full_roots", 0),
            ("scene_builds", 1),
            ("revision_advanced", 1),
            ("mounted_nodes_growth", 0),
            ("bindings_evaluated", 4),
            ("memo_recomputed", 4),
            ("layout_roots", 1),
            ("scene_elements", 16),
            ("snapshot_nodes_copied", 8),
            ("layout_nodes_recomputed", 8),
            ("layout_full_rebuilds", 0),
            // 只有窗口 a 的 detail 文本与祖先重建；未变化窗口没有 damage。
            ("paint_elements_rebuilt", 16),
            ("damage_elements", 8),
            ("damage_area", 57_600),
            // 基线录制后 runtime 增加了调度与诊断路径；当前实测 266。
            ("allocations", 320),
        ]),
        times_ns: samples.times_ns,
        repeats: 128,
        clock_ns: samples.clock_ns,
        notes: vec![String::from(
            "only window a reads the changed signal; b and c must not build snapshots or scenes",
        )],
    })
}

fn memory_soak() -> PerfResult<Measurement> {
    let (app, window) = single(ROWS)?;
    let mut harness = WindowHarness::new(app, window, false)?;
    let band = row_band(&harness.app, harness.window)?;
    let window_ctx = harness.window;
    let cycle = |harness: &mut WindowHarness| -> PerfResult<()> {
        for first in [0_usize, 7_000, 0] {
            turn_clean(
                harness
                    .app
                    .set_row_window(window_ctx, band, first, WINDOW_ROWS),
            )?;
            harness
                .app
                .click_label("mutate")
                .map_err(|error| fail(error.to_string()))?;
        }
        harness
            .app
            .click_label("filter")
            .map_err(|error| fail(error.to_string()))?;
        harness
            .app
            .click_label("filter")
            .map_err(|error| fail(error.to_string()))?;
        refresh_clean(&mut harness.app)?;
        Ok(())
    };

    cycle(&mut harness)?;
    let high = harness.app.storage_report();
    let started = Instant::now();
    for _ in 0..10 {
        cycle(&mut harness)?;
    }
    let elapsed = duration_ns(started.elapsed());
    let after = harness.app.storage_report();
    let memory = harness.app.memory_report();

    if memory.rowset_bytes < ROWS * std::mem::size_of::<RowId>() {
        return Err(fail(format!(
            "rowset bytes must count every row: {memory:?}"
        )));
    }
    if memory.rowset_count == 0 || memory.rowset_shared_count < memory.rowset_count * 2 {
        return Err(fail(format!(
            "each materialized projection must be shared by cache, memos and bindings: {memory:?}"
        )));
    }

    let mut counters = Counters::new();
    put(
        &mut counters,
        "mounted_node_bytes",
        memory.mounted_node_bytes as u64,
    );
    put(
        &mut counters,
        "for_bookkeeping_bytes",
        memory.for_bookkeeping_bytes as u64,
    );
    put(&mut counters, "rowset_bytes", memory.rowset_bytes as u64);
    put(
        &mut counters,
        "rowset_shared_count",
        memory.rowset_shared_count as u64,
    );
    put(&mut counters, "rowset_count", memory.rowset_count as u64);
    put(&mut counters, "mounted_nodes", memory.live_nodes as u64);
    let mut growth = |name: &str, high: usize, after: usize| {
        put(
            &mut counters,
            &format!("storage_growth_{name}"),
            after.saturating_sub(high) as u64,
        );
        put(&mut counters, &format!("storage_{name}"), after as u64);
    };
    growth("node_slots", high.node_slots, after.node_slots);
    growth(
        "element_payloads",
        high.element_payloads,
        after.element_payloads,
    );
    growth("binding_slots", high.binding_slots, after.binding_slots);
    growth("aux_slots", high.aux_slots, after.aux_slots);
    growth("dep_entries", high.dep_entries, after.dep_entries);
    growth("consumer_edges", high.consumer_edges, after.consumer_edges);
    growth("signal_slots", high.signal_slots, after.signal_slots);
    growth("memo_slots", high.memo_slots, after.memo_slots);
    growth("memo_deps_live", high.memo_deps_live, after.memo_deps_live);
    growth(
        "memo_deps_storage",
        high.memo_deps_storage,
        after.memo_deps_storage,
    );
    growth(
        "memo_storage_bytes",
        high.memo_storage_bytes,
        after.memo_storage_bytes,
    );
    growth(
        "memo_deps_storage_bytes",
        high.memo_deps_storage_bytes,
        after.memo_deps_storage_bytes,
    );
    growth(
        "free_signal_slots",
        high.free_signal_slots,
        after.free_signal_slots,
    );
    growth(
        "free_memo_slots",
        high.free_memo_slots,
        after.free_memo_slots,
    );
    growth(
        "binding_consumer_edges",
        high.binding_consumer_edges,
        after.binding_consumer_edges,
    );
    growth(
        "binding_consumer_nodes",
        high.binding_consumer_nodes,
        after.binding_consumer_nodes,
    );
    growth(
        "field_write_entries",
        high.field_write_entries,
        after.field_write_entries,
    );
    growth(
        "write_epoch_entries",
        high.write_epoch_entries,
        after.write_epoch_entries,
    );
    growth("owner_records", high.owner_records, after.owner_records);
    put(
        &mut counters,
        "signal_memo_bytes",
        memory.signal_memo_bytes as u64,
    );
    put(&mut counters, "owner_bytes", memory.owner_bytes as u64);
    // 共享计数的累计值只作趋势：本负载在测量窗口内不发布快照。
    put(
        &mut counters,
        "snapshot_nodes_copied",
        harness.app.snapshot_nodes_copied(),
    );
    put(
        &mut counters,
        "snapshot_subtrees_reused",
        harness.app.snapshot_subtrees_reused(),
    );

    Ok(Measurement {
        counters,
        limits: limits(&[
            ("storage_growth_node_slots", 32),
            ("storage_growth_element_payloads", 32),
            ("storage_growth_binding_slots", 128),
            ("storage_growth_aux_slots", 256),
            ("storage_growth_dep_entries", 8),
            ("storage_growth_consumer_edges", 64),
            ("storage_growth_signal_slots", 0),
            ("storage_growth_memo_slots", 0),
            ("storage_growth_memo_deps_live", 16),
            ("storage_growth_memo_deps_storage", 16),
            ("storage_growth_memo_storage_bytes", 256),
            ("storage_growth_memo_deps_storage_bytes", 256),
            ("storage_growth_free_signal_slots", 4),
            ("storage_growth_free_memo_slots", 4),
            ("storage_growth_binding_consumer_edges", 64),
            ("storage_growth_binding_consumer_nodes", 16),
            ("storage_growth_field_write_entries", 8),
            ("storage_growth_write_epoch_entries", 8),
            ("storage_growth_owner_records", 4),
            ("signal_memo_bytes", 512 * 1024),
            ("owner_bytes", 256 * 1024),
            (
                "rowset_bytes",
                (ROWS * std::mem::size_of::<RowId>() * 2 + 512) as u64,
            ),
            ("mounted_node_bytes", 512 * 1024),
            ("for_bookkeeping_bytes", 512 * 1024),
            ("rowset_count", 2),
            ("rowset_shared_count", 32),
        ]),
        times_ns: Vec::new(),
        repeats: 0,
        clock_ns: crate::harness::clock_probe(),
        notes: vec![
            String::from("ten churn cycles after a warm-up high-water mark"),
            format!("soak wall time: {elapsed} ns"),
        ],
    })
}

fn path_to_root(snapshot: &PresentationSnapshot, target: NodeId) -> Vec<NodeId> {
    fn find(node: &SnapshotNode, target: NodeId, out: &mut Vec<NodeId>) -> bool {
        let SnapshotNode::Element(el) = node else {
            return false;
        };
        out.push(el.id());
        if el.id() == target || el.children().any(|child| find(child, target, out)) {
            return true;
        }
        out.pop();
        false
    }
    let mut out = Vec::new();
    if snapshot
        .roots()
        .iter()
        .any(|root| find(root, target, &mut out))
    {
        out.reverse();
        out
    } else {
        Vec::new()
    }
}

fn hover_1k() -> PerfResult<Measurement> {
    const GROUPS: usize = 200;
    let mut app = Runtime::new();
    let store = app
        .setup(Store::new)
        .map_err(|error| fail(error.to_string()))?;
    let window = app
        .open_window("main", move |_| {
            let visible = memo(move || store.rows(Filter::All));
            view! {
                <view class="flex flex-col">
                    <button
                        aria:label="seed"
                        on:click={move || {
                            let mut tx = Transaction::new();
                            for index in 0..GROUPS {
                                tx = tx.write(store.insert(format!("g-{index}")));
                            }
                            let _ = tx.finish();
                        }}
                    >"Seed"</button>
                    <For each={visible} store={store} key={|row: &TodoRow| row.id}>
                        {move |row: RowView<TodoRow>| {
                            let name = row.get().title.clone();
                            view! {
                                <view
                                    aria:label={once(format!("{name}-root"))}
                                    class="group flex flex-row bg-[#101010]"
                                >
                                    <view
                                        aria:label={once(format!("{name}-leaf"))}
                                        class="w-[24px] h-[16px] bg-[#202020] hover:bg-[#ff0000]"
                                    />
                                    <view class="w-[24px] h-[16px] bg-[#202020] group-hover:bg-[#00ff00]" />
                                    <view class="w-[24px] h-[16px] bg-[#202020] group-hover:bg-[#0000ff]" />
                                    <view class="w-[24px] h-[16px] bg-[#202020] group-hover:bg-[#ffff00]" />
                                </view>
                            }
                        }}
                    </For>
                </view>
            }
        })
        .map_err(|error| fail(error.to_string()))?;
    app.click_label("seed")
        .map_err(|error| fail(error.to_string()))?;
    let mut harness = WindowHarness::new(app, window, true)?;
    harness.enable_a11y()?;
    let snapshot = harness
        .app
        .presentation_of(harness.window)
        .map_err(|error| fail(error.to_string()))?;
    let leaf_a = harness.labeled_node("g-10-leaf")?;
    let leaf_b = harness.labeled_node("g-11-leaf")?;
    let group_c = harness.labeled_node("g-12-root")?;
    let targets = [
        (leaf_a, path_to_root(&snapshot, leaf_a)),
        (leaf_b, path_to_root(&snapshot, leaf_b)),
        (group_c, path_to_root(&snapshot, group_c)),
    ];
    let mut step = 0usize;
    let samples = SampleSet::run(|| {
        repeat(32, || {
            let (node, path) = &targets[step % targets.len()];
            step = step.wrapping_add(1);
            harness.set_hovered_path(Some(*node), path.clone());
            harness.measure_scene()
        })
    })?;
    Ok(Measurement {
        counters: samples.max,
        limits: limits(&[
            ("changed_turns", 0),
            ("snapshot_roots_built", 0),
            ("snapshot_nodes_rebuilt", 0),
            ("snapshot_nodes_copied", 0),
            ("bindings_evaluated", 0),
            ("memo_recomputed", 0),
            ("scene_builds", 1),
            ("layout_nodes_recomputed", 0),
            ("layout_full_rebuilds", 0),
            // 1,000+ 节点树上在叶子与 5 节点 group 间切换悬停，端到端严格 O(K)（ADR-0078）。
            ("styles_resolved", 12),
            ("nodes_emitted", 12),
            ("records_compared", 12),
            ("ops_encoded", 32),
            ("uia_nodes_built", 0),
            ("damage_elements", 32),
            ("allocations", 4_000),
        ]),
        times_ns: samples.times_ns,
        repeats: 32,
        clock_ns: samples.clock_ns,
        notes: vec![String::from(
            "alternating leaf hover and 5-node group-hover across a 1,000-node cascade surface",
        )],
    })
}

/// 约 540 元素的典型响应布局在 60 帧连续拖拽 resize 下的增量路径测量。
///
/// 布局由 25 项定宽侧栏、2 个 `vw` 依赖块、2 个 `lg:` 媒体查询块、1 个 `position: fixed`
/// 浮标、1 段多行折行正文与 50 张 `flex-wrap` 卡片组成。60 步连续横跨 `820..=1115`（跨越
/// `lg:` 1024px 断点一次），验证每帧均走零全量重建的增量视口级联、布局与文本整形缓存路径。
fn resize_60f() -> PerfResult<Measurement> {
    const NAV_ITEMS: usize = 25;
    const CARDS: usize = 50;
    const STEPS: usize = 60;

    let mut app = Runtime::new();
    let (nav_store, card_store) = app
        .setup(|| (Store::new(), Store::new()))
        .map_err(|error| fail(error.to_string()))?;
    let window = app
        .open_window("main", move |_| {
            let nav_rows = memo(move || nav_store.rows(Filter::All));
            let card_rows = memo(move || card_store.rows(Filter::All));
            view! {
                <view class="flex flex-row w-full h-full bg-[#101010] text-[#e5e5e5]">
                    <view class="w-[220px] shrink-0 flex flex-col gap-1 p-3 bg-[#181818]">
                        <button
                            aria:label="seed"
                            class="h-[28px] px-2 rounded bg-[#242424]"
                            on:click={move || {
                                let mut nav_tx = Transaction::new();
                                for index in 0..NAV_ITEMS {
                                    nav_tx = nav_tx.write(nav_store.insert(format!("Section {index:02}")));
                                }
                                let _ = nav_tx.finish();
                                let mut card_tx = Transaction::new();
                                for index in 0..CARDS {
                                    card_tx = card_tx.write(card_store.insert(format!("Action {index:02}")));
                                }
                                let _ = card_tx.finish();
                            }}
                        >"Seed"</button>
                        <For each={nav_rows} store={nav_store} key={|row: &TodoRow| row.id}>
                            {move |row: RowView<TodoRow>| {
                                let label = row.get().title.clone();
                                view! {
                                    <view class="h-[24px] px-2 rounded flex flex-row items-center bg-[#202020]">
                                        <text>{once(label)}</text>
                                    </view>
                                }
                            }}
                        </For>
                    </view>
                    <view class="flex-1 flex flex-col gap-3 p-4 overflow-y-auto">
                        <view class="flex flex-col lg:flex-row gap-2 justify-between bg-[#181818] p-3 rounded">
                            <view class="w-[25vw] h-[32px] rounded bg-[#242424] flex flex-row items-center px-2">
                                <text>"Viewport Banner"</text>
                            </view>
                            <view class="max-w-[50vw] lg:px-4 px-2 h-[32px] rounded bg-[#242424] flex flex-row items-center">
                                <text>"Responsive Toolbar"</text>
                            </view>
                        </view>
                        <view class="p-3 rounded bg-[#181818]">
                            <text>
                                "Incremental viewport cascade, retained Taffy relayout, and layered text shaping keep live desktop window resizing smooth at 240Hz without rebuilding unchanged subtrees."
                            </text>
                        </view>
                        <view class="flex flex-row flex-wrap gap-2">
                            <For each={card_rows} store={card_store} key={|row: &TodoRow| row.id}>
                                {move |row: RowView<TodoRow>| {
                                    let title = row.get().title.clone();
                                    view! {
                                        <view class="w-[120px] h-[52px] p-2 rounded border border-[#333333] bg-[#1e1e1e] flex flex-col justify-between">
                                            <text>{once(title)}</text>
                                            <view class="flex flex-row justify-between">
                                                <text>"Ready"</text>
                                                <text>"240Hz"</text>
                                            </view>
                                        </view>
                                    }
                                }}
                            </For>
                        </view>
                    </view>
                    <view class="fixed top-2 right-4 px-2 h-[24px] rounded bg-[#2d5a88] flex flex-row items-center">
                        <text>"Live"</text>
                    </view>
                </view>
            }
        })
        .map_err(|error| fail(error.to_string()))?;
    app.click_label("seed")
        .map_err(|error| fail(error.to_string()))?;
    let mut harness = WindowHarness::new(app, window, true)?;
    let mut step = 0usize;
    let samples = SampleSet::run(|| {
        repeat(STEPS, || {
            let width = 820.0 + (step % STEPS) as f32 * 5.0;
            step = step.wrapping_add(1);
            let viewport =
                Viewport::new(width, 700.0, 1.0).map_err(|error| fail(error.to_string()))?;
            harness.set_viewport(viewport);
            harness.measure_scene()
        })
    })?;
    Ok(Measurement {
        counters: samples.max,
        limits: limits(&[
            ("changed_turns", 0),
            ("snapshot_roots_built", 0),
            ("snapshot_nodes_rebuilt", 0),
            ("snapshot_nodes_copied", 0),
            ("bindings_evaluated", 0),
            ("memo_recomputed", 0),
            ("scene_builds", 1),
            ("scene_elements", 600),
            // 增量视口路径全程零全量重建，仅极少数依赖视口单位、跨越断点或 fixed ICB 的元素重求值与重排。
            ("layout_full_rebuilds", 0),
            ("layout_nodes_recomputed", 16),
            ("styles_resolved", 8),
            ("allocations", 4_000),
        ]),
        times_ns: samples.times_ns,
        repeats: STEPS,
        clock_ns: samples.clock_ns,
        notes: vec![String::from(
            "60 continuous width steps (820..=1115 px, crossing lg: 1024px once) on a ~540-element responsive layout with fixed sidebar, vw blocks, fixed badge, wrapping prose, and flex-wrap cards",
        )],
    })
}

/// 126 个场景元素（60 行样式卡片项与 1 枚带 `animate-spin` 旋转图标的按钮）连续 60 帧
/// （60Hz / 16.667ms 步进，跨越 1000ms 周期回绕）的 Tier-1C 增量变换路径测量：验证零全量重建、
/// 零布局重算、零无障碍树重建与极低每帧分配。
fn spinner_tier1c_60f() -> PerfResult<Measurement> {
    const BUTTONS: usize = 60;
    const FRAMES: usize = 60;

    let mut app = Runtime::new();
    let store = app
        .setup(Store::new)
        .map_err(|error| fail(error.to_string()))?;
    let window = app
        .open_window("main", move |_| {
            let rows = memo(move || store.rows(Filter::All));
            view! {
                <view class="flex flex-col gap-3 p-4 w-full h-full bg-[#101010] text-[#e5e5e5]">
                    <view class="flex flex-row items-center gap-2">
                        <button
                            aria:label="seed"
                            class="h-[32px] px-3 rounded-md bg-[#2563eb] text-[#ffffff] flex flex-row items-center gap-2"
                            on:click={move || {
                                let mut tx = Transaction::new();
                                for index in 0..BUTTONS {
                                    tx = tx.write(store.insert(format!("Action {index:02}")));
                                }
                                let _ = tx.finish();
                            }}
                        >
                            <icon name="loader-2" class="w-4 h-4 animate-spin" />
                            <text>"Loading"</text>
                        </button>
                    </view>
                    <view class="flex flex-row flex-wrap gap-2">
                        <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                            {move |row: RowView<TodoRow>| {
                                let label = row.get().title.clone();
                                view! {
                                    <view class="h-[32px] px-3 rounded-md border border-[#333333] bg-[#1e1e1e] flex flex-row items-center gap-1.5">
                                        <text>{once(label)}</text>
                                    </view>
                                }
                            }}
                        </For>
                    </view>
                </view>
            }
        })
        .map_err(|error| fail(error.to_string()))?;
    app.click_label("seed")
        .map_err(|error| fail(error.to_string()))?;
    let mut harness = WindowHarness::new(app, window, true)?;
    harness.enable_a11y()?;

    let samples = SampleSet::run(|| {
        repeat(FRAMES, || {
            harness.advance_motion(std::time::Duration::from_micros(16_667));
            harness.measure_scene()
        })
    })?;
    Ok(Measurement {
        counters: samples.max,
        limits: limits(&[
            ("changed_turns", 0),
            ("snapshot_roots_built", 0),
            ("snapshot_nodes_rebuilt", 0),
            ("snapshot_nodes_copied", 0),
            ("bindings_evaluated", 0),
            ("memo_recomputed", 0),
            ("scene_builds", 1),
            ("layout_full_rebuilds", 0),
            ("layout_nodes_recomputed", 0),
            ("styles_resolved", 0),
            // 单枚旋转叶节点走 Tier-1C 原地更新，跨越 1000ms 周期回绕全程零全量发射、零 UIA 重建。
            ("nodes_emitted", 2),
            ("records_compared", 2),
            ("ops_encoded", 16),
            ("uia_nodes_built", 0),
            ("allocations", 512),
        ]),
        times_ns: samples.times_ns,
        repeats: FRAMES,
        clock_ns: samples.clock_ns,
        notes: vec![String::from(
            "60 consecutive 60Hz (16.667ms) frames (crossing the 1000ms wrap-around) of an animate-spin icon button beside 60 styled card items (126 scene elements) on Tier-1C incremental transform patch",
        )],
    })
}
