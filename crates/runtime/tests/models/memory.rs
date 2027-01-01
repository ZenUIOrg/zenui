//! Split memory reporting for the runtime v2 close-out gates.
//!
//! The UI/For working set must follow the mounted row window, while the shared
//! `RowSet` identity projection follows the total row count and is reported
//! separately from the handles that share it.

#![allow(unused_braces)]

use zenui_macro::{component, view};
use zenui_runtime::prelude::*;

use crate::todo::{TodoFilter, TodoRow, TodoStore};

#[component]
fn List(store: TodoStore, rows: usize) -> MountResult<MountPlan> {
    let filter = signal(TodoFilter::All);
    let visible = {
        let store = store.clone();
        memo(move || store.rows(filter.get()))
    };
    let seed_store = store.clone();
    let mutate_store = store.clone();
    let row_store = store.clone();

    view! {
        <view>
            <button
                aria:label="seed"
                on:click={move || {
                    let _ = seed_store.insert_batch((0..rows).map(|index| format!("row {index:05}")));
                }}
            >"Seed"</button>
            <button
                aria:label="filter"
                on:click={move || {
                    filter.set(if filter.get() == TodoFilter::All {
                        TodoFilter::Active
                    } else {
                        TodoFilter::All
                    });
                }}
            >"Filter"</button>
            <button
                aria:label="mutate"
                on:click={move || {
                    let ids = mutate_store.ids();
                    if let Some(first) = ids.first().copied() {
                        let _ = mutate_store.remove(first);
                    }
                    let _ = mutate_store.insert("churn");
                }}
            >"Mutate"</button>
            <view>
                <For
                    each={visible}
                    store={store}
                    key={|row: &TodoRow| row.id}
                    row-height={px(20.0)}
                >
                    {move |row: RowView<TodoRow>| {
                        let row_id = row.id();
                        let completed = row_store.completed(row_id);
                        view! {
                            <view>
                                <text>{once(row.get().title.clone())}</text>
                                <checkbox
                                    aria:label={once(format!("done {}", row.get().title))}
                                    checked={completed}
                                />
                            </view>
                        }
                    }}
                </For>
            </view>
        </view>
    }
}

fn fixture(rows: usize) -> (Runtime, WindowCtx) {
    let mut app = Runtime::with_clock(FakeClock::new());
    let store = app.setup(TodoStore::new).expect("application setup");
    let window = app
        .open_window("main", move |_| {
            let store = store.clone();
            view! { <List store={store} rows={rows} /> }
        })
        .expect("open the list window");
    app.click_label("seed").expect("seed the rows");
    (app, window)
}

fn band(app: &Runtime, window: WindowCtx) -> u64 {
    app.presentation_of(window)
        .expect("window snapshot")
        .row_bands()
        .first()
        .expect("a windowed list")
        .key()
}

#[test]
fn mounted_nodes_follow_the_window_while_the_rowset_follows_the_total() {
    let (small, _) = fixture(1_000);
    let (large, _) = fixture(10_000);
    let small = small.memory_report();
    let large = large.memory_report();

    // 共享投影是 8 B/行，单独计费；两套 1k/10k 行必须在字节上明显不同。
    assert!(
        small.rowset_bytes >= 1_000 * 8,
        "the shared projection counts every row: {small:?}"
    );
    assert!(
        large.rowset_bytes >= 10_000 * 8,
        "the shared projection counts every row: {large:?}"
    );
    assert!(
        large.rowset_bytes > small.rowset_bytes * 5,
        "RowSet bytes scale with the total row count: small={small:?} large={large:?}"
    );

    // UI/For 持久内存只看默认/声明的行窗口（32 行），与总行数无关。
    assert!(
        large.mounted_node_bytes < small.mounted_node_bytes + 16 * 1024,
        "mounted nodes must follow the window, not the store: small={small:?} large={large:?}"
    );
    assert!(
        large.for_bookkeeping_bytes < small.for_bookkeeping_bytes + 16 * 1024,
        "For bookkeeping must follow the window: small={small:?} large={large:?}"
    );

    // 缓存、For 的已提交投影、memo 值与绑定槽共享同一个 Arc。
    assert!(
        large.rowset_shared_count >= 2,
        "the shared projection has multiple live handles: {large:?}"
    );
    assert_eq!(
        large.rowset_count, 1,
        "only the All projection is materialized: {large:?}"
    );
}

/// 与 [`List`] 相同的 10k 行窗口化列表，放在固定高度的滚动容器里。
#[component]
fn NestedList(store: TodoStore, rows: usize) -> MountResult<MountPlan> {
    let visible = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let seed_store = store.clone();
    let row_store = store.clone();

    view! {
        <view>
            <button
                aria:label="seed"
                on:click={move || {
                    let _ = seed_store.insert_batch((0..rows).map(|index| format!("row {index:05}")));
                }}
            >"Seed"</button>
            <view
                aria:label="list"
                class="overflow-y-auto"
                style:height={once(px(200.0))}
            >
                <view class="gap-0">
                    <For
                        each={visible}
                        store={store}
                        key={|row: &TodoRow| row.id}
                        row-height={px(20.0)}
                    >
                        {move |row: RowView<TodoRow>| {
                            let row_id = row.id();
                            let completed = row_store.completed(row_id);
                            view! {
                                <view>
                                    <text>{once(row.get().title.clone())}</text>
                                    <checkbox
                                        aria:label={once(format!("done {}", row.get().title))}
                                        checked={completed}
                                    />
                                </view>
                            }
                        }}
                    </For>
                </view>
            </view>
        </view>
    }
}

fn nested_fixture(rows: usize) -> (Runtime, WindowCtx) {
    let mut app = Runtime::with_clock(FakeClock::new());
    let store = app.setup(TodoStore::new).expect("application setup");
    let window = app
        .open_window("main", move |_| {
            let store = store.clone();
            view! { <NestedList store={store} rows={rows} /> }
        })
        .expect("open the nested list window");
    app.click_label("seed").expect("seed the rows");
    (app, window)
}

#[test]
fn a_nested_scroll_container_keeps_the_mounted_set_at_window_size() {
    let (mut app, window) = nested_fixture(10_000);
    let snapshot = app.presentation_of(window).expect("window snapshot");
    let band = snapshot.row_bands()[0];
    let list = snapshot
        .find_label("list")
        .expect("the scroll container")
        .id();
    assert_eq!(band.container(), Some(list));
    assert_eq!(band.total_rows(), 10_000);
    let baseline = app.memory_report();
    assert!(
        baseline.rowset_bytes >= 10_000 * 8,
        "the shared projection counts every row: {baseline:?}"
    );

    let report = app
        .set_row_window(window, band.key(), 5_000, 32)
        .expect("move the row window inside the container");
    assert!(
        report.is_ok(),
        "the nested window turn reports no failure: {:?}",
        report.errors()
    );
    let after = app.memory_report();
    assert_eq!(
        after.live_nodes, baseline.live_nodes,
        "moving the window unmounts as many rows as it mounts: {baseline:?} -> {after:?}"
    );
    assert!(
        after.for_bookkeeping_bytes <= baseline.for_bookkeeping_bytes + 4 * 1_024,
        "For bookkeeping stays proportional to the mounted window: {baseline:?} -> {after:?}"
    );
    let snapshot = app.presentation_of(window).expect("window snapshot");
    assert_eq!(
        snapshot.row_bands()[0].first_row(),
        5_000,
        "the runtime owns the mounted window for the container's band"
    );
    assert!(
        snapshot.elements().count() < 300,
        "only the window is committed for a 10k-row list"
    );
}

#[component]
fn Payload() -> MountResult<MountPlan> {
    // 4000+ 字节的 owned 值：释放后必须从 `signal_memo_bytes` 消失。
    let draft = signal("payload-".repeat(500));
    let len = memo(move || draft.get().len().to_string());
    view! { <text>{len}</text> }
}

#[component]
fn ReactiveChurn() -> MountResult<MountPlan> {
    let open = signal(false);
    view! {
        <view>
            <button aria:label="toggle" on:click={move || open.set(!open.get())}>"Toggle"</button>
            <Show when={open}>
                <Payload />
            </Show>
        </view>
    }
}

#[test]
fn reactive_slots_recycle_and_release_owned_value_bytes() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <ReactiveChurn /> }).expect("mount");
    let baseline = app.memory_report();
    let base_storage = app.storage_report();
    assert_eq!(baseline.live_signals, 1, "only the host toggle signal");
    assert_eq!(baseline.live_memos, 0);

    app.click_label("toggle").expect("open the payload");
    let opened = app.memory_report();
    let opened_storage = app.storage_report();
    assert_eq!(opened.live_signals, 2);
    assert_eq!(opened.live_memos, 1);
    assert!(
        opened.signal_memo_bytes >= 4_000,
        "the owned payload is counted: {opened:?}"
    );

    app.click_label("toggle").expect("close the payload");
    let closed = app.memory_report();
    assert_eq!(closed.live_signals, 1);
    assert_eq!(closed.live_memos, 0);
    assert!(
        closed.signal_memo_bytes <= baseline.signal_memo_bytes + 512,
        "the released payload bytes leave the report: baseline={baseline:?} closed={closed:?}"
    );
    let closed_storage = app.storage_report();
    assert_eq!(
        closed_storage.free_signal_slots,
        base_storage.free_signal_slots + 1,
        "the payload signal returns to the free list"
    );
    assert_eq!(
        closed_storage.free_memo_slots,
        base_storage.free_memo_slots + 1,
        "the payload memo returns to the free list"
    );

    for _ in 0..20 {
        app.click_label("toggle").expect("remount the payload");
        app.click_label("toggle").expect("release the payload");
    }
    let after = app.storage_report();
    assert_eq!(
        after.signal_slots, opened_storage.signal_slots,
        "signal slots are reused instead of appended: opened={opened_storage:?} after={after:?}"
    );
    assert_eq!(
        after.memo_slots, opened_storage.memo_slots,
        "memo slots are reused instead of appended: opened={opened_storage:?} after={after:?}"
    );
    assert_eq!(
        after.binding_consumer_edges, closed_storage.binding_consumer_edges,
        "consumer edges follow the mounted payload: after={after:?}"
    );
    assert_eq!(
        after.binding_consumer_nodes, closed_storage.binding_consumer_nodes,
        "consumer nodes follow the mounted payload: after={after:?}"
    );
    let final_mem = app.memory_report();
    assert!(
        final_mem.signal_memo_bytes <= baseline.signal_memo_bytes + 512,
        "churn does not retain payload bytes: baseline={baseline:?} final={final_mem:?}"
    );
}

#[test]
fn two_windows_share_one_rowset_projection() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let store = app.setup(TodoStore::new).expect("application setup");
    app.declare_windows(move |catalog| {
        let main_store = store.clone();
        catalog.window(WindowSpec::new("main").primary(), move |_| {
            let store = main_store.clone();
            view! { <List store={store} rows={200usize} /> }
        })?;
        let side_store = store.clone();
        catalog.window(WindowSpec::new("side"), move |_| {
            let store = side_store.clone();
            view! { <List store={store} rows={200usize} /> }
        })?;
        Ok(())
    })
    .expect("declare the two windows");
    let main = app.show("main").expect("show the main window");
    let side = app.show("side").expect("show the side window");
    app.click_label("seed")
        .expect("seed through the focused window");

    let report = app.memory_report();
    assert_eq!(report.rowset_count, 1, "both windows read the All filter");
    assert!(
        report.rowset_shared_count >= 4,
        "cache, two For projections, memos and bindings share one Arc: {report:?}"
    );
    for window in [main, side] {
        assert!(
            !app.presentation_of(window)
                .expect("snapshot")
                .row_bands()
                .is_empty(),
            "both windows mount a windowed list"
        );
    }
}

#[test]
fn storage_stays_bounded_across_window_and_row_churn() {
    let (mut app, window) = fixture(1_000);
    let cycle = |app: &mut Runtime| {
        for first in [0usize, 900, 0] {
            let band = band(app, window);
            let report = app
                .set_row_window(window, band, first, 32)
                .expect("move the row window");
            assert!(
                report.is_ok(),
                "a clean window move reports no tree failure: {:?}",
                report.errors()
            );
            app.click_label("mutate").expect("remove and add a row");
        }
        app.click_label("filter").expect("hide completed");
        app.click_label("filter").expect("show all");
    };

    // 第一轮建立与 churn 历史无关的高水位。
    cycle(&mut app);
    let high = app.storage_report();
    for _ in 0..10 {
        cycle(&mut app);
    }
    let after = app.storage_report();
    assert!(
        after.node_slots <= high.node_slots + 32,
        "node slots reuse their pages: high={high:?} after={after:?}"
    );
    assert!(
        after.element_payloads <= high.element_payloads + 32,
        "element payloads reuse slots: high={high:?} after={after:?}"
    );
    assert!(
        after.binding_slots <= high.binding_slots + 128,
        "binding slots reuse cells: high={high:?} after={after:?}"
    );
    assert!(
        after.aux_slots <= high.aux_slots + 256,
        "aux lists reuse slots: high={high:?} after={after:?}"
    );
    assert!(
        after.dep_entries <= high.dep_entries + 8
            && after.consumer_edges <= high.consumer_edges + 64,
        "dependency storage does not grow with churn history: high={high:?} after={after:?}"
    );
    assert!(
        after.signal_slots == high.signal_slots && after.memo_slots == high.memo_slots,
        "no signals or memos are attached per churn: high={high:?} after={after:?}"
    );
    assert!(
        after.memo_deps_storage <= high.memo_deps_storage + 8
            && after.memo_storage_bytes == high.memo_storage_bytes
            && after.memo_deps_storage_bytes <= high.memo_deps_storage_bytes + 256,
        "memo and dependency storage are reused across churn: high={high:?} after={after:?}"
    );
    assert!(
        after.binding_consumer_edges <= high.binding_consumer_edges + 64
            && after.binding_consumer_nodes <= high.binding_consumer_nodes + 64,
        "binding consumer edges follow mounted nodes: high={high:?} after={after:?}"
    );
    assert!(
        after.field_write_entries <= high.field_write_entries + 8
            && after.write_epoch_entries <= high.write_epoch_entries + 8
            && after.pending_row_purges <= high.pending_row_purges + 8,
        "deleted rows release their interaction history: high={high:?} after={after:?}"
    );
    assert!(
        after.owner_records <= high.owner_records + 4,
        "owner records follow mounted structure: high={high:?} after={after:?}"
    );
    assert!(
        app.memory_report().owner_bytes <= 64 * 1024,
        "owner bookkeeping stays bounded: {:?}",
        app.memory_report()
    );
}

// ---- memo 依赖 arena ----
//
// 依赖列表不再内联在槽位；这里固定 arena 的语义：空依赖不占条目、重复
// 读取同一来源只登记一次、重算整体替换列表（清空后再装回同容量）、
// 依赖顺序变化不改存储、churn 后容量不按历史增长。

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum DepsMode {
    First,
    Both,
    Swapped,
}

#[component]
fn DepsHost() -> MountResult<MountPlan> {
    let first = signal(1i32);
    let second = signal(2i32);
    let mode = signal(DepsMode::First);
    let constant = memo(|| String::from("7"));
    let sum = memo(move || {
        let value = match mode.get() {
            DepsMode::First => first.get(),
            // 同一来源读两次：依赖集合只保留一条。
            DepsMode::Both => first.get() + second.get() + first.get(),
            // 与 Both 依赖相同、顺序相反。
            DepsMode::Swapped => second.get() + first.get(),
        };
        value.to_string()
    });
    view! {
        <view>
            <button aria:label="both" on:click={move || mode.set(DepsMode::Both)}>"Both"</button>
            <button aria:label="swapped" on:click={move || mode.set(DepsMode::Swapped)}>"Swapped"</button>
            <button aria:label="first-only" on:click={move || mode.set(DepsMode::First)}>"First"</button>
            <text aria:label="sum">{sum}</text>
            <text aria:label="constant">{constant}</text>
        </view>
    }
}

#[test]
fn memo_dependency_arena_replaces_lists_without_growing_storage() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <DepsHost /> }).expect("mount");
    // 按钮自身也有文本节点；用唯一数值判断 sum 的已提交内容。
    let texts = |app: &Runtime| app.texts();
    let shows = |app: &Runtime, expected: &str| texts(app).iter().any(|text| text == expected);

    // mode + first；恒量 memo 没有依赖，空列表不占条目。
    let initial = app.storage_report();
    assert_eq!(initial.memo_deps_live, 2, "{initial:?}");
    assert_eq!(initial.memo_deps_storage, 2, "{initial:?}");
    assert_eq!(initial.dep_entries, 2, "{initial:?}");
    assert_eq!(initial.consumer_edges, 2, "{initial:?}");
    assert!(
        shows(&app, "1"),
        "the sum follows the first source: {:?}",
        texts(&app)
    );

    // 重复读取 first 不复制条目；新增 second 只增加一条。侵入式 Link32 池直接复用单节点，
    // 存储高水位严格等于峰值活边数（3），无按长度分桶碎片。
    app.click_label("both").expect("read both sources");
    let both = app.storage_report();
    assert_eq!(both.memo_deps_live, 3, "{both:?}");
    assert_eq!(both.memo_deps_storage, 3, "{both:?}");
    assert_eq!(both.dep_entries, 3, "{both:?}");
    assert_eq!(both.consumer_edges, 3, "{both:?}");
    assert!(
        shows(&app, "4"),
        "first + second + first: {:?}",
        texts(&app)
    );

    // 顺序变化通过事务游标原地 diff 完成：条目数与存储均保持 3。
    app.click_label("swapped").expect("swap the read order");
    let swapped = app.storage_report();
    assert_eq!(swapped.memo_deps_live, 3, "{swapped:?}");
    assert_eq!(swapped.memo_deps_storage, 3, "{swapped:?}");
    assert!(shows(&app, "3"), "second + first: {:?}", texts(&app));

    // 清空 second 后重新装回：活边回落为 2，槽位留在空闲链表复用，反向活跃源桶即时降为 2。
    app.click_label("first-only")
        .expect("read only the first source");
    let first_only = app.storage_report();
    assert_eq!(first_only.memo_deps_live, 2, "{first_only:?}");
    assert_eq!(first_only.memo_deps_storage, 3, "{first_only:?}");
    assert_eq!(first_only.dep_entries, 2, "{first_only:?}");
    assert_eq!(first_only.consumer_edges, 2, "{first_only:?}");
    assert!(
        shows(&app, "1"),
        "the sum follows the first source: {:?}",
        texts(&app)
    );
    let first_only_memory = app.memory_report();

    // 反复切换：arena 存储按不同长度的区间计（2 与 3 两段），不随
    // 重算历史增长；报告在相同模式下回到相同形状。
    for round in 0..5 {
        for (label, expected) in [("both", "4"), ("swapped", "3"), ("first-only", "1")] {
            app.click_label(label).expect("switch the dependency set");
            assert!(
                shows(&app, expected),
                "round {round}: {label}: {:?}",
                texts(&app)
            );
        }
        let storage = app.storage_report();
        assert_eq!(
            storage.memo_deps_storage, first_only.memo_deps_storage,
            "round {round}: the arena does not grow with recompute history: {storage:?}"
        );
        assert_eq!(storage.memo_deps_live, 2, "round {round}: {storage:?}");
        assert_eq!(
            storage.memo_deps_storage_bytes, first_only.memo_deps_storage_bytes,
            "round {round}: entry capacity is reused: {storage:?}"
        );
        assert_eq!(
            app.memory_report().signal_memo_bytes,
            first_only_memory.signal_memo_bytes,
            "round {round}: dependency bytes do not accumulate"
        );
    }
}

// ---- 每行 Signal/Memo churn----
//
// 行 factory 在挂载期创建真实的每行资源（不是全局 Signal）：一个本地
// Signal 供文本输入编辑，一个绑定到它的 Memo。测试固定：
// - `set_title` 与行窗口滚动不重跑行 factory，保留仍挂载行的 NodeId；
// - 滚出窗口的行释放自己的 Signal/Memo，滚入的行创建新的；
// - 卸载整个列表后每行资源全部回到 free list；
// - 反复 churn 不增长 Signal/Memo 槽数组。

#[component]
fn PerRowResources(store: TodoStore) -> MountResult<MountPlan> {
    let open = signal(true);
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let seed_store = store.clone();
    let update_store = store.clone();
    let show_store = store.clone();
    view! {
        <view>
            <button aria:label="seed per-row" on:click={move || -> Result<(), WriteError> {
                seed_store.insert_batch((0..100u32).map(|index| format!("note {index}")))?;
                Ok(())
            }}>"Seed"</button>
            <button aria:label="update per-row" on:click={move || -> Result<(), WriteError> {
                let ids = update_store.ids();
                update_store.set_title(ids[10], "updated")?;
                Ok(())
            }}>"Update"</button>
            <button aria:label="unmount per-row" on:click={move || open.set(false)}>"Unmount"</button>
            <button aria:label="remount per-row" on:click={move || open.set(true)}>"Remount"</button>
            <Show when={open}>
                {{
                    let show_store = show_store.clone();
                    ChildrenFactory::from(move || {
                        let for_store = show_store.clone();
                        let row_store = show_store.clone();
                        view! {
                            <view class="gap-0">
                                <For
                                    each={rows}
                                    store={for_store}
                                    key={|row: &TodoRow| row.id}
                                    row-height={px(20.0)}
                                >
                                    {move |row: RowView<TodoRow>| {
                                        let id = row.key();
                                        let row_id = row.id();
                                        let title = row_store.title(row_id);
                                        let local = signal(row.get().title.clone());
                                        let derived = memo(move || format!("[{}]", local.get()));
                                        view! {
                                            <view style:height={once(px(20.0))}>
                                                <text aria:label={once(format!("row {}", id.raw()))}>{derived}</text>
                                                <text aria:label={once(format!("field {}", id.raw()))}>{title}</text>
                                                <text-input
                                                    aria:label={once(format!("edit {}", id.raw()))}
                                                    value={local}
                                                    on:input={move |value: String| local.set(value)}
                                                />
                                            </view>
                                        }
                                    }}
                                </For>
                            </view>
                        }
                    })
                }}
            </Show>
        </view>
    }
}

#[test]
fn per_row_signals_and_memos_follow_the_mounted_row_window() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let store = app.setup(TodoStore::new).expect("application setup");
    app.declare_windows(move |catalog| {
        catalog.window(WindowSpec::new("main").primary(), move |_| {
            let store = store.clone();
            view! { <PerRowResources store={store} /> }
        })
    })
    .expect("declare the per-row window");
    let window = app.show("main").expect("show the per-row window");

    let baseline = app.memory_report();
    assert_eq!(
        baseline.live_signals, 1,
        "only the open-toggle Signal before seeding"
    );
    assert_eq!(
        baseline.live_memos, 1,
        "only the rows projection Memo before seeding"
    );

    app.click_label("seed per-row").expect("seed the notes");
    let mounted = app.memory_report();
    assert_eq!(
        mounted.live_signals, 33,
        "the toggle plus one Signal per mounted row (32-row window): {mounted:?}"
    );
    assert_eq!(
        mounted.live_memos, 33,
        "the rows Memo plus one Memo per mounted row: {mounted:?}"
    );
    let first_storage = app.storage_report();
    assert_eq!(first_storage.signal_slots, 33);
    assert_eq!(first_storage.memo_slots, 33);

    let snapshot = app.presentation_of(window).expect("snapshot");
    let labels: Vec<String> = snapshot
        .elements()
        .filter_map(|element| element.label().map(str::to_owned))
        .filter(|label| label.starts_with("row "))
        .collect();
    assert_eq!(labels.len(), 32, "only the mounted window has row labels");
    let row_label = labels[10].clone();
    let raw = row_label.trim_start_matches("row ");
    let field_label = format!("field {raw}");
    let edit_label = format!("edit {raw}");
    let label_node = snapshot
        .find_label(&row_label)
        .expect("the tracked row")
        .id();
    let edit_node = snapshot
        .find_label(&edit_label)
        .expect("the tracked editor")
        .id();
    assert_eq!(
        snapshot
            .find_label(&field_label)
            .expect("the tracked field")
            .text(),
        "note 10",
        "the field binding starts from the model"
    );

    // 行数据更新：绑定更新，行 factory 不重跑，NodeId 与每行资源不变。
    app.click_label("update per-row")
        .expect("update the tracked row");
    let updated_snapshot = app.presentation_of(window).expect("snapshot");
    assert_eq!(
        updated_snapshot
            .find_label(&field_label)
            .expect("the tracked field")
            .text(),
        "updated",
        "the Field binding follows set_title"
    );
    assert_eq!(
        updated_snapshot
            .find_label(&row_label)
            .expect("the tracked row")
            .id(),
        label_node,
        "a field update does not remount the row"
    );
    assert_eq!(
        updated_snapshot
            .find_label(&edit_label)
            .expect("the tracked editor")
            .id(),
        edit_node,
        "the local editor keeps its identity"
    );
    let updated = app.memory_report();
    assert_eq!(updated.live_signals, 33);
    assert_eq!(updated.live_memos, 33);

    // 行窗口滚动：重叠行保留 NodeId；滚出窗口的行释放每行资源。
    let band = app.presentation_of(window).expect("snapshot").row_bands()[0].key();
    let report = app
        .set_row_window(window, band, 10, 32)
        .expect("scroll the row window");
    assert!(
        report.is_ok(),
        "a clean row-window change reports no tree failure: {:?}",
        report.errors()
    );
    let scrolled_snapshot = app.presentation_of(window).expect("snapshot");
    assert_eq!(
        scrolled_snapshot
            .find_label(&row_label)
            .expect("the overlapping row stays mounted")
            .id(),
        label_node,
        "a row inside both windows keeps its NodeId"
    );
    assert_eq!(app.node_status(label_node), NodeStatus::Live);
    let scrolled = app.memory_report();
    assert_eq!(
        scrolled.live_signals, 33,
        "the mounted window still owns exactly 32 row Signals: {scrolled:?}"
    );
    assert_eq!(
        scrolled.live_memos, 33,
        "the mounted window still owns exactly 32 row Memos: {scrolled:?}"
    );

    // 更远的窗口完全移出被跟踪行：该行卸载，旧 NodeId 变 Stale。
    let report = app
        .set_row_window(window, band, 20, 32)
        .expect("scroll past the tracked row");
    assert!(
        report.is_ok(),
        "the second scroll reports no tree failure: {:?}",
        report.errors()
    );
    assert_eq!(
        app.node_status(label_node),
        NodeStatus::Stale,
        "a row outside the window is unmounted"
    );
    assert_eq!(
        app.memory_report().live_signals,
        33,
        "the window still owns exactly 32 row Signals"
    );

    // 滚回第一窗口：被跟踪行重新挂载，得到新的 NodeId。
    let report = app
        .set_row_window(window, band, 0, 32)
        .expect("scroll back");
    assert!(
        report.is_ok(),
        "the scroll back reports no tree failure: {:?}",
        report.errors()
    );
    let remounted_snapshot = app.presentation_of(window).expect("snapshot");
    let remounted = remounted_snapshot
        .find_label(&row_label)
        .expect("the tracked row is mounted again")
        .id();
    assert_ne!(
        remounted, label_node,
        "a row that left and re-entered the window gets a fresh identity"
    );
    assert_eq!(app.node_status(remounted), NodeStatus::Live);

    // 卸载整个列表：每行资源释放。
    app.click_label("unmount per-row")
        .expect("unmount the rows");
    let unmounted = app.memory_report();
    assert_eq!(
        unmounted.live_signals, 1,
        "only the unmount toggle's Signal survives: {unmounted:?}"
    );
    assert_eq!(
        unmounted.live_memos, 1,
        "only the rows projection Memo survives: {unmounted:?}"
    );
    let empty_storage = app.storage_report();
    assert_eq!(
        empty_storage.free_signal_slots,
        empty_storage.signal_slots - 1,
        "every row Signal slot is back in the free list: {empty_storage:?}"
    );
    assert_eq!(
        empty_storage.free_memo_slots,
        empty_storage.memo_slots - 1,
        "every row Memo slot is back in the free list: {empty_storage:?}"
    );
    let unmounted_bytes = unmounted.signal_memo_bytes;
    // 行窗口滚动可能在同一次结构 turn 里先挂新行、后释放旧行，槽数组
    // 因此有一次性的高水位。churn 基线取第一次卸载之后：之后的每次
    // 挂载必须只复用 free list，不再追加槽位。
    let churn_baseline = app.storage_report();

    // 重复 churn：槽数组不按挂载历史增长，卸载后的内存报告回到同一形状。
    for round in 0..5 {
        app.click_label("remount per-row")
            .expect("remount the rows");
        let mounted = app.memory_report();
        assert_eq!(
            mounted.live_signals, 33,
            "round {round}: the remount owns the same per-row resources: {mounted:?}"
        );
        assert_eq!(mounted.live_memos, 33);
        app.click_label("unmount per-row")
            .expect("unmount the rows again");
        let storage = app.storage_report();
        assert_eq!(
            storage.signal_slots, churn_baseline.signal_slots,
            "round {round}: Signal slots are reused, not appended: {storage:?}"
        );
        assert_eq!(
            storage.memo_slots, churn_baseline.memo_slots,
            "round {round}: Memo slots are reused, not appended: {storage:?}"
        );
        let memory = app.memory_report();
        assert_eq!(memory.live_memos, 1);
        assert_eq!(
            memory.signal_memo_bytes, unmounted_bytes,
            "round {round}: row value bytes do not accumulate: {memory:?}"
        );
    }

    app.close_window(window).expect("close the per-row window");
    let closed = app.memory_report();
    assert_eq!(closed.live_signals, 0, "the toggle Signal is released");
    assert_eq!(closed.live_memos, 0, "the rows Memo is released");
}
