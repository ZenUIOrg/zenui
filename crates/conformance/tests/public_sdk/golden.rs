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

use std::cell::RefCell;
use std::rc::Rc;

use zenui::prelude::*;

const GOLDEN: &str = include_str!("golden/todolist_public.trace");

#[component]
fn GoldenTodo() -> MountResult<MountPlan> {
    let store = Store::new();
    let filter = signal(Filter::All);
    let rows = memo(move || store.rows(filter.get()));
    let remaining = memo(move || format!("{} remaining", store.rows(Filter::Active).len()));
    let ids: Rc<RefCell<Vec<TodoId>>> = Rc::new(RefCell::new(Vec::new()));

    let seed_ids = ids.clone();
    let toggle_ids = ids.clone();
    let delete_ids = ids.clone();
    let reorder_ids = ids.clone();

    view! {
        <view>
            <text>{remaining}</text>
            <button on:click={move || {
                let _ = Transaction::new()
                    .write(store.insert("A"))
                    .write(store.insert("B"))
                    .write(store.insert("C"))
                    .finish();
                *seed_ids.borrow_mut() = store.keys(Filter::All);
            }}>"Seed"</button>
            <button on:click={move || {
                if let Some(&id) = toggle_ids.borrow().get(1) {
                    let _ = Transaction::new().write(store.set_completed(id, true)).finish();
                }
            }}>"Toggle B"</button>
            <button on:click={move || filter.set(Filter::Active)}>"Filter Active"</button>
            <button on:click={move || filter.set(Filter::All)}>"Filter All"</button>
            <button on:click={move || {
                let ids = reorder_ids.borrow();
                if ids.len() == 3 {
                    let _ = Transaction::new()
                        .write(store.reorder(&[ids[2], ids[0], ids[1]]))
                        .finish();
                }
            }}>"Reorder"</button>
            <button on:click={move || {
                if let Some(&id) = delete_ids.borrow().first() {
                    let _ = Transaction::new().write(store.remove(id)).finish();
                }
            }}>"Delete A"</button>
            <button on:click={move || {
                let _ = Transaction::new().write(store.clear_completed()).finish();
            }}>"Clear Done"</button>
            <button on:click={move || {
                let _ = Transaction::new().write(store.insert("D")).finish();
            }}>"Insert D"</button>
            <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                {move |row: RowView<TodoRow>| {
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
