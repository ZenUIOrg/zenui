#![allow(unused_braces)]

use crate::prelude::*;
use crate::runtime::*;
use std::cell::Cell;
use std::rc::Rc;

/// 排队 Intent 的探针：run 计一次，write 可见地改值，input 可配置 panic。
#[component]
fn DrainProbe(runs: Rc<Cell<u32>>, panic_input: Rc<Cell<bool>>) -> MountResult<MountPlan> {
    let draft = signal(String::from("abc"));
    let shown = memo(move || draft.get());
    let run_runs = runs.clone();
    let input_panic = panic_input.clone();
    let write_draft = draft;
    view! {
        <view>
            <text>{shown}</text>
            <text-input
                aria:label="editor"
                value={draft}
                on:input={move |next: String| {
                    if input_panic.get() {
                        panic!("input boom");
                    }
                    draft.set(next);
                }}
            />
            <button aria:label="run" on:click={move || {
                run_runs.set(run_runs.get() + 1);
            }}>"Run"</button>
            <button aria:label="write" on:click={move || {
                write_draft.set(String::from("xyz"));
            }}>"Write"</button>
            <button aria:label="fail" on:click={move || -> Result<(), HandlerError> {
                Err(HandlerError::new("queued fail"))
            }}>"Fail"</button>
            <button aria:label="panic" on:click={move || -> () {
                panic!("queued panic");
            }}>"Panic"</button>
        </view>
    }
}

fn mounted_probe() -> (Runtime, Rc<Cell<u32>>, Rc<Cell<bool>>) {
    let runs = Rc::new(Cell::new(0));
    let panic_input = Rc::new(Cell::new(false));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let runs = runs.clone();
        let panic_input = panic_input.clone();
        move || view! { <DrainProbe runs={runs} panic_input={panic_input} /> }
    })
    .expect("mount the drain probe");
    (app, runs, panic_input)
}

fn node_id(app: &Runtime, label: &str) -> NodeId {
    app.presentation()
        .expect("snapshot")
        .find_label(label)
        .unwrap_or_else(|| panic!("label {label}"))
        .id()
}

/// 内部状态机用例：公开 API 当前没有“处理器内再次派发 Intent”的入口，
/// 因此这里直接设置 phase 来填充队列。它固定 `drain_queued_intents` 的
/// 实现契约，不冒充公开路径证据；公开可达的排队通道（窗口请求 FIFO、
/// 关闭回复、Delivery 批次）由 `crates/runtime/tests/windows/multi_window.rs`、
/// `crates/runtime/tests/windows/close_confirmation.rs` 与 `crates/runtime/tests/turns/tasks.rs` 覆盖。
fn queue_intent(app: &mut Runtime, intent: Intent) {
    app.state.borrow_mut().phase = Phase::Event;
    app.dispatch_intent(intent).expect("queue the intent");
    app.state.borrow_mut().phase = Phase::Idle;
}

#[test]
fn a_text_edit_entry_drains_its_queued_intent_before_returning() {
    let (mut app, runs, _) = mounted_probe();
    let editor = node_id(&app, "editor");
    let run = node_id(&app, "run");
    queue_intent(&mut app, Intent::click(run));

    let report = app.type_text_node(editor, "X").expect("the edit turn");
    assert_eq!(
        runs.get(),
        1,
        "the intent queued before the text edit runs inside the same entry"
    );
    assert!(report.is_ok(), "the queued intent is clean: {report:?}");
}

#[test]
fn the_insert_compatibility_entry_also_drains_queued_intents() {
    let (mut app, runs, _) = mounted_probe();
    let editor = node_id(&app, "editor");
    let run = node_id(&app, "run");
    queue_intent(&mut app, Intent::click(run));

    app.insert_text_node(editor, "X").expect("the edit turn");
    assert_eq!(
        runs.get(),
        1,
        "insert_text_node delegates to a draining entry"
    );
}

#[test]
fn replace_text_node_drains_queued_intents() {
    let (mut app, runs, _) = mounted_probe();
    let editor = node_id(&app, "editor");
    let run = node_id(&app, "run");
    queue_intent(&mut app, Intent::click(run));

    app.replace_text_node(editor, "new").expect("the edit turn");
    assert_eq!(runs.get(), 1);
}

#[test]
fn backspace_and_delete_entries_drain_queued_intents() {
    let (mut app, runs, _) = mounted_probe();
    let editor = node_id(&app, "editor");
    let run = node_id(&app, "run");
    app.set_caret_node(editor, 3).expect("caret at the end");
    queue_intent(&mut app, Intent::click(run));
    app.backspace_node(editor).expect("the backspace turn");
    assert_eq!(runs.get(), 1, "backspace drains after the edit");

    app.set_caret_node(editor, 0).expect("caret at the start");
    queue_intent(&mut app, Intent::click(run));
    app.delete_forward_node(editor).expect("the delete turn");
    assert_eq!(runs.get(), 2, "delete drains after the edit");
}

#[test]
fn the_input_panic_entry_drains_queued_intents() {
    let (mut app, runs, panic_input) = mounted_probe();
    let run = node_id(&app, "run");
    panic_input.set(true);
    queue_intent(&mut app, Intent::click(run));

    let report = app.input("editor", "boom").expect("the input turn");
    assert_eq!(
        runs.get(),
        1,
        "the still-flushing panic path drains queued work"
    );
    assert!(
            report
                .errors()
                .iter()
                .any(|error| matches!(error, TurnError::HandlerPanicked(panic) if panic.message() == "input boom")),
            "the input panic stays in the report: {:?}",
            report.errors()
        );
}

#[test]
fn undo_and_redo_drain_queued_intents() {
    let (mut app, runs, _) = mounted_probe();
    let editor = node_id(&app, "editor");
    let run = node_id(&app, "run");
    app.type_text_node(editor, "X")
        .expect("record an undo step");

    queue_intent(&mut app, Intent::click(run));
    app.undo_node(editor).expect("the undo turn");
    assert_eq!(runs.get(), 1, "undo drains after the history dispatch");

    queue_intent(&mut app, Intent::click(run));
    app.redo_node(editor).expect("the redo turn");
    assert_eq!(runs.get(), 2, "redo drains after the history dispatch");
}

#[test]
fn compose_commit_drains_queued_intents() {
    let (mut app, runs, _) = mounted_probe();
    let editor = node_id(&app, "editor");
    let run = node_id(&app, "run");
    app.compose_start_node(editor)
        .expect("start the composition");
    app.compose_update_node(editor, "に")
        .expect("update preedit");
    queue_intent(&mut app, Intent::click(run));

    app.compose_commit_node(editor, "日本")
        .expect("the composition commit turn");
    assert_eq!(
        runs.get(),
        1,
        "the composition end/input handlers' queued intent runs in the same turn"
    );
}

#[test]
fn a_windowless_command_entry_drains_queued_intents() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.on_app_command("noop", move |_| {})
        .expect("register the app command");
    let mut state = app.state.borrow_mut();
    state.phase = Phase::Event;
    drop(state);
    app.dispatch_intent(Intent::activate_app())
        .expect("queue the intent");
    app.state.borrow_mut().phase = Phase::Idle;
    let epoch_before = app.state.borrow().next_turn_epoch;

    app.dispatch_app_command("noop", CommandSource::Tray, None)
        .expect("the windowless command turn");
    let state = app.state.borrow();
    assert!(
        state.turn.queued_intents.is_empty(),
        "the command entry drains queued intents even without a tree"
    );
    // 没有树的窗口/应用目标派发在执行后仍返回空报告，队列清空也可能
    // 来自错误清理；每个 Intent 都以 `begin_turn` 开始自己的 turn，
    // 因此 epoch 推进数与 drain 次数一一对应（命令 turn 本身 + 一次
    // drain = +2）。这条断言证明队列是被执行掉的，而不是被清空的。
    assert_eq!(
        state.next_turn_epoch,
        epoch_before + 2,
        "the queued intent ran as its own turn inside the command entry"
    );
    assert!(!state.turn.draining_intents, "the drain flag is restored");
}

#[test]
fn an_empty_delivery_batch_drains_queued_intents() {
    let (mut app, runs, _) = mounted_probe();
    let run = node_id(&app, "run");
    queue_intent(&mut app, Intent::click(run));

    let report = app.drive_tasks().expect("the empty delivery batch");
    assert_eq!(
        runs.get(),
        1,
        "the batch drains queued work before returning"
    );
    assert!(report.is_ok(), "the intent is clean: {report:?}");
    assert_eq!(report.delivered, 0);
}

#[test]
fn a_delivery_batch_drains_intents_and_merges_their_errors() {
    let (mut app, _, _) = mounted_probe();
    let fail = node_id(&app, "fail");
    let task = app
        .spawn_task(app.task_scope(), |_| ())
        .expect("spawn the delivery task");
    app.task_done(task, move |_| Ok(()))
        .expect("register the continuation");
    app.wait_for_tasks();
    queue_intent(&mut app, Intent::click(fail));

    let report = app.drive_tasks().expect("the delivery batch");
    assert_eq!(report.delivered, 1, "the continuation still runs once");
    assert!(
        matches!(
            report.errors(),
            [MountError::HandlerFailed(error)] if error.to_string() == "queued fail"
        ),
        "the queued intent's handler error belongs to the batch report: {:?}",
        report.errors()
    );

    // 嵌套 turn 只执行一次；后续批次不会重复。
    let report = app.drive_tasks().expect("the next batch");
    assert!(report.is_ok(), "the intent is not replayed: {report:?}");
}

#[test]
fn a_delivery_intent_does_not_claim_a_non_turn_pending_error() {
    let (mut app, runs, _) = mounted_probe();
    let run = node_id(&app, "run");
    // 模拟公开 refresh 结算焦点时暂存、等待下一次普通 turn 的 handler
    // 错误（epoch 0）。
    app.state
        .borrow_mut()
        .turn
        .pending_errors
        .push(PendingError {
            epoch: 0,
            result: PendingResult::HandlerFailed(HandlerError::new("non-turn refused")),
        });
    queue_intent(&mut app, Intent::click(run));

    let report = app.drive_tasks().expect("the delivery batch");
    assert_eq!(runs.get(), 1, "the queued intent still runs");
    assert!(
        report.is_ok(),
        "the non-turn error is not claimed by the batch: {:?}",
        report.errors()
    );

    let report = app.click_label("run").expect("the next ordinary turn");
    assert!(
        matches!(
            report.errors(),
            [TurnError::HandlerFailed(error)] if error.to_string() == "non-turn refused"
        ),
        "the non-turn error keeps waiting for an ordinary turn: {:?}",
        report.errors()
    );
}

#[test]
fn a_close_panic_report_does_not_claim_a_non_turn_pending_error() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(
            WindowSpec::new("main")
                .primary()
                .close_policy(ClosePolicy::Confirm),
            |window| {
                window
                    .on_close(|_| -> CloseOutcome { panic!("close drain boom") })
                    .expect("register the close handler");
                view! {
                    <view>
                        <button aria:label="noop" on:click={|| {}}>"Noop"</button>
                    </view>
                }
            },
        )?;
        catalog.window(
            WindowSpec::new("confirm").confirmation_for("main"),
            |_| view! { <view /> },
        )?;
        Ok(())
    })
    .expect("declare the windows");
    let main = app.show("main").expect("show the primary window");
    app.state
        .borrow_mut()
        .turn
        .pending_errors
        .push(PendingError {
            epoch: 0,
            result: PendingResult::HandlerFailed(HandlerError::new("non-turn refused")),
        });

    let error = app
        .request_close(main)
        .expect_err("the close handler panics");
    let WindowError::Close(CloseError::HandlerPanicked { report, .. }) = &error else {
        panic!("unexpected close error: {error:?}");
    };
    assert!(
        matches!(
            report.errors(),
            [TurnError::HandlerPanicked(panic)] if panic.message() == "close drain boom"
        ),
        "the close report only claims its own turn's records: {:?}",
        report.errors()
    );

    let report = app.click_label("noop").expect("the next ordinary turn");
    assert!(
        matches!(
            report.errors(),
            [TurnError::HandlerFailed(error)] if error.message() == "non-turn refused"
        ),
        "the non-turn error keeps waiting for an ordinary turn: {:?}",
        report.errors()
    );
}

/// 收尾 flush 失败探针：`on:input` 写入同时打开一个失败分支。
#[component]
fn FlushFaultProbe(runs: Rc<Cell<u32>>) -> MountResult<MountPlan> {
    let draft = signal(String::from("abc"));
    let broken = signal(false);
    let when = memo(move || broken.get());
    view! {
        <view>
            <text-input
                aria:label="fault-editor"
                value={draft}
                on:input={move |next: String| {
                    draft.set(next);
                    broken.set(true);
                }}
            />
            <Show when={when}>
                <Boom />
            </Show>
            <button aria:label="fault-run" on:click={move || {
                runs.set(runs.get() + 1);
            }}>"Run"</button>
        </view>
    }
}

#[component]
fn Boom() -> MountResult<MountPlan> {
    Err(MountError::Component("flush boom"))
}

fn mounted_flush_fault_probe() -> (Runtime, Rc<Cell<u32>>) {
    let runs = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let runs = runs.clone();
        move || view! { <FlushFaultProbe runs={runs} /> }
    })
    .expect("mount the flush fault probe");
    (app, runs)
}

fn has_flush_boom(report: &TurnReport) -> bool {
    report.errors().iter().any(|error| {
        matches!(
            error,
            TurnError::FactoryFailed(MountError::Component("flush boom"))
        )
    })
}

#[test]
fn a_noop_text_edit_entry_drains_queued_intents() {
    let (mut app, runs, _) = mounted_probe();
    let editor = node_id(&app, "editor");
    let run = node_id(&app, "run");
    app.set_caret_node(editor, 0).expect("caret at the start");
    queue_intent(&mut app, Intent::click(run));

    let report = app.backspace_node(editor).expect("the no-op edit");
    assert_eq!(runs.get(), 1, "the reducer no-op exit still drains");
    assert!(report.is_ok(), "the no-op edit is clean: {report:?}");
}

#[test]
fn a_panicking_text_edit_entry_drains_queued_intents() {
    let (mut app, runs, panic_input) = mounted_probe();
    let editor = node_id(&app, "editor");
    let run = node_id(&app, "run");
    panic_input.set(true);
    queue_intent(&mut app, Intent::click(run));

    let report = app.type_text_node(editor, "X").expect("the edit turn");
    assert_eq!(runs.get(), 1, "the edit panic path drains queued work");
    assert!(
            report.errors().iter().any(
                |error| matches!(error, TurnError::HandlerPanicked(panic) if panic.message() == "input boom")
            ),
            "the edit panic stays in the report: {:?}",
            report.errors()
        );
}

#[test]
fn a_text_edit_flush_error_entry_drains_queued_intents() {
    let (mut app, runs) = mounted_flush_fault_probe();
    let editor = node_id(&app, "fault-editor");
    let run = node_id(&app, "fault-run");
    queue_intent(&mut app, Intent::click(run));

    let report = app.type_text_node(editor, "X").expect("the edit turn");
    assert_eq!(runs.get(), 1, "the flush-error exit drains queued work");
    assert!(
        has_flush_boom(&report),
        "the flush failure is reported: {:?}",
        report.errors()
    );
}

#[test]
fn an_empty_history_entry_drains_queued_intents() {
    let (mut app, runs, _) = mounted_probe();
    let editor = node_id(&app, "editor");
    let run = node_id(&app, "run");
    queue_intent(&mut app, Intent::click(run));

    let report = app.undo_node(editor).expect("the empty undo");
    assert_eq!(runs.get(), 1, "the empty-history exit drains");
    assert!(report.is_ok(), "the empty undo is clean: {report:?}");
}

#[test]
fn a_panicking_compose_commit_drains_queued_intents() {
    let (mut app, runs, panic_input) = mounted_probe();
    let editor = node_id(&app, "editor");
    let run = node_id(&app, "run");
    app.compose_start_node(editor)
        .expect("start the composition");
    app.compose_update_node(editor, "に")
        .expect("update preedit");
    panic_input.set(true);
    queue_intent(&mut app, Intent::click(run));

    let report = app
        .compose_commit_node(editor, "日本")
        .expect("the commit turn");
    assert_eq!(
        runs.get(),
        1,
        "the abandoned commit exit drains queued work"
    );
    assert!(
            report.errors().iter().any(
                |error| matches!(error, TurnError::HandlerPanicked(panic) if panic.message() == "input boom")
            ),
            "the commit panic stays in the report: {:?}",
            report.errors()
        );
}

#[test]
fn a_compose_commit_flush_error_drains_queued_intents() {
    let (mut app, runs) = mounted_flush_fault_probe();
    let editor = node_id(&app, "fault-editor");
    let run = node_id(&app, "fault-run");
    app.compose_start_node(editor)
        .expect("start the composition");
    app.compose_update_node(editor, "に")
        .expect("update preedit");
    queue_intent(&mut app, Intent::click(run));

    let report = app
        .compose_commit_node(editor, "日本")
        .expect("the commit turn");
    assert_eq!(
        runs.get(),
        1,
        "the finish-error commit exit drains queued work"
    );
    assert!(
        has_flush_boom(&report),
        "the commit flush failure is reported: {:?}",
        report.errors()
    );
}

/// 路由 keydown 的无操作默认编辑：队列必须留给外层 keydown turn。
#[component]
fn RoutedDrainProbe() -> MountResult<MountPlan> {
    let draft = signal(String::from("abc"));
    let broken = signal(false);
    let when = memo(move || broken.get());
    view! {
        <view>
            <text-input aria:label="routed-editor" value={draft} />
            <button aria:label="routed-break" on:click={move || broken.set(true)}>"Break"</button>
            <Show when={when}><RoutedBoom /></Show>
        </view>
    }
}

#[component]
fn RoutedBoom() -> MountResult<MountPlan> {
    Err(MountError::Component("routed boom"))
}

/// 路由 keydown 的 Backspace/Delete 默认把 `drain_intents=false` 传给
/// `apply_text_edit`：无操作编辑不在默认动作里执行队列，外层 keydown
/// turn 的收尾才 drain 且只执行一次。若默认动作提前 drain，嵌套 turn
/// 的失败工厂会留下 dirty，外层收尾重试同一个错误，报告出现两条。
#[test]
fn routed_backspace_and_delete_noop_defaults_leave_draining_to_the_outer_turn() {
    for (key, caret) in [(Key::Backspace, 0), (Key::Delete, 3)] {
        let mut app = Runtime::with_clock(FakeClock::new());
        app.mount(|| view! { <RoutedDrainProbe /> })
            .expect("mount the routed drain probe");
        let editor = node_id(&app, "routed-editor");
        let break_button = node_id(&app, "routed-break");
        app.set_caret_node(editor, caret)
            .expect("position the caret at the no-op boundary");
        queue_intent(&mut app, Intent::click(break_button));

        let report = app
            .dispatch_intent(Intent::keydown(
                editor,
                key,
                Modifiers::new(false, false, false, false),
            ))
            .expect("the routed keydown turn");
        assert_eq!(
            report.errors(),
            [TurnError::FactoryFailed(MountError::Component(
                "routed boom"
            ))],
            "the outer keydown turn drains the queued intent exactly once for {key:?}"
        );
        assert!(
            app.state.borrow().turn.queued_intents.is_empty(),
            "the routed default does not leave the queue behind for {key:?}"
        );
    }
}

/// 排队链探针：处理器直接向队列追加下一项（模拟 turn 内再次派发），
/// 并记录每个 handler 运行时的 turn epoch。
#[component]
fn EpochChainProbe(
    state: Rc<RefCell<State>>,
    nodes: Rc<RefCell<Vec<NodeId>>>,
    log: Rc<RefCell<Vec<(&'static str, u64)>>>,
) -> MountResult<MountPlan> {
    let a_state = state.clone();
    let a_nodes = nodes.clone();
    let a_log = log.clone();
    let b_state = state.clone();
    let b_nodes = nodes.clone();
    let b_log = log.clone();
    let c_state = state.clone();
    let c_log = log.clone();
    view! {
        <view>
            <button aria:label="epoch-root" on:click={move || {
                let epoch = state.borrow().turn.epoch;
                log.borrow_mut().push(("root", epoch));
            }}>"Root"</button>
            <button aria:label="epoch-a" on:click={move || {
                let epoch = a_state.borrow().turn.epoch;
                a_log.borrow_mut().push(("a", epoch));
                let next = a_nodes.borrow()[2];
                a_state.borrow_mut().turn.queued_intents.push_back(QueuedIntent {
                    epoch,
                    intent: Intent::click(next),
                });
            }}>"A"</button>
            <button aria:label="epoch-b" on:click={move || {
                let epoch = b_state.borrow().turn.epoch;
                b_log.borrow_mut().push(("b", epoch));
                let next = b_nodes.borrow()[3];
                b_state.borrow_mut().turn.queued_intents.push_back(QueuedIntent {
                    epoch,
                    intent: Intent::click(next),
                });
            }}>"B"</button>
            <button aria:label="epoch-c" on:click={move || {
                let epoch = c_state.borrow().turn.epoch;
                c_log.borrow_mut().push(("c", epoch));
            }}>"C"</button>
        </view>
    }
}

/// 每个排队 Intent 由 drain 循环以 `begin_turn` 开始自己的 turn：A 排 B、
/// B 排 C 时三者按 FIFO 各执行一次，且 epoch 严格递增。删除循环里的
/// `begin_turn` 会让三者共享外层 turn 的 epoch。
#[test]
fn each_drained_intent_owns_its_own_turn_epoch() {
    let log = Rc::new(std::cell::RefCell::new(Vec::new()));
    let nodes = Rc::new(std::cell::RefCell::new(Vec::new()));
    let mut app = Runtime::with_clock(FakeClock::new());
    let state = app.state.clone();
    app.mount({
        let state = state.clone();
        let nodes = nodes.clone();
        let log = log.clone();
        move || view! { <EpochChainProbe state={state} nodes={nodes} log={log} /> }
    })
    .expect("mount the epoch chain probe");
    {
        let snapshot = app.presentation().expect("snapshot");
        *nodes.borrow_mut() = ["epoch-root", "epoch-a", "epoch-b", "epoch-c"]
            .into_iter()
            .map(|label| {
                snapshot
                    .find_label(label)
                    .unwrap_or_else(|| panic!("label {label}"))
                    .id()
            })
            .collect();
    }
    let a = nodes.borrow()[1];
    queue_intent(&mut app, Intent::click(a));

    app.click_label("epoch-root").expect("the outer turn");

    let log = log.borrow();
    let labels: Vec<_> = log.iter().map(|(label, _)| *label).collect();
    assert_eq!(
        labels,
        ["root", "a", "b", "c"],
        "each queued intent runs exactly once in FIFO order: {log:?}"
    );
    let epochs: Vec<_> = log.iter().map(|(_, epoch)| *epoch).collect();
    assert!(
        epochs.windows(2).all(|pair| pair[0] < pair[1]),
        "every drained intent begins a fresh turn: {log:?}"
    );
}

/// 外层 panic 收尾在取样 changed/reveal 之后 drain：队列里先移动 caret、
/// 再可见地写入值的两个 Intent 都并入同一报告。
#[test]
fn drained_intents_merge_their_changed_and_reveal_evidence() {
    let (mut app, _, panic_input) = mounted_probe();
    let editor = node_id(&app, "editor");
    let write = node_id(&app, "write");
    panic_input.set(true);
    app.set_caret_node(editor, 0).expect("caret at the start");
    queue_intent(
        &mut app,
        Intent::keydown(
            editor,
            Key::ArrowRight,
            Modifiers::new(false, false, false, false),
        ),
    );
    queue_intent(&mut app, Intent::click(write));

    let report = app
        .type_text_node(editor, "X")
        .expect("the panicking edit turn");
    assert!(
            report
                .errors()
                .iter()
                .any(|error| matches!(error, TurnError::HandlerPanicked(panic) if panic.message() == "input boom")),
            "the outer panic stays in the report: {:?}",
            report.errors()
        );
    assert!(
        app.texts().iter().any(|text| text == "xyz"),
        "the second queued intent (the visible write) actually ran"
    );
    assert!(
        report.changed(),
        "the queued intent's committed write is merged into the outer report"
    );
    assert!(
        report.reveal().caret_changed(),
        "the queued keydown's committed caret move is merged into reveal"
    );
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HistoryFailure {
    Ok,
    Err,
    Panic,
    Budget,
}

/// 失败的历史入口探针：handler 返回 Err、panic 或设置预算标记。
#[component]
fn HistoryFailureProbe(
    state: Rc<RefCell<State>>,
    mode: Rc<Cell<HistoryFailure>>,
) -> MountResult<MountPlan> {
    let draft = signal(String::from("abc"));
    view! {
        <view>
            <text-input
                aria:label="history-editor"
                value={draft}
                on:input={move |next: String| -> Result<(), HandlerError> {
                    match mode.get() {
                        HistoryFailure::Ok => {}
                        HistoryFailure::Err => {
                            return Err(HandlerError::new("history refused"));
                        }
                        HistoryFailure::Panic => panic!("history boom"),
                        HistoryFailure::Budget => {
                            state.borrow_mut().turn.budget_exceeded = true;
                        }
                    }
                    draft.set(next);
                    Ok(())
                }}
            />
            <button aria:label="history-run" on:click={|| {}}>"Run"</button>
        </view>
    }
}

/// 失败的历史派发（handler Err/panic/预算）同样在 `Ok(report)` 返回前
/// drain 排队 Intent。
#[test]
fn failed_history_entries_drain_queued_intents() {
    for (failure, expected) in [
        (
            HistoryFailure::Err,
            TurnError::HandlerFailed(HandlerError::new("history refused")),
        ),
        (
            HistoryFailure::Panic,
            TurnError::HandlerPanicked(PanicInfo::new("history boom")),
        ),
        (
            HistoryFailure::Budget,
            TurnError::BudgetExceeded(TurnBudget::DEFAULT),
        ),
    ] {
        let mode = Rc::new(Cell::new(HistoryFailure::Ok));
        let mut app = Runtime::with_clock(FakeClock::new());
        let state = app.state.clone();
        app.mount({
            let state = state.clone();
            let mode = mode.clone();
            move || view! { <HistoryFailureProbe state={state} mode={mode} /> }
        })
        .expect("mount the history failure probe");
        let editor = node_id(&app, "history-editor");
        let run = node_id(&app, "history-run");
        app.type_text_node(editor, "X")
            .expect("record an undo step");

        mode.set(failure);
        queue_intent(&mut app, Intent::click(run));
        let report = app.undo_node(editor).expect("the failing undo turn");
        assert_eq!(
            report.errors(),
            [expected],
            "the failing history exit drains its queue for {failure:?}"
        );
        assert!(
            app.state.borrow().turn.queued_intents.is_empty(),
            "the failed history exit does not leave the queue behind for {failure:?}"
        );
    }
}

/// 侧窗口探针：处理器直接撤销主窗口的关闭 epoch（模拟 drain 期间解除
/// 挂起；生产入口由确认回复在宿主侧完成）。
#[component]
fn SuspensionReleaseProbe(state: Rc<RefCell<State>>) -> MountResult<MountPlan> {
    view! {
        <view>
            <button aria:label="release" on:click={move || {
                state.borrow_mut().close_epochs.remove("main");
            }}>"Release"</button>
        </view>
    }
}

/// `DeliveryReport::deferred` 在批次内 Intent drain 之后重新取样：drain
/// 解除主窗口挂起后，同一批次不能再报告旧快照。
#[test]
fn a_delivery_batch_re_snapshots_deferred_after_the_intent_drain() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let state = app.state.clone();
    app.declare_windows(move |catalog| {
        catalog.window(
            WindowSpec::new("main")
                .primary()
                .close_policy(ClosePolicy::Confirm),
            |window| {
                window
                    .on_close(move |_| {
                        window
                            .request_show("confirm")
                            .expect("queue the confirmation");
                        CloseOutcome::Pending
                    })
                    .expect("register the close handler");
                view! { <view /> }
            },
        )?;
        catalog.window(
            WindowSpec::new("confirm").confirmation_for("main"),
            |_| view! { <view /> },
        )?;
        catalog.window(WindowSpec::new("side"), move |_| {
            let state = state.clone();
            view! { <SuspensionReleaseProbe state={state} /> }
        })?;
        Ok(())
    })
    .expect("declare the windows");
    let main = app.show("main").expect("show main");
    let side = app.show("side").expect("show side");
    let task = app
        .spawn_task(main.task_scope(), |_| 1u32)
        .expect("spawn the suspended task");
    app.task_done(task, |_| Ok(()))
        .expect("register the continuation");
    app.wait_for_tasks();
    app.request_close(main).expect("begin the close epoch");
    assert_eq!(
        app.state.borrow().suspended_delivery_count(),
        1,
        "the completed window task is suspended by the close epoch"
    );
    let release = app
        .presentation_of(side)
        .expect("side snapshot")
        .find_label("release")
        .expect("release button")
        .id();
    queue_intent(&mut app, Intent::click(release));

    let report = app.drive_tasks().expect("the pending batch");
    assert_eq!(report.delivered, 0, "the suspended task is not delivered");
    assert_eq!(
        report.deferred, 0,
        "deferred is re-snapshotted after the queued intent releases the epoch"
    );
    assert_eq!(app.state.borrow().suspended_delivery_count(), 0);

    let report = app.drive_tasks().expect("the resumed batch");
    assert_eq!(
        report.delivered, 1,
        "the released task is ready immediately"
    );
}

/// `absorb_turn` 的探针行；只为取得两个可比较的 `StoreId`。
#[derive(Clone)]
struct MappingRow;

impl Row for MappingRow {
    type Key = u32;

    fn key(&self) -> u32 {
        0
    }
}

fn mapping_store_id() -> StoreId {
    RowStore::<MappingRow>::new(
        zenui_core::model::SchemaBuilder::new()
            .build()
            .expect("empty mapping schema"),
    )
    .id()
}

#[test]
fn delivery_error_preserves_every_nested_turn_variant() {
    use crate::task::DeliveryReport;

    let expected_store = mapping_store_id();
    let found_store = mapping_store_id();

    // 15 个 `TurnError` 叶子全部逐一固定映射；任何一个被重定向到别的
    // `MountError`（例如 HandlerPanicked → HandlerFailed）都会让本测试
    // 的精确向量失败。
    let mut report = TurnReport::default();
    report.push_error(TurnError::HandlerFailed(HandlerError::new(
        "handler failed",
    )));
    report.push_error(TurnError::HandlerPanicked(PanicInfo::new("handler boom")));
    report.push_error(TurnError::Reactive(ReactiveError::Context {
        operation: "probe",
        phase: Phase::Event,
    }));
    report.push_error(TurnError::Reactive(ReactiveError::Write(
        WriteError::Context {
            operation: "probe write",
            phase: Phase::Event,
        },
    )));
    report.push_error(TurnError::Reactive(ReactiveError::Store(
        StoreError::IncompleteOrder,
    )));
    report.push_error(TurnError::Reactive(ReactiveError::WrongStore {
        expected: expected_store,
        found: found_store,
    }));
    report.push_error(TurnError::Reactive(ReactiveError::DuplicateKey));
    report.push_error(TurnError::FactoryFailed(MountError::Component(
        "factory failed",
    )));
    report.push_error(TurnError::FactoryPanicked(PanicInfo::new("factory boom")));
    report.push_error(TurnError::CleanupPanicked(PanicInfo::new("cleanup boom")));
    report.push_error(TurnError::StructureWriteRejected);
    report.push_error(TurnError::FieldFault(ReadFault::Disposed));
    report.push_error(TurnError::Creation(CreationError::NoRuntime));
    report.push_error(TurnError::CloseConfirmationNotShown {
        window: ActivationId::from_bits(7),
        key: String::from("main"),
    });
    report.push_error(TurnError::BudgetExceeded(TurnBudget::DEFAULT));

    let mut delivery = DeliveryReport::default();
    delivery.absorb_turn(report);
    assert_eq!(
        delivery.errors(),
        [
            MountError::HandlerFailed(HandlerError::new("handler failed")),
            MountError::HandlerPanicked(PanicInfo::new("handler boom")),
            MountError::Context {
                operation: "probe",
                phase: Phase::Event,
            },
            MountError::Write(WriteError::Context {
                operation: "probe write",
                phase: Phase::Event,
            }),
            MountError::Store(StoreError::IncompleteOrder),
            MountError::WrongStore {
                expected: expected_store,
                found: found_store,
            },
            MountError::DuplicateKey,
            MountError::FactoryFailed(Box::new(MountError::Component("factory failed"))),
            MountError::FactoryPanicked(PanicInfo::new("factory boom")),
            MountError::CleanupPanicked(PanicInfo::new("cleanup boom")),
            MountError::StructureWriteRejected {
                operation: "a UI write",
            },
            MountError::Read(ReadFault::Disposed),
            MountError::Creation(CreationError::NoRuntime),
            MountError::Delivery("a close confirmation was not shown"),
            MountError::BudgetExceeded,
        ],
        "every nested TurnError leaf keeps its typed batch counterpart"
    );
}

#[test]
fn a_delivery_batch_maps_a_panicking_intent_to_handler_panicked() {
    let (mut app, _, _) = mounted_probe();
    let panic = node_id(&app, "panic");
    queue_intent(&mut app, Intent::click(panic));

    let report = app.drive_tasks().expect("the empty delivery batch");
    assert_eq!(
        report.errors(),
        [MountError::HandlerPanicked(PanicInfo::new("queued panic"))],
        "a nested Intent panic keeps the HandlerPanicked batch mapping"
    );
}

#[test]
fn the_delivery_finish_tail_reports_residual_flush_records() {
    let app = Runtime::with_clock(FakeClock::new());
    let mut state = app.state.borrow_mut();
    state
        .turn
        .extra_flush_errors
        .push(MountError::Component("extra boom"));
    state.structure_write = Some("probe structure write");

    let errors = state.finish_delivery_turn();
    assert_eq!(
        errors,
        [
            MountError::Component("extra boom"),
            MountError::StructureWriteRejected {
                operation: "probe structure write",
            },
        ],
        "the batch tail must not silently drop unconsumed flush records"
    );
}

thread_local! {
    /// 失败 factory 的执行次数。工厂体里写 Signal 本身是结构写入
    /// （`StructureWriteRejected`），测试因此用线程本地计数。
    static REFRESHED_DRAIN_FACTORY_RUNS: Cell<u32> = const { Cell::new(0) };
}

#[component]
fn RefreshedDrainBomb() -> MountResult<MountPlan> {
    REFRESHED_DRAIN_FACTORY_RUNS.with(|runs| runs.set(runs.get() + 1));
    Err(MountError::Component("refreshed boom"))
}

#[component]
fn RefreshedDrainHost(changes: Rc<Cell<u32>>) -> MountResult<MountPlan> {
    let open = signal(false);
    let when = memo(move || open.get());
    let changed = Rc::clone(&changes);
    view! {
        <view>
            <button
                aria:label="victim"
                on:focus={move |_event: FocusEvent| open.set(true)}
            >"Victim"</button>
            <button aria:label="noop" on:click={|| {}}>"Noop"</button>
            <checkbox
                aria:label="gate"
                on:change={move |_next: bool| changed.set(changed.get() + 1)}
            />
            <Show when={when}><RefreshedDrainBomb /></Show>
        </view>
    }
}

/// 焦点 turn 的刷新在提交之后失败（`Refreshed`）时，drain 的排队 click
/// 属于同一个 settlement：它的 change 默认仍然执行 handler 与本地切换，
/// 但不得再跑一次刷新。修复前嵌套 change 的收尾会重试带 dirty 标记的
/// Show factory，在同一个报告里追加第二条相同的 FactoryFailed 并第二次
/// 执行用户 factory。下一次独立 turn 才重试一次。
#[test]
fn a_refreshed_focus_drain_does_not_retry_the_dirty_factory() {
    REFRESHED_DRAIN_FACTORY_RUNS.with(|runs| runs.set(0));
    let changes = Rc::new(Cell::new(0_u32));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows({
        let changes = Rc::clone(&changes);
        move |catalog| {
            let changes = Rc::clone(&changes);
            catalog.window(WindowSpec::new("main").primary(), move |_| {
                let changes = Rc::clone(&changes);
                view! { <RefreshedDrainHost changes={changes} /> }
            })?;
            Ok(())
        }
    })
    .expect("declare the window");
    let _window = app.show("main").expect("show the window");
    let gate = node_id(&app, "gate");
    queue_intent(&mut app, Intent::click(gate));

    let report = app
        .focus("victim")
        .expect("the refreshed focus turn is contained");
    assert_eq!(
        report.errors(),
        [TurnError::FactoryFailed(MountError::Component(
            "refreshed boom"
        ))],
        "the settlement reports the failing factory exactly once"
    );
    assert_eq!(changes.get(), 1, "the queued click still runs");
    assert_eq!(
        REFRESHED_DRAIN_FACTORY_RUNS.with(Cell::get),
        1,
        "the drained click's finalize does not retry the dirty factory"
    );

    // 下一次独立 turn 才带着新的 settlement 重试一次；排队 click 的本地
    // 复选框切换也随这次提交发布。
    let report = app.click_label("noop").expect("the next independent turn");
    assert_eq!(
        report.errors(),
        [TurnError::FactoryFailed(MountError::Component(
            "refreshed boom"
        ))],
        "the next turn retries the still-broken branch once"
    );
    assert_eq!(
        REFRESHED_DRAIN_FACTORY_RUNS.with(Cell::get),
        2,
        "the retry happens on the next turn, not inside the failed settlement"
    );
    assert_eq!(
        app.checked("gate"),
        Some(true),
        "the queued click's local change is published by the next turn"
    );
}
