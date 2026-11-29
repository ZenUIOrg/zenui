//! 结构 staging 与多树错误聚合的回归测试。
//!
//! 覆盖独立评审在 84f6406 上发现的缺口：factory 返回计划里的
//! `Children`/`Factory` 节点与嵌套组件 setup 在工厂检查点之后才运行；
//! 非 turn 入口（`refresh`/`set_appearance`/`set_row_windows`）也必须
//! 收集每一棵失败树与绑定 fault；handler panic 不能吞掉 flush 首错。

#![allow(unused_braces)]

use zenui::model::{FieldDef, FieldId, FilterId, FilterSpec, SchemaBuilder};
use zenui::prelude::*;
use zenui::view::PlanNode;

// ---- staging 作用域覆盖 factory 返回计划中的延迟用户代码 ----

#[component]
fn NestedRowFactoryHost() -> MountResult<MountPlan> {
    let store = Store::new();
    let rows = memo(move || store.rows(Filter::All));
    let armed = signal(false);
    let probe = signal(0_u32);
    view! {
        <view>
            <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                Transaction::new()
                    .write(store.insert("a"))
                    .write(store.insert("b"))
                    .finish()
            }}>"seed"</button>
            <button aria:label="arm" on:click={move || armed.set(true)}>"arm"</button>
            <button aria:label="disarm" on:click={move || armed.set(false)}>"disarm"</button>
            <button aria:label="grow" on:click={move || -> Result<(), WriteError> {
                Transaction::new().write(store.insert("c")).finish()
            }}>"grow"</button>
            <button aria:label="probe" on:click={move || probe.set(probe.get() + 1)}>"probe"</button>
            <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                {move |row: RowView<TodoRow>| -> MountResult<MountPlan> {
                    // 行 factory 本身不写；写入发生在 mount_plan 执行
                    // Children 闭包时，也就是工厂检查点之后。
                    let children = Children::from(move || {
                        if armed.get() {
                            let first = store.keys(Filter::All)[0];
                            let _ = Transaction::new().write(store.remove(first)).finish();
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
    let mut app = Runtime::new();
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
    let store = Store::new();
    let open = signal(false);
    let armed = signal(false);
    let branch: ChildrenFactory = ChildrenFactory::from(move || {
        // Show 分支 factory 返回可重复调用的 `ChildrenFactory` 节点；写入
        // 同样发生在 mount_plan 展开时，即分支 factory 返回之后。
        let children: ChildrenFactory = ChildrenFactory::from(move || {
            if armed.get() {
                let first = store.keys(Filter::All)[0];
                let _ = Transaction::new().write(store.remove(first)).finish();
            }
            view! { <text>"branch"</text> }
        });
        Ok(MountPlan::new(vec![PlanNode::Factory(children)]))
    });
    view! {
        <view>
            <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                Transaction::new()
                    .write(store.insert("a"))
                    .write(store.insert("b"))
                    .finish()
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
    let mut app = Runtime::new();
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
    Ok(MountPlan::new(vec![zenui::view::show(when, branch, None)]))
}

#[component]
fn IgnoredSetupWriter(store: Store, armed: Signal<bool>) -> MountResult<MountPlan> {
    if armed.get() {
        // 被忽略的写入拒绝：不能等下一次无关 flush 才补报。
        let _ = Transaction::new().write(store.insert("nested")).finish();
    }
    view! { <text>"nested"</text> }
}

#[component]
fn SetupWriteRowHost() -> MountResult<MountPlan> {
    let store = Store::new();
    let rows = memo(move || store.rows(Filter::All));
    let armed = signal(false);
    let probe = signal(0_u32);
    view! {
        <view>
            <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                Transaction::new()
                    .write(store.insert("a"))
                    .write(store.insert("b"))
                    .finish()
            }}>"seed"</button>
            <button aria:label="arm" on:click={move || armed.set(true)}>"arm"</button>
            <button aria:label="disarm" on:click={move || armed.set(false)}>"disarm"</button>
            <button aria:label="grow" on:click={move || -> Result<(), WriteError> {
                Transaction::new().write(store.insert("c")).finish()
            }}>"grow"</button>
            <button aria:label="probe" on:click={move || probe.set(probe.get() + 1)}>"probe"</button>
            <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                {move |row: RowView<TodoRow>| -> MountResult<MountPlan> {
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
    let mut app = Runtime::new();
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
        "an ignored Transaction::finish from nested setup during staging is a structure write"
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
fn PropagatingSetupWriter(store: Store, armed: Signal<bool>) -> MountResult<MountPlan> {
    if armed.get() {
        // `?` 传播的写入错误仍必须按结构写入报告，而不是 Reactive(Write)。
        Transaction::new().write(store.insert("nested")).finish()?;
    }
    view! { <text>"branch-nested"</text> }
}

#[component]
fn SetupWriteShowHost() -> MountResult<MountPlan> {
    let store = Store::new();
    let open = signal(false);
    let armed = signal(false);
    let branch: ChildrenFactory = ChildrenFactory::from(move || {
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
    let mut app = Runtime::new();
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
    let mut app = Runtime::new();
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
    let mut app = Runtime::new();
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
    let mut app = Runtime::new();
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
    let _a = app.show("a").expect("show a");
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
}

// ---- 结构 turn 的绑定 fault 进入它自己的报告 ----

#[component]
fn WindowedMemoFault() -> MountResult<MountPlan> {
    let store = Store::new();
    let rows = memo(move || store.rows(Filter::All));
    view! {
        <view>
            <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                let mut transaction = Transaction::new();
                for index in 0..40 {
                    transaction = transaction.write(store.insert(format!("r{index}")));
                }
                transaction.finish()
            }}>"seed"</button>
            <For each={rows} store={store} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                {move |row: RowView<TodoRow>| -> MountResult<MountPlan> {
                    // 首次窗口里的行成功求值；行窗口滚到 32.. 后新挂载的行
                    // 在挂载期读到毒化 memo，产生 typed binding fault。
                    let index = row.get().title[1..].parse::<usize>().unwrap_or(0);
                    let when = memo(move || {
                        if index >= 32 {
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
    let mut app = Runtime::new();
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
}
