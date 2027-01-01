//! 结构 staging 与多树错误聚合的回归测试。
//!
//! 覆盖独立评审在 84f6406 与 ebb05da 上发现的缺口：factory 返回计划里的
//! `Children`/`Factory` 节点与嵌套组件 setup 在工厂检查点之后才运行；
//! 非 turn 入口（`refresh`/`set_appearance`/`set_row_windows`）也必须
//! 收集每一棵失败树与绑定 fault；handler panic 不能吞掉 flush 首错；
//! 直接原语的提前返回必须结束自己的 turn；行集投影失败不能把 staging
//! 写入标记遗留到下一次公开刷新；挂载/factory 错误与已拒绝写入同时出现
//! 时按文档的拒绝优先（panic 除外）报告。

#![allow(unused_braces)]

use zenui_macro::{component, view};
use zenui_runtime::model::{FieldDef, FieldId, FilterId, FilterSpec, SchemaBuilder};
use zenui_runtime::prelude::*;
use zenui_runtime::view::PlanNode;

use crate::todo::{TodoFilter, TodoRow, TodoStore};

// ---- staging 作用域覆盖 factory 返回计划中的延迟用户代码 ----

#[component]
fn NestedRowFactoryHost() -> MountResult<MountPlan> {
    let store = TodoStore::new();
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let armed = signal(false);
    let probe = signal(0_u32);
    let seed_store = store.clone();
    let grow_store = store.clone();
    let row_store = store.clone();
    view! {
        <view>
            <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                seed_store.insert_batch(["a".to_owned(), "b".to_owned()])?;
                Ok(())
            }}>"seed"</button>
            <button aria:label="arm" on:click={move || armed.set(true)}>"arm"</button>
            <button aria:label="disarm" on:click={move || armed.set(false)}>"disarm"</button>
            <button aria:label="grow" on:click={move || -> Result<(), WriteError> {
                grow_store.insert("c")?;
                Ok(())
            }}>"grow"</button>
            <button aria:label="probe" on:click={move || probe.set(probe.get() + 1)}>"probe"</button>
            <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                {move |row: RowView<TodoRow>| -> MountResult<MountPlan> {
                    // 行 factory 本身不写；写入发生在 mount_plan 执行
                    // Children 闭包时，也就是工厂检查点之后。
                    let child_store = row_store.clone();
                    let children = Children::from(move || {
                        if armed.get() {
                            let first = child_store.ids()[0];
                            let _ = child_store.remove(first);
                        }
                        view! { <text>{once(row.key().raw().to_string())}</text> }
                    });
                    Ok(MountPlan::new(vec![PlanNode::Children(children)]))
                }}
            </For>
        </view>
    }
}

#[test]
fn a_nested_children_factory_write_in_a_for_row_is_rejected_before_publication() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <NestedRowFactoryHost /> })
        .expect("mount");
    app.click_label("seed").expect("seed");
    app.click_label("arm").expect("arm");

    let report = app
        .click_label("grow")
        .expect("the staging write is contained in its own turn");
    assert_eq!(
        report.errors(),
        [TurnError::StructureWriteRejected],
        "a write from a Children factory executed during mount_plan is a structure write"
    );
    assert!(
        !app.texts().iter().any(|text| text == "3"),
        "the fresh row is not published: {:?}",
        app.texts()
    );

    // 拒绝之后关闭写入，下一次 turn 正常提交；标记没有泄漏。
    let report = app.click_label("disarm").expect("disarm the staging write");
    assert!(
        report.is_ok(),
        "the rejection does not leak into the next turn: {:?}",
        report.errors()
    );
    for text in ["1", "2", "3"] {
        assert!(
            app.texts().iter().any(|value| value == text),
            "row {text} survives the rejected write: {:?}",
            app.texts()
        );
    }
    let report = app.click_label("probe").expect("probe");
    assert!(
        report.is_ok(),
        "later turns stay clean: {:?}",
        report.errors()
    );
}

#[component]
fn NestedShowFactoryHost() -> MountResult<MountPlan> {
    let store = TodoStore::new();
    let open = signal(false);
    let armed = signal(false);
    let branch_store = store.clone();
    let branch: ChildrenFactory = ChildrenFactory::from(move || {
        // Show 分支 factory 返回可重复调用的 `ChildrenFactory` 节点；写入
        // 同样发生在 mount_plan 展开时，即分支 factory 返回之后。
        let child_store = branch_store.clone();
        let children: ChildrenFactory = ChildrenFactory::from(move || {
            if armed.get() {
                let first = child_store.ids()[0];
                let _ = child_store.remove(first);
            }
            view! { <text>"branch"</text> }
        });
        Ok(MountPlan::new(vec![PlanNode::Factory(children)]))
    });
    let seed_store = store.clone();
    view! {
        <view>
            <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                seed_store.insert_batch(["a".to_owned(), "b".to_owned()])?;
                Ok(())
            }}>"seed"</button>
            <button aria:label="arm" on:click={move || armed.set(true)}>"arm"</button>
            <button aria:label="disarm" on:click={move || armed.set(false)}>"disarm"</button>
            <button aria:label="open" on:click={move || open.set(true)}>"open"</button>
            <button aria:label="probe" on:click={move || {}}>"probe"</button>
            <ShowSlot when={memo(move || open.get())} branch={branch} />
        </view>
    }
}

#[test]
fn a_nested_children_factory_write_in_a_show_branch_is_rejected_before_publication() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <NestedShowFactoryHost /> })
        .expect("mount");
    app.click_label("seed").expect("seed");
    app.click_label("arm").expect("arm");

    let report = app
        .click_label("open")
        .expect("the staging write is contained in its own turn");
    assert_eq!(
        report.errors(),
        [TurnError::StructureWriteRejected],
        "a write from a Children factory executed during branch mount_plan is a structure write"
    );
    assert!(
        !app.texts().iter().any(|text| text == "branch"),
        "the proposed branch is not published: {:?}",
        app.texts()
    );

    let report = app.click_label("disarm").expect("disarm the staging write");
    assert!(
        report.is_ok(),
        "the rejection does not leak into the next turn: {:?}",
        report.errors()
    );
    assert!(
        app.texts().iter().any(|text| text == "branch"),
        "the branch mounts once the write is gone: {:?}",
        app.texts()
    );
    let report = app.click_label("probe").expect("probe");
    assert!(
        report.is_ok(),
        "later turns stay clean: {:?}",
        report.errors()
    );
}

#[component]
fn ShowSlot(when: Memo<bool>, branch: ChildrenFactory) -> MountResult<MountPlan> {
    Ok(MountPlan::new(vec![zenui_runtime::view::show(
        when, branch, None,
    )]))
}

#[component]
fn IgnoredSetupWriter(store: TodoStore, armed: Signal<bool>) -> MountResult<MountPlan> {
    if armed.get() {
        // 被忽略的写入拒绝：不能等下一次无关 flush 才补报。
        let _ = store.insert("nested");
    }
    view! { <text>"nested"</text> }
}

#[component]
fn SetupWriteRowHost() -> MountResult<MountPlan> {
    let store = TodoStore::new();
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let armed = signal(false);
    let probe = signal(0_u32);
    let seed_store = store.clone();
    let grow_store = store.clone();
    let row_store = store.clone();
    view! {
        <view>
            <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                seed_store.insert_batch(["a".to_owned(), "b".to_owned()])?;
                Ok(())
            }}>"seed"</button>
            <button aria:label="arm" on:click={move || armed.set(true)}>"arm"</button>
            <button aria:label="disarm" on:click={move || armed.set(false)}>"disarm"</button>
            <button aria:label="grow" on:click={move || -> Result<(), WriteError> {
                grow_store.insert("c")?;
                Ok(())
            }}>"grow"</button>
            <button aria:label="probe" on:click={move || probe.set(probe.get() + 1)}>"probe"</button>
            <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                {move |row: RowView<TodoRow>| -> MountResult<MountPlan> {
                    let store = row_store.clone();
                    view! {
                        <view>
                            <IgnoredSetupWriter store={store} armed={armed} />
                            <text>{once(row.key().raw().to_string())}</text>
                        </view>
                    }
                }}
            </For>
        </view>
    }
}

#[test]
fn a_nested_component_setup_write_in_a_for_row_is_a_structure_write() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <SetupWriteRowHost /> })
        .expect("mount");
    app.click_label("seed").expect("seed");
    app.click_label("arm").expect("arm");
    assert_eq!(app.for_items().len(), 2);

    let report = app
        .click_label("grow")
        .expect("the setup write is contained");
    assert_eq!(
        report.errors(),
        [TurnError::StructureWriteRejected],
        "an ignored RowStore write from nested setup during staging is a structure write"
    );
    assert_eq!(app.for_items().len(), 2, "the fresh row is not published");
    assert!(
        !app.texts().iter().any(|text| text == "3"),
        "the rejected row does not mount: {:?}",
        app.texts()
    );

    let report = app.click_label("disarm").expect("disarm the setup write");
    assert!(
        report.is_ok(),
        "the rejection does not leak into the next turn: {:?}",
        report.errors()
    );
    assert_eq!(
        app.for_items().len(),
        3,
        "the pending row mounts once the setup stops writing, and the rejected insert never landed"
    );
    let report = app.click_label("probe").expect("probe");
    assert!(
        report.is_ok(),
        "later turns stay clean: {:?}",
        report.errors()
    );
}

#[component]
fn PropagatingSetupWriter(store: TodoStore, armed: Signal<bool>) -> MountResult<MountPlan> {
    if armed.get() {
        // `?` 传播的写入错误仍必须按结构写入报告，而不是 Reactive(Write)。
        store.insert("nested").map_err(WriteError::from)?;
    }
    view! { <text>"branch-nested"</text> }
}

#[component]
fn SetupWriteShowHost() -> MountResult<MountPlan> {
    let store = TodoStore::new();
    let open = signal(false);
    let armed = signal(false);
    let branch: ChildrenFactory = ChildrenFactory::from(move || {
        let store = store.clone();
        view! { <PropagatingSetupWriter store={store} armed={armed} /> }
    });
    view! {
        <view>
            <button aria:label="arm" on:click={move || armed.set(true)}>"arm"</button>
            <button aria:label="disarm" on:click={move || armed.set(false)}>"disarm"</button>
            <button aria:label="open" on:click={move || open.set(true)}>"open"</button>
            <ShowSlot when={memo(move || open.get())} branch={branch} />
        </view>
    }
}

#[test]
fn a_propagated_setup_write_in_a_show_branch_is_a_structure_write() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <SetupWriteShowHost /> })
        .expect("mount");
    app.click_label("arm").expect("arm");

    let report = app
        .click_label("open")
        .expect("the setup write is contained");
    assert_eq!(
        report.errors(),
        [TurnError::StructureWriteRejected],
        "a setup `?`-propagated write during staging is a structure write, not Reactive(Write)"
    );
    assert!(
        !app.texts().iter().any(|text| text == "branch-nested"),
        "the proposed branch is not published: {:?}",
        app.texts()
    );

    let report = app.click_label("disarm").expect("disarm the setup write");
    assert!(
        report.is_ok(),
        "the rejection does not leak: {:?}",
        report.errors()
    );
    assert!(
        app.texts().iter().any(|text| text == "branch-nested"),
        "the branch mounts once the setup stops writing: {:?}",
        app.texts()
    );
}

// ---- 多树失败在非 turn 入口的聚合 ----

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

fn note_store() -> RowStore<Note> {
    let schema = SchemaBuilder::new()
        .field(FieldDef::comparing(TEXT, |row: &Note| &row.text))
        .filter(AllNotes)
        .build()
        .expect("note schema");
    RowStore::new(schema)
}

#[component]
fn RefreshFailingRows(store: RowStore<Note>, message: &'static str) -> MountResult<MountPlan> {
    let rows = store.rows(AllNotes)?;
    view! {
        <view>
            <For each={rows} key={|note: &Note| note.key}>
                {move |row: RowView<Note>| -> MountResult<MountPlan> {
                    if row.get().text == "fail" {
                        return Err(MountError::Component(message));
                    }
                    view! { <text>{once(row.key().to_string())}</text> }
                }}
            </For>
        </view>
    }
}

#[test]
fn every_failing_tree_in_one_refresh_is_reported() {
    let store_a = note_store();
    let store_b = note_store();
    let insert_a = store_a.clone();
    let insert_b = store_b.clone();
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(move |catalog| {
        let first = store_a.clone();
        catalog.window(WindowSpec::new("a").primary(), move |_| {
            let first = first.clone();
            view! { <RefreshFailingRows store={first} message="a boom" /> }
        })?;
        let second = store_b.clone();
        catalog.window(WindowSpec::new("b"), move |_| {
            let second = second.clone();
            view! { <RefreshFailingRows store={second} message="b boom" /> }
        })?;
        Ok(())
    })
    .expect("declare the windows");
    let _a = app.show("a").expect("show a");
    let _b = app.show("b").expect("show b");

    insert_a
        .insert(Note {
            key: 1,
            text: String::from("fail"),
        })
        .expect("insert into a");
    insert_b
        .insert(Note {
            key: 1,
            text: String::from("fail"),
        })
        .expect("insert into b");
    let report = app
        .refresh()
        .expect("both tree failures are contained in the refresh report");
    assert!(
        report.errors().iter().any(|error| {
            matches!(error, MountError::FactoryFailed(inner) if **inner == MountError::Component("a boom"))
        }),
        "the first tree's failure is reported: {:?}",
        report.errors()
    );
    assert!(
        report.errors().iter().any(|error| {
            matches!(error, MountError::FactoryFailed(inner) if **inner == MountError::Component("b boom"))
        }),
        "the later tree's failure is not dropped: {:?}",
        report.errors()
    );
    assert!(!report.is_ok(), "the report is not spuriously clean");
}

#[component]
fn ResidualWindowBomb(message: &'static str) -> MountResult<MountPlan> {
    Err(MountError::Component(message))
}

/// 结构阶段（`For` 装配新行）创建、值阶段第一次读取的 memo：`For` 新挂载
/// 行不运行分支预刷新，所以 compute 在树的值阶段以 `Phase::Memo` 运行，
/// 拒绝写入按 `mode` 记录 Context fault + 创建拒绝（1）或 Todo 事务 Write
/// 错误（2）。同树的 Show factory 在同一次刷新里失败。
#[component]
fn ResidualRowTree(
    store: TodoStore,
    mode: u8,
    open: Signal<bool>,
    message: &'static str,
) -> MountResult<MountPlan> {
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let when = memo(move || open.get());
    let sink = signal(0_i32);
    let open_store = store.clone();
    let row_store = store.clone();
    view! {
        <view>
            <button
                aria:label="open"
                on:click={move || {
                    open.set(true);
                    let _ = open_store.insert("lazy");
                }}
            >"Open"</button>
            <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                {move |_row: RowView<TodoRow>| -> MountResult<MountPlan> {
                    let memo_store = row_store.clone();
                    let probe = memo(move || {
                        match mode {
                            1 => {
                                // Memo 阶段的 Signal 写入被拒绝，记录 Context
                                // fault；同一 compute 里的隐式创建没有 owner。
                                sink.set(1);
                                let _rejected = signal(1_u32);
                            }
                            _ => {
                                // Memo 阶段的 RowStore 写入被拒绝，记录 Write 错误。
                                let _ = memo_store.insert("ghost");
                            }
                        }
                        String::from("lazy")
                    });
                    view! { <view><text>{probe}</text></view> }
                }}
            </For>
            <Show when={when}>
                <ResidualWindowBomb message={message} />
            </Show>
        </view>
    }
}

/// 两棵失败树各自的残留通道（Context / 创建 / Write）在本 turn 的公开
/// 报告里各出现一次、按树序，首个 flush 失败在前。修复前：第一棵树的
/// fault 被下一棵树的刷新入口清空，第二棵树的 write 被前者冒领后又写回
/// `State` 留给无关 turn；click 报告只剩首错、创建拒绝与另一棵树的
/// factory 错误。
#[test]
fn a_public_turn_reports_every_failing_trees_residual_channels_in_tree_order() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let (store, open) = app
        .setup(|| (TodoStore::new(), signal(false)))
        .expect("application setup");
    app.declare_windows(move |catalog| {
        let left_store = store.clone();
        let right_store = store.clone();
        catalog.window(WindowSpec::new("left").primary(), move |_| {
            let store = left_store.clone();
            view! {
                <ResidualRowTree store={store} mode={1_u8} open={open} message="left boom" />
            }
        })?;
        catalog.window(WindowSpec::new("right"), move |_| {
            let store = right_store.clone();
            view! {
                <ResidualRowTree store={store} mode={2_u8} open={open} message="right boom" />
            }
        })?;
        Ok(())
    })
    .expect("declare the windows");
    let _left = app.show("left").expect("show the left window");
    let _right = app.show("right").expect("show the right window");

    let report = app
        .click_label("open")
        .expect("the multi-tree flush is contained in the click turn");
    assert_eq!(
        report.errors(),
        [
            TurnError::FactoryFailed(MountError::Component("left boom")),
            TurnError::Reactive(ReactiveError::Context {
                operation: "Signal::set",
                phase: Phase::Memo,
            }),
            TurnError::Creation(CreationError::NoOwner { phase: Phase::Memo }),
            TurnError::Reactive(ReactiveError::Write(WriteError::Context {
                operation: "RowStore::insert",
                phase: Phase::Memo,
            })),
            TurnError::FactoryFailed(MountError::Component("right boom")),
        ],
        "the first flush error leads; each failing tree's residuals follow in tree order"
    );
}

#[component]
fn FailingA() -> MountResult<MountPlan> {
    Err(MountError::Component("a boom"))
}

#[component]
fn FailingB() -> MountResult<MountPlan> {
    Err(MountError::Component("b boom"))
}

#[component]
fn AppearanceFailingA(window: WindowCtx) -> MountResult<MountPlan> {
    let dark = memo(move || window.appearance() == Ok(Appearance::Dark));
    view! { <view><Show when={dark}><FailingA /></Show></view> }
}

#[component]
fn AppearanceFailingB(window: WindowCtx) -> MountResult<MountPlan> {
    let dark = memo(move || window.appearance() == Ok(Appearance::Dark));
    view! { <view><Show when={dark}><FailingB /></Show></view> }
}

#[test]
fn set_appearance_reports_every_failing_tree() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("a").primary(), |window| {
            view! { <AppearanceFailingA window={window} /> }
        })?;
        catalog.window(WindowSpec::new("b"), |window| {
            view! { <AppearanceFailingB window={window} /> }
        })?;
        Ok(())
    })
    .expect("declare the windows");
    let _a = app.show("a").expect("show a");
    let _b = app.show("b").expect("show b");

    let report = app
        .set_appearance(Appearance::Dark)
        .expect("the appearance turn is contained");
    assert!(
        report.errors().iter().any(|error| {
            matches!(
                error,
                TurnError::FactoryFailed(MountError::Component("a boom"))
            )
        }),
        "the first tree's failure is reported: {:?}",
        report.errors()
    );
    assert!(
        report.errors().iter().any(|error| {
            matches!(
                error,
                TurnError::FactoryFailed(MountError::Component("b boom"))
            )
        }),
        "the later tree's failure is not dropped: {:?}",
        report.errors()
    );
}

// ---- 直接原语的提前返回不能遗留 turn 归属 ----

#[component]
fn InterleavedFailingRows(store: RowStore<Note>, message: &'static str) -> MountResult<MountPlan> {
    let rows = store.rows(AllNotes)?;
    view! {
        <view aria:label="container">
            <button aria:label="disabled" disabled={once(true)} on:click={move || {}}>"disabled"</button>
            <For each={rows} key={|note: &Note| note.key}>
                {move |row: RowView<Note>| -> MountResult<MountPlan> {
                    if row.get().text == "fail" {
                        return Err(MountError::Component(message));
                    }
                    view! { <text>{once(row.key().to_string())}</text> }
                }}
            </For>
        </view>
    }
}

fn snapshot_node(app: &Runtime, window: WindowCtx, label: &str) -> NodeId {
    app.presentation_of(window)
        .expect("snapshot")
        .find_label(label)
        .unwrap_or_else(|| panic!("no element labelled {label}"))
        .id()
}

#[test]
fn a_direct_primitive_early_return_does_not_strand_multi_tree_errors() {
    let store_a = note_store();
    let store_b = note_store();
    let insert_a = store_a.clone();
    let insert_b = store_b.clone();
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(move |catalog| {
        let first = store_a.clone();
        catalog.window(WindowSpec::new("a").primary(), move |_| {
            let first = first.clone();
            view! { <InterleavedFailingRows store={first} message="a boom" /> }
        })?;
        let second = store_b.clone();
        catalog.window(WindowSpec::new("b"), move |_| {
            let second = second.clone();
            view! { <RefreshFailingRows store={second} message="b boom" /> }
        })?;
        Ok(())
    })
    .expect("declare the windows");
    let window_a = app.show("a").expect("show a");
    let _b = app.show("b").expect("show b");
    for store in [&insert_a, &insert_b] {
        store
            .insert(Note {
                key: 1,
                text: String::from("fail"),
            })
            .expect("insert the failing row");
    }

    let report = app
        .refresh()
        .expect("both tree failures are contained in the refresh report");
    assert_eq!(
        report.errors().len(),
        2,
        "the first refresh reports both trees: {:?}",
        report.errors()
    );

    // 禁用的直接点击在进入 Event 阶段之前返回 Ok；它没有报告可写，但
    // 不能把 turn 留成活动状态。
    let disabled = snapshot_node(&app, window_a, "disabled");
    let report = app
        .click_node(disabled)
        .expect("a disabled click is a no-op");
    assert!(report.is_ok(), "a disabled click reports no error");

    let report = app
        .refresh()
        .expect("the refresh after the disabled click still contains both failures");
    assert_eq!(
        report.errors().len(),
        2,
        "the disabled click did not drop the later tree's failure: {:?}",
        report.errors()
    );
    assert!(
        report.errors().iter().any(|error| matches!(
            error,
            MountError::FactoryFailed(inner)
                if **inner == MountError::Component("a boom")
        )) && report.errors().iter().any(|error| matches!(
            error,
            MountError::FactoryFailed(inner)
                if **inner == MountError::Component("b boom")
        )),
        "both failing trees survive the disabled early return: {:?}",
        report.errors()
    );

    // 普通容器的直接 click 返回 WrongKind；同样不能让 turn 遗留。
    let container = snapshot_node(&app, window_a, "container");
    let error = app
        .click_node(container)
        .expect_err("a plain container has no direct click handler");
    assert!(
        matches!(error, DispatchError::WrongKind { node, .. } if node == container),
        "the container is rejected as a wrong kind: {error:?}"
    );

    let report = app
        .refresh()
        .expect("the refresh after the wrong-kind click still contains both failures");
    assert_eq!(
        report.errors().len(),
        2,
        "the wrong-kind early return did not drop the later tree's failure: {:?}",
        report.errors()
    );

    // 窗口/App 的 Activate Intent 同样在 turn 内返回 Ok(default)；它们
    // 不能把 turn 留成活动状态。
    let report = app
        .dispatch_intent(Intent::activate_window(window_a))
        .expect("a window activation is a no-op");
    assert!(report.is_ok());
    let report = app
        .refresh()
        .expect("the refresh after the window intent still contains both failures");
    assert_eq!(
        report.errors().len(),
        2,
        "the window intent did not drop the later tree's failure: {:?}",
        report.errors()
    );

    let report = app
        .dispatch_intent(Intent::activate_app())
        .expect("an app activation is a no-op");
    assert!(report.is_ok());
    let report = app
        .refresh()
        .expect("the refresh after the app intent still contains both failures");
    assert_eq!(
        report.errors().len(),
        2,
        "the app intent did not drop the later tree's failure: {:?}",
        report.errors()
    );

    // 缺失的 input 目标在派发处理器之前返回入口错误。
    let error = app
        .input("missing input", "value")
        .expect_err("there is no such input target");
    assert!(
        matches!(error, MountError::Component("input target not found")),
        "the missing input target is rejected before dispatch: {error:?}"
    );
    let report = app
        .refresh()
        .expect("the refresh after the missing input target still contains both failures");
    assert_eq!(
        report.errors().len(),
        2,
        "the missing input target did not drop the later tree's failure: {:?}",
        report.errors()
    );

    // 修好两棵树后，下一次公开刷新干净通过：没有残留的 turn 归属。
    for store in [&insert_a, &insert_b] {
        let id = store.id_of_key(1).expect("the failing row is live");
        store.remove(id).expect("heal the failing row");
    }
    let report = app.refresh().expect("the healed trees refresh cleanly");
    assert!(
        report.is_ok(),
        "no failure survives the heal: {:?}",
        report.errors()
    );
}

// ---- key 选择器的写入标记不能遗留到下一次公开刷新 ----

#[component]
fn DuplicateKeyWriter(store: RowStore<Note>, armed: Signal<bool>) -> MountResult<MountPlan> {
    let rows = store.rows(AllNotes)?;
    view! {
        <view>
            <button aria:label="arm" on:click={move || armed.set(true)}>"arm"</button>
            <button aria:label="disarm" on:click={move || armed.set(false)}>"disarm"</button>
            <For each={rows}
                 key={move |note: &Note| {
                     if armed.get() {
                         // 结构阶段被写入门拒绝；拒绝不改值，选择器仍然返回
                         // 重复 key，让投影失败先于 staging 检查返回。
                         armed.set(true);
                         7_u32
                     } else {
                         note.key
                     }
                 }}>
                {move |row: RowView<Note>| view! { <text>{once(row.key().to_string())}</text> }}
            </For>
        </view>
    }
}

#[component]
fn HealthyNoteRows(store: RowStore<Note>) -> MountResult<MountPlan> {
    let rows = store.rows(AllNotes)?;
    view! {
        <view>
            <For each={rows} key={|note: &Note| note.key}>
                {move |row: RowView<Note>| view! { <text>{once(format!("ok {}", row.key()))}</text> }}
            </For>
        </view>
    }
}

#[test]
fn a_key_selector_write_does_not_leak_a_structure_marker_between_public_refreshes() {
    let store_a = note_store();
    let store_b = note_store();
    let insert_a = store_a.clone();
    let insert_b = store_b.clone();
    let mut app = Runtime::with_clock(FakeClock::new());
    let armed = app.setup(|| signal(false)).expect("application setup");
    app.declare_windows(move |catalog| {
        let first = store_a.clone();
        catalog.window(WindowSpec::new("a").primary(), move |_| {
            let first = first.clone();
            view! { <DuplicateKeyWriter store={first} armed={armed} /> }
        })?;
        let second = store_b.clone();
        catalog.window(WindowSpec::new("b"), move |_| {
            let second = second.clone();
            view! { <HealthyNoteRows store={second} /> }
        })?;
        Ok(())
    })
    .expect("declare the windows");
    let window_a = app.show("a").expect("show a");
    let _b = app.show("b").expect("show b");
    app.click_label("arm").expect("arm the key selector");

    for key in [1, 2] {
        insert_a
            .insert(Note {
                key,
                text: format!("row {key}"),
            })
            .expect("insert into a");
    }
    insert_b
        .insert(Note {
            key: 1,
            text: String::from("ok"),
        })
        .expect("insert into b");

    let report = app
        .refresh()
        .expect("the duplicate key is contained in the refresh report");
    assert_eq!(
        report.errors(),
        [MountError::DuplicateKey],
        "the key selector's rejected write is not a second error in the same refresh"
    );
    assert!(
        report.changed_windows().contains(&"b"),
        "the healthy tree refreshed in the same frame: {:?}",
        report.changed_windows()
    );

    // 第二次刷新：第一次的写入标记不能被当成这次刷新的首个错误；健康的
    // 第二棵树仍必须刷新。
    insert_b
        .insert(Note {
            key: 2,
            text: String::from("ok"),
        })
        .expect("insert into b");
    let report = app.refresh().expect("the duplicate key is reported again");
    assert_eq!(
        report.errors(),
        [MountError::DuplicateKey],
        "the first refresh's staging marker leaked into the next refresh"
    );
    assert!(
        report.changed_windows().contains(&"b"),
        "the leaked marker did not skip the healthy tree's flush: {:?}",
        report.changed_windows()
    );

    // 关闭写入后同一投影恢复：重复 key 消失，行集照常提交。
    let report = app.click_label("disarm").expect("disarm the key selector");
    assert!(
        report.is_ok(),
        "the recovery turn is clean: {:?}",
        report.errors()
    );
    let report = app.refresh().expect("the recovered refresh is clean");
    assert!(
        report.is_ok(),
        "no marker or duplicate key survives the recovery: {:?}",
        report.errors()
    );
    let snapshot = app
        .presentation_of(window_a)
        .expect("the recovered snapshot");
    assert!(
        snapshot.elements().any(|element| element.text() == "1")
            && snapshot.elements().any(|element| element.text() == "2"),
        "the rows mount once the keys are unique: {:?}",
        snapshot
            .elements()
            .map(|element| element.text())
            .collect::<Vec<_>>()
    );
}

// ---- 挂载/factory 错误与拒绝同时发生时的报告优先级 ----

#[component]
fn ForMountPlanErrorHost() -> MountResult<MountPlan> {
    let store = TodoStore::new();
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let armed = signal(false);
    let seed_store = store.clone();
    let grow_store = store.clone();
    view! {
        <view>
            <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                seed_store.insert("a")?;
                Ok(())
            }}>"seed"</button>
            <button aria:label="arm" on:click={move || armed.set(true)}>"arm"</button>
            <button aria:label="disarm" on:click={move || armed.set(false)}>"disarm"</button>
            <button aria:label="grow" on:click={move || -> Result<(), WriteError> {
                grow_store.insert("b")?;
                Ok(())
            }}>"grow"</button>
            <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                {move |row: RowView<TodoRow>| -> MountResult<MountPlan> {
                    if armed.get() && row.get().title == "b" {
                        return Ok(MountPlan::new(vec![PlanNode::Children(Children::from(
                            move || {
                                // 行 factory 返回的计划展开时才运行：写入被拒绝，
                                // 随后的挂载错误不能把拒绝降级成这个错误。
                                armed.set(true);
                                Err(MountError::Component("inner boom"))
                            },
                        ))]));
                    }
                    view! { <text>{once(row.get().title.clone())}</text> }
                }}
            </For>
        </view>
    }
}

#[test]
fn a_mount_error_after_a_rejected_for_write_reports_the_rejection_first() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <ForMountPlanErrorHost /> })
        .expect("mount");
    app.click_label("seed").expect("seed");
    app.click_label("arm").expect("arm the nested write");

    let report = app
        .click_label("grow")
        .expect("the rejected write and the mount error share one turn");
    assert_eq!(
        report.errors(),
        [TurnError::StructureWriteRejected],
        "the rejected write wins over the later mount error"
    );
    assert!(
        !app.texts().iter().any(|text| text == "b"),
        "the proposed row is not published: {:?}",
        app.texts()
    );

    let report = app.click_label("disarm").expect("disarm the nested write");
    assert!(
        report.is_ok(),
        "the recovery turn is clean: {:?}",
        report.errors()
    );
    assert!(
        app.texts().iter().any(|text| text == "b"),
        "the row mounts once the nested write is gone: {:?}",
        app.texts()
    );
}

#[component]
fn ShowMountPlanErrorHost() -> MountResult<MountPlan> {
    let open = signal(false);
    let armed = signal(false);
    let branch: ChildrenFactory = ChildrenFactory::from(move || {
        if armed.get() {
            Ok(MountPlan::new(vec![PlanNode::Children(Children::from(
                move || {
                    armed.set(true);
                    Err(MountError::Component("show boom"))
                },
            ))]))
        } else {
            view! { <text>"branch"</text> }
        }
    });
    view! {
        <view>
            <button aria:label="arm" on:click={move || armed.set(true)}>"arm"</button>
            <button aria:label="disarm" on:click={move || armed.set(false)}>"disarm"</button>
            <button aria:label="open" on:click={move || open.set(true)}>"open"</button>
            <ShowSlot when={memo(move || open.get())} branch={branch} />
        </view>
    }
}

#[test]
fn a_mount_error_after_a_rejected_show_write_reports_the_rejection_first() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <ShowMountPlanErrorHost /> })
        .expect("mount");
    app.click_label("arm").expect("arm the nested write");

    let report = app
        .click_label("open")
        .expect("the rejected write and the mount error share one turn");
    assert_eq!(
        report.errors(),
        [TurnError::StructureWriteRejected],
        "the rejected write wins over the later mount error"
    );
    assert!(
        !app.texts().iter().any(|text| text == "branch"),
        "the proposed branch is not published: {:?}",
        app.texts()
    );

    let report = app.click_label("disarm").expect("disarm the nested write");
    assert!(
        report.is_ok(),
        "the recovery turn is clean: {:?}",
        report.errors()
    );
    assert!(
        app.texts().iter().any(|text| text == "branch"),
        "the branch mounts once the nested write is gone: {:?}",
        app.texts()
    );
}

#[component]
fn NestedPlanError(armed: Signal<bool>) -> MountResult<MountPlan> {
    let children = Children::from(move || {
        if armed.get() {
            armed.set(true);
            Err(MountError::Component("component boom"))
        } else {
            view! { <text>"nested"</text> }
        }
    });
    Ok(MountPlan::new(vec![PlanNode::Children(children)]))
}

#[component]
fn ComponentMountPlanErrorHost() -> MountResult<MountPlan> {
    let store = TodoStore::new();
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let armed = signal(false);
    let seed_store = store.clone();
    let grow_store = store.clone();
    view! {
        <view>
            <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                seed_store.insert("a")?;
                Ok(())
            }}>"seed"</button>
            <button aria:label="arm" on:click={move || armed.set(true)}>"arm"</button>
            <button aria:label="disarm" on:click={move || armed.set(false)}>"disarm"</button>
            <button aria:label="grow" on:click={move || -> Result<(), WriteError> {
                grow_store.insert("b")?;
                Ok(())
            }}>"grow"</button>
            <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                {move |row: RowView<TodoRow>| -> MountResult<MountPlan> {
                    if row.get().title == "b" {
                        // 失败条件由嵌套组件自己的 Children 决定：关闭写入后
                        // 同一行挂载正常分支。
                        view! { <NestedPlanError armed={armed} /> }
                    } else {
                        view! { <text>{once(row.get().title.clone())}</text> }
                    }
                }}
            </For>
        </view>
    }
}

#[test]
fn a_mount_error_after_a_rejected_component_write_reports_the_rejection_first() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <ComponentMountPlanErrorHost /> })
        .expect("mount");
    app.click_label("seed").expect("seed");
    app.click_label("arm").expect("arm the nested write");

    let report = app
        .click_label("grow")
        .expect("the rejected write and the mount error share one turn");
    assert_eq!(
        report.errors(),
        [TurnError::StructureWriteRejected],
        "the rejected write wins over the later nested-component mount error"
    );
    assert!(
        !app.texts().iter().any(|text| text == "nested"),
        "the proposed row is not published: {:?}",
        app.texts()
    );

    let report = app.click_label("disarm").expect("disarm the nested write");
    assert!(
        report.is_ok(),
        "the recovery turn is clean: {:?}",
        report.errors()
    );
    assert!(
        app.texts().iter().any(|text| text == "nested"),
        "the nested branch mounts once the write is gone: {:?}",
        app.texts()
    );
}

// ---- handler panic 的 flush 首错 ----

#[component]
fn PanicInputWindow(broken: Signal<bool>) -> MountResult<MountPlan> {
    let value = signal(String::from("start"));
    view! {
        <view>
            <text-input
                aria:label="draft"
                value={value}
                on:input={move |_next: String| -> () {
                    broken.set(true);
                    panic!("input boom");
                }}
            />
            <button aria:label="reset" on:click={move || broken.set(false)}>"reset"</button>
            <Show when={broken}><FailingA /></Show>
        </view>
    }
}

#[component]
fn PanicShowWindow(broken: Signal<bool>) -> MountResult<MountPlan> {
    view! { <view><Show when={broken}><FailingB /></Show></view> }
}

#[test]
fn an_input_handler_panic_keeps_the_first_flush_failure_and_the_other_trees() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let broken = app.setup(|| signal(false)).expect("application setup");
    app.declare_windows(move |catalog| {
        catalog.window(WindowSpec::new("a").primary(), move |_| {
            view! { <PanicInputWindow broken={broken} /> }
        })?;
        catalog.window(WindowSpec::new("b"), move |_| {
            view! { <PanicShowWindow broken={broken} /> }
        })?;
        Ok(())
    })
    .expect("declare the windows");
    let a = app.show("a").expect("show a");
    let _b = app.show("b").expect("show b");

    let report = app
        .input("draft", "typed")
        .expect("the handler panic and its flush failures are contained");
    assert!(
        report
            .errors()
            .iter()
            .any(|error| matches!(error, TurnError::HandlerPanicked(_))),
        "the handler panic is reported: {:?}",
        report.errors()
    );
    assert!(
        report.errors().iter().any(|error| {
            matches!(
                error,
                TurnError::FactoryFailed(MountError::Component("a boom"))
            )
        }),
        "the first failing tree's error is not dropped by the panic path: {:?}",
        report.errors()
    );
    assert!(
        report.errors().iter().any(|error| {
            matches!(
                error,
                TurnError::FactoryFailed(MountError::Component("b boom"))
            )
        }),
        "the later tree's error is reported too: {:?}",
        report.errors()
    );

    // 触发条件移除后，两棵树都恢复干净，失败分支不会再出现。
    let report = app.click_label("reset").expect("remove the panic trigger");
    assert!(
        report.is_ok(),
        "the recovered turn is clean: {:?}",
        report.errors()
    );
    let report = app.refresh().expect("the recovered trees refresh");
    assert!(
        report.is_ok(),
        "no failure survives the trigger removal: {:?}",
        report.errors()
    );
    let snapshot = app.presentation_of(a).expect("the recovered snapshot");
    assert!(
        snapshot.find_label("reset").is_some() && snapshot.find_label("draft").is_some(),
        "the committing tree keeps its live structure after the panic"
    );
}

// ---- 结构 turn 的绑定 fault 进入它自己的报告 ----

#[component]
fn WindowedMemoFault() -> MountResult<MountPlan> {
    let store = TodoStore::new();
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let armed = signal(true);
    let seed_store = store.clone();
    view! {
        <view>
            <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                seed_store.insert_batch((0..40).map(|index| format!("r{index}")))?;
                Ok(())
            }}>"seed"</button>
            <button aria:label="disarm" on:click={move || armed.set(false)}>"disarm"</button>
            <For each={rows} store={store} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                {move |row: RowView<TodoRow>| -> MountResult<MountPlan> {
                    // 首次窗口里的行成功求值；行窗口滚到 32.. 后新挂载的行
                    // 在挂载期读到毒化 memo，产生 typed binding fault。
                    let index = row.get().title[1..].parse::<usize>().unwrap_or(0);
                    let when = memo(move || {
                        if armed.get() && index >= 32 {
                            panic!("fresh row memo");
                        }
                        true
                    });
                    view! {
                        <view>
                            <Show when={when}>
                                <text>{once(row.key().raw().to_string())}</text>
                            </Show>
                        </view>
                    }
                }}
            </For>
        </view>
    }
}

#[test]
fn a_row_window_turn_reports_its_binding_faults() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <WindowedMemoFault /> }
        })
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");
    app.click_label("seed").expect("seed the rows");
    let band = app.presentation_of(window).expect("snapshot").row_bands()[0].key();

    let report = app
        .set_row_window(window, band, 32, 8)
        .expect("the structure turn is contained");
    assert!(
        report
            .errors()
            .iter()
            .any(|error| matches!(error, TurnError::FieldFault(ReadFault::ComputedPanicked))),
        "binding faults from the structure refresh belong to this turn's report: {:?}",
        report.errors()
    );
    assert!(
        !app.texts().iter().any(|text| text == "33"),
        "a faulting fresh binding does not publish its branch: {:?}",
        app.texts()
    );

    // 触发条件移除后，结构 turn 恢复干净并把行挂回来。
    let report = app.click_label("disarm").expect("disarm the fault");
    assert!(
        report.is_ok(),
        "the turn that removes the trigger is clean: {:?}",
        report.errors()
    );
    let report = app
        .set_row_window(window, band, 0, 8)
        .expect("the recovered structure turn is contained");
    assert!(
        report.is_ok(),
        "a structure turn with the fault removed is clean: {:?}",
        report.errors()
    );
    assert_eq!(
        app.presentation_of(window).expect("snapshot").row_bands()[0].first_row(),
        0
    );
    assert!(
        app.texts().iter().any(|text| text == "1"),
        "the first rows mount again: {:?}",
        app.texts()
    );
}

// ---- 只读作用域内的 staging 写入同样拒绝拟议结构 ----

#[component]
fn ReadOnlyTransactionRowHost() -> MountResult<MountPlan> {
    let store = TodoStore::new();
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let armed = signal(false);
    let gate = signal(0_u32);
    let seed_store = store.clone();
    let grow_store = store.clone();
    let row_store = store.clone();
    view! {
        <view>
            <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                seed_store.insert_batch(["a".to_owned(), "b".to_owned()])?;
                Ok(())
            }}>"seed"</button>
            <button aria:label="arm" on:click={move || armed.set(true)}>"arm"</button>
            <button aria:label="disarm" on:click={move || armed.set(false)}>"disarm"</button>
            <button aria:label="grow" on:click={move || -> Result<(), WriteError> {
                grow_store.insert("c")?;
                Ok(())
            }}>"grow"</button>
            <button aria:label="probe" on:click={move || gate.set(gate.get() + 1)}>"probe"</button>
            <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                {move |row: RowView<TodoRow>| -> MountResult<MountPlan> {
                    // 新行的 factory 在 staging 作用域内；只读作用域只是
                    // 写入时机限制，不能让被拒绝的写入以事后 Context/Write
                    // 错误出现并放过已经构造好的新行。
                    if armed.get() && row.get().title == "c" {
                        let first = row_store.ids()[0];
                        gate.with(|_| {
                            let _ = row_store.remove(first);
                        });
                    }
                    view! { <text>{once(row.key().raw().to_string())}</text> }
                }}
            </For>
        </view>
    }
}

#[test]
fn a_read_only_transaction_write_in_a_for_row_factory_is_a_structure_write() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <ReadOnlyTransactionRowHost /> })
        .expect("mount");
    app.click_label("seed").expect("seed");
    let texts_before = app.texts();
    assert_eq!(app.for_items().len(), 2);

    app.click_label("arm").expect("arm");
    let report = app
        .click_label("grow")
        .expect("the staging write is contained in its own turn");
    assert_eq!(
        report.errors(),
        [TurnError::StructureWriteRejected],
        "a transaction write inside a read-only scope is still a structure write"
    );
    assert_eq!(
        app.for_items().len(),
        2,
        "the fresh row is not published: {:?}",
        app.for_items()
    );
    assert_eq!(
        app.texts(),
        texts_before,
        "the mounted tree equals the pre-turn state"
    );

    let report = app.click_label("disarm").expect("disarm the staging write");
    assert!(
        report.is_ok(),
        "the next turn is clean: {:?}",
        report.errors()
    );
    assert_eq!(
        app.for_items().len(),
        3,
        "the pending row mounts once the write is gone"
    );
    let rows: Vec<String> = app
        .texts()
        .into_iter()
        .filter(|text| text.parse::<u64>().is_ok())
        .collect();
    assert_eq!(
        rows,
        ["1", "2", "3"],
        "the model keeps the first rows and the committed insert; the rejected remove never lands"
    );
    let report = app.click_label("probe").expect("probe");
    assert!(
        report.is_ok(),
        "later turns stay clean: {:?}",
        report.errors()
    );
}

#[component]
fn ReadOnlySignalRowHost() -> MountResult<MountPlan> {
    let store = TodoStore::new();
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let armed = signal(false);
    let gate = signal(0_u32);
    let gate_text = memo(move || format!("gate={}", gate.get()));
    let seed_store = store.clone();
    let grow_store = store.clone();
    view! {
        <view>
            <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                seed_store.insert_batch(["a".to_owned(), "b".to_owned()])?;
                Ok(())
            }}>"seed"</button>
            <button aria:label="arm" on:click={move || armed.set(true)}>"arm"</button>
            <button aria:label="disarm" on:click={move || armed.set(false)}>"disarm"</button>
            <button aria:label="grow" on:click={move || -> Result<(), WriteError> {
                grow_store.insert("c")?;
                Ok(())
            }}>"grow"</button>
            <button aria:label="probe" on:click={move || gate.set(gate.get() + 1)}>"probe"</button>
            <text aria:label="gate">{gate_text}</text>
            <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                {move |row: RowView<TodoRow>| -> MountResult<MountPlan> {
                    if armed.get() && row.get().title == "c" {
                        // 只读作用域内的 `Signal::set` 同样让拟议结构失败。
                        gate.with(|_| gate.set(7));
                    }
                    view! { <text>{once(row.key().raw().to_string())}</text> }
                }}
            </For>
        </view>
    }
}

#[test]
fn a_read_only_signal_write_in_a_for_row_factory_is_a_structure_write() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <ReadOnlySignalRowHost /> })
        .expect("mount");
    app.click_label("seed").expect("seed");
    let texts_before = app.texts();
    assert_eq!(app.for_items().len(), 2);

    app.click_label("arm").expect("arm");
    let report = app
        .click_label("grow")
        .expect("the staging write is contained in its own turn");
    assert_eq!(
        report.errors(),
        [TurnError::StructureWriteRejected],
        "a signal write inside a read-only scope is still a structure write"
    );
    assert_eq!(
        app.for_items().len(),
        2,
        "the fresh row is not published: {:?}",
        app.for_items()
    );
    assert_eq!(
        app.texts(),
        texts_before,
        "the mounted tree and the rejected signal equal the pre-turn state"
    );

    let report = app.click_label("disarm").expect("disarm the staging write");
    assert!(
        report.is_ok(),
        "the next turn is clean: {:?}",
        report.errors()
    );
    assert_eq!(
        app.for_items().len(),
        3,
        "the pending row mounts once the write is gone"
    );
    let report = app.click_label("probe").expect("probe the gate signal");
    assert!(
        report.is_ok(),
        "later turns stay clean: {:?}",
        report.errors()
    );
    assert!(
        app.texts().iter().any(|text| text == "gate=1"),
        "the signal accepts writes again after the structure turn: {:?}",
        app.texts()
    );
}

// ---- 连续结构 turn 的同一 binding fault 不能被上一 turn 的去重吞掉 ----

#[component]
fn ConsecutiveWindowedMemoFault() -> MountResult<MountPlan> {
    let store = TodoStore::new();
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let armed = signal(false);
    let seed_store = store.clone();
    let store_a = store.clone();
    let store_b = store.clone();
    view! {
        <view>
            <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                seed_store.insert_batch((0..40).map(|index| format!("r{index}")))?;
                Ok(())
            }}>"seed"</button>
            <button aria:label="arm" on:click={move || armed.set(true)}>"arm"</button>
            <button aria:label="disarm" on:click={move || armed.set(false)}>"disarm"</button>
            <For each={rows} store={store_a} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                {move |row: RowView<TodoRow>| -> MountResult<MountPlan> {
                    let index = row.get().title[1..].parse::<usize>().unwrap_or(0);
                    let when = memo(move || {
                        if armed.get() && index >= 32 {
                            panic!("fresh row memo");
                        }
                        true
                    });
                    view! {
                        <view>
                            <Show when={when}>
                                <text>{once(format!("a {}", row.key().raw()))}</text>
                            </Show>
                        </view>
                    }
                }}
            </For>
            <For each={rows} store={store_b} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                {move |row: RowView<TodoRow>| -> MountResult<MountPlan> {
                    let index = row.get().title[1..].parse::<usize>().unwrap_or(0);
                    let when = memo(move || {
                        if armed.get() && index >= 32 {
                            panic!("fresh row memo");
                        }
                        true
                    });
                    view! {
                        <view>
                            <Show when={when}>
                                <text>{once(format!("b {}", row.key().raw()))}</text>
                            </Show>
                        </view>
                    }
                }}
            </For>
        </view>
    }
}

#[test]
fn consecutive_row_window_turns_report_the_same_fault_and_recover() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <ConsecutiveWindowedMemoFault /> }
        })
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");
    app.click_label("seed").expect("seed the rows");
    app.click_label("arm").expect("arm the fresh-row memo");
    let bands = {
        let snapshot = app.presentation_of(window).expect("snapshot");
        assert_eq!(snapshot.row_bands().len(), 2, "two windowed bands");
        [snapshot.row_bands()[0].key(), snapshot.row_bands()[1].key()]
    };

    let report = app
        .set_row_window(window, bands[0], 32, 8)
        .expect("the first structure turn is contained");
    assert_eq!(
        report.errors(),
        [TurnError::FieldFault(ReadFault::ComputedPanicked)],
        "the first fresh row's binding fault belongs to its own turn"
    );

    let report = app
        .set_row_window(window, bands[1], 32, 8)
        .expect("the second structure turn is contained");
    assert_eq!(
        report.errors(),
        [TurnError::FieldFault(ReadFault::ComputedPanicked)],
        "the next scroll frame reports the same fault again instead of deduping it away"
    );

    let report = app
        .click_label("disarm")
        .expect("disarm the fresh-row memo");
    assert!(
        report.is_ok(),
        "the turn that removes the fault is clean: {:?}",
        report.errors()
    );
    let report = app
        .set_row_window(window, bands[0], 0, 8)
        .expect("the recovered structure turn is contained");
    assert!(
        report.is_ok(),
        "a structure turn with the fault removed is clean: {:?}",
        report.errors()
    );
    assert_eq!(
        app.presentation_of(window).expect("snapshot").row_bands()[0].first_row(),
        0
    );
    assert!(
        app.texts().iter().any(|text| text == "a 1"),
        "the first band mounts its rows again: {:?}",
        app.texts()
    );
}

// ---- 嵌套 For 拒绝不能偷走外层作用域先前的写入标记 ----

#[component]
fn NestedForInWritingChildrenHost() -> MountResult<MountPlan> {
    let store = note_store();
    let open = signal(false);
    let armed = signal(false);
    let duplicate = signal(false);
    let branch_store = store.clone();
    let branch: ChildrenFactory = ChildrenFactory::from(move || {
        // 分支 factory 可被重试多次；每次把 store 的克隆交给新的
        // `Children` 闭包，外层保持 `Fn`。
        let store = branch_store.clone();
        Ok(MountPlan::new(vec![PlanNode::Children(Children::from(
            move || {
                if armed.get() {
                    // 外层拟议结构（Show 分支）的受门写入；随后展开的嵌套
                    // For 即使拒绝自己的投影，也不能把它消费掉。
                    armed.set(true);
                }
                let rows = store.rows(AllNotes)?;
                view! {
                    <For each={rows} key={move |note: &Note| {
                        if duplicate.get() { 7_u32 } else { note.key }
                    }}>
                        {move |row: RowView<Note>| view! {
                            <text>{once(format!("nested-{}", row.get().text))}</text>
                        }}
                    </For>
                }
            },
        ))]))
    });
    view! {
        <view>
            <button aria:label="seed" on:click={move || {
                let _ = store.insert(Note { key: 1, text: String::from("a") });
                let _ = store.insert(Note { key: 2, text: String::from("b") });
            }}>"seed"</button>
            <button aria:label="arm" on:click={move || armed.set(true)}>"arm"</button>
            <button aria:label="disarm" on:click={move || armed.set(false)}>"disarm"</button>
            <button aria:label="duplicate" on:click={move || duplicate.set(true)}>"duplicate"</button>
            <button aria:label="unique" on:click={move || duplicate.set(false)}>"unique"</button>
            <button aria:label="open" on:click={move || open.set(true)}>"open"</button>
            <ShowSlot when={memo(move || open.get())} branch={branch} />
        </view>
    }
}

#[test]
fn a_nested_for_rejection_does_not_steal_the_enclosing_write_marker() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <NestedForInWritingChildrenHost /> })
        .expect("mount");
    app.click_label("seed").expect("seed");
    app.click_label("arm").expect("arm the outer staging write");
    app.click_label("duplicate")
        .expect("make the nested projection duplicate");

    let report = app
        .click_label("open")
        .expect("the rejected write and the nested rejection share one turn");
    assert_eq!(
        report.errors(),
        [TurnError::StructureWriteRejected],
        "the enclosing staging write wins over the nested For's DuplicateKey"
    );
    assert!(
        !app.texts().iter().any(|text| text.starts_with("nested-")),
        "the proposed branch is not published: {:?}",
        app.texts()
    );

    // 关掉外层写入后，同一嵌套投影错误按自己的类型报告；外层标记没有
    // 被嵌套拒绝偷走，也没有残留到后续 turn。
    let report = app
        .click_label("disarm")
        .expect("retry without the outer staging write");
    assert_eq!(
        report.errors(),
        [TurnError::Reactive(ReactiveError::DuplicateKey)],
        "the nested For rejection is reported as its own error once the write is gone"
    );
    assert!(
        !app.texts().iter().any(|text| text.starts_with("nested-")),
        "the duplicate projection still does not publish: {:?}",
        app.texts()
    );

    let report = app
        .click_label("unique")
        .expect("retry with a healthy projection");
    assert!(
        report.is_ok(),
        "the healthy nested For mounts cleanly: {:?}",
        report.errors()
    );
    for text in ["nested-a", "nested-b"] {
        assert!(
            app.texts().iter().any(|value| value == text),
            "{text} is mounted once the nested projection is healthy: {:?}",
            app.texts()
        );
    }
}

#[test]
fn a_healthy_nested_for_keeps_the_enclosing_write_rejection() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <NestedForInWritingChildrenHost /> })
        .expect("mount");
    app.click_label("seed").expect("seed");
    app.click_label("arm").expect("arm the outer staging write");

    let report = app
        .click_label("open")
        .expect("the staging write is contained in its own turn");
    assert_eq!(
        report.errors(),
        [TurnError::StructureWriteRejected],
        "a healthy nested For cannot mask the enclosing staging write"
    );
    assert!(
        !app.texts().iter().any(|text| text.starts_with("nested-")),
        "the proposed branch is not published: {:?}",
        app.texts()
    );

    let report = app
        .click_label("disarm")
        .expect("disarm the outer staging write");
    assert!(
        report.is_ok(),
        "the branch mounts once the write is gone: {:?}",
        report.errors()
    );
    for text in ["nested-a", "nested-b"] {
        assert!(
            app.texts().iter().any(|value| value == text),
            "{text} is mounted after the clean retry: {:?}",
            app.texts()
        );
    }
}

// ---- 已提交行的 Show 不继承被拒绝 For 的标记 ----

#[component]
fn CommittedShowRowsHost() -> MountResult<MountPlan> {
    let store = note_store();
    let rows = store.rows(AllNotes)?;
    let open = signal(false);
    let armed = signal(false);
    let seed_store = store.clone();
    let go_store = store.clone();
    view! {
        <view>
            <button aria:label="seed" on:click={move || {
                let _ = seed_store.insert(Note { key: 1, text: String::from("a") });
                let _ = seed_store.insert(Note { key: 2, text: String::from("b") });
            }}>"seed"</button>
            <button aria:label="arm" on:click={move || armed.set(true)}>"arm"</button>
            <button aria:label="disarm" on:click={move || armed.set(false)}>"disarm"</button>
            <button aria:label="go" on:click={move || {
                open.set(true);
                let _ = go_store.insert(Note { key: 3, text: String::from("c") });
            }}>"go"</button>
            <For each={rows} key={move |note: &Note| {
                if armed.get() {
                    // 本次 For 求值期间被拒绝的受门写入；投影随后因重复 key
                    // 被拒绝，已提交行的 Show 不能继承这个标记。
                    open.set(true);
                    7_u32
                } else {
                    note.key
                }
            }}>
                {move |row: RowView<Note>| view! {
                    <view>
                        <text>{once(format!("row-{}", row.key()))}</text>
                        <Show when={open}><text>"branch"</text></Show>
                    </view>
                }}
            </For>
        </view>
    }
}

#[test]
fn committed_rows_open_their_show_branches_when_the_for_projection_is_rejected() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <CommittedShowRowsHost /> })
        .expect("mount");
    app.click_label("seed").expect("seed");
    assert_eq!(app.for_items().len(), 2, "two committed rows");
    app.click_label("arm").expect("arm the key selector");

    let report = app
        .click_label("go")
        .expect("the duplicate projection and the committed branches share one turn");
    assert_eq!(
        report.errors(),
        [TurnError::Reactive(ReactiveError::DuplicateKey)],
        "the For rejection is reported; the key selector's write ends with it"
    );
    let texts = app.texts();
    assert_eq!(
        texts
            .iter()
            .filter(|text| text.as_str() == "branch")
            .count(),
        2,
        "both committed rows open their Show branch: {texts:?}"
    );
    assert!(
        !texts.iter().any(|text| text == "row-3"),
        "the rejected projection does not publish the fresh row: {texts:?}"
    );

    let report = app
        .click_label("disarm")
        .expect("the pending projection mounts once the selector is clean");
    assert!(
        report.is_ok(),
        "the recovery turn is clean: {:?}",
        report.errors()
    );
    assert_eq!(
        app.for_items().len(),
        3,
        "the fresh row mounts once the keys are unique"
    );
    assert!(
        app.texts().iter().any(|text| text == "row-3"),
        "the fresh row is presented: {:?}",
        app.texts()
    );
}

// ---- panic 优先于同一 staging 作用域的写入拒绝 ----

#[component]
fn PanicAfterStagingWriteHost() -> MountResult<MountPlan> {
    let store = note_store();
    let rows = store.rows(AllNotes)?;
    let armed = signal(false);
    let probe = signal(0_u32);
    let seed_store = store.clone();
    let grow_store = store.clone();
    view! {
        <view>
            <button aria:label="seed" on:click={move || {
                let _ = seed_store.insert(Note { key: 1, text: String::from("a") });
            }}>"seed"</button>
            <button aria:label="arm" on:click={move || armed.set(true)}>"arm"</button>
            <button aria:label="disarm" on:click={move || armed.set(false)}>"disarm"</button>
            <button aria:label="grow" on:click={move || {
                let _ = grow_store.insert(Note { key: 2, text: String::from("boom") });
            }}>"grow"</button>
            <button aria:label="probe" on:click={move || probe.set(probe.get() + 1)}>"probe"</button>
            <For each={rows} key={|note: &Note| note.key}>
                {move |row: RowView<Note>| -> MountResult<MountPlan> {
                    if armed.get() && row.get().text == "boom" {
                        // 受门写入被拒绝后 panic：panic 优先，标记只被消费。
                        armed.set(false);
                        panic!("row factory boom");
                    }
                    view! { <text>{once(row.key().to_string())}</text> }
                }}
            </For>
        </view>
    }
}

#[test]
fn a_staging_write_followed_by_a_panic_reports_only_the_panic() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <PanicAfterStagingWriteHost /> })
        .expect("mount");
    app.click_label("seed").expect("seed");
    app.click_label("arm").expect("arm the staging write");

    let report = app
        .click_label("grow")
        .expect("the factory panic is contained in the turn report");
    assert!(
        matches!(
            report.errors(),
            [TurnError::FactoryPanicked(panic)] if panic.message() == "row factory boom"
        ),
        "the panic wins and the consumed write marker is not a second error: {:?}",
        report.errors()
    );
    assert_eq!(
        app.texts()
            .iter()
            .filter(|text| text.as_str() == "2")
            .count(),
        0,
        "the panicking row is not published: {:?}",
        app.texts()
    );

    let report = app
        .click_label("disarm")
        .expect("the next turn ends the staging write");
    assert!(
        report.is_ok(),
        "no marker or panic survives the next turn: {:?}",
        report.errors()
    );
    assert!(
        app.texts().iter().any(|text| text == "2"),
        "the pending row mounts after the factory is healthy: {:?}",
        app.texts()
    );
    let report = app.click_label("probe").expect("probe");
    assert!(
        report.is_ok(),
        "later turns stay clean: {:?}",
        report.errors()
    );
}
