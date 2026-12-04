#![allow(unused_braces)]

//! 验收：通用 `RowStore` 提交受结构 staging 写入门约束。
//!
//! 结构 staging（Show/For factory、组件 setup、挂载计划与分支预刷新）期间
//! 的通用行 Store 写入在应用前被拒绝：模型保持 pre-write 状态，拟议结构不
//! 发布，报告 `StructureWriteRejected`。staging 读取、Event handler 与
//! Delivery 写入不受影响。

use std::cell::RefCell;
use std::rc::Rc;

use zenui_macro::{component, view};
use zenui_runtime::model::{
    FieldDef, FieldId, FilterId, FilterSpec, RowId, SchemaBuilder, StoreError, TransactionError,
};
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

const NOTE_TEXT: FieldId = FieldId::new(0);
const ALL_NOTES: FilterId = FilterId::new(0);

struct AllNotes;

impl FilterSpec<Note> for AllNotes {
    fn id(&self) -> FilterId {
        ALL_NOTES
    }

    fn watched_fields(&self) -> &'static [FieldId] {
        &[]
    }

    fn matches(&self, _row: &Note) -> bool {
        true
    }
}

fn note_store() -> RowStore<Note> {
    RowStore::new(
        SchemaBuilder::new()
            .field(FieldDef::comparing(NOTE_TEXT, |row: &Note| &row.text))
            .filter(AllNotes)
            .build()
            .expect("note schema"),
    )
}

fn note(key: u32, text: &str) -> Note {
    Note {
        key,
        text: String::from(text),
    }
}

fn texts(app: &Runtime) -> Vec<String> {
    app.texts().to_vec()
}

fn row_with_key(store: &RowStore<Note>, key: u32) -> Option<Note> {
    store
        .ids()
        .into_iter()
        .filter_map(|id| store.get(id))
        .find(|row| row.key == key)
}

/// 五种写入入口；返回 Store 拒绝的 typed 错误（事务取出内部 Store 错误）。
fn attempt_store_write(kind: u8, store: &RowStore<Note>, target: RowId) -> Option<StoreError> {
    let result = match kind {
        0 => store.insert(note(4, "D")).map(|_| ()),
        1 => store
            .update(target, |row: &mut Note| row.text = String::from("changed"))
            .map(|_| ()),
        2 => store.remove(target).map(|_| ()),
        // 不完整的顺序列表：写门在参数校验之前就拒绝，证明拒绝不是
        // `IncompleteOrder` 的副作用。
        3 => store.reorder(&[target]).map(|_| ()),
        4 => store
            .transaction(|tx| tx.insert(note(4, "D")).map(|_| ()))
            .map(|_| ())
            .map_err(|error| match error {
                TransactionError::Store(error) | TransactionError::Aborted(error) => error,
            }),
        _ => unreachable!("unknown write kind"),
    };
    result.err()
}

/// For 行 factory 在结构阶段执行写入；只对新行（C）写入，挂载期保持干净。
#[component]
fn GateForHost(
    store: RowStore<Note>,
    target: RowId,
    kind: u8,
    seen: Rc<RefCell<Vec<StoreError>>>,
) -> MountResult<MountPlan> {
    let rows = store.rows(AllNotes)?;
    let grow_store = store.clone();
    let factory_store = store.clone();

    view! {
        <view>
            <button aria:label="grow" on:click={move || {
                grow_store
                    .insert(note(3, "C"))
                    .expect("the Event handler inserts the third row");
            }}>"Grow"</button>
            <For each={rows} key={|note: &Note| note.key}>
                {move |row: RowView<Note>| {
                    let text = row.get().text.clone();
                    if text == "C"
                        && let Some(error) = attempt_store_write(kind, &factory_store, target)
                    {
                        seen.borrow_mut().push(error);
                    }
                    view! { <text>{once(format!("memo {text}"))}</text> }
                }}
            </For>
        </view>
    }
}

struct GateHost {
    app: Runtime,
    store: RowStore<Note>,
    seen: Rc<RefCell<Vec<StoreError>>>,
    first: RowId,
    ids: Vec<RowId>,
}

fn gate_host(kind: u8) -> GateHost {
    let store = note_store();
    let first = store.insert(note(1, "A")).expect("insert A").0;
    store.insert(note(2, "B")).expect("insert B");
    let ids = store.ids();
    let seen = Rc::new(RefCell::new(Vec::new()));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        let seen = Rc::clone(&seen);
        move || view! { <GateForHost store={store} target={first} kind={kind} seen={seen.clone()} /> }
    })
    .expect("mount the gate host");
    GateHost {
        app,
        store,
        seen,
        first,
        ids,
    }
}

/// 五个写入入口在结构 staging 都被拒绝：每次恰好一个 typed 拒绝，模型与
/// 已提交树停留在 pre-write 状态。
#[test]
fn for_factory_store_writes_are_rejected_before_apply() {
    let cases = [
        (0_u8, "RowStore::insert"),
        (1, "RowStore::update"),
        (2, "RowStore::remove"),
        (3, "RowStore::reorder"),
        (4, "RowStore::transaction"),
    ];
    for (kind, operation) in cases {
        let GateHost {
            mut app,
            store,
            seen,
            first,
            ids,
        } = gate_host(kind);
        assert_eq!(ids.len(), 2, "the fixture starts with two rows");

        let report = app
            .click_label("grow")
            .expect("the rejected staging write is contained");
        assert_eq!(
            report.errors(),
            [TurnError::StructureWriteRejected],
            "{operation}: the staging write is the turn's structure failure"
        );
        assert!(
            !report.changed(),
            "{operation}: a rejected structure publishes no frame"
        );
        assert_eq!(
            &*seen.borrow(),
            &[StoreError::WriteRejected { operation }],
            "{operation}: the factory sees the typed rejection exactly once"
        );

        // 模型保持 pre-write 状态；grow handler 自己的插入仍然提交。
        assert!(
            store.get(first).is_some(),
            "{operation}: the target row is not removed"
        );
        assert_eq!(
            store.get(first).expect("A").text,
            "A",
            "{operation}: the target row keeps its committed text"
        );
        assert_eq!(
            store.ids().len(),
            3,
            "{operation}: the grow handler's own insert still committed"
        );
        assert!(
            row_with_key(&store, 4).is_none(),
            "{operation}: no staging insert reached the model"
        );
        let keys = store.ids();
        assert_eq!(
            &keys[..2],
            &ids[..],
            "{operation}: the committed order of the original rows is unchanged"
        );

        // 拟议结构不发布：新行 C 不挂载，保留行仍在。
        let app_texts = texts(&app);
        assert!(
            app_texts.iter().any(|text| text == "memo A"),
            "{operation}: the retained row stays mounted: {app_texts:?}"
        );
        assert!(
            !app_texts.iter().any(|text| text == "memo C"),
            "{operation}: the rejected proposal is not published: {app_texts:?}"
        );
    }
}

// Show 分支 factory 的写入同样被拒绝：分支不发布，模型不变。
//
// `Show` 的子 factory 必须是 `Fn`，而通用 `RowStore` 只实现 `Clone`；
// 测试因此用线程本地槽把 Store 交给分支组件（与运行时无关，仅测试脚手架）。
thread_local! {
    static SHOW_STORE: RefCell<Option<RowStore<Note>>> = const { RefCell::new(None) };
}

fn show_store() -> RowStore<Note> {
    SHOW_STORE.with(|slot| {
        slot.borrow()
            .clone()
            .expect("the show fixture installs its store")
    })
}

#[component]
fn ShowGateBranch() -> MountResult<MountPlan> {
    // 组件 setup 属于分支 staging；写入拒绝只记录，分支仍会构造，但在发布
    // 检查点被整体拒绝。
    let store = show_store();
    let _ = store.insert(note(9, "branch"));
    view! { <text aria:label="show-branch">"branch"</text> }
}

#[component]
fn ShowGateHost() -> MountResult<MountPlan> {
    let open = signal(false);
    let is_open = memo(move || open.get());
    view! {
        <view>
            <button aria:label="open" on:click={move || open.set(true)}>"Open"</button>
            <Show when={is_open}>
                <ShowGateBranch />
            </Show>
        </view>
    }
}

#[test]
fn show_branch_store_writes_are_rejected_before_apply() {
    let store = note_store();
    store.insert(note(1, "A")).expect("insert A");
    let before = store.ids();
    SHOW_STORE.with(|slot| *slot.borrow_mut() = Some(store.clone()));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <ShowGateHost /> })
        .expect("mount the show host");

    let report = app
        .click_label("open")
        .expect("the rejected branch write is contained");
    assert_eq!(report.errors(), [TurnError::StructureWriteRejected]);
    assert!(
        app.presentation()
            .expect("snapshot")
            .find_label("show-branch")
            .is_none(),
        "the rejected Show branch is not published"
    );
    assert_eq!(
        store.ids(),
        before,
        "the branch write never reached the model"
    );
}

/// staging 读取不受影响：factory 读 rows/get/keys 后正常发布。
#[component]
fn ReadOnlyForHost(store: RowStore<Note>, target: RowId) -> MountResult<MountPlan> {
    let rows = store.rows(AllNotes)?;
    let grow_store = store.clone();
    view! {
        <view>
            <button aria:label="grow" on:click={move || {
                grow_store.insert(note(2, "B")).expect("insert B in the handler");
            }}>"Grow"</button>
            <For each={rows} key={|note: &Note| note.key}>
                {move |row: RowView<Note>| {
                    let text = row.get().text.clone();
                    let label = if text == "B" {
                        let found = store.get(target).map(|row| row.text);
                        let keys = store.ids().len();
                        format!("reads ok {found:?} {keys}")
                    } else {
                        format!("memo {text}")
                    };
                    view! { <text>{once(label)}</text> }
                }}
            </For>
        </view>
    }
}

#[test]
fn reads_during_staging_are_allowed() {
    let store = note_store();
    let first = store.insert(note(1, "A")).expect("insert A").0;
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        move || view! { <ReadOnlyForHost store={store} target={first} /> }
    })
    .expect("mount the read-only host");

    let report = app
        .click_label("grow")
        .expect("staging reads commit the new row");
    assert!(
        report.is_ok(),
        "reads are not structure writes: {:?}",
        report.errors()
    );
    assert!(report.changed(), "the new row publishes");
    assert!(
        texts(&app)
            .iter()
            .any(|text| text == "reads ok Some(\"A\") 2"),
        "the factory read the committed model during staging: {:?}",
        texts(&app)
    );
}

/// Event handler 写入不受门约束：提交并发布。
#[component]
fn EventHandlerHost(store: RowStore<Note>) -> MountResult<MountPlan> {
    let rows = store.rows(AllNotes)?;
    let handler_store = store.clone();
    view! {
        <view>
            <button
                aria:label="insert-d"
                on:click={move || {
                    handler_store
                        .insert(note(4, "D"))
                        .expect("the Event handler commits");
                }}
            >"Insert D"</button>
            <For each={rows} key={|note: &Note| note.key}>
                {move |row: RowView<Note>| {
                    let label = format!("memo {}", row.get().text);
                    view! { <text>{once(label)}</text> }
                }}
            </For>
        </view>
    }
}

#[test]
fn event_handler_store_writes_are_not_gated() {
    let store = note_store();
    store.insert(note(1, "A")).expect("insert A");
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        move || view! { <EventHandlerHost store={store} /> }
    })
    .expect("mount the event host");

    let report = app
        .click_label("insert-d")
        .expect("the handler write commits");
    assert!(
        report.is_ok(),
        "an Event handler write is allowed: {:?}",
        report.errors()
    );
    assert!(report.changed(), "the inserted row publishes");
    assert!(
        texts(&app).iter().any(|text| text == "memo D"),
        "the new row is mounted: {:?}",
        texts(&app)
    );
}

/// Delivery 写入不受门约束：任务交付提交并发布。
#[test]
fn delivery_store_writes_are_not_gated() {
    let store = note_store();
    store.insert(note(1, "A")).expect("insert A");
    let mut app = Runtime::with_clock(FakeClock::new());
    let window_store = store.clone();
    app.declare_windows(move |catalog| {
        let view_store = window_store.clone();
        catalog.window(WindowSpec::new("main").primary(), move |window| {
            let rows = view_store.rows(AllNotes)?;
            let task_store = view_store.clone();
            view! {
                <view>
                    <button
                        aria:label="spawn"
                        on:click={move || {
                            let task = window
                                .app_task_scope()
                                .spawn(|_| ())
                                .expect("spawn the task");
                            let store = task_store.clone();
                            task.on_done(move |_| {
                                store
                                    .insert(note(5, "E"))
                                    .expect("the Delivery write commits");
                                Ok(())
                            })
                            .expect("register the continuation");
                        }}
                    >"Spawn"</button>
                    <For each={rows} key={|note: &Note| note.key}>
                        {move |row: RowView<Note>| {
                            let label = format!("memo {}", row.get().text);
                            view! { <text>{once(label)}</text> }
                        }}
                    </For>
                </view>
            }
        })?;
        Ok(())
    })
    .expect("declare the window");
    let main = app.show("main").expect("show main");
    assert!(app.window_alive(main));

    app.click_label("spawn").expect("queue the task");
    app.wait_for_tasks();
    let report = app.drive_tasks().expect("deliver the task");
    assert!(
        report.is_ok(),
        "a Delivery write is allowed: {:?}",
        report.errors()
    );
    assert!(
        row_with_key(&store, 5).is_some(),
        "the Delivery continuation committed"
    );
    assert!(
        texts(&app).iter().any(|text| text == "memo E"),
        "the new row is published by the batch-end flush: {:?}",
        texts(&app)
    );
}

/// 挂载期 factory 的写入同样被拒绝：根挂载以 `StructureWriteRejected`
/// 失败，模型不变，没有部分树发布。
#[component]
fn MountWriter(store: RowStore<Note>) -> MountResult<MountPlan> {
    let rows = store.rows(AllNotes)?;
    view! {
        <view>
            <For each={rows} key={|note: &Note| note.key}>
                {move |row: RowView<Note>| {
                    let _ = store.insert(note(9, "mount"));
                    let label = format!("memo {}", row.get().text);
                    view! { <text>{once(label)}</text> }
                }}
            </For>
        </view>
    }
}

#[test]
fn mount_time_factory_store_writes_are_rejected() {
    let store = note_store();
    store.insert(note(1, "A")).expect("insert A");
    let before = store.ids();
    let mut app = Runtime::with_clock(FakeClock::new());
    let error = app
        .mount({
            let store = store.clone();
            move || view! { <MountWriter store={store} /> }
        })
        .expect_err("the mount-time staging write rejects the proposed tree");
    assert_eq!(
        error,
        MountError::StructureWriteRejected {
            operation: "RowStore::insert"
        },
        "the mount reports the gated entry"
    );
    assert_eq!(
        store.ids(),
        before,
        "the rejected mount-time write never reached the model"
    );
    assert!(
        app.presentation().is_err(),
        "no partial tree is published by the failed mount"
    );
}
