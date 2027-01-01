//! turn 报告的错误契约：typed FieldFault、结构写入拒绝与多树 flush 的完整错误。
//!
//! 这些场景在 turn 边界可观察，不依赖公开 `refresh` 的累积报告。

#![allow(unused_braces)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use zenui_macro::{component, view};
use zenui_runtime::prelude::*;

use crate::todo::{TodoFilter, TodoRow, TodoStore};

#[component]
fn StagingWriteHost() -> MountResult<MountPlan> {
    let store = TodoStore::new();
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let armed = signal(false);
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
            <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                {move |row: RowView<TodoRow>| -> MountResult<MountPlan> {
                    if armed.get() {
                        // 结构 staging 的 factory 只能读；写入被写入门拒绝，且
                        // 被忽略的返回值不能在 turn 收尾时悄悄补报。
                        let first = row_store.ids()[0];
                        let _ = row_store.remove(first);
                    }
                    view! { <text>{once(row.key().raw().to_string())}</text> }
                }}
            </For>
        </view>
    }
}

#[test]
fn a_for_factory_write_is_rejected_as_a_structure_write_and_keeps_the_tree() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <StagingWriteHost /> }).expect("mount");
    app.click_label("seed").expect("seed");
    app.click_label("arm").expect("arm the staging write");

    let report = app
        .click_label("grow")
        .expect("the structure write is contained in the turn report");
    assert_eq!(
        report.errors(),
        [TurnError::StructureWriteRejected],
        "the factory write is the turn's typed failure"
    );
    assert_eq!(
        app.texts(),
        ["seed", "arm", "disarm", "grow", "1", "2"],
        "the rejected structure write neither deletes a row nor mounts the fresh row"
    );

    // 故障持续存在时，同一拒绝仍是可重试的 typed 失败；不会把错误挪到
    // 下一次普通刷新才补报。
    let report = app.click_label("grow").expect("retry is contained");
    assert_eq!(report.errors(), [TurnError::StructureWriteRejected]);

    // 事件处理器插入的行属于已提交模型；被拒绝的是结构提交，不是处理器
    // 写入。关闭 staging 写入后，普通刷新把模型里待挂载的行挂上，而 factory
    // 试图删除的第一行仍在模型与挂载树中。
    app.click_label("disarm").expect("disarm");
    let report = app.refresh().expect("the pending rows mount");
    assert!(
        report.is_ok(),
        "the pending rows mount with no tree failure: {:?}",
        report.errors()
    );
    assert_eq!(
        app.texts(),
        ["seed", "arm", "disarm", "grow", "1", "2", "3", "4"],
        "both retained rows survive and the pending rows mount once the write is gone"
    );
}

#[component]
fn ShowWriteHost() -> MountResult<MountPlan> {
    let store = TodoStore::new();
    let open = signal(false);
    let branch: ChildrenFactory = ChildrenFactory::from(move || {
        // Show 分支 factory 与行 factory 同属结构 staging：写入被拒绝，
        // 拟议分支不提交。
        let _ = store.insert("ghost");
        view! { <text>"branch"</text> }
    });
    view! {
        <view>
            <button aria:label="open" on:click={move || open.set(true)}>"open"</button>
            <ShowSlot when={memo(move || open.get())} branch={branch} />
        </view>
    }
}

#[component]
fn ShowSlot(when: Memo<bool>, branch: ChildrenFactory) -> MountResult<MountPlan> {
    Ok(MountPlan::new(vec![zenui_runtime::view::show(
        when, branch, None,
    )]))
}

#[test]
fn a_show_factory_write_is_rejected_as_a_structure_write() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <ShowWriteHost /> }).expect("mount");
    let report = app.click_label("open").expect("the write is contained");
    assert_eq!(report.errors(), [TurnError::StructureWriteRejected]);
    assert_eq!(
        app.texts(),
        ["open"],
        "the proposed branch is not published from a staging write"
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
fn WindowA(broken: Signal<bool>) -> MountResult<MountPlan> {
    view! {
        <view>
            <button aria:label="break" on:click={move || broken.set(true)}>"break"</button>
            <Show when={broken}><FailingA /></Show>
        </view>
    }
}

#[component]
fn WindowB(broken: Signal<bool>) -> MountResult<MountPlan> {
    view! {
        <view>
            <Show when={broken}><FailingB /></Show>
        </view>
    }
}

#[test]
fn every_failing_tree_in_one_flush_is_reported() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let broken = app.setup(|| signal(false)).expect("application setup");
    app.declare_windows(move |catalog| {
        catalog.window(WindowSpec::new("a").primary(), move |_| {
            view! { <WindowA broken={broken} /> }
        })?;
        catalog.window(WindowSpec::new("b"), move |_| {
            view! { <WindowB broken={broken} /> }
        })?;
        Ok(())
    })
    .expect("declare the windows");
    let a = app.show("a").expect("show a");
    let _b = app.show("b").expect("show b");

    let node = app
        .presentation_of(a)
        .expect("snapshot")
        .find_label("break")
        .expect("break button")
        .id();
    let report = app
        .click_node(node)
        .expect("both branch failures are contained");

    assert!(
        report
            .errors()
            .contains(&TurnError::FactoryFailed(MountError::Component("a boom"))),
        "the first tree's failure is reported: {:?}",
        report.errors()
    );
    assert!(
        report
            .errors()
            .contains(&TurnError::FactoryFailed(MountError::Component("b boom"))),
        "the later tree's failure is not dropped: {:?}",
        report.errors()
    );
}

#[component]
fn FieldBinding(store: TodoStore, id: RowId) -> MountResult<MountPlan> {
    view! {
        <view aria:label="bound"><text>{store.title(id)}</text></view>
    }
}

#[component]
fn KeydownDeleteHost() -> MountResult<MountPlan> {
    let store = TodoStore::new();
    let target: Signal<Option<RowId>> = signal(None);
    let ready = signal(false);
    let seed_store = store.clone();
    let del_store = store.clone();
    view! {
        <view>
            <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                let (_key, id) = seed_store.insert("row")?;
                target.set(Some(id));
                Ok(())
            }}>"seed"</button>
            <button aria:label="bind" on:click={move || ready.set(true)}>"bind"</button>
            <button aria:label="delete" on:click={move || -> Result<(), WriteError> {
                let id = target.get().expect("seeded");
                del_store.remove(id)?;
                Ok(())
            }}>"delete"</button>
            <Show when={ready}>
                {{
                    let store = store.clone();
                    ChildrenFactory::from(move || {
                        let store = store.clone();
                        view! { <FieldBinding store={store} id={target.get().expect("seeded")} /> }
                    })
                }}
            </Show>
        </view>
    }
}

#[test]
fn a_keydown_read_of_a_deleted_rows_field_reports_field_fault() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <KeydownDeleteHost /> })
        .expect("mount");
    app.click_label("seed").expect("seed");
    app.click_label("bind").expect("bind the live row");
    assert!(app.texts().iter().any(|text| text == "row"));

    app.focus("delete").expect("focus the delete button");
    let node = app
        .presentation()
        .expect("snapshot")
        .find_label("delete")
        .expect("delete button")
        .id();
    let report = app
        .dispatch_intent(Intent::keydown(node, Key::Enter, Modifiers::default()))
        .expect("the keydown turn is contained");

    assert!(
        report
            .errors()
            .iter()
            .any(|error| matches!(error, TurnError::FieldFault(ReadFault::FieldMissing(_)))),
        "the keydown turn reports the field fault: {:?}",
        report.errors()
    );
    assert!(
        app.texts().iter().any(|text| text == "row"),
        "the previous committed text stays visible in the same turn"
    );
}

#[component]
fn CycleTurnHost() -> MountResult<MountPlan> {
    let armed = signal(false);
    let a_slot: Rc<RefCell<Option<Memo<String>>>> = Rc::new(RefCell::new(None));
    let b_slot: Rc<RefCell<Option<Memo<String>>>> = Rc::new(RefCell::new(None));
    let a = {
        let b_slot = b_slot.clone();
        memo(move || {
            if armed.get() {
                b_slot.borrow().expect("b").get()
            } else {
                String::from("a")
            }
        })
    };
    let b = {
        let a_slot = a_slot.clone();
        memo(move || {
            if armed.get() {
                a_slot.borrow().expect("a").get()
            } else {
                String::from("b")
            }
        })
    };
    *a_slot.borrow_mut() = Some(a);
    *b_slot.borrow_mut() = Some(b);
    view! {
        <view>
            <text aria:label="bound">{a}</text>
            <button aria:label="arm" on:click={move || armed.set(true)}>"arm"</button>
        </view>
    }
}

#[test]
fn a_click_that_creates_a_memo_cycle_reports_field_fault() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <CycleTurnHost /> }).expect("mount");
    assert_eq!(app.texts(), ["a", "arm"]);

    let report = app.click_label("arm").expect("the cycle is contained");
    assert!(
        report
            .errors()
            .iter()
            .any(|error| matches!(error, TurnError::FieldFault(ReadFault::GraphCycle))),
        "the turn reports the memo cycle as a binding fault: {:?}",
        report.errors()
    );
    assert_eq!(
        app.texts(),
        ["a", "arm"],
        "the cycle keeps the last committed text"
    );
}

type Shared = Rc<RefCell<Option<Signal<String>>>>;

#[component]
fn DisposedOwner(shared: Shared) -> MountResult<MountPlan> {
    let value = signal(String::from("owned"));
    *shared.borrow_mut() = Some(value);
    view! { <text aria:label="owner">{value}</text> }
}

#[component]
fn DisposedBorrower(shared: Shared) -> MountResult<MountPlan> {
    let value = shared.borrow().expect("the owner mounted first");
    let bump = signal(0);
    view! {
        <view>
            <text aria:label="borrower">{value}</text>
            <button aria:label="bump" on:click={move || bump.set(bump.get() + 1)}>"bump"</button>
        </view>
    }
}

#[test]
fn a_click_after_owner_teardown_reports_field_fault_disposed() {
    let shared: Shared = Rc::new(RefCell::new(None));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows({
        let owner = shared.clone();
        let borrower = shared.clone();
        move |catalog| {
            catalog.window(WindowSpec::new("owner").primary(), {
                let owner = owner.clone();
                move |_| {
                    let owner = owner.clone();
                    view! { <DisposedOwner shared={owner} /> }
                }
            })?;
            catalog.window(WindowSpec::new("borrower"), {
                let borrower = borrower.clone();
                move |_| {
                    let borrower = borrower.clone();
                    view! { <DisposedBorrower shared={borrower} /> }
                }
            })?;
            Ok(())
        }
    })
    .expect("declare the windows");
    let owner = app.show("owner").expect("show owner");
    let borrower = app.show("borrower").expect("show borrower");
    app.close_window(owner).expect("close the owner");

    let node = app
        .presentation_of(borrower)
        .expect("borrower snapshot")
        .find_label("bump")
        .expect("bump button")
        .id();
    let report = app
        .click_node(node)
        .expect("the disposed read stays contained");
    assert!(
        report
            .errors()
            .iter()
            .any(|error| matches!(error, TurnError::FieldFault(ReadFault::Disposed))),
        "the turn reports the disposed binding: {:?}",
        report.errors()
    );
}

/// 失败的 turn 只改模型、不提交：收尾在值阶段之前停住，绑定槽仍是旧值，
/// 宿主看到的已提交快照不变。发布要等之后一次 handler-less 的路由 keydown。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DeferredContent {
    Text,
    TextAttribute,
    BoolAttribute,
    Style,
    /// 写入没有任何已挂载绑定读取的 Signal：快照不渲染，不进入内容指纹。
    Unrendered,
    /// 写入与已提交值相同的文本：等值提交不改变呈现。
    EqualText,
}

#[component]
fn DeferredContentHost(kind: DeferredContent, armed: Rc<Cell<bool>>) -> MountResult<MountPlan> {
    let text = signal(String::from("idle"));
    let description = signal(String::from("before"));
    let pressed = signal(false);
    let width = signal(px(100.0));
    let unrendered = signal(0_i32);
    let sink = signal(0_i32);
    let lazy = memo(move || {
        // Memo 阶段写 Signal 非法：本 turn 的收尾在值阶段之前停住。
        sink.set(1);
        1_i32
    });
    view! {
        <view>
            <text aria:label="deferred-text">{text}</text>
            <view
                aria:label="deferred-attrs"
                id={description}
                aria:pressed={pressed}
                style:width={width}
            />
            <button
                aria:label="deferred-write"
                on:click={move || {
                    if !armed.get() {
                        return;
                    }
                    match kind {
                        DeferredContent::Text => text.set(String::from("live")),
                        DeferredContent::TextAttribute => description.set(String::from("after")),
                        DeferredContent::BoolAttribute => pressed.set(true),
                        DeferredContent::Style => width.set(px(160.0)),
                        DeferredContent::Unrendered => unrendered.set(1),
                        DeferredContent::EqualText => text.set(String::from("idle")),
                    }
                    let _ = lazy.get();
                }}
            >"Write"</button>
            <button aria:label="deferred-idle">"Idle"</button>
        </view>
    }
}

fn deferred_content_runtime(kind: DeferredContent) -> (Runtime, Rc<Cell<bool>>, NodeId) {
    let armed = Rc::new(Cell::new(false));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let armed = armed.clone();
        move || view! { <DeferredContentHost kind={kind} armed={armed.clone()} /> }
    })
    .expect("mount the deferred content host");
    // 先构建与当前 revision 匹配的快照：失败的 turn 不推进 revision，
    // 之后的读取保持 turn 前的已提交帧。
    let idle = app
        .presentation()
        .expect("snapshot")
        .find_label("deferred-idle")
        .expect("idle button")
        .id();
    (app, armed, idle)
}

fn fail_deferred_write(app: &mut Runtime, armed: &Rc<Cell<bool>>) {
    armed.set(true);
    let failed = app
        .click_label("deferred-write")
        .expect("the pre-refresh fault is contained");
    assert_eq!(
        failed.errors(),
        [TurnError::Reactive(ReactiveError::Context {
            operation: "Signal::set",
            phase: Phase::Memo,
        })],
        "the handler's Memo-phase write is the turn's typed failure"
    );
    assert!(
        !failed.changed(),
        "the failed turn publishes no content change"
    );
    armed.set(false);
}

fn committing_keydown(app: &mut Runtime, idle: NodeId) -> TurnReport {
    app.dispatch_intent(Intent::keydown(
        idle,
        Key::Character('j'),
        Modifiers::default(),
    ))
    .expect("the handler-less keydown commits the deferred publish")
}

fn plain_text(app: &Runtime) -> String {
    app.presentation()
        .expect("snapshot")
        .find_label("deferred-text")
        .expect("plain text")
        .text()
}

#[test]
fn a_later_turn_reports_a_deferred_plain_text_publish() {
    let (mut app, armed, idle) = deferred_content_runtime(DeferredContent::Text);
    assert_eq!(plain_text(&app), "idle");

    fail_deferred_write(&mut app, &armed);
    assert_eq!(
        plain_text(&app),
        "idle",
        "the failed turn keeps the committed plain text"
    );

    // 被路由的按钮没有任何处理器：这次 turn 的 changed 只能来自它收尾时
    // 真正发布的已提交内容。
    let report = committing_keydown(&mut app, idle);
    assert!(
        report.is_ok(),
        "the handler-less turn reports no error: {:?}",
        report.errors()
    );
    assert!(
        report.changed(),
        "the handler-less turn reports the deferred plain text publish"
    );
    assert_eq!(
        plain_text(&app),
        "live",
        "the committed snapshot carries the deferred plain text"
    );

    let repeat = committing_keydown(&mut app, idle);
    assert!(
        !repeat.changed(),
        "an equal follow-up commit reports no change"
    );
}

#[test]
fn a_later_turn_reports_a_deferred_text_attribute_publish() {
    let (mut app, armed, idle) = deferred_content_runtime(DeferredContent::TextAttribute);
    let witness = |app: &Runtime| {
        app.presentation()
            .expect("snapshot")
            .find_label("deferred-attrs")
            .expect("bound attributes")
            .attr("id")
            .and_then(SnapshotAttr::as_text)
            .map(str::to_owned)
    };
    assert_eq!(witness(&app), Some(String::from("before")));

    fail_deferred_write(&mut app, &armed);
    assert_eq!(
        witness(&app),
        Some(String::from("before")),
        "the failed turn keeps the committed text attribute"
    );

    let report = committing_keydown(&mut app, idle);
    assert!(
        report.is_ok(),
        "the handler-less turn reports no error: {:?}",
        report.errors()
    );
    assert!(
        report.changed(),
        "the handler-less turn reports the deferred text attribute publish"
    );
    assert_eq!(
        witness(&app),
        Some(String::from("after")),
        "the committed snapshot carries the deferred text attribute"
    );
}

#[test]
fn a_later_turn_reports_a_deferred_semantic_state_publish() {
    let (mut app, armed, idle) = deferred_content_runtime(DeferredContent::BoolAttribute);
    let witness = |app: &Runtime| {
        app.presentation()
            .expect("snapshot")
            .find_label("deferred-attrs")
            .expect("bound attributes")
            .semantics()
            .state(SnapshotState::Pressed)
    };
    assert_eq!(witness(&app), Some(false));

    fail_deferred_write(&mut app, &armed);
    assert_eq!(
        witness(&app),
        Some(false),
        "the failed turn keeps the committed semantic state"
    );

    let report = committing_keydown(&mut app, idle);
    assert!(
        report.is_ok(),
        "the handler-less turn reports no error: {:?}",
        report.errors()
    );
    assert!(
        report.changed(),
        "the handler-less turn reports the deferred semantic state publish"
    );
    assert_eq!(
        witness(&app),
        Some(true),
        "the committed snapshot carries the deferred semantic state"
    );
}

#[test]
fn a_later_turn_reports_a_deferred_inline_style_publish() {
    let (mut app, armed, idle) = deferred_content_runtime(DeferredContent::Style);
    let expected_100 = zenui_style::cascade::InlineDecl::parse_css(
        "width: 100px",
        zenui_style::cascade::CapabilityMatrix::CURRENT,
    )
    .expect("parse width: 100px");
    let expected_160 = zenui_style::cascade::InlineDecl::parse_css(
        "width: 160px",
        zenui_style::cascade::CapabilityMatrix::CURRENT,
    )
    .expect("parse width: 160px");
    let witness = |app: &Runtime| {
        app.presentation()
            .expect("snapshot")
            .find_label("deferred-attrs")
            .expect("bound attributes")
            .inline_decls()
            .to_vec()
    };
    assert_eq!(witness(&app), expected_100);

    fail_deferred_write(&mut app, &armed);
    assert_eq!(
        witness(&app),
        expected_100,
        "the failed turn keeps the committed inline style"
    );

    let report = committing_keydown(&mut app, idle);
    assert!(
        report.is_ok(),
        "the handler-less turn reports no error: {:?}",
        report.errors()
    );
    assert!(
        report.changed(),
        "the handler-less turn reports the deferred inline style publish"
    );
    assert_eq!(
        witness(&app),
        expected_160,
        "the committed snapshot carries the deferred inline style"
    );
}

#[test]
fn equal_or_unrendered_deferred_writes_report_no_change() {
    for kind in [DeferredContent::EqualText, DeferredContent::Unrendered] {
        let (mut app, armed, idle) = deferred_content_runtime(kind);
        fail_deferred_write(&mut app, &armed);

        let report = committing_keydown(&mut app, idle);
        assert!(
            !report.changed(),
            "{kind:?}: state the snapshot does not render is not a content change"
        );
        assert_eq!(
            plain_text(&app),
            "idle",
            "{kind:?}: the committed text is unchanged"
        );
    }
}

// ---- handler panic vs factory panic 的分类----

#[component]
fn PanicFactory() -> MountResult<MountPlan> {
    panic!("factory boom")
}

#[component]
fn PanicClassificationHost() -> MountResult<MountPlan> {
    let broken = signal(false);
    let when = memo(move || broken.get());
    view! {
        <view>
            <button
                aria:label="handler panic"
                on:click={|| -> () { panic!("handler boom") }}
            >"Handler"</button>
            <button
                aria:label="both panic"
                on:click={move || -> () {
                    broken.set(true);
                    panic!("handler boom");
                }}
            >"Both"</button>
            <button aria:label="arm factory" on:click={move || broken.set(true)}>"Arm"</button>
            <button aria:label="disarm factory" on:click={move || broken.set(false)}>"Disarm"</button>
            <button aria:label="clean" on:click={|| {}}>"Clean"</button>
            <Show when={when}>
                <PanicFactory />
            </Show>
        </view>
    }
}

#[test]
fn factory_and_handler_panics_keep_distinct_exact_turn_error_vectors() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <PanicClassificationHost /> })
        .expect("mount the panic classification host");

    // 事件处理器 panic：HandlerPanicked，且不伪装成 factory 失败。
    let report = app
        .click_label("handler panic")
        .expect("the handler panic is contained");
    assert_eq!(
        report.errors(),
        [TurnError::HandlerPanicked(PanicInfo::new("handler boom"))],
        "a handler panic is classified as HandlerPanicked"
    );

    // 结构 factory panic：arm turn 的 flush 挂载 Show 分支，分类为
    // FactoryPanicked。
    let report = app
        .click_label("arm factory")
        .expect("the factory panic is contained");
    assert_eq!(
        report.errors(),
        [TurnError::FactoryPanicked(PanicInfo::new("factory boom"))],
        "a factory panic is classified as FactoryPanicked"
    );
    app.click_label("disarm factory")
        .expect("disarm the failing factory");

    // 同一 turn 里处理器先 panic、随后 flush 挂载失败：两条都按各自类别
    // 进入报告，处理器错误在前。
    let report = app
        .click_label("both panic")
        .expect("both panics are contained");
    assert_eq!(
        report.errors(),
        [
            TurnError::HandlerPanicked(PanicInfo::new("handler boom")),
            TurnError::FactoryPanicked(PanicInfo::new("factory boom")),
        ],
        "each panic keeps its own classification in one report"
    );

    // 退出故障后运行时仍然可用。
    app.click_label("disarm factory")
        .expect("disarm after the combined turn");
    let report = app.click_label("clean").expect("the recovered turn");
    assert!(
        report.is_ok(),
        "the recovered turn reports no failure: {:?}",
        report.errors()
    );
}
