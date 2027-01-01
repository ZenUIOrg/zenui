#![allow(unused_braces)]

//! 验收：flush step 0 quarantine、结构提交失败与 `PendingChanges` 累计。
//!
//! 观察点全部来自公开 UI/runtime：行 memo 的求值计数、存活资源数量、文本与
//! 焦点结算；不直接读取内部隔离集合。

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use zenui_macro::{component, view};
use zenui_runtime::model::{FieldDef, FieldId, FilterId, FilterSpec, SchemaBuilder};
use zenui_runtime::prelude::*;

use crate::todo::{TodoFilter, TodoRow, TodoStore};

fn mount(root: impl FnOnce() -> MountResult<MountPlan> + 'static) -> Runtime {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(root).expect("mount");
    app
}

fn text_present(app: &Runtime, wanted: &str) -> bool {
    app.texts().iter().any(|text| text == wanted)
}

fn report_runs(app: &mut Runtime) -> String {
    app.click_label("report").expect("report the memo runs");
    app.texts()
        .iter()
        .find(|text| text.starts_with("runs "))
        .cloned()
        .expect("the report text")
}

/// 行 memo 每求值一次就把共享计数器加一；quarantine 的效果因此可以从
/// 公开 runtime 直接观察。
#[component]
fn QuarantineHost() -> MountResult<MountPlan> {
    let store = TodoStore::new();
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let a_key = signal(None::<RowId>);
    let b_key = signal(None::<RowId>);
    let runs = Rc::new(Cell::new(0u32));
    let report = signal(String::from("runs 0"));
    let report_runs = Rc::clone(&runs);
    let seed_store = store.clone();
    let del_a_store = store.clone();
    let del_both_store = store.clone();
    let break_store = store.clone();
    let rename_store = store.clone();
    let heal_store = store.clone();
    let row_store = store.clone();

    view! {
        <view>
            <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                let inserted = seed_store.insert_batch(["A".to_owned(), "B".to_owned()])?;
                a_key.set(Some(inserted[0].1));
                b_key.set(Some(inserted[1].1));
                Ok(())
            }}>"Seed"</button>
            <button aria:label="delete-a" on:click={move || -> Result<(), WriteError> {
                if let Some(key) = a_key.get() {
                    del_a_store.remove(key)?;
                }
                Ok(())
            }}>"DeleteA"</button>
            <button aria:label="delete-both" on:click={move || -> Result<(), WriteError> {
                // 两个独立事务：PendingChanges 必须累计到 flush 结束。
                if let Some(key) = a_key.get() {
                    del_both_store.remove(key)?;
                }
                if let Some(key) = b_key.get() {
                    del_both_store.remove(key)?;
                }
                Ok(())
            }}>"DeleteBoth"</button>
            <button aria:label="break" on:click={move || -> Result<(), WriteError> {
                if let Some(key) = a_key.get() {
                    break_store.remove(key)?;
                }
                // "fresh" 会先成功挂载，"boom" 随后失败：拟议窗口必须把已经
                // 挂载成功的 fresh 行与资源一并回滚。
                break_store.insert_batch(["fresh".to_owned(), "boom".to_owned()])?;
                Ok(())
            }}>"Break"</button>
            <button aria:label="rename-b" on:click={move || -> Result<(), WriteError> {
                if let Some(key) = b_key.get() {
                    rename_store.set_title(key, "B2")?;
                }
                Ok(())
            }}>"RenameB"</button>
            <button aria:label="heal" on:click={move || -> Result<(), WriteError> {
                let broken: Vec<RowId> = heal_store
                    .ids()
                    .into_iter()
                    .filter(|row| {
                        matches!(
                            heal_store.title(*row).read_once().ok().as_deref(),
                            Some("boom" | "fresh")
                        )
                    })
                    .collect();
                for row in broken {
                    heal_store.remove(row)?;
                }
                Ok(())
            }}>"Heal"</button>
            <button aria:label="report" on:click={move || {
                report.set(format!("runs {}", report_runs.get()));
            }}>"Report"</button>
            <text>{report}</text>
            <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                {move |row: RowView<TodoRow>| {
                    let id = row.id();
                    let title = row.get().title.clone();
                    let counter = Rc::clone(&runs);
                    let memo_store = row_store.clone();
                    let label = memo(move || {
                        counter.set(counter.get() + 1);
                        match memo_store.title(id).get() {
                            Ok(title) => format!("memo {title}"),
                            Err(FieldError::MissingRow(_)) => String::from("memo gone"),
                            Err(other) => panic!("unexpected field error: {other}"),
                        }
                    });
                    // 行 owner 的资源：factory 失败时必须随拟议行一起释放。
                    let _marker = signal(title.clone());
                    if title == "boom" {
                        return Err(MountError::Component("row boom"));
                    }
                    view! { <text>{label}</text> }
                }}
            </For>
        </view>
    }
}

#[test]
fn a_deleted_rows_memo_is_not_recomputed_before_the_structure_commit() {
    let mut app = mount(|| view! { <QuarantineHost /> });
    app.click_label("seed").expect("seed A and B");
    assert!(text_present(&app, "memo A"));
    assert!(text_present(&app, "memo B"));
    assert_eq!(report_runs(&mut app), "runs 2", "each row memo ran once");

    app.click_label("delete-a").expect("delete A");
    assert!(
        !text_present(&app, "memo A"),
        "the mounted row is unmounted"
    );
    assert_eq!(
        report_runs(&mut app),
        "runs 2",
        "the deleted row's memo is quarantined, not recomputed before unmount"
    );
}

#[test]
fn a_failed_for_factory_releases_fresh_rows_and_keeps_retained_rows() {
    let mut app = mount(|| view! { <QuarantineHost /> });
    app.click_label("seed").expect("seed A and B");
    let signals = app.live_signals();
    let memos = app.live_memos();
    assert_eq!(report_runs(&mut app), "runs 2");

    let report = app
        .click_label("break")
        .expect("the boom row factory failure is contained");
    assert!(
        matches!(
            report.errors(),
            [TurnError::FactoryFailed(MountError::Component("row boom"))]
        ),
        "unexpected failure: {:?}",
        report.errors()
    );
    assert_eq!(
        app.live_signals(),
        signals,
        "the rejected fresh row releases its signal"
    );
    assert_eq!(
        app.live_memos(),
        memos,
        "the rejected fresh row releases its memo"
    );
    assert!(
        text_present(&app, "memo gone"),
        "the retained deleted row is still mounted and evaluates its binding"
    );
    assert!(text_present(&app, "memo B"));

    let report = app
        .click_label("rename-b")
        .expect("the failing row factory result is contained");
    assert!(
        matches!(
            report.errors(),
            [TurnError::FactoryFailed(MountError::Component("row boom"))]
        ),
        "unexpected failure: {:?}",
        report.errors()
    );
    assert!(
        text_present(&app, "memo B2"),
        "the retained row keeps its field subscription across failed commits"
    );

    app.click_label("heal").expect("remove the failing row");
    assert!(
        !text_present(&app, "memo gone"),
        "the deleted row finally unmounts"
    );
    assert!(text_present(&app, "memo B2"));
    assert_eq!(
        app.live_memos(),
        memos - 1,
        "commit-time unsubscribe releases the unmounted row's memo"
    );
}

#[test]
fn pending_changes_accumulate_every_commit_until_the_flush_completes() {
    let mut app = mount(|| view! { <QuarantineHost /> });
    app.click_label("seed").expect("seed A and B");
    assert_eq!(report_runs(&mut app), "runs 2");

    app.click_label("delete-both")
        .expect("delete A and B in two transactions");
    assert!(!text_present(&app, "memo A"));
    assert!(!text_present(&app, "memo B"));
    assert_eq!(
        report_runs(&mut app),
        "runs 2",
        "both removals stay quarantined: the accumulator keeps every commit"
    );
}

/// 焦点结算的 blur 处理器删除一行；该提交必须在回到 memo 求值前进入
/// quarantine。
#[component]
fn SettlementCommitHost() -> MountResult<MountPlan> {
    let store = TodoStore::new();
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let disable = signal(false);
    let disabled = memo(move || disable.get());
    let x_key = signal(None::<RowId>);
    let runs = Rc::new(Cell::new(0u32));
    let report = signal(String::from("runs 0"));
    let report_runs = Rc::clone(&runs);
    let seed_store = store.clone();
    let row_store = store.clone();

    view! {
        <view>
            <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                let inserted = seed_store.insert_batch(["A".to_owned(), "X".to_owned()])?;
                x_key.set(Some(inserted[1].1));
                Ok(())
            }}>"Seed"</button>
            <button aria:label="disable" on:click={move || disable.set(true)}>"Disable"</button>
            <button aria:label="report" on:click={move || {
                report.set(format!("runs {}", report_runs.get()));
            }}>"Report"</button>
            <text>{report}</text>
            <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                {move |row: RowView<TodoRow>| {
                    let id = row.id();
                    let title = row.get().title.clone();
                    let is_a = title == "A";
                    let counter = Rc::clone(&runs);
                    let memo_store = row_store.clone();
                    let blur_store = row_store.clone();
                    let label = memo(move || {
                        counter.set(counter.get() + 1);
                        match memo_store.title(id).get() {
                            Ok(title) => format!("memo {title}"),
                            Err(FieldError::MissingRow(_)) => String::from("memo gone"),
                            Err(other) => panic!("unexpected field error: {other}"),
                        }
                    });
                    let row_disabled = memo(move || is_a && disabled.get());
                    view! {
                        <button
                            aria:label={once(format!("row {title}"))}
                            disabled={row_disabled}
                            on:blur={move |_event: BlurEvent| {
                                if let Some(key) = x_key.get()
                                    && blur_store.row_store().get(key).is_some()
                                {
                                    blur_store
                                        .remove(key)
                                        .expect("delete X from the settlement blur");
                                }
                            }}
                        >
                            <text>{label}</text>
                        </button>
                    }
                }}
            </For>
        </view>
    }
}

#[test]
fn a_commit_from_focus_settlement_is_quarantined_before_memos() {
    let mut app = mount(|| view! { <SettlementCommitHost /> });
    app.click_label("seed").expect("seed A and X");
    let x_node = app
        .presentation()
        .expect("snapshot")
        .find_label("row X")
        .expect("row X")
        .id();
    app.focus("row A").expect("focus A");
    assert_eq!(report_runs(&mut app), "runs 2");

    // 禁用聚焦行触发结算 blur；blur 处理器删除 X。结算轮次必须在 memo
    // 求值之前 quarantine 这次提交，否则 X 的 memo 会在卸载前重算一次。
    app.click_label("disable").expect("disable A");
    assert_eq!(app.node_status(x_node), NodeStatus::Stale);
    assert!(!text_present(&app, "memo X"));
    assert_eq!(
        report_runs(&mut app),
        "runs 2",
        "the settlement commit is quarantined before memo evaluation"
    );
}

/// Show/For 结构触发必须使用本 turn 写入的值。
#[component]
fn SameTurnShowHost() -> MountResult<MountPlan> {
    let open = signal(false);
    let label = signal(String::from("before"));
    let shown = memo(move || format!("shown {}", label.get()));

    view! {
        <view>
            <button aria:label="go" on:click={move || {
                label.set(String::from("after"));
                open.set(true);
            }}>"Go"</button>
            <Show when={open}>
                <text>{shown}</text>
            </Show>
        </view>
    }
}

#[test]
fn show_mounts_the_branch_with_the_value_written_in_the_same_turn() {
    let mut app = mount(|| view! { <SameTurnShowHost /> });
    assert!(!text_present(&app, "shown after"));

    app.click_label("go").expect("open the branch");
    assert!(
        text_present(&app, "shown after"),
        "the branch mounts with this turn's value: {:?}",
        app.texts()
    );
    assert!(!text_present(&app, "shown before"));
}

#[component]
fn SameTurnForHost() -> MountResult<MountPlan> {
    let store = TodoStore::new();
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let label = signal(String::from("before"));
    let shown = memo(move || format!("shown {}", label.get()));
    let go_store = store.clone();

    view! {
        <view>
            <button aria:label="go" on:click={move || -> Result<(), WriteError> {
                label.set(String::from("after"));
                go_store.insert("A")?;
                Ok(())
            }}>"Go"</button>
            <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                {move |_row: RowView<TodoRow>| view! { <text>{shown}</text> }}
            </For>
        </view>
    }
}

#[test]
fn for_mounts_rows_with_the_value_written_in_the_same_turn() {
    let mut app = mount(|| view! { <SameTurnForHost /> });
    assert!(!text_present(&app, "shown after"));

    app.click_label("go").expect("insert the first row");
    assert!(
        text_present(&app, "shown after"),
        "the fresh row mounts with this turn's projection and value: {:?}",
        app.texts()
    );
}

/// 组件级 memo 只被隔离行上的绑定消费时也不能结算；行 memo 的上游依赖同理。
#[component]
fn DeepQuarantineHost() -> MountResult<MountPlan> {
    let store = TodoStore::new();
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let a_key = signal(None::<RowId>);
    let outer_runs = Rc::new(Cell::new(0u32));
    let inner_runs = Rc::new(Cell::new(0u32));
    let label_runs = Rc::new(Cell::new(0u32));
    let report = signal(String::from("runs 0 0 0"));

    let outer_count = Rc::clone(&outer_runs);
    let outer_store = store.clone();
    let outer = memo(move || {
        outer_count.set(outer_count.get() + 1);
        match a_key.get() {
            Some(key) => match outer_store.title(key).get() {
                Ok(title) => format!("outer {title}"),
                Err(FieldError::MissingRow(_)) => String::from("outer gone"),
                Err(other) => panic!("unexpected field error: {other}"),
            },
            None => String::from("outer idle"),
        }
    });
    let inner_count = Rc::clone(&inner_runs);
    let inner_store = store.clone();
    let inner = memo(move || {
        inner_count.set(inner_count.get() + 1);
        match a_key.get() {
            Some(key) => match inner_store.title(key).get() {
                Ok(title) => format!("inner {title}"),
                Err(FieldError::MissingRow(_)) => String::from("inner gone"),
                Err(other) => panic!("unexpected field error: {other}"),
            },
            None => String::from("inner idle"),
        }
    });
    let label_count = Rc::clone(&label_runs);
    let outer_report = Rc::clone(&outer_runs);
    let inner_report = Rc::clone(&inner_runs);
    let label_report = Rc::clone(&label_runs);
    let seed_store = store.clone();
    let del_store = store.clone();

    view! {
        <view>
            <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                let (_todo, row) = seed_store.insert("A")?;
                a_key.set(Some(row));
                Ok(())
            }}>"Seed"</button>
            <button aria:label="delete-a" on:click={move || -> Result<(), WriteError> {
                if let Some(key) = a_key.get() {
                    del_store.remove(key)?;
                }
                Ok(())
            }}>"DeleteA"</button>
            <button aria:label="report" on:click={move || {
                report.set(format!(
                    "runs {} {} {}",
                    outer_report.get(),
                    inner_report.get(),
                    label_report.get()
                ));
            }}>"Report"</button>
            <text>{report}</text>
            <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                {move |row: RowView<TodoRow>| {
                    let id = row.key();
                    debug_assert_eq!(id, row.key());
                    let counter = Rc::clone(&label_count);
                    let label = memo(move || {
                        counter.set(counter.get() + 1);
                        format!("label {} / {}", inner.get(), outer.get())
                    });
                    view! { <text>{label}</text> }
                }}
            </For>
        </view>
    }
}

#[test]
fn quarantine_prunes_row_bindings_and_their_upstream_memos() {
    let mut app = mount(|| view! { <DeepQuarantineHost /> });
    app.click_label("seed").expect("seed the row");
    assert_eq!(report_runs(&mut app), "runs 1 1 1");

    app.click_label("delete-a").expect("delete the row");
    assert_eq!(
        report_runs(&mut app),
        "runs 1 1 1",
        "component-level consumers and upstream deps of a quarantined row do not settle"
    );
}

/// 过滤移出：行仍存活但离开投影，也必须在本轮 memo 求值前进入隔离。
#[component]
fn FilterLeaveHost() -> MountResult<MountPlan> {
    let store = TodoStore::new();
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::Active))
    };
    let a_key = signal(None::<RowId>);
    let runs = Rc::new(Cell::new(0u32));
    let report = signal(String::from("runs 0"));
    let report_runs = Rc::clone(&runs);
    let seed_store = store.clone();
    let complete_store = store.clone();
    let row_store = store.clone();

    view! {
        <view>
            <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                let inserted = seed_store.insert_batch(["A".to_owned(), "B".to_owned()])?;
                a_key.set(Some(inserted[0].1));
                Ok(())
            }}>"Seed"</button>
            <button aria:label="complete-a" on:click={move || -> Result<(), WriteError> {
                if let Some(key) = a_key.get() {
                    complete_store.set_completed(key, true)?;
                }
                Ok(())
            }}>"CompleteA"</button>
            <button aria:label="report" on:click={move || {
                report.set(format!("runs {}", report_runs.get()));
            }}>"Report"</button>
            <text>{report}</text>
            <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                {move |row: RowView<TodoRow>| {
                    let id = row.id();
                    let counter = Rc::clone(&runs);
                    let memo_store = row_store.clone();
                    let label = memo(move || {
                        counter.set(counter.get() + 1);
                        match memo_store.completed(id).get() {
                            Ok(done) => format!("done {done}"),
                            Err(FieldError::MissingRow(_)) => String::from("gone"),
                            Err(other) => panic!("unexpected field error: {other}"),
                        }
                    });
                    view! { <text>{label}</text> }
                }}
            </For>
        </view>
    }
}

#[test]
fn a_row_leaving_the_projection_is_quarantined_before_memos() {
    let mut app = mount(|| view! { <FilterLeaveHost /> });
    app.click_label("seed").expect("seed two active rows");
    assert_eq!(report_runs(&mut app), "runs 2");

    app.click_label("complete-a").expect("move A out of Active");
    assert_eq!(
        report_runs(&mut app),
        "runs 2",
        "the leaving row's memo is quarantined before the structural commit"
    );
}

/// `ForSource` 可以在 runtime 外构造；提交观察者必须在挂载期安装。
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

/// 没有注册任何 filter 的 Store：行删除只产生 `ChangeSet.removed`，
/// quarantine 因此只能来自累计的删除日志（成员迁移规则覆盖不到）。
fn note_store() -> RowStore<Note> {
    RowStore::new(
        SchemaBuilder::new()
            .field(FieldDef::comparing(NOTE_TEXT, |row: &Note| &row.text))
            .build()
            .expect("note schema"),
    )
}

#[component]
fn PrebuiltHost(
    prebuilt: For<Note, u32>,
    store: RowStore<Note>,
    target: RowId,
    runs: Rc<Cell<u32>>,
    tick: Rc<RefCell<Option<Signal<u32>>>>,
) -> MountResult<MountPlan> {
    let report = signal(String::from("runs 0"));
    let report_runs = Rc::clone(&runs);
    let delete_store = store;

    view! {
        <view>
            <button aria:label="delete" on:click={move || {
                if let Some(tick) = *tick.borrow() {
                    tick.set(tick.get() + 1);
                }
                delete_store.remove(target).expect("remove the prebuilt row");
            }}>"Delete"</button>
            <button aria:label="report" on:click={move || {
                report.set(format!("runs {}", report_runs.get()));
            }}>"Report"</button>
            <text>{report}</text>
            {prebuilt}
        </view>
    }
}

/// 构造一个挂载前就可用的 `For` 计划；工厂里的 signal/memo 只在真正挂载的
/// runtime 里创建。
fn prebuilt_plan(
    store: &RowStore<Note>,
    target: RowId,
    runs: &Rc<Cell<u32>>,
    tick: &Rc<RefCell<Option<Signal<u32>>>>,
) -> For<Note, u32> {
    let runs = Rc::clone(runs);
    let tick = Rc::clone(tick);
    For::new(
        ForSource::new(store.clone(), store.rowset([target])),
        |note: &Note| note.key,
        move |_row: RowView<Note>| {
            let row_tick = signal(0u32);
            *tick.borrow_mut() = Some(row_tick);
            let counter = Rc::clone(&runs);
            let label = memo(move || {
                counter.set(counter.get() + 1);
                format!("prebuilt {}", row_tick.get())
            });
            view! { <text>{label}</text> }
        },
    )
}

#[test]
fn a_prebuilt_for_source_installs_the_commit_observer_at_mount() {
    let store = note_store();
    let target = store
        .insert(Note {
            key: 1,
            text: String::from("A"),
        })
        .expect("insert the note")
        .0;
    let runs = Rc::new(Cell::new(0u32));
    let tick = Rc::new(RefCell::new(None::<Signal<u32>>));

    // 在 Runtime::with_clock(FakeClock::new()) 之前构造来源与 For：观察者必须在 For 真正挂载时
    // 安装，否则删除行不会进入 PendingChanges。
    let prebuilt = prebuilt_plan(&store, target, &runs, &tick);

    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        let runs = Rc::clone(&runs);
        let tick = Rc::clone(&tick);
        move || {
            view! { <PrebuiltHost prebuilt={prebuilt} store={store} target={target} runs={runs} tick={tick} /> }
        }
    })
    .expect("mount the prebuilt For");
    assert!(text_present(&app, "prebuilt 0"));
    assert_eq!(runs.get(), 1);

    app.click_label("delete").expect("delete the row");
    app.click_label("report").expect("report the runs");
    assert!(
        text_present(&app, "runs 1"),
        "the mount-time observer quarantines the removed row: {:?}",
        app.texts()
    );
}

#[test]
fn two_runtimes_observe_one_store_without_stealing_commits() {
    let store = note_store();
    let target = store
        .insert(Note {
            key: 1,
            text: String::from("A"),
        })
        .expect("insert the note")
        .0;
    let runs_a = Rc::new(Cell::new(0u32));
    let runs_b = Rc::new(Cell::new(0u32));
    let tick_a = Rc::new(RefCell::new(None::<Signal<u32>>));
    let tick_b = Rc::new(RefCell::new(None::<Signal<u32>>));

    let mut first = Runtime::with_clock(FakeClock::new());
    first
        .mount({
            let store = store.clone();
            let runs = Rc::clone(&runs_a);
            let tick = Rc::clone(&tick_a);
            let prebuilt = prebuilt_plan(&store, target, &runs, &tick);
            move || {
                view! { <PrebuiltHost prebuilt={prebuilt} store={store} target={target} runs={runs} tick={tick} /> }
            }
        })
        .expect("mount the first runtime");

    let mut second = Runtime::with_clock(FakeClock::new());
    second
        .mount({
            let store = store.clone();
            let runs = Rc::clone(&runs_b);
            let tick = Rc::clone(&tick_b);
            let prebuilt = prebuilt_plan(&store, target, &runs, &tick);
            move || {
                view! { <PrebuiltHost prebuilt={prebuilt} store={store} target={target} runs={runs} tick={tick} /> }
            }
        })
        .expect("mount the second runtime");

    first
        .click_label("delete")
        .expect("delete in the first runtime");
    first
        .click_label("report")
        .expect("report the first runtime");
    assert!(
        text_present(&first, "runs 1"),
        "the first runtime keeps observing after the second mounts: {:?}",
        first.texts()
    );
}

/// 没有 filter 的静态行集：两个独立删除事务必须都进入隔离日志。
#[component]
fn StaticPendingHost(store: RowStore<Note>, first: RowId, second: RowId) -> MountResult<MountPlan> {
    let tick = signal(0u32);
    let runs = Rc::new(Cell::new(0u32));
    let report = signal(String::from("runs 0"));
    let report_runs = Rc::clone(&runs);
    let row_runs = Rc::clone(&runs);
    let prebuilt = For::new(
        ForSource::new(store.clone(), store.rowset([first, second])),
        |note: &Note| note.key,
        move |_row: RowView<Note>| {
            let counter = Rc::clone(&row_runs);
            let label = memo(move || {
                counter.set(counter.get() + 1);
                format!("memo {}", tick.get())
            });
            view! { <text>{label}</text> }
        },
    );

    view! {
        <view>
            <button aria:label="remove-both" on:click={
                let delete_store = store.clone();
                move || {
                    delete_store.remove(first).expect("remove the first row");
                    delete_store.remove(second).expect("remove the second row");
                    tick.set(tick.get() + 1);
                }
            }>"RemoveBoth"</button>
            <button aria:label="report" on:click={move || {
                report.set(format!("runs {}", report_runs.get()));
            }}>"Report"</button>
            <text>{report}</text>
            {prebuilt}
        </view>
    }
}

#[test]
fn pending_changes_keep_every_commit_for_static_rows() {
    let store = note_store();
    let first = store
        .insert(Note {
            key: 1,
            text: String::from("A"),
        })
        .expect("insert the first note")
        .0;
    let second = store
        .insert(Note {
            key: 2,
            text: String::from("B"),
        })
        .expect("insert the second note")
        .0;

    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        move || view! { <StaticPendingHost store={store} first={first} second={second} /> }
    })
    .expect("mount the static rows");
    assert_eq!(app.for_items().len(), 2);

    app.click_label("remove-both").expect("remove both rows");
    app.click_label("report").expect("report the runs");
    assert!(
        text_present(&app, "runs 2"),
        "both removals stay quarantined: the log keeps every commit: {:?}",
        app.texts()
    );
}

/// 结构提交失败的帧保留删除行；下一次 flush 的 step 0 必须仍然能看到它。
///
/// 使用无 filter 的 Store + `Signal<RowSet>` 行源：heal 帧自身没有成员迁移，
/// 因此隔离只能来自错误帧保留的删除日志。
#[component]
fn ErrorRetentionHost(store: RowStore<Note>, target: RowId) -> MountResult<MountPlan> {
    let rows = signal(store.rowset([target]));
    let tick = signal(0u32);
    let runs = Rc::new(Cell::new(0u32));
    let report = signal(String::from("runs 0"));
    let report_runs = Rc::clone(&runs);
    let label_runs = Rc::clone(&runs);

    view! {
        <view>
            <button aria:label="break" on:click={
                let break_store = store.clone();
                move || {
                    break_store.remove(target).expect("remove the first row");
                    break_store
                        .insert(Note {
                            key: 9,
                            text: String::from("boom"),
                        })
                        .expect("insert the failing row");
                    rows.set(break_store.rowset(break_store.ids()));
                }
            }>"Break"</button>
            <button aria:label="heal" on:click={
                let heal_store = store.clone();
                move || {
                    let boom: Vec<RowId> = heal_store
                        .ids()
                        .into_iter()
                        .filter(|id| {
                            heal_store.with_row(*id, |row| row.text == "boom") == Some(true)
                        })
                        .collect();
                    for id in boom {
                        heal_store.remove(id).expect("remove the failing row");
                    }
                    tick.set(tick.get() + 1);
                    rows.set(heal_store.rowset(heal_store.ids()));
                }
            }>"Heal"</button>
            <button aria:label="report" on:click={move || {
                report.set(format!("runs {}", report_runs.get()));
            }}>"Report"</button>
            <text>{report}</text>
            <For each={rows} store={store} key={|note: &Note| note.key}>
                {move |row: RowView<Note>| {
                    let text = row.get().text.clone();
                    if text == "boom" {
                        return Err(MountError::Component("row boom"));
                    }
                    let counter = Rc::clone(&label_runs);
                    let label = memo(move || {
                        counter.set(counter.get() + 1);
                        // tick 让 memo 在 heal 帧变脏：若错误帧清空了累计器，
                        // 这一帧的 step 1 会在卸载前重算它。
                        let _ = tick.get();
                        format!("memo {text}")
                    });
                    view! { <text>{label}</text> }
                }}
            </For>
        </view>
    }
}

#[test]
fn an_error_flush_keeps_pending_changes_for_the_next_flush() {
    let store = note_store();
    let target = store
        .insert(Note {
            key: 1,
            text: String::from("A"),
        })
        .expect("insert the note")
        .0;

    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        move || view! { <ErrorRetentionHost store={store} target={target} /> }
    })
    .expect("mount");
    assert_eq!(report_runs(&mut app), "runs 1");

    let report = app
        .click_label("break")
        .expect("the boom row failure is contained");
    assert!(
        matches!(
            report.errors(),
            [TurnError::FactoryFailed(MountError::Component("row boom"))]
        ),
        "unexpected failure: {:?}",
        report.errors()
    );

    app.click_label("heal").expect("heal the row set");
    assert_eq!(
        report_runs(&mut app),
        "runs 1",
        "the failed frame keeps the removal pending until the next flush quarantines it"
    );
}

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

fn filtered_note_store() -> RowStore<Note> {
    RowStore::new(
        SchemaBuilder::new()
            .field(FieldDef::comparing(NOTE_TEXT, |row: &Note| &row.text))
            .filter(AllNotes)
            .build()
            .expect("note schema"),
    )
}

/// 结构阶段（新行 factory）尝试提交通用 Store：写入门拒绝，模型与挂载树
/// 都不改变。quarantine 只服务仍可达的非 staging 提交路径。
#[component]
fn MidFlushForHost(store: RowStore<Note>, target: RowId) -> MountResult<MountPlan> {
    let rows = store.rows(AllNotes)?;
    let tick = signal(0u32);
    let runs = Rc::new(Cell::new(0u32));
    let report = signal(String::from("runs 0"));
    let row_runs = Rc::clone(&runs);
    let report_runs = Rc::clone(&runs);
    let factory_store = store.clone();

    view! {
        <view>
            <button aria:label="grow" on:click={move || {
                store
                    .insert(Note {
                        key: 3,
                        text: String::from("C"),
                    })
                    .expect("insert the third row");
            }}>"Grow"</button>
            <button aria:label="tick" on:click={move || tick.set(tick.get() + 1)}>"Tick"</button>
            <button aria:label="report" on:click={move || {
                report.set(format!("runs {}", report_runs.get()));
            }}>"Report"</button>
            <text>{report}</text>
            <For each={rows} key={|note: &Note| note.key}>
                {move |row: RowView<Note>| {
                    let text = row.get().text.clone();
                    if text == "C" {
                        // 新行的 factory 在结构阶段执行；写入门在提交前拒绝
                        // 这次删除。factory 忽略返回值时，staging 作用域仍
                        // 记下拒绝并让整个拟议结构失败。
                        let _ = factory_store.remove(target);
                    }
                    let counter = Rc::clone(&row_runs);
                    let label = memo(move || {
                        counter.set(counter.get() + 1);
                        let _ = tick.get();
                        format!("memo {text}")
                    });
                    view! { <text>{label}</text> }
                }}
            </For>
        </view>
    }
}

#[test]
fn a_commit_from_inside_the_structural_pass_is_rejected() {
    let store = filtered_note_store();
    let first = store
        .insert(Note {
            key: 1,
            text: String::from("A"),
        })
        .expect("insert the first note")
        .0;
    store
        .insert(Note {
            key: 2,
            text: String::from("B"),
        })
        .expect("insert the second note");

    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        move || view! { <MidFlushForHost store={store} target={first} /> }
    })
    .expect("mount");
    assert!(text_present(&app, "memo A"));
    assert!(text_present(&app, "memo B"));

    // grow 帧：Event handler 插入 C 成功；结构阶段 C 的 factory 尝试删除
    // A，被写入门在提交前拒绝。整个拟议结构失败：C 不挂载，A 仍是模型里
    // 的存活行，也没有“推迟到下一次 flush 的删除”。
    let report = app
        .click_label("grow")
        .expect("the rejected staging write is contained");
    assert_eq!(
        report.errors(),
        [TurnError::StructureWriteRejected],
        "the staging write is the turn's structure failure"
    );
    assert!(
        !report.changed(),
        "a rejected structure publishes no new frame"
    );
    assert!(
        store.get(first).is_some(),
        "the rejected remove leaves the model at the pre-write state"
    );
    assert!(
        text_present(&app, "memo A"),
        "the retained row stays mounted"
    );
    assert!(
        !text_present(&app, "memo C"),
        "the rejected proposal is not published"
    );

    // 下一次独立 turn 重试同一个失败结构（失败的 Show/For 保留 dirty）：
    // 写门仍然在应用前拒绝，模型与挂载树保持一致。
    let retry = app
        .click_label("tick")
        .expect("the structure retry is contained");
    assert_eq!(retry.errors(), [TurnError::StructureWriteRejected]);
    assert!(
        store.get(first).is_some(),
        "the retry never commits the rejected remove"
    );
    assert!(!text_present(&app, "memo C"));
}

/// Todo 删除与失败 factory 同一 turn：值阶段完成后提交日志被丢弃，修复帧的
/// step 0 没有提交可读。删除行必须已经进入持久隔离集合，否则行 memo 会在
/// 重试帧卸载前重算一次。
///
/// 同一 turn 还插入了 `boom`，Todo Store 的 `membership` 非空；本用例因此
/// 只证明“删除行或成员迁移”任一持久隔离路径有效，不单独固定删除行记录。
/// 空 membership 的 Todo 删除无法经公开 API 构造，删除行路径由
/// `src/runtime.rs` 的 `field_attempt_tests` 直接注入提交日志的单元用例固定。
#[component]
fn TodoRetryQuarantineHost(armed: Rc<Cell<bool>>) -> MountResult<MountPlan> {
    let store = TodoStore::new();
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let key = signal(None::<RowId>);
    let tick = signal(0u32);
    let runs = Rc::new(Cell::new(0u32));
    let report = signal(String::from("runs 0"));
    let report_runs = Rc::clone(&runs);
    let row_runs = Rc::clone(&runs);
    let factory_armed = Rc::clone(&armed);
    let seed_store = store.clone();
    let break_store = store.clone();

    view! {
        <view>
            <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                let (_todo, row) = seed_store.insert("A")?;
                key.set(Some(row));
                Ok(())
            }}>"Seed"</button>
            <button aria:label="break" on:click={move || -> Result<(), WriteError> {
                if let Some(id) = key.get() {
                    break_store.remove(id)?;
                }
                // fresh 行的 factory 只在结构阶段运行：插入与删除必须同 turn。
                armed.set(true);
                break_store.insert("boom")?;
                Ok(())
            }}>"Break"</button>
            <button aria:label="retry" on:click={move || tick.set(tick.get() + 1)}>"Retry"</button>
            <button aria:label="report" on:click={move || {
                report.set(format!("runs {}", report_runs.get()));
            }}>"Report"</button>
            <text>{report}</text>
            <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                {move |row: RowView<TodoRow>| {
                    if row.get().title == "boom" {
                        if factory_armed.get() {
                            return Err(MountError::Component("row boom"));
                        }
                        // 修复帧挂载的新行不带 memo：计数只观察被删除行。
                        return view! { <text>"fresh"</text> };
                    }
                    let counter = Rc::clone(&row_runs);
                    let label = memo(move || {
                        counter.set(counter.get() + 1);
                        format!("memo {}", tick.get())
                    });
                    view! { <text>{label}</text> }
                }}
            </For>
        </view>
    }
}

#[test]
fn a_todo_deletion_stays_quarantined_across_a_failed_structure_retry() {
    let armed = Rc::new(Cell::new(false));
    let mut app = mount({
        let armed = Rc::clone(&armed);
        move || view! { <TodoRetryQuarantineHost armed={armed} /> }
    });
    app.click_label("seed").expect("seed A");
    assert_eq!(report_runs(&mut app), "runs 1");

    armed.set(true);
    let report = app
        .click_label("break")
        .expect("the boom row failure is contained");
    assert!(
        matches!(
            report.errors(),
            [TurnError::FactoryFailed(MountError::Component("row boom"))]
        ),
        "unexpected failure: {:?}",
        report.errors()
    );
    let after_failure = report_runs(&mut app);

    armed.set(false);
    app.click_label("retry")
        .expect("the retried structure commits");
    assert!(text_present(&app, "fresh"), "the fresh row mounts");
    assert!(!text_present(&app, "memo 0"), "the deleted row unmounts");
    assert_eq!(
        report_runs(&mut app),
        after_failure,
        "the deleted Todo row's memo is quarantined across the failed retry"
    );
}

const VISIBLE: FilterId = FilterId::new(1);

/// 过滤 `text != "hide"`：更新文本可以把存活行移出投影。
struct VisibleNotes;

impl FilterSpec<Note> for VisibleNotes {
    fn id(&self) -> FilterId {
        VISIBLE
    }

    fn watched_fields(&self) -> &'static [FieldId] {
        &[NOTE_TEXT]
    }

    fn matches(&self, row: &Note) -> bool {
        row.text != "hide"
    }
}

fn visible_note_store() -> RowStore<Note> {
    RowStore::new(
        SchemaBuilder::new()
            .field(FieldDef::comparing(NOTE_TEXT, |row: &Note| &row.text))
            .filter(VisibleNotes)
            .build()
            .expect("visible note schema"),
    )
}

/// 通用 Store 的成员迁移在失败的修复帧之后仍要隔离离开投影的行；修复帧
/// 的提交日志已经丢弃，隔离集合是唯一来源。
#[component]
fn MembershipRetryQuarantineHost(
    store: RowStore<Note>,
    target: RowId,
    armed: Rc<Cell<bool>>,
) -> MountResult<MountPlan> {
    let rows = store.rows(VisibleNotes)?;
    let tick = signal(0u32);
    let runs = Rc::new(Cell::new(0u32));
    let report = signal(String::from("runs 0"));
    let report_runs = Rc::clone(&runs);
    let row_runs = Rc::clone(&runs);
    let write = store.clone();
    let leave_armed = Rc::clone(&armed);
    let factory_armed = Rc::clone(&armed);

    view! {
        <view>
            <button aria:label="leave" on:click={move || {
                write
                    .update(target, |note| note.text = String::from("hide"))
                    .expect("move the row out of the projection");
                leave_armed.set(true);
                write
                    .insert(Note {
                        key: 9,
                        text: String::from("boom"),
                    })
                    .expect("insert the failing row");
            }}>"Leave"</button>
            <button aria:label="retry" on:click={move || tick.set(tick.get() + 1)}>"Retry"</button>
            <button aria:label="report" on:click={move || {
                report.set(format!("runs {}", report_runs.get()));
            }}>"Report"</button>
            <text>{report}</text>
            <For each={rows} key={|note: &Note| note.key}>
                {move |row: RowView<Note>| {
                    if row.get().text == "boom" {
                        if factory_armed.get() {
                            return Err(MountError::Component("row boom"));
                        }
                        return view! { <text>"fresh"</text> };
                    }
                    let counter = Rc::clone(&row_runs);
                    let label = memo(move || {
                        counter.set(counter.get() + 1);
                        format!("memo {}", tick.get())
                    });
                    view! { <text>{label}</text> }
                }}
            </For>
        </view>
    }
}

#[test]
fn a_membership_change_stays_quarantined_across_a_failed_structure_retry() {
    let store = visible_note_store();
    let target = store
        .insert(Note {
            key: 1,
            text: String::from("A"),
        })
        .expect("insert the row")
        .0;
    let armed = Rc::new(Cell::new(false));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        let armed = Rc::clone(&armed);
        move || view! { <MembershipRetryQuarantineHost store={store} target={target} armed={armed} /> }
    })
    .expect("mount the visible list");
    assert_eq!(report_runs(&mut app), "runs 1");

    armed.set(true);
    let report = app
        .click_label("leave")
        .expect("the boom row failure is contained");
    assert!(
        matches!(
            report.errors(),
            [TurnError::FactoryFailed(MountError::Component("row boom"))]
        ),
        "unexpected failure: {:?}",
        report.errors()
    );
    let after_failure = report_runs(&mut app);

    armed.set(false);
    app.click_label("retry")
        .expect("the retried structure commits");
    assert!(text_present(&app, "fresh"), "the fresh row mounts");
    assert!(!text_present(&app, "memo 0"), "the leaving row unmounts");
    assert_eq!(
        report_runs(&mut app),
        after_failure,
        "the leaving row's memo is quarantined across the failed retry"
    );
}

/// 行卸载时用户值 `Drop` panic：释放批次收敛 panic，刷新继续完成
/// 值阶段，删除清理与字段写入历史在同一个 turn 结算。
///
/// 宿主在 `For` 外保留一个绑定同一行的编辑器；行卸载后该编辑器在值阶段
/// 读到 `FieldMissing`，断言因此同时固定“panic 没有结束这一帧”和删除已
/// 结算，而不依赖行内绑定（它随卸载释放历史）。
struct DropBomb {
    armed: Rc<Cell<bool>>,
}

impl Clone for DropBomb {
    fn clone(&self) -> Self {
        Self {
            armed: Rc::clone(&self.armed),
        }
    }
}

impl Drop for DropBomb {
    fn drop(&mut self) {
        if self.armed.get() {
            panic!("drop bomb");
        }
    }
}

impl ReactiveValue for DropBomb {
    fn equivalent(&self, _other: &Self) -> bool {
        true
    }
}

#[component]
fn DropPanicHost(
    store: RowStore<Note>,
    target: RowId,
    armed: Rc<Cell<bool>>,
) -> MountResult<MountPlan> {
    let rows = store.rows(AllNotes)?;
    let write = store.clone();
    // 外部编辑器保留被删除行的编辑器消费者：行卸载后该编辑器在值阶段读到
    // `FieldMissing`，断言因此同时固定 panic 没有结束这一帧。
    let target_text = store.field::<String>(target, NOTE_TEXT);
    let factory_armed = Rc::clone(&armed);
    view! {
        <view>
            <button aria:label="unmount" on:click={move || {
                write.remove(target).expect("remove the row");
            }}>"Unmount"</button>
            <text-input
                aria:label="retry editor"
                value={target_text}
                on:input={move |_value: String| {}}
            />
            <For each={rows} key={|note: &Note| note.key}>
                {move |row: RowView<Note>| {
                    // 行 owner 的 Signal 值随卸载释放；armed 时释放批次捕获
                    // 这条 Drop panic 并记为 CleanupPanicked，刷新继续值阶段。
                    let _bomb = signal(DropBomb {
                        armed: Rc::clone(&factory_armed),
                    });
                    let text = row.field::<String>(NOTE_TEXT);
                    view! { <text>{text}</text> }
                }}
            </For>
        </view>
    }
}

#[test]
fn a_contained_row_value_drop_still_settles_the_deletion() {
    let store = filtered_note_store();
    let target = store
        .insert(Note {
            key: 1,
            text: String::from("A"),
        })
        .expect("insert the row")
        .0;
    let armed = Rc::new(Cell::new(false));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        let armed = Rc::clone(&armed);
        move || view! { <DropPanicHost store={store} target={target} armed={armed} /> }
    })
    .expect("mount the drop panic host");
    assert!(text_present(&app, "A"));

    armed.set(true);
    let report = app
        .click_label("unmount")
        .expect("the drop panic is contained in the turn report");
    assert!(
        report.errors().iter().any(|error| matches!(
            error,
            TurnError::CleanupPanicked(panic) if panic.message() == "drop bomb"
        )),
        "the destructor panic is a contained cleanup diagnostic: {:?}",
        report.errors()
    );
    assert!(
        report
            .errors()
            .iter()
            .any(|error| matches!(error, TurnError::FieldFault(ReadFault::FieldMissing(_)))),
        "the external editor observes the deleted row in the value stage: {:?}",
        report.errors()
    );
    let storage = app.storage_report();
    assert_eq!(
        storage.pending_row_purges, 0,
        "the value stage ran; the deletion settles in the same turn"
    );
    assert_eq!(
        storage.field_write_entries, 0,
        "the completed value stage releases the deleted row's attempts"
    );
    assert!(!text_present(&app, "A"), "the deleted row is unmounted");
    armed.set(false);
}
