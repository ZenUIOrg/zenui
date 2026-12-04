#![allow(dead_code, unused_braces)]

//! 验收：泛型 `For` 在第二个模型上经 `ForSource`/`RowView` 挂载。
//!
//! 覆盖：非 Todo 模型的行工厂、RowId 身份、投影顺序与重排可见性、按已解析
//! 行快照计算键与重复检测、工厂错误/panic 保留旧映射、跨 Store 行集拒绝、
//! 静态 RowSet 快照语义，以及 Todo 行仍经同一 `ForSource` 通道挂载。

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

use zenui_macro::{component, view};
use zenui_runtime::model::{FieldDef, FieldId, FilterId, FilterSpec, SchemaBuilder};
use zenui_runtime::prelude::*;

#[derive(Clone, Debug, PartialEq)]
struct Note {
    key: u32,
    text: String,
    pinned: bool,
}

impl Row for Note {
    type Key = u32;

    fn key(&self) -> u32 {
        self.key
    }
}

const TEXT: FieldId = FieldId::new(0);
const PINNED: FieldId = FieldId::new(1);
const ALL: FilterId = FilterId::new(0);
const PINNED_ONLY: FilterId = FilterId::new(1);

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

struct PinnedNotes;

impl FilterSpec<Note> for PinnedNotes {
    fn id(&self) -> FilterId {
        PINNED_ONLY
    }

    fn watched_fields(&self) -> &'static [FieldId] {
        &[PINNED]
    }

    fn matches(&self, row: &Note) -> bool {
        row.pinned
    }
}

fn note_store() -> RowStore<Note> {
    let schema = SchemaBuilder::new()
        .field(FieldDef::comparing(TEXT, |row: &Note| &row.text))
        .field(FieldDef::comparing(PINNED, |row: &Note| &row.pinned))
        .filter(AllNotes)
        .filter(PinnedNotes)
        .build()
        .expect("note schema");
    RowStore::new(schema)
}

fn note(key: u32, text: &str) -> Note {
    Note {
        key,
        text: text.to_owned(),
        pinned: false,
    }
}

fn pinned_note(key: u32, text: &str) -> Note {
    Note {
        pinned: true,
        ..note(key, text)
    }
}

fn insert(store: &RowStore<Note>, row: Note) -> RowId {
    store.insert(row).expect("insert note").0
}

fn rows_of(app: &Runtime) -> Vec<RowId> {
    app.for_items().iter().map(|item| item.row).collect()
}

fn instances_by_row(app: &Runtime) -> BTreeMap<RowId, u64> {
    app.for_items()
        .iter()
        .map(|item| (item.row, item.instance))
        .collect()
}

/// 跟随 `Rows` 投影的列表：重排、成员迁移与字段写入都在下一次 refresh 可见。
#[component]
fn NoteList(store: RowStore<Note>) -> MountResult<MountPlan> {
    let rows = store.rows(AllNotes)?;
    view! {
        <view>
            <For each={rows} key={|note: &Note| note.key}>
                {move |row: RowView<Note>| {
                    let label = format!("note {}:{}", row.key(), row.get().text);
                    view! { <text>{once(label)}</text> }
                }}
            </For>
        </view>
    }
}

/// 记录每个 factory 收到的 RowId；用于证明身份来自 RowSet，而不是业务键。
#[component]
fn RecordedList(
    store: RowStore<Note>,
    seen: Rc<RefCell<Vec<RowId>>>,
    mounts: Rc<Cell<u32>>,
) -> MountResult<MountPlan> {
    let rows = store.rows(AllNotes)?;
    view! {
        <view>
            <For each={rows} key={|note: &Note| note.key}>
                {move |row: RowView<Note>| {
                    mounts.set(mounts.get() + 1);
                    seen.borrow_mut().push(row.id());
                    let label = format!("note {}:{}", row.key(), row.get().text);
                    view! { <text>{once(label)}</text> }
                }}
            </For>
        </view>
    }
}

/// 键选择器只观察已解析的行字段：两个不同业务键可以因为文本长度相同而冲突。
#[component]
fn LengthKeyList(
    store: RowStore<Note>,
    seen: Rc<RefCell<Vec<(u32, usize)>>>,
    mounts: Rc<Cell<u32>>,
) -> MountResult<MountPlan> {
    let rows = store.rows(AllNotes)?;
    view! {
        <view>
            <For each={rows} key={move |note: &Note| {
                seen.borrow_mut().push((note.key, note.text.len()));
                note.text.len()
            }}>
                {move |row: RowView<Note>| {
                    mounts.set(mounts.get() + 1);
                    let label = format!("len {}", row.get().text.len());
                    view! { <text>{once(label)}</text> }
                }}
            </For>
        </view>
    }
}

#[component]
fn PinnedList(store: RowStore<Note>) -> MountResult<MountPlan> {
    let rows = store.rows(PinnedNotes)?;
    view! {
        <view>
            <For each={rows} key={|note: &Note| note.key}>
                {move |row: RowView<Note>| {
                    let label = format!("note {}:{}", row.key(), row.get().text);
                    view! { <text>{once(label)}</text> }
                }}
            </For>
        </view>
    }
}

#[component]
fn FailingList(store: RowStore<Note>, armed: Rc<Cell<bool>>) -> MountResult<MountPlan> {
    let rows = store.rows(AllNotes)?;
    view! {
        <view>
            <For each={rows} key={|note: &Note| note.key}>
                {move |row: RowView<Note>| {
                    if armed.get() {
                        return Err(MountError::Component("note boom"));
                    }
                    let label = format!("note {}:{}", row.key(), row.get().text);
                    view! { <text>{once(label)}</text> }
                }}
            </For>
        </view>
    }
}

#[component]
fn PanicList(store: RowStore<Note>, armed: Rc<Cell<bool>>) -> MountResult<MountPlan> {
    let rows = store.rows(AllNotes)?;
    view! {
        <view>
            <For each={rows} key={|note: &Note| note.key}>
                {move |row: RowView<Note>| {
                    if armed.get() {
                        panic!("row boom");
                    }
                    let label = format!("note {}:{}", row.key(), row.get().text);
                    view! { <text>{once(label)}</text> }
                }}
            </For>
        </view>
    }
}

#[component]
fn BoomKeyList(store: RowStore<Note>) -> MountResult<MountPlan> {
    let rows = store.rows(AllNotes)?;
    view! {
        <view>
            <For each={rows} key={|note: &Note| {
                if note.text == "boom" {
                    panic!("key boom");
                }
                note.key
            }}>
                {move |row: RowView<Note>| {
                    let label = format!("note {}:{}", row.key(), row.get().text);
                    view! { <text>{once(label)}</text> }
                }}
            </For>
        </view>
    }
}

#[component]
fn StaticList(store: RowStore<Note>, set: RowSet) -> MountResult<MountPlan> {
    view! {
        <view>
            <For each={set} store={store} key={|note: &Note| note.key}>
                {move |row: RowView<Note>| {
                    let label = format!("note {}:{}", row.key(), row.get().text);
                    view! { <text>{once(label)}</text> }
                }}
            </For>
            <text>{once(format!("count:{}", store.len()))}</text>
        </view>
    }
}

#[component]
fn WindowedStaticList(store: RowStore<Note>, set: RowSet) -> MountResult<MountPlan> {
    view! {
        <view class="gap-0">
            <For each={set} store={store} key={|note: &Note| note.key} row-height={px(20.0)}>
                {move |row: RowView<Note>| view! {
                    <view style:height={once(px(20.0))}>
                        <text>{once(format!("row {}", row.key()))}</text>
                    </view>
                }}
            </For>
        </view>
    }
}

/// 非窗口化 `For` 的行源是一个可写信号；快照里保留一个已删除、从未挂载
/// 的行，`next` 只去掉这个幽灵行。受控复选框用于提交一次与已提交帧等值
/// 的结构 turn。
#[component]
fn StaticGhostRows(store: RowStore<Note>, stale: RowSet, next: RowSet) -> MountResult<MountPlan> {
    let rows = signal(stale);
    let checked = signal(false);
    view! {
        <view>
            <button aria:label="drop-ghost" on:click={move || rows.set(next.clone())}>
                "Drop ghost"
            </button>
            <checkbox
                aria:label="aligned"
                checked={checked}
                on:change={move |_event: &mut ChangeEvent| {}}
            />
            <For each={rows} store={store} key={|note: &Note| note.key}>
                {move |row: RowView<Note>| view! {
                    <text>{once(format!("note {}:{}", row.key(), row.get().text))}</text>
                }}
            </For>
        </view>
    }
}

/// 同上的窗口化形态：窗口化 `For` 才会发布行带，`total_rows` 因此属于
/// 宿主可见的呈现。
#[component]
fn WindowedGhostRows(store: RowStore<Note>, stale: RowSet, next: RowSet) -> MountResult<MountPlan> {
    let rows = signal(stale);
    view! {
        <view class="gap-0">
            <button aria:label="drop-ghost" on:click={move || rows.set(next.clone())}>
                "Drop ghost"
            </button>
            <For each={rows} store={store} key={|note: &Note| note.key} row-height={px(20.0)}>
                {move |row: RowView<Note>| view! {
                    <view style:height={once(px(20.0))}>
                        <text>{once(format!("row {}", row.key()))}</text>
                    </view>
                }}
            </For>
        </view>
    }
}

/// 两个窗口化静态列表，各自按行键拒绝新挂载；用于批量回滚失败后的窗口对账。
#[component]
fn FaultedStaticBands(
    store: RowStore<Note>,
    set: RowSet,
    first_fails: Rc<RefCell<Vec<u32>>>,
    second_fails: Rc<RefCell<Vec<u32>>>,
) -> MountResult<MountPlan> {
    let other = set.clone();
    let second_fails = Rc::clone(&second_fails);
    view! {
        <view class="gap-0">
            <For each={set} store={store} key={|note: &Note| note.key} row-height={px(20.0)}>
                {move |row: RowView<Note>| {
                    if first_fails.borrow().contains(&row.key()) {
                        return Err(MountError::Component("first boom"));
                    }
                    view! {
                        <view style:height={once(px(20.0))}>
                            <text>{once(format!("row {}", row.key()))}</text>
                        </view>
                    }
                }}
            </For>
            <For each={other} store={store} key={|note: &Note| note.key} row-height={px(20.0)}>
                {move |row: RowView<Note>| {
                    if second_fails.borrow().contains(&row.key()) {
                        return Err(MountError::Component("second boom"));
                    }
                    view! {
                        <view style:height={once(px(20.0))}>
                            <text>{once(format!("other {}", row.key()))}</text>
                        </view>
                    }
                }}
            </For>
        </view>
    }
}

/// Todo 列表保持既有形态：`Store` 属性 + `Memo<RowSet>` 读源，行工厂收 RowView。
#[component]
fn TodoList(
    keys: Rc<RefCell<Vec<TodoId>>>,
    seen: Rc<RefCell<Vec<RowId>>>,
) -> MountResult<MountPlan> {
    let store = Store::new();
    let rows = memo(move || store.rows(Filter::All));
    view! {
        <view>
            <button on:click={move || {
                let _ = Transaction::new()
                    .write(store.insert("first"))
                    .write(store.insert("second"))
                    .finish();
            }}>"Seed"</button>
            <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                {move |row: RowView<TodoRow>| {
                    keys.borrow_mut().push(row.key());
                    seen.borrow_mut().push(row.id());
                    let label = format!("todo {}:{}", row.key().raw(), row.get().title);
                    view! { <text>{once(label)}</text> }
                }}
            </For>
        </view>
    }
}

#[test]
fn a_second_model_mounts_rows_through_row_view() {
    let store = note_store();
    let alpha = insert(&store, note(1, "alpha"));
    let beta = insert(&store, note(2, "beta"));
    let seen = Rc::new(RefCell::new(Vec::new()));
    let mounts = Rc::new(Cell::new(0));

    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        let seen = Rc::clone(&seen);
        let mounts = Rc::clone(&mounts);
        move || view! { <RecordedList store={store} seen={seen} mounts={mounts} /> }
    })
    .expect("a second model mounts");

    assert_eq!(*seen.borrow(), vec![alpha, beta], "factories see RowIds");
    assert_eq!(mounts.get(), 2);
    assert_eq!(app.texts(), vec!["note 1:alpha", "note 2:beta"]);
    let items = app.for_items();
    assert_eq!(rows_of(&app), vec![alpha, beta]);
    assert!(
        items.iter().all(|item| item.store == store.id()),
        "every row reports the note store"
    );

    // 直接写入普通模型 Store 后，投影在下一次 refresh 取到新行。
    let gamma = insert(&store, note(3, "gamma"));
    let report = app.refresh().expect("refresh the live projection");
    assert!(
        report.is_ok(),
        "the live projection refresh is clean: {:?}",
        report.errors()
    );
    assert_eq!(
        app.texts(),
        vec!["note 1:alpha", "note 2:beta", "note 3:gamma"]
    );
    assert_eq!(rows_of(&app), store.ids());
    assert_eq!(
        seen.borrow().last(),
        Some(&gamma),
        "only the fresh row mounts"
    );
    assert_eq!(mounts.get(), 3);
}

#[test]
fn reordering_the_model_reorders_rows_without_remounting() {
    let store = note_store();
    let one = insert(&store, note(1, "one"));
    let two = insert(&store, note(2, "two"));
    let three = insert(&store, note(3, "three"));

    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        move || view! { <NoteList store={store} /> }
    })
    .expect("mount the note list");
    let before = instances_by_row(&app);
    let unmounts = app.unmounts();
    assert_eq!(
        app.texts(),
        vec!["note 1:one", "note 2:two", "note 3:three"]
    );

    store
        .reorder(&[three, two, one])
        .expect("reorder the note store");
    assert_eq!(store.ids(), vec![three, two, one]);
    let report = app.refresh().expect("the model order is visible");
    assert!(
        report.is_ok(),
        "the reordered projection refresh is clean: {:?}",
        report.errors()
    );

    assert_eq!(
        app.texts(),
        vec!["note 3:three", "note 2:two", "note 1:one"],
        "RowSet order equals Store order"
    );
    assert_eq!(rows_of(&app), vec![three, two, one]);
    assert_eq!(app.unmounts(), unmounts, "reordering mounts nothing");
    for (row, instance) in instances_by_row(&app) {
        assert_eq!(
            before.get(&row),
            Some(&instance),
            "row {row:?} keeps its mounted instance across reorder"
        );
    }
}

#[test]
fn a_live_projection_tracks_field_updates() {
    let store = note_store();
    let anchor = insert(&store, pinned_note(1, "anchor"));
    let later = insert(&store, note(2, "later"));

    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        move || view! { <PinnedList store={store} /> }
    })
    .expect("mount the pinned list");
    assert_eq!(app.texts(), vec!["note 1:anchor"]);
    assert_eq!(rows_of(&app), vec![anchor]);

    store
        .update(later, |row| row.pinned = true)
        .expect("pin the second note");
    let report = app.refresh().expect("membership follows the field write");
    assert!(
        report.is_ok(),
        "the pinned projection refresh is clean: {:?}",
        report.errors()
    );
    assert_eq!(app.texts(), vec!["note 1:anchor", "note 2:later"]);
    assert_eq!(rows_of(&app), vec![anchor, later]);

    store
        .update(anchor, |row| row.pinned = false)
        .expect("unpin the first note");
    let report = app.refresh().expect("the row leaves the projection");
    assert!(
        report.is_ok(),
        "the unpinned projection refresh is clean: {:?}",
        report.errors()
    );
    assert_eq!(app.texts(), vec!["note 2:later"]);
    assert_eq!(rows_of(&app), vec![later]);
}

#[test]
fn duplicate_keys_are_resolved_from_rows_before_any_factory_runs() {
    let store = note_store();
    insert(&store, note(1, "aa"));
    insert(&store, note(2, "bb"));
    let seen = Rc::new(RefCell::new(Vec::new()));
    let mounts = Rc::new(Cell::new(0));

    let mut app = Runtime::with_clock(FakeClock::new());
    let failure = app
        .mount({
            let store = store.clone();
            let seen = Rc::clone(&seen);
            let mounts = Rc::clone(&mounts);
            move || view! { <LengthKeyList store={store} seen={seen} mounts={mounts} /> }
        })
        .expect_err("equal text lengths collide even though the business keys differ");

    assert_eq!(failure, MountError::DuplicateKey);
    // 每次键相等比较也会对两个已解析行重跑选择器，因此这里只断言观察到的输入。
    assert!(
        seen.borrow()
            .iter()
            .all(|&(_, length)| length == "aa".len()),
        "the selector only ever saw the resolved text: {:?}",
        seen.borrow()
    );
    assert!(seen.borrow().contains(&(1, 2)));
    assert!(seen.borrow().contains(&(2, 2)));
    assert_eq!(mounts.get(), 0, "no row factory runs before publication");
}

#[test]
fn a_duplicate_key_in_a_new_projection_keeps_the_old_mapping() {
    let store = note_store();
    let one = insert(&store, note(1, "a"));
    let two = insert(&store, note(2, "bb"));
    let seen = Rc::new(RefCell::new(Vec::new()));
    let mounts = Rc::new(Cell::new(0));

    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        let seen = Rc::clone(&seen);
        let mounts = Rc::clone(&mounts);
        move || view! { <LengthKeyList store={store} seen={seen} mounts={mounts} /> }
    })
    .expect("mount the length-keyed list");
    let before = app.texts();
    let before_rows = rows_of(&app);
    seen.borrow_mut().clear();

    let colliding = insert(&store, note(3, "c"));
    let report = app
        .refresh()
        .expect("the third note collides with the first by text length");
    assert_eq!(
        report.errors(),
        [MountError::DuplicateKey],
        "the rejected frame reports exactly the duplicate key"
    );
    assert!(
        seen.borrow().contains(&(3, 1)),
        "the colliding row was resolved before key mapping: {:?}",
        seen.borrow()
    );
    assert_eq!(app.texts(), before, "the committed mapping is untouched");
    assert_eq!(rows_of(&app), before_rows);
    assert_eq!(
        mounts.get(),
        2,
        "no fresh factory runs in the rejected frame"
    );

    store.remove(colliding).expect("remove the collision");
    let report = app
        .refresh()
        .expect("the previous mapping refreshes cleanly");
    assert!(
        report.is_ok(),
        "the healed projection refresh is clean: {:?}",
        report.errors()
    );
    assert_eq!(app.texts(), before);
    assert_eq!(rows_of(&app), vec![one, two]);
}

#[test]
fn a_factory_error_keeps_the_old_mapping_until_the_row_heals() {
    let store = note_store();
    let alpha = insert(&store, note(1, "alpha"));
    let beta = insert(&store, note(2, "beta"));
    let armed = Rc::new(Cell::new(false));

    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        let armed = Rc::clone(&armed);
        move || view! { <FailingList store={store} armed={armed} /> }
    })
    .expect("mount the failing list");
    let before = app.texts();
    let before_instances = instances_by_row(&app);

    armed.set(true);
    insert(&store, note(3, "gamma"));
    let report = app.refresh().expect("the fresh row factory fails");
    assert_eq!(
        report.errors(),
        [MountError::FactoryFailed(Box::new(MountError::Component(
            "note boom"
        )))],
        "the rejected frame reports exactly the fresh row failure"
    );
    assert_eq!(app.texts(), before, "the committed interface is untouched");
    assert_eq!(rows_of(&app), vec![alpha, beta]);
    assert_eq!(instances_by_row(&app), before_instances);

    armed.set(false);
    let report = app.refresh().expect("the healed row mounts");
    assert!(
        report.is_ok(),
        "the healed row refresh is clean: {:?}",
        report.errors()
    );
    assert_eq!(
        app.texts(),
        vec!["note 1:alpha", "note 2:beta", "note 3:gamma"]
    );
    assert_eq!(rows_of(&app), store.ids());
}

#[test]
fn a_factory_panic_keeps_the_old_mapping() {
    let store = note_store();
    let alpha = insert(&store, note(1, "alpha"));
    let armed = Rc::new(Cell::new(false));

    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        let armed = Rc::clone(&armed);
        move || view! { <PanicList store={store} armed={armed} /> }
    })
    .expect("mount the panic list");
    let before = app.texts();

    armed.set(true);
    insert(&store, note(2, "beta"));
    let report = app.refresh().expect("the fresh row factory panics");
    assert!(
        matches!(report.errors(), [MountError::FactoryPanicked(_)]),
        "the rejected frame reports exactly one factory panic: {:?}",
        report.errors()
    );
    assert_eq!(app.texts(), before);
    assert_eq!(rows_of(&app), vec![alpha]);

    armed.set(false);
    let report = app.refresh().expect("the next frame mounts the row");
    assert!(
        report.is_ok(),
        "the healed panic refresh is clean: {:?}",
        report.errors()
    );
    assert_eq!(app.texts(), vec!["note 1:alpha", "note 2:beta"]);
}

#[test]
fn a_key_selector_panic_keeps_the_old_mapping() {
    let store = note_store();
    let safe = insert(&store, note(1, "safe"));

    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        move || view! { <BoomKeyList store={store} /> }
    })
    .expect("mount the boom-keyed list");
    let before = app.texts();

    let boom = insert(&store, note(2, "boom"));
    let report = app.refresh().expect("the key selector panics");
    assert!(
        matches!(report.errors(), [MountError::Panic(_)]),
        "the rejected frame reports exactly one panic: {:?}",
        report.errors()
    );
    assert_eq!(
        app.texts(),
        before,
        "the committed key mapping is untouched"
    );
    assert_eq!(rows_of(&app), vec![safe]);

    store
        .update(boom, |row| row.text = String::from("fixed"))
        .expect("heal the row");
    let report = app.refresh().expect("the healed row mounts");
    assert!(
        report.is_ok(),
        "the healed key refresh is clean: {:?}",
        report.errors()
    );
    assert_eq!(app.texts(), vec!["note 1:safe", "note 2:fixed"]);
}

#[test]
fn a_rowset_from_another_store_is_rejected() {
    let foreign = note_store();
    insert(&foreign, note(1, "alpha"));
    let set = foreign.rowset(foreign.ids());
    let target = note_store();

    let mut app = Runtime::with_clock(FakeClock::new());
    let failure = app
        .mount({
            let target = target.clone();
            move || view! { <StaticList store={target} set={set.clone()} /> }
        })
        .expect_err("a row set from another store cannot resolve rows");

    assert_eq!(
        failure,
        MountError::WrongStore {
            expected: target.id(),
            found: foreign.id(),
        }
    );
}

#[test]
fn a_static_rowset_is_a_snapshot_of_the_store_order() {
    let store = note_store();
    let one = insert(&store, note(1, "one"));
    let two = insert(&store, note(2, "two"));
    let set = store.rowset([one, two]);

    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        move || view! { <StaticList store={store} set={set.clone()} /> }
    })
    .expect("mount the static set");
    assert_eq!(app.texts(), vec!["note 1:one", "note 2:two", "count:2"]);
    assert_eq!(rows_of(&app), vec![one, two]);

    store.reorder(&[two, one]).expect("reorder the store");
    let report = app
        .refresh()
        .expect("a static set keeps refreshing its rows");
    assert!(
        report.is_ok(),
        "the static set refresh is clean: {:?}",
        report.errors()
    );
    assert_eq!(
        app.texts(),
        vec!["note 1:one", "note 2:two", "count:2"],
        "a store-built RowSet is an immutable snapshot, not a live projection"
    );
    assert_eq!(rows_of(&app), vec![one, two]);
    assert_eq!(store.ids(), vec![two, one], "the store itself did reorder");
}

#[test]
fn a_stale_static_rowset_mounts_and_drops_deleted_rows() {
    let store = note_store();
    let one = insert(&store, note(1, "one"));
    let dead = insert(&store, note(2, "dead"));
    let three = insert(&store, note(3, "three"));
    let set = store.rowset([one, dead, three]);
    store
        .remove(dead)
        .expect("delete the middle row after the snapshot");

    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        move || view! { <StaticList store={store} set={set.clone()} /> }
    })
    .expect("a stale snapshot still mounts its live rows");
    assert_eq!(app.texts(), vec!["note 1:one", "note 3:three", "count:2"]);
    assert_eq!(rows_of(&app), vec![one, three]);

    store.remove(three).expect("delete a mounted row");
    let report = app.refresh().expect("the live rows keep refreshing");
    assert!(
        report.is_ok(),
        "the stale snapshot refresh is clean: {:?}",
        report.errors()
    );
    assert_eq!(app.texts(), vec!["note 1:one", "count:2"]);
    assert_eq!(rows_of(&app), vec![one]);
}

/// 非窗口化 `For` 的静态快照保留一个已删除、从未挂载的行；之后行集只
/// 去掉这个幽灵行。未窗口化行带不在快照里，`total_rows` 的变化不是呈现
/// 变化：turn 保持静默、不请求显露、不推进 revision，已提交快照的公开
/// 内容（根、行带、焦点、外观）相同。与已提交帧等值的一次结构 turn 也
/// 不能因为这次静默变化而谎报 `changed`——已提交影子只包含宿主可见的
/// 状态。
#[test]
fn a_non_windowed_ghost_row_drop_leaves_the_committed_presentation_unchanged() {
    let store = note_store();
    let one = insert(&store, note(1, "one"));
    let ghost = insert(&store, note(2, "ghost"));
    let stale = store.rowset([one, ghost]);
    store.remove(ghost).expect("delete the never-mounted row");
    let next = store.rowset([one]);

    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        move || view! { <StaticGhostRows store={store} stale={stale.clone()} next={next.clone()} /> }
    })
    .expect("mount the stale snapshot");
    assert_eq!(app.for_items().len(), 1, "the deleted row never mounts");
    assert_eq!(rows_of(&app), vec![one]);
    let before = app.presentation().expect("the committed snapshot");
    assert!(
        before.row_bands().is_empty(),
        "a non-windowed For publishes no row band"
    );

    let report = app
        .click_label("drop-ghost")
        .expect("drop the never-mounted row");
    assert!(
        report.is_ok(),
        "the ghost drop reports no error: {:?}",
        report.errors()
    );
    assert!(
        !report.changed(),
        "a non-windowed band field change is not a presentation change"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "the ghost drop moves no focus, caret or preedit"
    );
    let after = app.presentation().expect("the committed snapshot");
    assert_eq!(
        after.revision(),
        before.revision(),
        "the silent drop commits no revision"
    );
    assert_eq!(after.roots(), before.roots(), "no committed node changed");
    assert_eq!(
        after.focus(),
        before.focus(),
        "the committed focus is unchanged"
    );
    assert_eq!(
        after.appearance(),
        before.appearance(),
        "the committed appearance is unchanged"
    );
    assert_eq!(rows_of(&app), vec![one]);

    // 受控复选框的本地切换被 `checked` 绑定对齐回原值：这次收尾推进
    // revision 却提交一个与已提交帧等值的结构 turn。上一次静默的
    // `total_rows` 变化不在已提交影子里，不能在这里冒充呈现变化。
    let aligned = after
        .find_label("aligned")
        .expect("the controlled checkbox")
        .id();
    let revision = app.presentation_revision();
    let report = app.change_node(aligned, true).expect("the equal commit");
    assert_ne!(
        app.presentation_revision(),
        revision,
        "the controlled toggle commits an equal frame"
    );
    assert!(
        !report.changed(),
        "an equal commit after the silent band change still reports no change"
    );
    assert!(!report.reveal().needs_reveal());
    let equal = app.presentation().expect("the committed snapshot");
    assert_eq!(
        equal.roots(),
        before.roots(),
        "the equal commit changes no node"
    );
    assert!(equal.row_bands().is_empty());
}

/// 正对照：同样只去掉幽灵行，窗口化 `For` 的行带 `total_rows` 属于快照，
/// 这次 turn 必须提交、报告 `changed` 并在发布 delta 里标记行带变化。
#[test]
fn a_windowed_ghost_row_drop_reports_changed_and_a_band_delta() {
    let store = note_store();
    let one = insert(&store, note(1, "one"));
    let ghost = insert(&store, note(2, "ghost"));
    let stale = store.rowset([one, ghost]);
    store.remove(ghost).expect("delete the never-mounted row");
    let next = store.rowset([one]);

    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows({
        let store = store.clone();
        move |catalog| {
            catalog.window(WindowSpec::new("main").primary(), move |_| {
                let store = store.clone();
                let stale = stale.clone();
                let next = next.clone();
                view! { <WindowedGhostRows store={store} stale={stale} next={next} /> }
            })
        }
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");
    let band = app.presentation_of(window).expect("snapshot").row_bands()[0];
    assert_eq!(
        band.total_rows(),
        2,
        "the deleted row still counts toward the declared row set"
    );
    assert_eq!(band.first_row(), 0);
    assert_eq!(app.for_items().len(), 1, "the deleted row never mounts");
    let first = app
        .presentation_update_of(window)
        .expect("the first publication");
    assert!(first.delta().is_none());

    let report = app
        .click_label("drop-ghost")
        .expect("drop the never-mounted row");
    assert!(
        report.is_ok(),
        "the windowed ghost drop reports no error: {:?}",
        report.errors()
    );
    assert!(
        report.changed(),
        "a windowed band change is a committed presentation change"
    );
    let update = app
        .presentation_update_of(window)
        .expect("the band publication");
    let delta = update.delta().expect("a band delta");
    assert!(delta.row_bands_changed(), "the row band metadata changed");
    let band = update.snapshot().row_bands()[0];
    assert_eq!(band.first_row(), 0, "the mounted window start is unchanged");
    assert_eq!(
        band.total_rows(),
        1,
        "the declared row set shrank by the ghost"
    );
    assert_eq!(app.for_items().len(), 1, "the ghost row never mounted");
}

#[test]
fn a_windowed_static_rowset_crosses_a_deleted_row_without_failing() {
    let store = note_store();
    let ids: Vec<RowId> = (0..60)
        .map(|index| insert(&store, note(index, &format!("n{index}"))))
        .collect();
    let set = store.rowset(ids.iter().copied());

    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows({
        let store = store.clone();
        let set = set.clone();
        move |catalog| {
            catalog.window(WindowSpec::new("main").primary(), move |_| {
                let store = store.clone();
                let set = set.clone();
                view! { <WindowedStaticList store={store} set={set} /> }
            })
        }
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");

    let band = app.presentation_of(window).expect("snapshot").row_bands()[0];
    let band_key = band.key();
    assert_eq!(band.total_rows(), 60);
    assert_eq!(band.first_row(), 0);
    assert_eq!(
        app.for_items().len(),
        32,
        "the default window mounts 32 rows"
    );

    store.remove(ids[5]).expect("delete a mounted row");
    let report = app.refresh().expect("the stale snapshot keeps refreshing");
    assert!(
        report.is_ok(),
        "the deleted-row refresh is clean: {:?}",
        report.errors()
    );
    assert_eq!(app.for_items().len(), 31);
    assert!(
        !rows_of(&app).contains(&ids[5]),
        "the deleted row is unmounted instead of staying a ghost"
    );

    let report = app
        .set_row_window(window, band_key, 40, 10)
        .expect("scroll past the deleted row");
    assert!(
        report.is_ok(),
        "scrolling past the deleted row reports no tree failure: {:?}",
        report.errors()
    );
    assert!(report.changed());
    let report = app
        .set_row_window(window, band_key, 0, 10)
        .expect("a range crossing the deleted row still applies");
    assert!(
        report.is_ok(),
        "crossing the deleted row reports no tree failure: {:?}",
        report.errors()
    );
    assert!(report.changed(), "the requested window differs");
    assert_eq!(
        app.presentation_of(window).expect("snapshot").row_bands()[0].first_row(),
        0,
        "the rejected frame cannot strand the host below the deleted row"
    );
    assert_eq!(
        rows_of(&app),
        vec![
            ids[0], ids[1], ids[2], ids[3], ids[4], ids[6], ids[7], ids[8], ids[9]
        ],
        "the window mounts the live rows and skips the deleted slot"
    );
}

#[test]
fn a_failed_repair_reconciles_the_window_span_not_the_mounted_count() {
    let store = note_store();
    let ids: Vec<RowId> = (0..8)
        .map(|index| insert(&store, note(index, &format!("n{index}"))))
        .collect();
    let set = store.rowset(ids.iter().copied());
    store
        .remove(ids[2])
        .expect("delete a row inside the window span");

    let first_fails = Rc::new(RefCell::new(Vec::new()));
    let second_fails = Rc::new(RefCell::new(Vec::new()));

    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows({
        let store = store.clone();
        let set = set.clone();
        let first_fails = Rc::clone(&first_fails);
        let second_fails = Rc::clone(&second_fails);
        move |catalog| {
            catalog.window(WindowSpec::new("main").primary(), move |_| {
                let store = store.clone();
                let set = set.clone();
                let first_fails = Rc::clone(&first_fails);
                let second_fails = Rc::clone(&second_fails);
                view! {
                    <FaultedStaticBands
                        store={store}
                        set={set}
                        first_fails={first_fails}
                        second_fails={second_fails}
                    />
                }
            })
        }
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");
    let snapshot = app.presentation_of(window).expect("snapshot");
    assert_eq!(snapshot.row_bands().len(), 2);
    let (head, tail) = (snapshot.row_bands()[0].key(), snapshot.row_bands()[1].key());

    let moved = app
        .set_row_windows(
            window,
            &[(head, RowWindow::new(3, 5)), (tail, RowWindow::new(3, 5))],
        )
        .expect("both empty batches apply");
    assert!(
        moved.is_ok(),
        "the empty batches report no tree failure: {:?}",
        moved.errors()
    );
    assert!(moved.changed());

    // 首个行带的提交窗口 (0,7) 不需要 ids[7]，失败的是修复回旧窗口；
    // 第二个行带在同一批里挂 ids[0] 时失败。
    first_fails.borrow_mut().push(7);
    second_fails.borrow_mut().push(0);
    app.set_row_windows(
        window,
        &[(head, RowWindow::new(0, 7)), (tail, RowWindow::new(0, 7))],
    )
    .expect_err("the second band cannot mount the new window");

    let texts = app.texts();
    assert!(
        !texts.iter().any(|text| text == "row 7"),
        "committed window excludes ids[7]"
    );
    assert!(
        texts.iter().any(|text| text == "row 6"),
        "the committed span still holds the live row after the deleted slot"
    );
    assert!(
        texts.iter().any(|text| text == "other 7"),
        "the failed band keeps its committed rows"
    );

    // 修复失败后请求映射描述实际提交的窗口跨度 (0,7)。若按已挂行数
    // (6) 改写，接下来的普通刷新会把窗口收窄到 (0,6)，丢掉 span 末尾
    // 仍存活的 ids[6]。
    first_fails.borrow_mut().clear();
    second_fails.borrow_mut().clear();
    let report = app
        .refresh()
        .expect("the reconciled windows keep refreshing");
    assert!(
        report.is_ok(),
        "the reconciled window refresh is clean: {:?}",
        report.errors()
    );
    let texts = app.texts();
    assert!(
        texts.iter().any(|text| text == "row 6"),
        "the reconciled span keeps the live trailing row"
    );
    assert!(!texts.iter().any(|text| text == "row 7"));
    assert_eq!(
        app.presentation_of(window).expect("snapshot").row_bands()[0].first_row(),
        0
    );
}

/// 两个窗口化行带；第一个行带的行 factory 在 `arm` 后对窗口里的新行
/// 立即读取一个会隐式创建 Signal 的 memo（Memo 阶段、有 owner，拒绝为
/// `ForbiddenPhase`），第二个行带按行键拒绝新挂载。
///
/// 失败批次的首错来自第二个行带；第一个行带的创建拒绝是同一批 flush 的
/// 次要错误，没有 TurnReport 通道，必须留给下一次带报告的 turn。
#[component]
fn EagerCreationBands(
    store: RowStore<Note>,
    set: RowSet,
    armed: Rc<Cell<bool>>,
    second_fails: Rc<RefCell<Vec<u32>>>,
) -> MountResult<MountPlan> {
    let other = set.clone();
    let second_fails = Rc::clone(&second_fails);
    view! {
        <view class="gap-0">
            <button aria:label="noop" on:click={move || {}}>"Noop"</button>
            <For each={set} store={store} key={|note: &Note| note.key} row-height={px(20.0)}>
                {move |row: RowView<Note>| {
                    let key = row.key();
                    let probe = memo({
                        let armed = Rc::clone(&armed);
                        move || {
                            if armed.get() && key >= 20 {
                                // factory 的首次读取让 memo 在 Memo 阶段计算：
                                // 有 owner、阶段禁止，记录创建拒绝。
                                let _rejected = signal(1_u32);
                            }
                            format!("a {key}")
                        }
                    });
                    let label = probe.get();
                    view! {
                        <view style:height={once(px(20.0))}>
                            <text>{once(label)}</text>
                        </view>
                    }
                }}
            </For>
            <For each={other} store={store} key={|note: &Note| note.key} row-height={px(20.0)}>
                {move |row: RowView<Note>| {
                    if second_fails.borrow().contains(&row.key()) {
                        return Err(MountError::Component("second boom"));
                    }
                    view! {
                        <view style:height={once(px(20.0))}>
                            <text>{once(format!("b {}", row.key()))}</text>
                        </view>
                    }
                }}
            </For>
        </view>
    }
}

/// 与 [`EagerCreationBands`] 相同的两个行带，但第一个行带的创建拒绝只在
/// 文本绑定于值阶段读取 memo 时发生：失败批次的修复刷新重挂旧行后，值阶段
/// 返回 `Err(Creation)`，由失败批次的恢复步骤转成 detached 记录。
#[component]
fn LazyCreationBands(
    store: RowStore<Note>,
    set: RowSet,
    armed: Rc<Cell<bool>>,
    second_fails: Rc<RefCell<Vec<u32>>>,
    primary: Rc<Cell<u8>>,
) -> MountResult<MountPlan> {
    let other = set.clone();
    let second_fails = Rc::clone(&second_fails);
    let sink = signal(0_i32);
    let todo = Store::new();
    view! {
        <view class="gap-0">
            <button aria:label="noop" on:click={move || {}}>"Noop"</button>
            <For each={set} store={store} key={|note: &Note| note.key} row-height={px(20.0)}>
                {move |row: RowView<Note>| {
                    let key = row.key();
                    let probe = memo({
                        let armed = Rc::clone(&armed);
                        let primary = Rc::clone(&primary);
                        move || {
                            if armed.get() && key < 10 {
                                // `primary` 选择修复值刷新的主错误：
                                // 0 只有创建拒绝；1 = Context fault；
                                // 2 = Todo 事务写入错误。
                                match primary.get() {
                                    1 => sink.set(1_i32),
                                    2 => {
                                        let _ = Transaction::new()
                                            .write(todo.insert("ghost"))
                                            .finish();
                                    }
                                    _ => {}
                                }
                                // 值阶段读取时才计算：flush 期间没有当前
                                // owner，隐式创建是 `NoOwner { phase: Memo }`。
                                let _rejected = signal(1_u32);
                            }
                            format!("a {key}")
                        }
                    });
                    view! {
                        <view style:height={once(px(20.0))}>
                            <text>{probe}</text>
                        </view>
                    }
                }}
            </For>
            <For each={other} store={store} key={|note: &Note| note.key} row-height={px(20.0)}>
                {move |row: RowView<Note>| {
                    if second_fails.borrow().contains(&row.key()) {
                        return Err(MountError::Component("second boom"));
                    }
                    view! {
                        <view style:height={once(px(20.0))}>
                            <text>{once(format!("b {}", row.key()))}</text>
                        </view>
                    }
                }}
            </For>
        </view>
    }
}

/// 单个窗口化行带；`armed` 后行 20 的 factory 首次读取一个隐式创建
/// Signal 的 memo（Memo 阶段且有 owner，拒绝为 `ForbiddenPhase`），行 21
/// 的 factory 直接返回 `Err`。批次在新窗口里失败，没有已提交行带需要
/// 回滚或修复。
#[component]
fn SingleCreationBand(
    store: RowStore<Note>,
    set: RowSet,
    armed: Rc<Cell<bool>>,
) -> MountResult<MountPlan> {
    view! {
        <view>
            <button aria:label="noop" on:click={move || {}}>"Noop"</button>
            <For each={set} store={store} key={|note: &Note| note.key} row-height={px(20.0)}>
                {move |row: RowView<Note>| {
                    let key = row.key();
                    if armed.get() && key == 21 {
                        return Err(MountError::Component("row boom"));
                    }
                    let probe = memo({
                        let armed = Rc::clone(&armed);
                        move || {
                            if armed.get() && key == 20 {
                                // factory 的首次读取让 memo 在 Memo 阶段计算：
                                // 有 owner、阶段禁止，记录创建拒绝。
                                let _rejected = signal(1_u32);
                            }
                            format!("n {key}")
                        }
                    });
                    let label = probe.get();
                    view! {
                        <view style:height={once(px(20.0))}>
                            <text>{once(label)}</text>
                        </view>
                    }
                }}
            </For>
        </view>
    }
}

/// 两个窗口化行带；第一个行带在 `armed` 后对每个挂载行 eager 读取一个
/// 隐式创建 Signal 的 memo（factory 首次读取，Memo 阶段且有 owner，拒绝
/// 为 `ForbiddenPhase`），第二个行带按行键拒绝新挂载。失败批次的新窗口
/// 挂载与修复重挂旧窗口各记录一条创建拒绝。
#[component]
fn BatchAndRepairCreationBands(
    store: RowStore<Note>,
    set: RowSet,
    armed: Rc<Cell<bool>>,
    second_fails: Rc<RefCell<Vec<u32>>>,
) -> MountResult<MountPlan> {
    let other = set.clone();
    let second_fails = Rc::clone(&second_fails);
    view! {
        <view class="gap-0">
            <button aria:label="noop" on:click={move || {}}>"Noop"</button>
            <For each={set} store={store} key={|note: &Note| note.key} row-height={px(20.0)}>
                {move |row: RowView<Note>| {
                    let key = row.key();
                    let probe = memo({
                        let armed = Rc::clone(&armed);
                        move || {
                            if armed.get() {
                                let _rejected = signal(1_u32);
                            }
                            format!("n {key}")
                        }
                    });
                    let label = probe.get();
                    view! {
                        <view style:height={once(px(20.0))}>
                            <text>{once(label)}</text>
                        </view>
                    }
                }}
            </For>
            <For each={other} store={store} key={|note: &Note| note.key} row-height={px(20.0)}>
                {move |row: RowView<Note>| {
                    if second_fails.borrow().contains(&row.key()) {
                        return Err(MountError::Component("second boom"));
                    }
                    view! {
                        <view style:height={once(px(20.0))}>
                            <text>{once(format!("b {}", row.key()))}</text>
                        </view>
                    }
                }}
            </For>
        </view>
    }
}

/// 两个行带都先收敛到 0..10，然后第一个行带滚到 20..30、第二个行带在同
/// 一批里挂载新行失败。返回 `(runtime, window, bands)` 与失败前的状态。
fn prime_two_band_failure(
    lazy_creation: bool,
    armed: Rc<Cell<bool>>,
    second_fails: Rc<RefCell<Vec<u32>>>,
    primary: Rc<Cell<u8>>,
) -> (Runtime, WindowCtx, [u64; 2]) {
    let store = note_store();
    let ids: Vec<RowId> = (0..40)
        .map(|index| insert(&store, note(index, &format!("n{index}"))))
        .collect();
    let set = store.rowset(ids.iter().copied());

    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows({
        let store = store.clone();
        let set = set.clone();
        move |catalog| {
            catalog.window(WindowSpec::new("main").primary(), move |_| {
                // 每次窗口重建都拿新的克隆；factory 是 `Fn`。
                let store = store.clone();
                let set = set.clone();
                let armed = Rc::clone(&armed);
                let second_fails = Rc::clone(&second_fails);
                let primary = Rc::clone(&primary);
                if lazy_creation {
                    view! {
                        <LazyCreationBands
                            store={store}
                            set={set}
                            armed={armed}
                            second_fails={second_fails}
                            primary={primary}
                        />
                    }
                } else {
                    view! {
                        <EagerCreationBands
                            store={store}
                            set={set}
                            armed={armed}
                            second_fails={second_fails}
                        />
                    }
                }
            })
        }
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");
    let snapshot = app.presentation_of(window).expect("snapshot");
    assert_eq!(snapshot.row_bands().len(), 2, "two windowed bands");
    let bands = [snapshot.row_bands()[0].key(), snapshot.row_bands()[1].key()];
    let report = app
        .set_row_windows(
            window,
            &[
                (bands[0], RowWindow::new(0, 10)),
                (bands[1], RowWindow::new(0, 10)),
            ],
        )
        .expect("prime both bands to rows 0..10");
    assert!(
        report.is_ok(),
        "the priming batch is clean: {:?}",
        report.errors()
    );
    (app, window, bands)
}

#[test]
fn a_failed_row_window_batch_keeps_its_secondary_creation_rejection() {
    let armed = Rc::new(Cell::new(false));
    let second_fails = Rc::new(RefCell::new(Vec::new()));
    let (mut app, window, bands) = prime_two_band_failure(
        false,
        Rc::clone(&armed),
        Rc::clone(&second_fails),
        Rc::new(Cell::new(0)),
    );

    armed.set(true);
    second_fails.borrow_mut().push(20);
    let failure = app
        .set_row_windows(
            window,
            &[
                (bands[0], RowWindow::new(20, 10)),
                (bands[1], RowWindow::new(20, 10)),
            ],
        )
        .expect_err("the second band cannot mount its window");
    assert!(
        matches!(
            &failure,
            WindowError::Mount(MountError::FactoryFailed(error))
                if **error == MountError::Component("second boom")
        ),
        "the second band's factory is the batch's primary error: {failure:?}"
    );

    // 失败批次没有 TurnReport；第一个行带在新窗口里 eager 读取 memo 产生的
    // 创建拒绝是次要错误，必须留给下一次带报告的 turn，而不是随
    // end_turn_scope 丢弃。
    let report = app
        .click_label("noop")
        .expect("the next turn surfaces the detached creation");
    assert_eq!(
        report.errors(),
        [TurnError::Creation(CreationError::ForbiddenPhase {
            phase: Phase::Memo
        })],
        "the failed flush's secondary creation belongs to the next report"
    );
    let report = app.click_label("noop").expect("the runtime stays usable");
    assert!(
        report.errors().is_empty(),
        "the detached record is not repeated: {:?}",
        report.errors()
    );
}

#[test]
fn a_failed_repair_reports_the_remounted_creation_rejection_on_the_next_turn() {
    let armed = Rc::new(Cell::new(false));
    let second_fails = Rc::new(RefCell::new(Vec::new()));
    let (mut app, window, bands) = prime_two_band_failure(
        true,
        Rc::clone(&armed),
        Rc::clone(&second_fails),
        Rc::new(Cell::new(0)),
    );

    armed.set(true);
    second_fails.borrow_mut().push(20);
    let failure = app
        .set_row_windows(
            window,
            &[
                (bands[0], RowWindow::new(20, 10)),
                (bands[1], RowWindow::new(20, 10)),
            ],
        )
        .expect_err("the second band cannot mount its window");
    assert!(
        matches!(
            &failure,
            WindowError::Mount(MountError::FactoryFailed(error))
                if **error == MountError::Component("second boom")
        ),
        "the second band's factory is the batch's primary error: {failure:?}"
    );

    // 修复刷新把第一个行带重挂回 0..10；重挂行的值阶段读取逐行 memo，
    // 其中的隐式创建被拒绝。失败批次没有 TurnReport，修复步骤必须以
    // detached 记录把 Creation 留给下一次带报告的 turn。
    let texts = app.texts();
    assert!(
        texts.iter().any(|text| text == "a 0"),
        "the repair remounted the old window: {texts:?}"
    );
    let report = app
        .click_label("noop")
        .expect("the next turn is the repair's report channel");
    assert_eq!(
        report.errors(),
        [TurnError::Creation(CreationError::NoOwner {
            phase: Phase::Memo
        })],
        "the repair's creation rejection is detached, not dropped by the failed batch"
    );
    let report = app.click_label("noop").expect("the runtime stays usable");
    assert!(
        report.errors().is_empty(),
        "the detached record is not repeated: {:?}",
        report.errors()
    );
}

/// 与 [`a_failed_repair_reports_the_remounted_creation_rejection_on_the_next_turn`]
/// 相同的失败批次；`primary` 选择修复值刷新里 memo 记录的更高优先级错误。
fn failed_repair_with_memo_primary(primary: u8) -> Runtime {
    let armed = Rc::new(Cell::new(false));
    let second_fails = Rc::new(RefCell::new(Vec::new()));
    let (mut app, window, bands) = prime_two_band_failure(
        true,
        Rc::clone(&armed),
        Rc::clone(&second_fails),
        Rc::new(Cell::new(primary)),
    );

    armed.set(true);
    second_fails.borrow_mut().push(20);
    let failure = app
        .set_row_windows(
            window,
            &[
                (bands[0], RowWindow::new(20, 10)),
                (bands[1], RowWindow::new(20, 10)),
            ],
        )
        .expect_err("the second band cannot mount its window");
    assert!(
        matches!(
            &failure,
            WindowError::Mount(MountError::FactoryFailed(error))
                if **error == MountError::Component("second boom")
        ),
        "the second band's factory stays the batch's immediate error: {failure:?}"
    );
    assert!(
        app.texts().iter().any(|text| text == "a 0"),
        "the repair remounted the old window: {:?}",
        app.texts()
    );
    app
}

/// 修复值刷新的主错误是 Context（重挂行的 memo 在 Memo 阶段写入 Signal
/// 被拒绝）时，主错误仍作为 `refresh_values_once` 的立即返回值被恢复步骤
/// 忽略；并发记录的创建拒绝不能一起丢掉，以 detached 记录留给下一 turn。
#[test]
fn a_context_primary_repair_keeps_the_creation_rejection_for_the_next_turn() {
    let mut app = failed_repair_with_memo_primary(1);
    let report = app
        .click_label("noop")
        .expect("the next turn reports the detached creation");
    assert_eq!(
        report.errors(),
        [TurnError::Creation(CreationError::NoOwner {
            phase: Phase::Memo
        })],
        "only the creation is extra; the Context primary stays the repair's return"
    );
    let report = app.click_label("noop").expect("the runtime stays usable");
    assert!(
        report.errors().is_empty(),
        "the detached record is not repeated: {:?}",
        report.errors()
    );
}

/// 修复值刷新的主错误是 Write（重挂行的 memo 提交 Todo 事务被拒绝）时，
/// 创建拒绝同样作为 detached 额外记录保留，且不重复报告。
#[test]
fn a_write_primary_repair_keeps_the_creation_rejection_for_the_next_turn() {
    let mut app = failed_repair_with_memo_primary(2);
    let report = app
        .click_label("noop")
        .expect("the next turn reports the detached creation");
    assert_eq!(
        report.errors(),
        [TurnError::Creation(CreationError::NoOwner {
            phase: Phase::Memo
        })],
        "only the creation is extra; the Write primary stays the repair's return"
    );
    let report = app.click_label("noop").expect("the runtime stays usable");
    assert!(
        report.errors().is_empty(),
        "the detached record is not repeated: {:?}",
        report.errors()
    );
}

/// 失败批次没有已提交行带需要回滚或修复：创建拒绝来自失败批次自己的新
/// 窗口挂载，必须由失败批次的收尾 sweep 转成 detached 记录；下一次普通
/// turn 报告它，重复 turn 不再报告。
#[test]
fn a_failed_batch_without_a_repair_keeps_its_eager_creation_rejection() {
    let store = note_store();
    let ids: Vec<RowId> = (0..40)
        .map(|index| insert(&store, note(index, &format!("n{index}"))))
        .collect();
    let set = store.rowset(ids.iter().copied());
    let armed = Rc::new(Cell::new(false));

    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows({
        let store = store.clone();
        let set = set.clone();
        let armed = Rc::clone(&armed);
        move |catalog| {
            catalog.window(WindowSpec::new("main").primary(), move |_| {
                // 每次窗口重建都拿新的克隆；factory 是 `Fn`。
                let store = store.clone();
                let set = set.clone();
                let armed = Rc::clone(&armed);
                view! {
                    <SingleCreationBand store={store} set={set} armed={armed} />
                }
            })
        }
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");
    let snapshot = app.presentation_of(window).expect("snapshot");
    assert_eq!(snapshot.row_bands().len(), 1, "one windowed band");
    let band = snapshot.row_bands()[0].key();
    let report = app
        .set_row_windows(window, &[(band, RowWindow::new(0, 10))])
        .expect("prime the band to rows 0..10");
    assert!(
        report.is_ok(),
        "the priming batch is clean: {:?}",
        report.errors()
    );

    armed.set(true);
    let failure = app
        .set_row_windows(window, &[(band, RowWindow::new(20, 10))])
        .expect_err("row 21 rejects the new window");
    assert!(
        matches!(
            &failure,
            WindowError::Mount(MountError::FactoryFailed(error))
                if **error == MountError::Component("row boom")
        ),
        "the failing row is the batch's primary error: {failure:?}"
    );

    // 没有已提交行带需要修复：唯一创建记录来自失败批次的新窗口挂载。
    let report = app
        .click_label("noop")
        .expect("the next turn surfaces the detached creation");
    assert_eq!(
        report.errors(),
        [TurnError::Creation(CreationError::ForbiddenPhase {
            phase: Phase::Memo
        })],
        "the failed batch's eager creation belongs to the next report"
    );
    let report = app.click_label("noop").expect("the runtime stays usable");
    assert!(
        report.errors().is_empty(),
        "the detached record is not repeated: {:?}",
        report.errors()
    );
}

/// 同一失败批次产生两条创建拒绝：新窗口挂载的一条由批次收尾 sweep 转成
/// detached 记录，修复重挂旧窗口的一条由恢复步骤转成 detached 记录；两条
/// 都按记录顺序进入下一次普通 turn 的报告。
#[test]
fn a_failed_batch_keeps_the_new_window_and_repair_creation_rejections() {
    let store = note_store();
    let ids: Vec<RowId> = (0..40)
        .map(|index| insert(&store, note(index, &format!("n{index}"))))
        .collect();
    let set = store.rowset(ids.iter().copied());
    let armed = Rc::new(Cell::new(false));
    let second_fails = Rc::new(RefCell::new(Vec::new()));

    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows({
        let store = store.clone();
        let set = set.clone();
        let armed = Rc::clone(&armed);
        let second_fails = Rc::clone(&second_fails);
        move |catalog| {
            catalog.window(WindowSpec::new("main").primary(), move |_| {
                let store = store.clone();
                let set = set.clone();
                let armed = Rc::clone(&armed);
                let second_fails = Rc::clone(&second_fails);
                view! {
                    <BatchAndRepairCreationBands
                        store={store}
                        set={set}
                        armed={armed}
                        second_fails={second_fails}
                    />
                }
            })
        }
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");
    let snapshot = app.presentation_of(window).expect("snapshot");
    assert_eq!(snapshot.row_bands().len(), 2, "two windowed bands");
    let bands = [snapshot.row_bands()[0].key(), snapshot.row_bands()[1].key()];
    let report = app
        .set_row_windows(
            window,
            &[
                (bands[0], RowWindow::new(0, 10)),
                (bands[1], RowWindow::new(0, 10)),
            ],
        )
        .expect("prime both bands to rows 0..10");
    assert!(
        report.is_ok(),
        "the priming batch is clean: {:?}",
        report.errors()
    );

    armed.set(true);
    second_fails.borrow_mut().push(20);
    let failure = app
        .set_row_windows(
            window,
            &[
                (bands[0], RowWindow::new(20, 10)),
                (bands[1], RowWindow::new(20, 10)),
            ],
        )
        .expect_err("the second band cannot mount its window");
    assert!(
        matches!(
            &failure,
            WindowError::Mount(MountError::FactoryFailed(error))
                if **error == MountError::Component("second boom")
        ),
        "the second band's factory is the batch's primary error: {failure:?}"
    );

    // 第一条来自失败批次里第一个行带的新窗口挂载；第二条来自把该行带搬回
    // 旧窗口的修复刷新。两条都是应用契约违反，都不能随批次收尾丢弃。
    let report = app
        .click_label("noop")
        .expect("the next turn surfaces both detached creations");
    assert_eq!(
        report.errors(),
        [
            TurnError::Creation(CreationError::ForbiddenPhase { phase: Phase::Memo }),
            TurnError::Creation(CreationError::ForbiddenPhase { phase: Phase::Memo }),
        ],
        "both the batch's new-window creation and the repair's creation survive"
    );
    let report = app.click_label("noop").expect("the runtime stays usable");
    assert!(
        report.errors().is_empty(),
        "the detached records are not repeated: {:?}",
        report.errors()
    );
}

#[test]
fn todo_rows_still_mount_through_for_source_and_row_view() {
    let keys = Rc::new(RefCell::new(Vec::new()));
    let seen = Rc::new(RefCell::new(Vec::new()));

    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let keys = Rc::clone(&keys);
        let seen = Rc::clone(&seen);
        move || view! { <TodoList keys={keys} seen={seen} /> }
    })
    .expect("mount the todo list");
    app.click_text("Seed").expect("seed two todos");

    let items = app.for_items();
    assert_eq!(items.len(), 2);
    assert_eq!(
        items.iter().map(|item| item.row).collect::<Vec<_>>(),
        *seen.borrow(),
        "ItemInfo::row matches the identity the factory received"
    );
    let texts = app.texts();
    for (key, title) in keys.borrow().iter().zip(["first", "second"]) {
        assert!(
            texts
                .iter()
                .any(|text| text == &format!("todo {}:{title}", key.raw())),
            "RowView::key reaches the rendered row"
        );
    }
}

fn editor(app: &Runtime, label: &str) -> NodeId {
    app.presentation()
        .expect("snapshot")
        .find_label(label)
        .expect("the note editor")
        .id()
}

/// 行数据来自应用自己的模型；业务 key 由应用定义，因此可以同 key 重建。
///
/// `reinsert` 用不同正文重建，证明新行读取自己的快照而不是复用旧缓存；
/// `swap` 在同一帧里先删后建并保持相同正文，用来验证仅按业务 key 合并的路径。
#[component]
fn EditableNotes(store: RowStore<Note>) -> MountResult<MountPlan> {
    let rows = store.rows(AllNotes)?;
    let delete_store = store.clone();
    let reinsert_store = store.clone();
    let swap_store = store.clone();
    view! {
        <view>
            <button aria:label="delete" on:click={move || {
                if let Some(id) = delete_store.id_of_key(1) {
                    delete_store.remove(id).expect("delete note 1");
                }
            }}>"Delete"</button>
            <button aria:label="reinsert" on:click={move || {
                reinsert_store.insert(note(1, "omega")).expect("reinsert note 1");
            }}>"Reinsert"</button>
            <button aria:label="swap" on:click={move || {
                if let Some(id) = swap_store.id_of_key(1) {
                    swap_store.remove(id).expect("remove note 1");
                    swap_store.insert(note(1, "alpha")).expect("reinsert note 1");
                }
            }}>"Swap"</button>
            <For each={rows} key={|note: &Note| note.key}>
                {move |row: RowView<Note>| {
                    let key = row.key();
                    // 可编辑的 value 需要动态来源；静态值会在刷新时把本地编辑
                    // 当成外部重置。
                    let value = signal(row.get().text.clone());
                    view! {
                        <text-input
                            aria:label={once(format!("note {key}"))}
                            value={value}
                            on:input={move |_text: String| {}}
                        />
                    }
                }}
            </For>
        </view>
    }
}

#[test]
fn delete_and_reinsert_of_the_same_model_key_starts_a_fresh_row() {
    let store = note_store();
    let old_row = insert(&store, note(1, "alpha"));
    let other = insert(&store, note(2, "beta"));

    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        move || view! { <EditableNotes store={store} /> }
    })
    .expect("mount the note list");
    assert_eq!(rows_of(&app), vec![old_row, other]);
    let old_node = editor(&app, "note 1");
    let other_node = editor(&app, "note 2");
    let baseline_signals = app.live_signals();
    let old_item = app.for_items()[0];

    app.focus("note 1").expect("focus note 1");
    app.set_caret_node(old_node, 1).expect("place the caret");
    app.insert_text_node(old_node, "X")
        .expect("edit the old note");
    assert_eq!(
        app.presentation()
            .expect("snapshot")
            .find_label("note 1")
            .expect("the old editor")
            .text_value(),
        Some("aXlpha")
    );

    app.click_label("delete").expect("delete note 1");
    assert_eq!(app.node_status(old_node), NodeStatus::Stale);
    assert_eq!(rows_of(&app), vec![other]);
    assert!(store.id_of_key(1).is_none());
    assert_eq!(
        app.live_signals(),
        baseline_signals - 1,
        "the deleted row's owner resources are released"
    );
    assert_eq!(
        app.presentation().expect("snapshot").focus(),
        Some(other_node),
        "deleting the focused row settles focus on the surviving editor"
    );

    app.click_label("reinsert")
        .expect("reinsert the same business key");
    let new_row = store.id_of_key(1).expect("note 1 is back");
    assert_ne!(new_row, old_row, "the same key gets a new RowId");
    assert_eq!(rows_of(&app), vec![other, new_row]);

    let new_node = editor(&app, "note 1");
    assert_ne!(new_node, old_node, "the reinserted row mounts a fresh node");
    assert_eq!(app.node_status(old_node), NodeStatus::Stale);
    assert_eq!(
        app.live_signals(),
        baseline_signals,
        "the reinserted row owns exactly one fresh signal"
    );
    let new_item = app.for_items()[1];
    assert_ne!(new_item.instance, old_item.instance, "fresh instance");
    assert_ne!(new_item.owner, old_item.owner, "fresh owner");

    let snapshot = app.presentation().expect("snapshot");
    assert_eq!(
        snapshot.focus(),
        Some(other_node),
        "the reinserted row does not inherit focus"
    );
    let element = snapshot.find_label("note 1").expect("the new editor");
    assert_eq!(
        element.text_value(),
        Some("omega"),
        "the fresh row reads its own snapshot, not the deleted row's"
    );
    let edit = element.edit().expect("edit state");
    assert_eq!(edit.caret(), 0);
    assert_eq!(edit.selection(), None);
    assert_eq!(
        app.insert_text_node(old_node, "Z"),
        Err(DispatchError::StaleNode(old_node)),
        "the old mount rejects delivery"
    );
}

#[test]
fn deleting_and_reinserting_the_same_key_in_one_turn_mounts_a_fresh_row() {
    let store = note_store();
    let old_row = insert(&store, note(1, "alpha"));
    let other = insert(&store, note(2, "beta"));

    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        move || view! { <EditableNotes store={store} /> }
    })
    .expect("mount the note list");
    let old_node = editor(&app, "note 1");
    let other_node = editor(&app, "note 2");
    let baseline_signals = app.live_signals();
    let old_item = app.for_items()[0];
    app.focus("note 1").expect("focus note 1");
    app.set_caret_node(old_node, 1).expect("place the caret");
    app.insert_text_node(old_node, "X")
        .expect("edit the old note");

    app.click_label("swap")
        .expect("delete and reinsert the same key in one turn");
    let new_row = store.id_of_key(1).expect("note 1 is back");
    assert_ne!(new_row, old_row, "the same key gets a new RowId");
    assert_eq!(rows_of(&app), vec![other, new_row]);

    let new_node = editor(&app, "note 1");
    assert_ne!(new_node, old_node, "the frame mounts a fresh row element");
    assert_eq!(app.node_status(old_node), NodeStatus::Stale);
    assert_eq!(
        app.live_signals(),
        baseline_signals,
        "the swap releases the old row owner and allocates one for the new row"
    );
    let new_item = app.for_items()[1];
    assert_ne!(new_item.instance, old_item.instance, "fresh instance");
    assert_ne!(new_item.owner, old_item.owner, "fresh owner");

    let snapshot = app.presentation().expect("snapshot");
    assert_eq!(
        snapshot.focus(),
        Some(other_node),
        "stale focus settles on the surviving editor, not the reinserted row"
    );
    let element = snapshot.find_label("note 1").expect("the new editor");
    assert_eq!(element.text_value(), Some("alpha"));
    let edit = element.edit().expect("edit state");
    assert_eq!(edit.caret(), 0);
    assert_eq!(edit.selection(), None);
    assert_eq!(
        app.insert_text_node(old_node, "Z"),
        Err(DispatchError::StaleNode(old_node))
    );
}

fn probe_id(row: RowId) -> String {
    format!("{}:{}", row.slot(), row.generation().raw())
}

fn probe_text(app: &Runtime) -> String {
    app.texts()
        .into_iter()
        .find(|text| text.contains('='))
        .expect("the Probe button wrote a reading")
}

/// 每行经 `RowView::field` 绑定 TEXT；测试保留句柄，经 UI 探针读取错误分类。
#[component]
fn BoundNoteList(
    store: RowStore<Note>,
    fields: Rc<RefCell<BTreeMap<RowId, Field<String>>>>,
    unknown: Rc<RefCell<Option<Field<String>>>>,
    mounts: Rc<Cell<u32>>,
) -> MountResult<MountPlan> {
    let rows = store.rows(AllNotes)?;
    let probe = signal(String::from("idle"));
    let probe_fields = Rc::clone(&fields);
    let probe_unknown = Rc::clone(&unknown);
    view! {
        <view>
            <button aria:label="probe" on:click={move || {
                let mut parts = Vec::new();
                for (row, field) in probe_fields.borrow().iter() {
                    let id = probe_id(*row);
                    parts.push(match field.read_once() {
                        Ok(text) => format!("{id}={text}"),
                        Err(FieldError::MissingRow(_)) => format!("{id}=missing"),
                        Err(FieldError::Missing(todo)) => {
                            format!("{id}=todo-missing-{}", todo.raw())
                        }
                        Err(FieldError::UnknownField { .. }) => format!("{id}=unknown"),
                    });
                }
                if let Some(field) = *probe_unknown.borrow() {
                    parts.push(match field.read_once() {
                        Ok(text) => format!("unknown={text}"),
                        Err(FieldError::MissingRow(_)) => String::from("unknown=missing"),
                        Err(FieldError::Missing(_)) => String::from("unknown=todo-missing"),
                        Err(FieldError::UnknownField { .. }) => String::from("unknown=unknown"),
                    });
                }
                probe.set(parts.join(","));
            }}>"Probe"</button>
            <text>{probe}</text>
            <For each={rows} key={|note: &Note| note.key}>
                {move |row: RowView<Note>| {
                    mounts.set(mounts.get() + 1);
                    let text = row.field::<String>(TEXT);
                    fields.borrow_mut().insert(row.id(), text);
                    // 未注册字段的探针只绑定到 note 1，删除/重建时便于断言。
                    if row.key() == 1 && unknown.borrow().is_none() {
                        *unknown.borrow_mut() = Some(row.field::<String>(FieldId::new(9)));
                    }
                    view! { <text>{text}</text> }
                }}
            </For>
        </view>
    }
}

#[test]
fn row_view_field_updates_the_mounted_binding_without_a_remount() {
    let store = note_store();
    let alpha = insert(&store, note(1, "alpha"));
    let beta = insert(&store, note(2, "beta"));
    let fields = Rc::new(RefCell::new(BTreeMap::new()));
    let unknown = Rc::new(RefCell::new(None));
    let mounts = Rc::new(Cell::new(0));

    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        let fields = Rc::clone(&fields);
        let unknown = Rc::clone(&unknown);
        let mounts = Rc::clone(&mounts);
        move || {
            view! { <BoundNoteList store={store} fields={fields} unknown={unknown} mounts={mounts} /> }
        }
    })
    .expect("mount the bound note list");
    assert_eq!(mounts.get(), 2);
    let instances = instances_by_row(&app);
    app.click_label("probe").expect("probe the live fields");
    assert!(
        probe_text(&app).contains(&format!("{}={}", probe_id(alpha), "alpha")),
        "the row handle reads its field: {}",
        probe_text(&app)
    );
    assert!(probe_text(&app).contains(&format!("{}={}", probe_id(beta), "beta")));
    assert!(app.texts().iter().any(|text| text == "alpha"));

    store
        .update(alpha, |note| note.text = String::from("changed"))
        .expect("update the bound field");
    let report = app.refresh().expect("the field write reaches the binding");
    assert!(
        report.is_ok(),
        "the field-write refresh is clean: {:?}",
        report.errors()
    );

    assert!(
        app.texts().iter().any(|text| text == "changed"),
        "the mounted text reads the new field value: {:?}",
        app.texts()
    );
    assert!(!app.texts().iter().any(|text| text == "alpha"));
    assert_eq!(mounts.get(), 2, "the row does not remount");
    assert_eq!(instances_by_row(&app), instances, "instances stay mounted");
    app.click_label("probe").expect("probe the updated field");
    assert!(
        probe_text(&app).contains(&format!("{}={}", probe_id(alpha), "changed")),
        "the handle reads the updated value: {}",
        probe_text(&app)
    );

    store
        .update(beta, |note| note.text = String::from("direct"))
        .expect("update the second field");
    let report = app.refresh().expect("the second write reaches the binding");
    assert!(
        report.is_ok(),
        "the second field-write refresh is clean: {:?}",
        report.errors()
    );
    assert!(app.texts().iter().any(|text| text == "direct"));
    assert_eq!(mounts.get(), 2, "the second row does not remount");
}

#[test]
fn a_deleted_rows_field_keeps_its_identity_across_reinsertion() {
    let store = note_store();
    let old_row = insert(&store, note(1, "alpha"));
    let other = insert(&store, note(2, "beta"));
    let fields = Rc::new(RefCell::new(BTreeMap::new()));
    let unknown = Rc::new(RefCell::new(None));
    let mounts = Rc::new(Cell::new(0));

    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        let fields = Rc::clone(&fields);
        let unknown = Rc::clone(&unknown);
        let mounts = Rc::clone(&mounts);
        move || {
            view! { <BoundNoteList store={store} fields={fields} unknown={unknown} mounts={mounts} /> }
        }
    })
    .expect("mount the bound note list");
    app.click_label("probe").expect("probe the live fields");
    assert!(probe_text(&app).contains(&format!("{}={}", probe_id(old_row), "alpha")));
    assert!(
        probe_text(&app).contains("unknown=unknown"),
        "an unregistered field reads UnknownField: {}",
        probe_text(&app)
    );

    store.remove(old_row).expect("delete the row");
    let report = app.refresh().expect("the deletion reaches the tree");
    assert!(
        report.is_ok(),
        "the deletion refresh is clean: {:?}",
        report.errors()
    );
    assert_eq!(rows_of(&app), vec![other]);
    app.click_label("probe").expect("probe the deleted row");
    assert!(
        probe_text(&app).contains(&format!("{}=missing", probe_id(old_row))),
        "the field handle follows the deleted row identity: {}",
        probe_text(&app)
    );
    assert!(
        probe_text(&app).contains("unknown=unknown"),
        "the schema check precedes row liveness: {}",
        probe_text(&app)
    );

    let new_row = insert(&store, note(1, "omega"));
    let report = app.refresh().expect("the reinsertion reaches the tree");
    assert!(
        report.is_ok(),
        "the reinsertion refresh is clean: {:?}",
        report.errors()
    );
    assert_ne!(new_row, old_row, "the same key gets a new RowId");
    assert_eq!(rows_of(&app), vec![other, new_row]);
    assert!(
        app.texts().iter().any(|text| text == "omega"),
        "the fresh row binds its own field"
    );
    app.click_label("probe")
        .expect("probe after the reinsertion");
    let reading = probe_text(&app);
    assert!(
        reading.contains(&format!("{}=missing", probe_id(old_row))),
        "the old handle never resolves the reinserted row: {reading}"
    );
    assert!(
        reading.contains(&format!("{}={}", probe_id(new_row), "omega")),
        "the new row's handle reads the new value: {reading}"
    );
}
