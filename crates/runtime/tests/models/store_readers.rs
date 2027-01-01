//! 类型擦除 Store 读取器的回收与报告。
//!
//! `Field` 句柄按 `StoreId` 读取；Store 释放后读取器条目必须从
//! `StorageReport`/`MemoryReport` 消失，而不是随 Store churn 增长。

#![allow(unused_braces)]

use std::cell::RefCell;
use std::rc::Rc;

use zenui_macro::{component, view};
use zenui_runtime::model::{FieldDef, FieldId, FilterId, FilterSpec, SchemaBuilder};
use zenui_runtime::prelude::*;

#[derive(Clone, Debug, PartialEq)]
struct Note {
    key: u32,
    text: String,
}

impl Row for Note {
    type Key = u32;

    fn key(&self) -> u32 {
        self.key
    }
}

const TEXT: FieldId = FieldId::new(0);
const ALL: FilterId = FilterId::new(0);

struct AllNotes;

impl FilterSpec<Note> for AllNotes {
    fn id(&self) -> FilterId {
        ALL
    }

    fn watched_fields(&self) -> &'static [FieldId] {
        &[]
    }

    fn matches(&self, _row: &Note) -> bool {
        true
    }
}

/// 每次挂载都创建新的 Store；`For` 挂载时登记一个类型擦除读取器。
#[component]
fn ReaderBranch() -> MountResult<MountPlan> {
    let store = note_store();
    let rows = store.rows(AllNotes)?;
    view! {
        <view>
            <For each={rows} key={|note: &Note| note.key}>
                {move |row: RowView<Note>| view! { <text>{once(row.get().text.clone())}</text> }}
            </For>
        </view>
    }
}

#[component]
fn ReaderChurn() -> MountResult<MountPlan> {
    let open = signal(false);
    view! {
        <view>
            <button aria:label="toggle" on:click={move || open.set(!open.get())}>"Toggle"</button>
            <Show when={open}>
                <ReaderBranch />
            </Show>
        </view>
    }
}

fn note_store() -> RowStore<Note> {
    let schema = SchemaBuilder::new()
        .field(FieldDef::comparing(TEXT, |row: &Note| &row.text))
        .filter(AllNotes)
        .build()
        .expect("note schema");
    RowStore::new(schema)
}

#[test]
fn released_store_readers_leave_storage_accounting() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <ReaderChurn /> }).expect("mount");
    // 惰性初始化的 Todo Store 未触及时不占读取器条目；以空基线为参照，挂载项各增 1。
    let baseline = app.storage_report();
    let baseline_memory = app.memory_report();
    assert_eq!(
        baseline.store_reader_entries, baseline.store_readers,
        "a fresh runtime has no released reader entries: {baseline:?}"
    );
    assert_eq!(baseline_memory.live_store_readers, baseline.store_readers);

    for round in 0..5 {
        app.click_label("toggle").expect("mount the branch");
        let mounted = app.storage_report();
        assert_eq!(
            mounted.store_readers,
            baseline.store_readers + 1,
            "round {round}: the live Store registers one reader: {mounted:?}"
        );
        assert_eq!(
            mounted.store_reader_entries,
            baseline.store_reader_entries + 1,
            "round {round}: the raw map holds the mounted reader: {mounted:?}"
        );
        let memory = app.memory_report();
        assert_eq!(memory.live_store_readers, baseline.store_readers + 1);
        assert!(
            memory.store_reader_bytes > baseline_memory.store_reader_bytes,
            "round {round}: the live reader contributes bytes: {memory:?}"
        );
        assert!(
            memory.store_reader_bytes > 0,
            "round {round}: live reader accounting is non-zero: {memory:?}"
        );

        app.click_label("toggle").expect("unmount the branch");
        let released = app.storage_report();
        assert_eq!(
            released.store_readers, baseline.store_readers,
            "round {round}: the released Store's reader is not live: {released:?}"
        );
        assert_eq!(
            released.store_reader_entries, baseline.store_reader_entries,
            "round {round}: turn-end reclamation removes the raw entry; live filtering \
             must not be the only reason the count drops: {released:?}"
        );
        let memory = app.memory_report();
        assert_eq!(
            memory.live_store_readers, baseline.store_readers,
            "round {round}: the report follows live Stores: {memory:?}"
        );
        assert_eq!(
            memory.store_reader_bytes, baseline_memory.store_reader_bytes,
            "round {round}: reader bytes do not grow with Store churn: {memory:?}"
        );
    }
}

#[test]
fn a_live_store_keeps_its_reader_across_window_release() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let initial = app.storage_report();
    let initial_memory = app.memory_report();
    let store = note_store();
    let window = app
        .open_window("main", {
            let store = store.clone();
            move |_| {
                let store = store.clone();
                view! { <NoteList store={store} /> }
            }
        })
        .expect("open the window");
    let mounted = app.storage_report();
    assert_eq!(
        mounted.store_readers,
        initial.store_readers + 1,
        "the mounted For registered its reader: {mounted:?}"
    );
    assert_eq!(
        mounted.store_reader_entries,
        initial.store_reader_entries + 1,
        "the raw map holds the mounted reader: {mounted:?}"
    );

    // 应用仍持有 Store：窗口关闭释放界面，但读取器仍然命中存活 Store。
    app.close_window(window).expect("close the window");
    let after = app.storage_report();
    assert_eq!(
        after.store_readers,
        initial.store_readers + 1,
        "the application-owned Store keeps its reader: {after:?}"
    );
    assert_eq!(
        after.store_reader_entries,
        initial.store_reader_entries + 1,
        "the entry stays while its Store is alive: {after:?}"
    );
    drop(store);
    let unreclaimed = app.storage_report();
    assert_eq!(
        unreclaimed.store_readers, initial.store_readers,
        "the live count filters the released Store immediately: {unreclaimed:?}"
    );
    assert_eq!(
        unreclaimed.store_reader_entries,
        initial.store_reader_entries + 1,
        "the raw map keeps the dead entry until a lifecycle reclaim: {unreclaimed:?}"
    );
    // 原始映射仍持有死条目时，live 计数与字节已经不把它计入。
    let unreclaimed_memory = app.memory_report();
    assert_eq!(
        unreclaimed_memory.live_store_readers, initial_memory.live_store_readers,
        "a dead entry is filtered from the live count while it is still in the raw map: \
         {unreclaimed_memory:?}"
    );
    assert_eq!(
        unreclaimed_memory.store_reader_bytes, initial_memory.store_reader_bytes,
        "a dead entry contributes no reader bytes: {unreclaimed_memory:?}"
    );
    // 报告只观察；turn 开始会回收已释放 Store 的条目。
    app.drive_tasks()
        .expect("a turn boundary reclaims released readers");
    let released = app.storage_report();
    assert_eq!(
        released.store_readers, initial.store_readers,
        "the released Store's reader is not live: {released:?}"
    );
    assert_eq!(
        released.store_reader_entries, initial.store_reader_entries,
        "the raw entry is reclaimed at the next turn: {released:?}"
    );
}

#[component]
fn NoteList(store: RowStore<Note>) -> MountResult<MountPlan> {
    let rows = store.rows(AllNotes)?;
    view! {
        <view>
            <For each={rows} key={|note: &Note| note.key}>
                {move |row: RowView<Note>| view! { <text>{once(row.get().text.clone())}</text> }}
            </For>
        </view>
    }
}

fn seeded_note_store() -> RowStore<Note> {
    let store = note_store();
    store
        .insert(Note {
            key: 1,
            text: String::from("boom"),
        })
        .expect("seed note outside runtime phase");
    store
}

/// 每次打开都接手一个预填充好的组件本地 Store 并登记 `For` 读取器，然后行 factory 失败。
#[component]
fn BrokenRows(store: RowStore<Note>) -> MountResult<MountPlan> {
    let rows = store.rows(AllNotes)?;
    view! {
        <view>
            <For each={rows} key={|note: &Note| note.key}>
                {move |_row: RowView<Note>| -> MountResult<MountPlan> {
                    Err(MountError::Component("row factory failure"))
                }}
            </For>
        </view>
    }
}

#[test]
fn failed_opens_reclaim_their_store_readers() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let pending: Rc<RefCell<Option<RowStore<Note>>>> = Rc::new(RefCell::new(None));
    {
        let pending = Rc::clone(&pending);
        app.declare_windows(move |catalog| {
            let pending = Rc::clone(&pending);
            catalog.window(WindowSpec::new("bad").primary(), move |_| {
                let store = pending.borrow_mut().take().expect("round store");
                view! { <BrokenRows store={store} /> }
            })?;
            Ok(())
        })
        .expect("declare the failing window");
    }
    let baseline = app.storage_report();
    let baseline_memory = app.memory_report();

    for round in 0..4 {
        *pending.borrow_mut() = Some(seeded_note_store());
        let error = app.show("bad").expect_err("the row factory fails");
        assert!(
            matches!(error, WindowError::Mount(MountError::FactoryFailed(_))),
            "round {round}: unexpected error: {error:?}"
        );
        let report = app.storage_report();
        assert_eq!(
            report.store_readers, baseline.store_readers,
            "round {round}: no live reader survives the failed open: {report:?}"
        );
        assert_eq!(
            report.store_reader_entries, baseline.store_reader_entries,
            "round {round}: the failed open reclaims its dead reader instead of growing \
             the raw map: {report:?}"
        );
        let memory = app.memory_report();
        assert_eq!(
            memory.live_store_readers, baseline_memory.live_store_readers,
            "round {round}: live reader accounting is stable: {memory:?}"
        );
        assert_eq!(
            memory.store_reader_bytes, baseline_memory.store_reader_bytes,
            "round {round}: dead reader bytes are reclaimed with the failed open: {memory:?}"
        );
    }
}

#[test]
fn failed_mounts_reclaim_their_store_readers() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let baseline = app.storage_report();
    let baseline_memory = app.memory_report();

    for round in 0..4 {
        let store = seeded_note_store();
        let error = app
            .mount(move || view! { <BrokenRows store={store} /> })
            .expect_err("the row factory fails");
        assert!(
            matches!(error, MountError::FactoryFailed(_)),
            "round {round}: unexpected error: {error:?}"
        );
        let report = app.storage_report();
        assert_eq!(
            report.store_readers, baseline.store_readers,
            "round {round}: no live reader survives the failed root mount: {report:?}"
        );
        assert_eq!(
            report.store_reader_entries, baseline.store_reader_entries,
            "round {round}: the failed root mount reclaims its dead reader instead of \
             growing the raw map: {report:?}"
        );
        let memory = app.memory_report();
        assert_eq!(
            memory.live_store_readers, baseline_memory.live_store_readers,
            "round {round}: live reader accounting is stable: {memory:?}"
        );
        assert_eq!(
            memory.store_reader_bytes, baseline_memory.store_reader_bytes,
            "round {round}: dead reader bytes are reclaimed with the failed mount: {memory:?}"
        );
    }
}

/// 每次刷新都接手新的预填充 Store 并登记 `For` 读取器，然后在行 factory 失败。
/// 失败的结构刷新没有发布分支，Store 随 factory 返回释放。
#[component]
fn RefreshBrokenRowsHost(pending: Rc<RefCell<Option<RowStore<Note>>>>) -> MountResult<MountPlan> {
    let gate = signal(0_u32);
    let when = memo(move || gate.get() > 0);
    let branch = ChildrenFactory::from(move || {
        let store = pending.borrow_mut().take().expect("round store");
        view! { <BrokenRows store={store} /> }
    });
    view! {
        <view>
            <button
                aria:label="arm"
                on:click={move || gate.set(gate.get() + 1)}
            >"Arm"</button>
            <RefreshShowSlot when={when} then={branch} />
        </view>
    }
}

#[component]
fn RefreshShowSlot(when: Memo<bool>, then: ChildrenFactory) -> MountResult<MountPlan> {
    Ok(MountPlan::new(vec![zenui_runtime::view::show(
        when, then, None,
    )]))
}

#[test]
fn failed_turns_reclaim_their_store_readers() {
    let pending: Rc<RefCell<Option<RowStore<Note>>>> = Rc::new(RefCell::new(None));
    let mut app = Runtime::with_clock(FakeClock::new());
    {
        let pending = Rc::clone(&pending);
        app.mount(move || view! { <RefreshBrokenRowsHost pending={pending} /> })
            .expect("mount the failing branch host");
    }
    let baseline = app.storage_report();
    let baseline_memory = app.memory_report();

    for round in 0..4 {
        *pending.borrow_mut() = Some(seeded_note_store());
        let report = app
            .click_label("arm")
            .expect("the failed structure turn is contained");
        assert!(
            report
                .errors()
                .iter()
                .any(|error| matches!(error, TurnError::FactoryFailed(_))),
            "round {round}: the branch row factory fails: {:?}",
            report.errors()
        );
        let storage = app.storage_report();
        assert_eq!(
            storage.store_readers, baseline.store_readers,
            "round {round}: no live reader survives the failed refresh: {storage:?}"
        );
        assert_eq!(
            storage.store_reader_entries, baseline.store_reader_entries,
            "round {round}: the failed refresh reclaims its dead reader instead of \
             growing the raw map: {storage:?}"
        );
        let memory = app.memory_report();
        assert_eq!(
            memory.live_store_readers, baseline_memory.live_store_readers,
            "round {round}: live reader accounting is stable: {memory:?}"
        );
        assert_eq!(
            memory.store_reader_bytes, baseline_memory.store_reader_bytes,
            "round {round}: dead reader bytes are reclaimed with the failed refresh: {memory:?}"
        );
    }
}

/// 直接驱动公开 `Runtime::refresh()` 的失败重试：与 turn 入口共用
/// `refresh_internal` 的读取器回收，保证反复失败的公开刷新同样不增长
/// 读取器映射。
#[test]
fn failed_public_refreshes_reclaim_their_store_readers() {
    let pending: Rc<RefCell<Option<RowStore<Note>>>> = Rc::new(RefCell::new(None));
    let mut app = Runtime::with_clock(FakeClock::new());
    {
        let pending = Rc::clone(&pending);
        app.mount(move || view! { <RefreshBrokenRowsHost pending={pending} /> })
            .expect("mount the failing branch host");
    }
    *pending.borrow_mut() = Some(seeded_note_store());
    app.click_label("arm")
        .expect("arm the failing branch and settle the first failure");
    let baseline = app.storage_report();
    let baseline_memory = app.memory_report();

    for round in 0..4 {
        *pending.borrow_mut() = Some(seeded_note_store());
        let report = app.refresh().expect("the failed refresh is contained");
        assert!(
            report
                .errors()
                .iter()
                .any(|error| matches!(error, MountError::FactoryFailed(_))),
            "round {round}: the branch row factory fails on the public refresh: {:?}",
            report.errors()
        );
        let storage = app.storage_report();
        assert_eq!(
            storage.store_readers, baseline.store_readers,
            "round {round}: no live reader survives the failed public refresh: {storage:?}"
        );
        assert_eq!(
            storage.store_reader_entries, baseline.store_reader_entries,
            "round {round}: the failed public refresh reclaims its dead reader instead of \
             growing the raw map: {storage:?}"
        );
        let memory = app.memory_report();
        assert_eq!(
            memory.live_store_readers, baseline_memory.live_store_readers,
            "round {round}: live reader accounting is stable: {memory:?}"
        );
        assert_eq!(
            memory.store_reader_bytes, baseline_memory.store_reader_bytes,
            "round {round}: dead reader bytes are reclaimed with the failed public refresh: \
             {memory:?}"
        );
    }
}
