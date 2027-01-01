//! 绑定表 teardown 回归：窗口关闭/退出、行窗口收缩与扩展、行删除、Show 切换、
//! 刷新期 panic 与挂载失败的路径都必须把每个绑定槽归还它所属的树表。
//!
//! 这些场景不直接读取内部计数：泄漏会让树的 `drop_binding_table` 在 debug
//! 构建里触发 live-slot 断言，测试因此失败；单元测试另有显式的槽位计数断言。

#![allow(unused_braces)]

use zenui_macro::{component, view};
use zenui_runtime::model::{FieldDef, FieldId, FilterId, FilterSpec, SchemaBuilder};
use zenui_runtime::prelude::*;

use crate::todo::{TodoFilter, TodoRow, TodoStore};

#[component]
fn Broken() -> MountResult<MountPlan> {
    Err(MountError::Component("broken sibling"))
}

#[derive(Clone, Debug, PartialEq)]
struct PanicNote {
    key: u32,
    text: String,
}

impl Row for PanicNote {
    type Key = u32;

    fn key(&self) -> u32 {
        self.key
    }
}

const PANIC_TEXT: FieldId = FieldId::new(0);
const PANIC_ALL: FilterId = FilterId::new(0);

struct AllPanicNotes;

impl FilterSpec<PanicNote> for AllPanicNotes {
    fn id(&self) -> FilterId {
        PANIC_ALL
    }

    fn watched_fields(&self) -> &'static [FieldId] {
        &[]
    }

    fn matches(&self, _row: &PanicNote) -> bool {
        true
    }
}

fn panic_store() -> RowStore<PanicNote> {
    let schema = SchemaBuilder::new()
        .field(FieldDef::comparing(PANIC_TEXT, |row: &PanicNote| &row.text))
        .filter(AllPanicNotes)
        .build()
        .expect("panic note schema");
    RowStore::new(schema)
}

/// 首帧 panic 前先创建真实资源：依赖 Store 的 `For` 读取器、两个 Signal、
/// 一个绑定到文本的 Memo 和一棵 `Show` 分支；panic 来自行 factory。
#[component]
fn PanickingRows(store: RowStore<PanicNote>) -> MountResult<MountPlan> {
    let rows = store.rows(AllPanicNotes)?;
    let visible = signal(true);
    let draft = signal(String::from("draft"));
    let derived = memo(move || format!("draft={}", draft.get()));
    view! {
        <view role="main">
            <text aria:label="stable">{once("stable")}</text>
            <text aria:label="draft">{draft}</text>
            <Show when={visible}>
                <view aria:label="branch">
                    <text>{once("branch")}</text>
                </view>
            </Show>
            <text aria:label="derived">{derived}</text>
            <For each={rows} key={|note: &PanicNote| note.key}>
                {move |_row: RowView<PanicNote>| -> MountResult<MountPlan> {
                    panic!("first refresh boom")
                }}
            </For>
        </view>
    }
}

#[component]
fn TeardownWindow(store: TodoStore) -> MountResult<MountPlan> {
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let visible = signal(true);
    let seed_store = store.clone();
    let remove_store = store.clone();
    let row_store = store.clone();
    view! {
        <view role="main">
            <button aria:label="Seed" on:click={move || -> Result<(), WriteError> {
                seed_store.insert_batch((0..60).map(|index| format!("r{index}")))?;
                Ok(())
            }}>"Seed"</button>
            <button aria:label="Remove" on:click={move || -> Result<(), WriteError> {
                let ids: Vec<RowId> = remove_store.ids().into_iter().take(5).collect();
                for row in ids {
                    remove_store.remove(row)?;
                }
                Ok(())
            }}>"Remove"</button>
            <button aria:label="Toggle" on:click={move || visible.set(!visible.get())}>"Toggle"</button>
            <view class="gap-0">
                <For each={rows} store={store} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                    {move |row: RowView<TodoRow>| {
                        let id = row.key();
                        let row_id = row.id();
                        let title = row_store.title(row_id);
                        view! {
                            <view style:height={once(px(20.0))}>
                                <Show when={visible}>
                                    <view aria:label={once(format!("Inner {}", id.raw()))}>
                                        <text>{title}</text>
                                    </view>
                                </Show>
                                <button aria:label={once(format!("Row {}", id.raw()))}>"row"</button>
                            </view>
                        }
                    }}
                </For>
            </view>
        </view>
    }
}

fn teardown_fixture() -> (Runtime, WindowCtx) {
    let mut app = Runtime::with_clock(FakeClock::new());
    let store = app.setup(TodoStore::new).expect("application setup");
    app.declare_windows(move |catalog| {
        catalog.window(
            WindowSpec::new("main").primary().sized(900, 700),
            move |_| {
                let store = store.clone();
                view! { <TeardownWindow store={store} /> }
            },
        )
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");
    (app, window)
}

#[test]
fn closing_a_window_after_row_windows_removals_and_show_toggles_releases_every_slot() {
    let (mut app, window) = teardown_fixture();
    app.click_label("Seed").expect("seed");
    let band = app.presentation_of(window).expect("snapshot").row_bands()[0].key();
    for _ in 0..8 {
        let report = app
            .set_row_window(window, band, 30, 5)
            .expect("shrink the window");
        assert!(
            report.is_ok(),
            "a clean shrink reports no tree failure: {:?}",
            report.errors()
        );
        let report = app
            .set_row_window(window, band, 0, 12)
            .expect("grow the window");
        assert!(
            report.is_ok(),
            "a clean grow reports no tree failure: {:?}",
            report.errors()
        );
        app.click_label("Toggle").expect("hide inner branches");
        app.click_label("Toggle").expect("show inner branches");
    }
    app.click_label("Remove").expect("remove rows");
    let report = app
        .set_row_window(window, band, 0, 96)
        .expect("mount all rows");
    assert!(
        report.is_ok(),
        "mounting all rows reports no tree failure: {:?}",
        report.errors()
    );
    let report = app
        .set_row_window(window, band, 10, 3)
        .expect("shrink again");
    assert!(
        report.is_ok(),
        "the final shrink reports no tree failure: {:?}",
        report.errors()
    );
    app.click_label("Toggle")
        .expect("hide inner branches again");
    app.close_window(window).expect("close the window");
}

#[test]
fn quitting_after_row_windows_and_removals_releases_every_slot() {
    let (mut app, window) = teardown_fixture();
    app.click_label("Seed").expect("seed");
    let band = app.presentation_of(window).expect("snapshot").row_bands()[0].key();
    let report = app
        .set_row_window(window, band, 20, 4)
        .expect("shrink the window");
    assert!(
        report.is_ok(),
        "the quit-path shrink reports no tree failure: {:?}",
        report.errors()
    );
    app.click_label("Remove").expect("remove rows");
    app.click_label("Toggle").expect("hide inner branches");
    app.quit().expect("quit the session");
}

#[test]
fn a_window_whose_first_refresh_panics_releases_its_bindings() {
    let fresh = Runtime::with_clock(FakeClock::new());
    let fresh_memory = fresh.memory_report();
    let fresh_storage = fresh.storage_report();

    let mut app = Runtime::with_clock(FakeClock::new());
    let seeded_store = panic_store();
    seeded_store
        .insert(PanicNote {
            key: 1,
            text: String::from("one"),
        })
        .expect("seed the panicking row");
    let pending_store = std::rc::Rc::new(std::cell::RefCell::new(Some(seeded_store)));
    {
        let pending_store = pending_store.clone();
        app.declare_windows(move |catalog| {
            catalog.window(WindowSpec::new("main").primary(), move |_| {
                if let Some(store) = pending_store.borrow_mut().take() {
                    view! { <PanickingRows store={store} /> }
                } else {
                    view! { <text>"calm"</text> }
                }
            })
        })
        .expect("declare the window");
    }
    let error = app
        .show("main")
        .expect_err("the refresh panic fails the open");
    match error {
        WindowError::Mount(MountError::FactoryPanicked(panic)) => {
            assert_eq!(
                panic.message(),
                "first refresh boom",
                "the panic comes from the first refresh's structure pass"
            );
        }
        other => panic!("expected a contained factory panic, got {other:?}"),
    }

    // 挂载确实分配了资源（否则下面的回收断言没有意义）：两个 Signal 与
    // 一个 Memo 的槽数组已经存在，且都被放回 free list。
    let storage = app.storage_report();
    assert_eq!(
        storage.signal_slots, 2,
        "the failed mount created its two signals first: {storage:?}"
    );
    assert_eq!(
        storage.memo_slots, 1,
        "the failed mount created its bound memo first: {storage:?}"
    );
    assert_eq!(
        storage.free_signal_slots, storage.signal_slots,
        "every Signal slot is released: {storage:?}"
    );
    assert_eq!(
        storage.free_memo_slots, storage.memo_slots,
        "every Memo slot is released: {storage:?}"
    );
    assert_eq!(
        storage.owner_records, 1,
        "only the application owner remains"
    );
    assert_eq!(
        storage.binding_slots, 0,
        "the window binding table is dropped: {storage:?}"
    );
    assert_eq!(storage.memo_deps_live, 0, "no memo dependency survives");
    assert_eq!(storage.dep_entries, 0, "the reverse graph is empty");
    assert_eq!(storage.consumer_edges, 0, "no consumer edge survives");
    assert_eq!(storage.binding_consumer_edges, 0);
    assert_eq!(storage.binding_consumer_nodes, 0);
    assert_eq!(storage.field_write_entries, 0);
    assert_eq!(storage.write_epoch_entries, 0);
    assert_eq!(storage.pending_row_purges, 0);
    assert_eq!(
        storage.store_readers, fresh_storage.store_readers,
        "the failed mount's generic Store reader is gone: {storage:?}"
    );
    assert_eq!(
        storage.store_reader_entries, fresh_storage.store_reader_entries,
        "the raw reader map holds no entry for the released Store: {storage:?}"
    );

    let memory = app.memory_report();
    assert_eq!(memory.live_signals, 0, "no Signal stays live: {memory:?}");
    assert_eq!(memory.live_memos, 0, "no Memo stays live: {memory:?}");
    assert_eq!(
        memory.live_nodes, 0,
        "no mounted node stays live: {memory:?}"
    );
    assert_eq!(
        memory.signal_memo_bytes, 0,
        "released Signal/Memo values leave no bytes: {memory:?}"
    );
    assert_eq!(
        memory.mounted_node_bytes, 0,
        "the failed tree leaves no mounted bytes: {memory:?}"
    );
    assert_eq!(
        memory.for_bookkeeping_bytes, 0,
        "the failed For leaves no bookkeeping bytes: {memory:?}"
    );
    assert_eq!(
        memory.rowset_count, 0,
        "the released Store's projection is not cached: {memory:?}"
    );
    assert_eq!(
        memory.live_store_readers, fresh_memory.live_store_readers,
        "released store leaves live_store_readers back at fresh baseline: {memory:?}"
    );
    assert_eq!(
        memory.store_reader_bytes, fresh_memory.store_reader_bytes,
        "the released reader contributes no bytes: {memory:?}"
    );
    let released_memory = memory;

    let window = app
        .show("main")
        .expect("the aborted activation can be retried");
    assert!(app.texts().iter().any(|text| text == "calm"));
    app.close_window(window).expect("close the calm window");
    // 失败的打开只在应用 owner 上留下可复用的 Vec 容量，不留下任何 live
    // 记录；重开/关闭后整份报告逐字段回到同一形状，不随打开历史增长。
    assert_eq!(
        app.memory_report(),
        released_memory,
        "the retried open/close returns to the post-failure report exactly"
    );
    let storage = app.storage_report();
    assert_eq!(storage.free_signal_slots, storage.signal_slots);
    assert_eq!(storage.free_memo_slots, storage.memo_slots);
    assert_eq!(storage.owner_records, 1);
    assert_eq!(
        storage.store_reader_entries,
        fresh_storage.store_reader_entries
    );
}

#[component]
fn RowsThenBroken(store: TodoStore) -> MountResult<MountPlan> {
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    view! {
        <view>
            <For each={rows} store={store} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                {move |row: RowView<TodoRow>| view! {
                    <text>{once(format!("row {}", row.key().raw()))}</text>
                }}
            </For>
            <Broken />
        </view>
    }
}

#[test]
fn a_window_mount_failure_after_spacers_releases_the_table() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let store = app.setup(TodoStore::new).expect("setup");
    app.declare_windows(move |catalog| {
        catalog.window(WindowSpec::new("main").primary(), move |_| {
            let store = store.clone();
            view! { <RowsThenBroken store={store} /> }
        })
    })
    .expect("declare the window");
    let error = app.show("main").expect_err("the sibling fails the mount");
    assert!(matches!(
        error,
        WindowError::Mount(MountError::Component("broken sibling"))
    ));
}

#[component]
fn ShowThenBroken() -> MountResult<MountPlan> {
    let shown = signal(true);
    view! {
        <view>
            <Show when={shown}>
                <view aria:label="branch">
                    <text>{once("branch text")}</text>
                    <button disabled={once(true)}>"inside"</button>
                </view>
            </Show>
            <Broken />
        </view>
    }
}

#[test]
fn a_window_mount_failure_after_a_show_branch_releases_the_table() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <ShowThenBroken /> }
        })
    })
    .expect("declare the window");
    let error = app.show("main").expect_err("the sibling fails the mount");
    assert!(matches!(
        error,
        WindowError::Mount(MountError::Component("broken sibling"))
    ));
}

#[test]
fn a_root_context_fault_with_structure_releases_the_table() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let error = app
        .mount(|| {
            let store = TodoStore::new();
            let rows = {
                let store = store.clone();
                memo(move || store.rows(TodoFilter::All))
            };
            let shown = signal(true);
            let trigger = signal(0u32);
            trigger.set(1); // idle-phase write: a context fault after the plan mounts
            view! {
                <view role="group" style:width={once(px(10.0))}>
                    <text>"root text"</text>
                    <Show when={shown}>
                        <text>{once("branch text")}</text>
                    </Show>
                    <For each={rows} store={store} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                        {move |row: RowView<TodoRow>| view! {
                            <text>{once(format!("row {}", row.key().raw()))}</text>
                        }}
                    </For>
                </view>
            }
        })
        .expect_err("the idle-phase write is a context fault");
    match error {
        MountError::Context { .. } => {}
        other => panic!("expected a context fault, got {other:?}"),
    }
}
