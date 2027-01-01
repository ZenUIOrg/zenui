//! 公共 API 的确定性 headless golden trace。
//!
//! `crates/app/tests/app/golden/todolist_headless.trace` 由 `zenui-app` 直接驱动
//! `zenui-core` 的模型运行时生成，包含 `zenui-app` 内部的 `ViewId` 与计数器
//! 投影；它无法在不依赖 `zenui-app` 内部实现的情况下复现。本 fixture 因此
//! 用 `zenui` 的公开 Runtime 重写同一 Todo 场景，只记录公开可观察量：已提交
//! 文本、挂载行数、快照节点数与 revision、存活源与卸载计数。场景语义与原
//! trace 对齐（增删、完成、过滤、重排），格式与统计口径不同。
//!
//! 更新 fixture：以 `UPDATE_GOLDEN=1` 运行本测试会重写
//! `tests/public_sdk/golden/todolist_public.trace`，随后不带该变量重跑以验证。

#![allow(unused_braces)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use zenui::model::{FieldDef, FieldId, FilterId, FilterSpec, SchemaBuilder, StoreError};
use zenui::prelude::*;

const GOLDEN: &str = include_str!("golden/todolist_public.trace");

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ListFilter {
    All,
    Active,
}

#[derive(Clone, Debug)]
struct TaskRow {
    id: u64,
    title: String,
    completed: bool,
}

impl Row for TaskRow {
    type Key = u64;

    fn key(&self) -> u64 {
        self.id
    }
}

const TITLE_FIELD: FieldId = FieldId::new(0);
const COMPLETED_FIELD: FieldId = FieldId::new(1);
const ALL_FILTER: FilterId = FilterId::new(0);
const ACTIVE_FILTER: FilterId = FilterId::new(1);

struct AllTasks;
impl FilterSpec<TaskRow> for AllTasks {
    fn id(&self) -> FilterId {
        ALL_FILTER
    }
    fn watched_fields(&self) -> &'static [FieldId] {
        &[]
    }
    fn matches(&self, _row: &TaskRow) -> bool {
        true
    }
}

struct ActiveTasks;
impl FilterSpec<TaskRow> for ActiveTasks {
    fn id(&self) -> FilterId {
        ACTIVE_FILTER
    }
    fn watched_fields(&self) -> &'static [FieldId] {
        &[COMPLETED_FIELD]
    }
    fn matches(&self, row: &TaskRow) -> bool {
        !row.completed
    }
}

#[component]
fn GoldenTodo() -> MountResult<MountPlan> {
    let schema = SchemaBuilder::new()
        .field(FieldDef::comparing(TITLE_FIELD, |r: &TaskRow| &r.title))
        .field(FieldDef::comparing(COMPLETED_FIELD, |r: &TaskRow| {
            &r.completed
        }))
        .filter(AllTasks)
        .filter(ActiveTasks)
        .build()
        .expect("schema");
    let store = RowStore::new(schema);
    let next_id = Rc::new(Cell::new(1u64));
    let filter = signal(ListFilter::All);
    let store_rows = store.clone();
    let rows = memo(move || {
        let fid = match filter.get() {
            ListFilter::All => ALL_FILTER,
            ListFilter::Active => ACTIVE_FILTER,
        };
        store_rows.watch_rows(fid).expect("filter")
    });
    let store_rem = store.clone();
    let remaining = memo(move || {
        format!(
            "{} remaining",
            store_rem.watch_rows(ACTIVE_FILTER).expect("active").len()
        )
    });
    let ids: Rc<RefCell<Vec<RowId>>> = Rc::new(RefCell::new(Vec::new()));

    let seed_ids = ids.clone();
    let toggle_ids = ids.clone();
    let delete_ids = ids.clone();
    let reorder_ids = ids.clone();
    let store_seed = store.clone();
    let next_seed = next_id.clone();
    let store_toggle = store.clone();
    let store_reorder = store.clone();
    let store_delete = store.clone();
    let store_clear = store.clone();
    let store_insert_d = store.clone();

    view! {
        <view>
            <text>{remaining}</text>
            <button on:click={move || {
                let _ = store_seed.transaction(|tx| {
                    for title in ["A", "B", "C"] {
                        let id = next_seed.get();
                        next_seed.set(id + 1);
                        tx.insert(TaskRow {
                            id,
                            title: String::from(title),
                            completed: false,
                        })?;
                    }
                    Ok::<_, StoreError>(())
                });
                *seed_ids.borrow_mut() = store_seed.ids();
            }}>"Seed"</button>
            <button on:click={move || {
                if let Some(&id) = toggle_ids.borrow().get(1) {
                    let _ = store_toggle.update(id, |r| r.completed = true);
                }
            }}>"Toggle B"</button>
            <button on:click={move || filter.set(ListFilter::Active)}>"Filter Active"</button>
            <button on:click={move || filter.set(ListFilter::All)}>"Filter All"</button>
            <button on:click={move || {
                let ids = reorder_ids.borrow();
                if ids.len() == 3 {
                    let _ = store_reorder.reorder(&[ids[2], ids[0], ids[1]]);
                }
            }}>"Reorder"</button>
            <button on:click={move || {
                if let Some(&id) = delete_ids.borrow().first() {
                    let _ = store_delete.remove(id);
                }
            }}>"Delete A"</button>
            <button on:click={move || {
                let _ = store_clear.transaction(|tx| {
                    for row in tx.ids() {
                        if tx.get(row).is_some_and(|r| r.completed) {
                            tx.remove(row)?;
                        }
                    }
                    Ok::<_, StoreError>(())
                });
            }}>"Clear Done"</button>
            <button on:click={move || {
                let id = next_id.get();
                next_id.set(id + 1);
                let _ = store_insert_d.insert(TaskRow {
                    id,
                    title: String::from("D"),
                    completed: false,
                });
            }}>"Insert D"</button>
            <For each={rows} store={store} key={|row: &TaskRow| row.id}>
                {move |row: RowView<TaskRow>| {
                    // 行标签在挂载时取一次快照，只有行集与 `remaining` 随提交更新；
                    // trace 因此同时记录行窗口（rows）与剩余计数。
                    let snapshot = row.get();
                    let state = if snapshot.completed { "done" } else { "open" };
                    view! { <text>{once(format!("{}:{state}", snapshot.title))}</text> }
                }}
            </For>
        </view>
    }
}

fn record_trace_step(out: &mut String, name: &str, runtime: &Runtime) {
    let texts = runtime.texts().join("|");
    let snapshot = runtime.presentation().expect("a committed snapshot");
    out.push_str(&format!("[step {name}]\n"));
    out.push_str(&format!(
        "  texts={}\n",
        if texts.is_empty() { "-" } else { &texts }
    ));
    out.push_str(&format!(
        "  rows={} nodes={} revision={} live_signals={} live_memos={} unmounts={}\n\n",
        runtime.for_items().len(),
        snapshot.node_count(),
        snapshot.revision(),
        runtime.live_signals(),
        runtime.live_memos(),
        runtime.unmounts(),
    ));
}

fn trace() -> String {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| view! { <GoldenTodo /> })
        .expect("mount the golden scenario");

    let mut out = String::from("zenui conformance golden v1\nscenario=todolist-public-api\n\n");
    record_trace_step(&mut out, "01 empty", &runtime);

    for (name, action) in [
        ("02 seed", "Seed"),
        ("03 toggle-b", "Toggle B"),
        ("04 filter-active", "Filter Active"),
        ("05 reorder", "Reorder"),
        ("06 delete-a", "Delete A"),
        ("07 clear-done", "Clear Done"),
        ("08 insert-d", "Insert D"),
        ("09 filter-all", "Filter All"),
    ] {
        runtime
            .click_text(action)
            .expect("drive the golden scenario");
        record_trace_step(&mut out, name, &runtime);
    }

    let summary = runtime.presentation().expect("a committed snapshot");
    out.push_str("[summary]\n");
    out.push_str(&format!(
        "  steps=9 rows={} nodes={} revision={} unmounts={}\n",
        runtime.for_items().len(),
        summary.node_count(),
        summary.revision(),
        runtime.unmounts(),
    ));
    out
}

#[test]
fn golden_trace_matches_the_fixture() {
    let actual = trace();
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/public_sdk/golden/todolist_public.trace"
        );
        std::fs::write(path, &actual).expect("write the golden fixture");
        return;
    }
    assert_eq!(
        actual, GOLDEN,
        "the public-API golden trace drifted from tests/public_sdk/golden/todolist_public.trace"
    );
}

#[test]
fn two_runs_are_byte_identical() {
    assert_eq!(
        trace(),
        trace(),
        "the golden trace must not depend on run state"
    );
}

#[test]
fn trace_carries_no_addresses_or_timings() {
    let actual = trace();
    for forbidden in ["0x", "Instant", "elapsed", "nanos", "micros", "thread_id"] {
        assert!(
            !actual.contains(forbidden),
            "the golden trace must not contain {forbidden:?}"
        );
    }
}
