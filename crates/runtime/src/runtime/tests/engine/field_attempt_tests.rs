#![allow(unused_braces)]

use crate::prelude::*;
use crate::runtime::*;
use crate::{component, memo, signal, view};
use zenui_core::model::{FieldDef, SchemaBuilder};

const TEXT: FieldId = FieldId::new(0);

#[derive(Clone, Debug, PartialEq)]
struct AttemptNote {
    key: u32,
    text: String,
}

impl Row for AttemptNote {
    type Key = u32;

    fn key(&self) -> u32 {
        self.key
    }
}

fn attempt_store() -> RowStore<AttemptNote> {
    let schema = SchemaBuilder::new()
        .field(FieldDef::comparing(TEXT, |note: &AttemptNote| &note.text))
        .build()
        .expect("attempt schema");
    RowStore::new(schema)
}

fn insert_note(store: &RowStore<AttemptNote>, text: &str) -> RowId {
    store
        .insert(AttemptNote {
            key: 1,
            text: text.to_owned(),
        })
        .expect("insert the row")
        .0
}

fn input_node(app: &Runtime, label: &str) -> NodeId {
    app.presentation()
        .expect("snapshot")
        .find_label(label)
        .expect("the text input")
        .id()
}

fn input_text(app: &Runtime, label: &str) -> Option<String> {
    app.presentation()
        .expect("snapshot")
        .find_label(label)
        .expect("the text input")
        .text_value()
        .map(str::to_owned)
}

fn attempt_key(app: &Runtime, store: &RowStore<AttemptNote>, row: RowId) -> crate::node::FieldKey {
    let state = app.state.borrow();
    crate::node::FieldKey::new(state.id, store.id(), Some(row), TEXT)
}

/// 值阶段的 memo 在 flush 内发起一次等值写入；提交记录在 step 0 之后。
#[component]
fn InFlushEqualEditor(store: RowStore<AttemptNote>, row: RowId) -> MountResult<MountPlan> {
    let text = store.field::<String>(row, TEXT);
    let trip = signal(false);
    let store_id = store.id();
    let probe = memo(move || {
        if trip.get() {
            // 公开模型写入门已在 Phase::Memo 拒绝直接写入；这里直接向 `pending`
            // 注入一条 `in_flush` 等值提交，保留对 `in_flush` 归属防线的独立白盒覆盖。
            crate::context::with_state(|state| {
                state
                    .pending
                    .borrow_mut()
                    .record(store_id, &ChangeSet::default(), &[row]);
            });
        }
        String::from("probe")
    });
    view! {
        <view>
            <text aria:label="in-flush probe">{probe}</text>
            <button aria:label="in-flush trip" on:click={move || trip.set(true)}>"Trip"</button>
            <text-input
                aria:label="in-flush editor"
                value={text}
                on:input={move |_value: String| {}}
            />
        </view>
    }
}

/// flush 内产生的等值提交不结算之后派发的编辑：FIFO 队列里的 Backspace
/// 由 `drain_queued_intents` 以新 turn 派发，因此这条提交在 flush 2 的
/// step 0 已经过期。`in_flush` 归属是同一规则的第二道保险：即使下一个
/// `begin_turn` 之前的 `Runtime::refresh()` 重试，也不能把它当成本 turn
/// 的处理器写入。`!in_flush` 这一半没有独立的公开路径，源码注释已说明。
#[test]
fn an_in_flush_equal_write_does_not_settle_a_later_turn_edit() {
    let store = attempt_store();
    let row = insert_note(&store, "alpha");
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        move || view! { <InFlushEqualEditor store={store} row={row} /> }
    })
    .expect("mount the editor host");
    let input = input_node(&app, "in-flush editor");
    app.focus_node(input).expect("focus the editor");
    app.set_caret_node(input, 5).expect("caret at the end");

    // 内部状态机用例：公开 API 没有 handler 内再次派发的入口，这里与
    // `nested_intents_run_after_the_outer_turn_in_fifo_order` 一样直接
    // 设置 phase 来填充队列，只固定 drain 实现本身；公开队列证据见
    // `crates/runtime/tests/windows/multi_window.rs::handler_queued_window_requests_apply_in_fifo_order_after_the_turn`。
    app.state.borrow_mut().phase = Phase::Event;
    app.dispatch_intent(Intent::keydown(
        input,
        Key::Backspace,
        Modifiers::new(false, false, false, false),
    ))
    .expect("queue the backspace");
    app.state.borrow_mut().phase = Phase::Idle;

    // 外层 turn：flush 1 结算 memo 并记录等值提交；同一 turn 的
    // FIFO drain 随后派发 Backspace，flush 2 在同一个 turn 内运行。
    let report = app.click_label("in-flush trip").expect("the outer turn");
    assert!(
        report.is_ok(),
        "in-flush whitebox injection must not fault: {:?}",
        report.errors()
    );

    assert_eq!(
        input_text(&app, "in-flush editor").as_deref(),
        Some("alph"),
        "an equal write recorded during a flush must not settle the later edit"
    );
    assert_eq!(
        app.storage_report().field_write_entries,
        0,
        "the dropped equal attempt leaves no field attempt entry"
    );

    // 下一个真实 turn 仍然干净：没有遗留尝试结算新编辑。直接派发
    // 走 Backspace 内建默认，编辑器不需要 `on:keydown`。
    app.dispatch_intent(Intent::keydown(
        input,
        Key::Backspace,
        Modifiers::new(false, false, false, false),
    ))
    .expect("a real next turn");
    assert_eq!(
        input_text(&app, "in-flush editor").as_deref(),
        Some("alp"),
        "the next real turn keeps the local text"
    );
}

/// 处理器先做等值写入，再让 memo 在 Memo 阶段写 Signal；flush 在 step 0
/// 之后、值阶段之前以 Context fault 结束，提交留在日志里。
#[component]
fn FailedFlushEditor(store: RowStore<AttemptNote>, row: RowId) -> MountResult<MountPlan> {
    let text = store.field::<String>(row, TEXT);
    let trip = signal(false);
    let sink = signal(0u32);
    let probe = memo(move || {
        if trip.get() {
            // Memo 阶段写 Signal 非法：本轮 flush 在值阶段之前失败。
            sink.set(0);
        }
        String::from("probe")
    });
    let write = store.clone();
    view! {
        <view>
            <text aria:label="failed probe">{probe}</text>
            <button aria:label="failed trip" on:click={move || {
                write
                    .update(row, |note| note.text = String::from("alpha"))
                    .expect("equal write");
                trip.set(true);
            }}>"Trip"</button>
            <text-input
                aria:label="failed editor"
                value={text}
                on:input={move |_value: String| {}}
            />
        </view>
    }
}

/// 没有已提交界面时，`refresh_internal` 的前置检查也必须结算删除清理
/// 并丢弃提交日志；否则窗口关闭后的行历史与等值提交会留到 runtime 结束。
#[test]
fn a_no_tree_refresh_internal_settles_the_deferred_deletion() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let store = attempt_store();
    let row = insert_note(&store, "alpha");
    let key = attempt_key(&app, &store, row);
    {
        let mut state = app.state.borrow_mut();
        let fid = state
            .reactive
            .fields
            .intern(crate::reactive::compact_dep::CompactFieldKey::from_field_key(key));
        state.bump_compact(crate::reactive::compact_dep::CompactDep::field(fid));
        state.reactive.fields.bump_write_attempt_by_id(fid);
        state.queue_row_purge(&[row]);
        state
            .pending
            .borrow_mut()
            .record(store.id(), &ChangeSet::default(), &[row]);
    }
    let before = app.storage_report();
    assert_eq!(before.field_write_entries, 1);
    assert_eq!(before.write_epoch_entries, 1);
    assert_eq!(before.pending_row_purges, 1);

    let error = app
        .refresh_internal()
        .expect_err("a refresh without a committed interface reports the precondition");
    assert!(matches!(error, MountError::Component(_)));
    let after = app.storage_report();
    assert_eq!(
        after.field_write_entries, 0,
        "the no-tree refresh releases the field attempts"
    );
    assert_eq!(
        after.write_epoch_entries, 0,
        "the no-tree refresh releases the field epochs"
    );
    assert_eq!(
        after.pending_row_purges, 0,
        "the no-tree refresh settles the deferred purge"
    );
    assert!(
        app.state.borrow().pending.borrow().is_empty(),
        "the no-tree refresh discards the commit log"
    );
}

/// 在 setup 内创建字段句柄，为 Store 安装提交观察者；返回的观察者
/// 在 runtime 存活期间记录等值写入。
fn observed_windowless_store(app: &mut Runtime) -> (RowStore<AttemptNote>, RowId) {
    let store = attempt_store();
    let row = insert_note(&store, "alpha");
    let setup_store = store.clone();
    app.setup(move || {
        let _observer = setup_store.field::<String>(row, TEXT);
    })
    .expect("application setup");
    (store, row)
}

/// 没有已提交界面时，命令收尾丢弃提交日志：只有等值写入的提交没有
/// 净变化，也不会进入刷新 step 0，否则会按命令次数常驻。必须先安装
/// 观察者：没有观察者的等值写入根本不进入日志，断言会是空转。
#[test]
fn a_windowless_equal_command_discards_the_commit_log() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let (store, row) = observed_windowless_store(&mut app);
    app.on_app_command("noop", move |_| {})
        .expect("register the noop command");
    store
        .update(row, |note| note.text = note.text.clone())
        .expect("equal write");
    assert_eq!(
        app.state.borrow().pending.borrow().len(),
        1,
        "the installed observer records the equal commit"
    );

    app.dispatch_app_command("noop", CommandSource::Tray, None)
        .expect("run the command without a tree");
    assert!(
        app.state.borrow().pending.borrow().is_empty(),
        "a windowless turn must discard the commit log"
    );
}

/// 公开 `refresh()` 在无树时返回前置条件错误，但仍必须结算延迟清理并
/// 丢弃日志；这条入口不经过 `refresh_internal` 的 step 0。
#[test]
fn a_windowless_refresh_discards_the_commit_log() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let (store, row) = observed_windowless_store(&mut app);
    store
        .update(row, |note| note.text = note.text.clone())
        .expect("equal write");
    assert_eq!(app.state.borrow().pending.borrow().len(), 1);

    let error = app
        .refresh()
        .expect_err("refresh requires a committed interface");
    assert!(matches!(error, MountError::Component(_)));
    assert!(
        app.state.borrow().pending.borrow().is_empty(),
        "the windowless refresh discards the commit log"
    );
}

/// 无树的外观 turn 不进入刷新；它同样结算延迟清理并丢弃日志。
#[test]
fn a_windowless_appearance_turn_discards_the_commit_log() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let (store, row) = observed_windowless_store(&mut app);
    store
        .update(row, |note| note.text = note.text.clone())
        .expect("equal write");
    assert_eq!(app.state.borrow().pending.borrow().len(), 1);

    app.set_appearance(Appearance::Dark)
        .expect("appearance without a tree");
    assert!(
        app.state.borrow().pending.borrow().is_empty(),
        "the windowless appearance turn discards the commit log"
    );
}

/// 一个只在按下后于 Memo 阶段非法写 Signal 的探针；flush 在值阶段之前
/// 以 Context fault 结束，提交日志与持久隔离集合因此保留下来。
#[component]
fn MemoFaultProbe() -> MountResult<MountPlan> {
    let trip = signal(false);
    let sink = signal(0u32);
    let probe = memo(move || {
        if trip.get() {
            sink.set(0);
        }
        String::from("probe")
    });
    view! {
        <view>
            <text aria:label="memo fault probe">{probe}</text>
            <button aria:label="memo fault trip" on:click={move || trip.set(true)}>"Trip"</button>
        </view>
    }
}

/// Todo 删除只有 `removed`、没有 filter 成员迁移时，step 0 仍要把删除行
/// 记入持久隔离集合。公开 API 的 Todo 删除必然带成员迁移（存活行至少
/// 属于 `All`），构造不出空 membership；这里直接向提交日志记录一条只有
/// `removed` 的 Todo 提交，单独固定删除行记录路径。
///
/// 只有 `pending_quarantine_rows` 含该行是独立 pin：失败的 flush 仍保留
/// 提交日志，`QuarantineCtx::pre_structure` 只是同一集合的派生视图，
/// `pending_quarantine_stores` 为空说明本提交没有成员迁移；后两条是
/// 一致性观察，不是互相独立的回归证据。
#[test]
fn a_todo_removal_without_membership_is_recorded_in_the_persistent_quarantine() {
    let store = attempt_store();
    let row = insert_note(&store, "alpha");
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <MemoFaultProbe /> })
        .expect("mount the memo fault probe");
    app.state.borrow().pending.borrow_mut().record(
        store.id(),
        &ChangeSet {
            removed: vec![row],
            ..ChangeSet::default()
        },
        &[],
    );
    assert_eq!(app.pending_change_count(), 1);

    let report = app
        .click_label("memo fault trip")
        .expect("the memo fault is contained in the turn report");
    assert!(
        report.errors().iter().any(|error| matches!(
            error,
            TurnError::Reactive(ReactiveError::Context {
                operation: "Signal::set",
                ..
            })
        )),
        "the flush ends before the value stage: {:?}",
        report.errors()
    );
    let state = app.state.borrow();
    assert!(
        state.pending_quarantine_rows.contains(&row),
        "the Todo removed row is quarantined without a membership change"
    );
    assert!(
        state.pending_quarantine_stores.is_empty(),
        "consistency: the commit carries no membership change"
    );
    assert!(
        crate::runtime::state::QuarantineCtx::pre_structure(&state).contains_row(row),
        "consistency: the derived quarantine view contains the removed row"
    );
}

/// 编辑所在命令在值阶段之前失败：派发与 turn 身份保留，之后 turn 的
/// 删除是投递滞后（trace 不出现 `Settlement`/`ExternalReset`），本地
/// 文本保留到卸载。删掉 turn 身份闸门时本用例按 `Settlement` 丢字。
#[component]
fn PreValueStageFaultEditor(store: RowStore<AttemptNote>, row: RowId) -> MountResult<MountPlan> {
    let text = store.field::<String>(row, TEXT);
    let trip = signal(false);
    let sink = signal(0u32);
    let probe = memo(move || {
        if trip.get() {
            // Memo 阶段写 Signal 非法：本轮 flush 在值阶段之前失败。
            sink.set(0);
        }
        String::from("probe")
    });
    let write = store.clone();
    view! {
        <view>
            <text aria:label="pre-value probe">{probe}</text>
            <button aria:label="pre-value delete" on:click={move || {
                // 先停止故障，让删除 turn 的 flush 完成值阶段。
                trip.set(false);
                write.remove(row).expect("delete the edited row");
            }}>"Delete"</button>
            <text-input
                aria:label="pre-value editor"
                value={text}
                on:input={move |_value: String| trip.set(true)}
            />
        </view>
    }
}

#[test]
fn a_pre_value_stage_command_failure_keeps_the_dispatch_as_delivery_lag() {
    let store = attempt_store();
    let row = insert_note(&store, "alpha");
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        move || view! { <PreValueStageFaultEditor store={store} row={row} /> }
    })
    .expect("mount the pre-value fault host");
    let input = input_node(&app, "pre-value editor");
    app.focus_node(input).expect("focus the editor");
    app.set_caret_node(input, 5).expect("caret at the end");

    let report = app
        .type_text_node(input, "X")
        .expect("the memo fault stays in the turn report");
    assert!(
        report.errors().iter().any(|error| matches!(
            error,
            TurnError::Reactive(ReactiveError::Context {
                operation: "Signal::set",
                ..
            })
        )),
        "the edit's flush ends before the value stage: {:?}",
        report.errors()
    );
    assert_eq!(
        input_text(&app, "pre-value editor").as_deref(),
        Some("alphaX"),
        "the failed turn leaves the residual local text on screen"
    );

    let report = app
        .click_label("pre-value delete")
        .expect("the deletion turn completes");
    assert!(
        report.errors().iter().any(|error| matches!(
            error,
            TurnError::FieldFault(ReadFault::FieldMissing(FieldError::MissingRow(missing)))
                if *missing == row
        )),
        "the deleted row is reported as MissingRow: {:?}",
        report.errors()
    );
    assert_eq!(
        input_text(&app, "pre-value editor").as_deref(),
        Some("alphaX"),
        "the later deletion is delivery lag; the pending edit keeps its text"
    );

    let events: Vec<TextTrace> = app.state.borrow().text_trace.iter().copied().collect();
    let origin = match events.first().copied() {
        Some(TextTrace::Remount { origin }) => origin,
        other => panic!("the first event is the mount: {other:?}"),
    };
    assert_eq!(
        events,
        [
            TextTrace::Remount { origin },
            TextTrace::LocalEdit {
                origin,
                revision: 1,
            },
        ],
        "the deletion neither settles nor resets the pending edit"
    );
}

/// 失败的窗口挂载是“最后一棵树”上的失败：abort 之后没有绑定会再运行
/// 刷新 step 0/值阶段，等值提交、排队删除与隔离集合必须在入口立即
/// 结算，否则会留到 runtime 结束；反复失败的打开不得累积这些状态。
/// 仍存活的其它树需要这份日志，测试见
/// `a_failed_open_keeps_the_commit_log_for_the_surviving_tree`。
#[test]
fn a_failed_open_as_the_last_tree_settles_the_commit_log() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let (store, row) = observed_windowless_store(&mut app);
    // 失败的 flush 会留下这些延迟清理状态；无树入口必须立即结算。
    let key = attempt_key(&app, &store, row);
    {
        let mut state = app.state.borrow_mut();
        let fid = state
            .reactive
            .fields
            .intern(crate::reactive::compact_dep::CompactFieldKey::from_field_key(key));
        state.bump_compact(crate::reactive::compact_dep::CompactDep::field(fid));
        state.reactive.fields.bump_write_attempt_by_id(fid);
        state.queue_row_purge(&[row]);
        state.pending_quarantine_rows.insert(row);
    }
    let before = app.storage_report();
    assert_eq!(before.field_write_entries, 1);
    assert_eq!(before.write_epoch_entries, 1);
    assert_eq!(before.pending_row_purges, 1);
    assert!(
        crate::runtime::state::QuarantineCtx::pre_structure(&app.state.borrow()).contains_row(row),
        "the queued deletion is quarantined before the failed open"
    );

    // 顶层非 staging 窗口 factory 内向观察中的 Store 记入一条等值提交，再让唯一窗口的打开失败。
    let factory_store = store.clone();
    let error = app
        .open_window("bad", move |_| {
            factory_store
                .update(row, |note| note.text = note.text.clone())
                .expect("equal write inside failing top-level window factory");
            Err(MountError::Component("open boom"))
        })
        .expect_err("the window factory fails");
    assert!(matches!(
        error,
        WindowError::Mount(MountError::Component("open boom"))
    ));
    assert!(
        app.state.borrow().pending.borrow().is_empty(),
        "a failed open as the last tree settles the commit log"
    );
    let after = app.storage_report();
    assert_eq!(
        after.field_write_entries, 0,
        "the failed-open cleanup releases the queued row's write attempts"
    );
    assert_eq!(
        after.write_epoch_entries, 0,
        "the failed-open cleanup releases the queued row's field epochs"
    );
    assert_eq!(
        after.pending_row_purges, 0,
        "the failed-open cleanup purges the queued row"
    );
    assert!(
        crate::runtime::state::QuarantineCtx::pre_structure(&app.state.borrow()).is_empty(),
        "the failed-open cleanup clears the quarantine"
    );

    // 反复失败的打开每次都会带入一条已观察的等值提交；结算必须逐次发生，
    // 不能累积到下一次打开或 runtime 结束。
    for round in 0..3 {
        store
            .update(row, |note| note.text = note.text.clone())
            .expect("equal write before the repeated failed open");
        assert_eq!(app.pending_change_count(), 1);
        let error = app
            .open_window("bad", move |_| Err(MountError::Component("open boom")))
            .expect_err("the repeated window factory fails");
        assert!(matches!(
            error,
            WindowError::Mount(MountError::Component("open boom"))
        ));
        assert!(
            app.state.borrow().pending.borrow().is_empty(),
            "failed open {round} leaves no commit log behind"
        );
        let storage = app.storage_report();
        assert_eq!(
            storage.pending_row_purges, 0,
            "failed open {round} leaves no queued purge behind"
        );
        assert_eq!(
            storage.field_write_entries, 0,
            "failed open {round} leaves no field attempt entry behind"
        );
        assert_eq!(
            storage.write_epoch_entries, 0,
            "failed open {round} leaves no field epoch behind"
        );
    }
}

/// 关闭最后一个窗口本身不是 flush；它也必须丢弃已消费的提交日志，
/// 否则行历史与等值提交会留到下一次挂载或 runtime 结束。
#[test]
fn closing_the_last_window_discards_the_commit_log() {
    let store = attempt_store();
    let row = insert_note(&store, "alpha");
    let mut app = Runtime::with_clock(FakeClock::new());
    let window = app
        .open_window("main", {
            let store = store.clone();
            move |_| {
                let store = store.clone();
                view! { <InFlushEqualEditor store={store} row={row} /> }
            }
        })
        .expect("open the editor window");
    // 组件里的字段句柄安装了观察者；turn 之外的等值写入进入日志。
    store
        .update(row, |note| note.text = note.text.clone())
        .expect("equal write");
    assert_eq!(app.pending_change_count(), 1);

    app.close_window(window).expect("close the last window");
    assert_eq!(
        app.pending_change_count(),
        0,
        "closing the last window discards the commit log"
    );
}

#[component]
fn WindowFieldNote(store: RowStore<AttemptNote>, row: RowId) -> MountResult<MountPlan> {
    let text = store.field::<String>(row, TEXT);
    view! { <text aria:label="window field">{text}</text> }
}

/// 关闭两个窗口中的一个不是“没有已提交界面”：存活树的下一次 flush 仍要
/// 消费提交日志。`close_window_now` 只在释放最后一棵树时结算延迟清理；
/// 无条件调用会把日志与待清理行提前丢弃，存活树的绑定再也看不到更新。
#[test]
fn closing_one_of_two_windows_keeps_the_commit_log_for_the_remaining_tree() {
    let store = attempt_store();
    let row = insert_note(&store, "alpha");
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows({
        let store = store.clone();
        move |catalog| {
            let main_store = store.clone();
            catalog.window(WindowSpec::new("main").primary(), move |_| {
                let store = main_store.clone();
                view! { <WindowFieldNote store={store} row={row} /> }
            })?;
            catalog.window(WindowSpec::new("details"), move |_| {
                let store = store.clone();
                view! { <WindowFieldNote store={store} row={row} /> }
            })?;
            Ok(())
        }
    })
    .expect("declare the two windows");
    app.show("main").expect("show the main window");
    let details = app.show("details").expect("show the details window");
    assert_eq!(app.windows().len(), 2);

    store
        .update(row, |note| note.text = String::from("changed"))
        .expect("the remote update");
    assert_eq!(
        app.pending_change_count(),
        1,
        "the mounted field's observer records the update"
    );

    app.close_window(details)
        .expect("close the non-last window");
    assert_eq!(
        app.pending_change_count(),
        1,
        "closing one of two windows must not settle the windowless cleanup"
    );

    app.refresh()
        .expect("the remaining tree consumes the retained log");
    assert!(
        app.texts().iter().any(|text| text == "changed"),
        "the remaining window's binding sees the update: {:?}",
        app.texts()
    );
}

/// `abort_open` 只在被放弃的挂载是最后一棵树时立即结算延迟清理。
/// 仍存活的树还要在后续值阶段消费提交日志：把守卫改成无条件结算会让
/// 存活窗口的绑定再也看不到 turn 之外的更新。
#[test]
fn a_failed_open_keeps_the_commit_log_for_the_surviving_tree() {
    let store = attempt_store();
    let row = insert_note(&store, "alpha");
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows({
        let store = store.clone();
        move |catalog| {
            let main_store = store.clone();
            catalog.window(WindowSpec::new("main").primary(), move |_| {
                let store = main_store.clone();
                view! { <WindowFieldNote store={store} row={row} /> }
            })?;
            let details_store = store.clone();
            catalog.window(WindowSpec::new("details"), move |_| {
                let store = details_store.clone();
                view! { <WindowFieldNote store={store} row={row} /> }
            })?;
            catalog.window(WindowSpec::new("bad"), move |_| {
                Err(MountError::Component("bad open boom"))
            })?;
            Ok(())
        }
    })
    .expect("declare the windows");
    let main = app.show("main").expect("show the main window");
    app.show("details").expect("show the details window");

    store
        .update(row, |note| note.text = String::from("changed"))
        .expect("the remote update");
    assert_eq!(
        app.pending_change_count(),
        1,
        "the mounted field's observer records the update"
    );

    let error = app.show("bad").expect_err("the bad window factory fails");
    assert!(matches!(
        error,
        WindowError::Mount(MountError::Component("bad open boom"))
    ));
    assert_eq!(
        app.pending_change_count(),
        1,
        "a surviving tree still needs the commit log: the failed open must not settle it"
    );

    app.refresh()
        .expect("the surviving windows consume the retained log");
    let snapshot = app.presentation_of(main).expect("the main window snapshot");
    assert_eq!(
        snapshot
            .find_label("window field")
            .expect("the main field text")
            .text(),
        "changed",
        "the surviving tree's binding sees the pending update"
    );
}

/// step 0 应用等值尝试后 flush 失败，记录保留给同一 turn 内的重试。
/// 重试不能再推进尝试代数一次（`updated` 切片必须已被消费清空）。
/// 条目计数无法区分重复推进（map 长度不变），这里直接比较代数。
#[test]
fn a_same_turn_flush_retry_does_not_advance_the_attempt_epoch_again() {
    let store = attempt_store();
    let row = insert_note(&store, "alpha");
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        move || view! { <FailedFlushEditor store={store} row={row} /> }
    })
    .expect("mount the editor host");
    let key = attempt_key(&app, &store, row);
    let before = app.state.borrow().field_write_epoch(key);

    let report = app
        .click_label("failed trip")
        .expect("the fault is contained in the turn report");
    assert!(
        matches!(
            report.errors(),
            [TurnError::Reactive(ReactiveError::Context {
                operation: "Signal::set",
                ..
            })]
        ),
        "the failed flush is reported after step 0: {:?}",
        report.errors()
    );
    let applied = app.state.borrow().field_write_epoch(key);
    assert_eq!(
        applied,
        before + 1,
        "step 0 applies the handler's equal attempt once before the flush fails"
    );
    assert_eq!(app.storage_report().field_write_entries, 1);

    // 同一 turn 内再 flush 一次：`Runtime::refresh` 在下一个
    // `begin_turn` 之前仍看到同一条记录（turn 归属不变）。
    let _ = app.refresh();
    assert_eq!(
        app.state.borrow().field_write_epoch(key),
        applied,
        "the retry must not advance the consumed attempt again"
    );
}
