#![allow(unused_braces)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use zenui_macro::{component, view};
use zenui_runtime::prelude::*;

#[component]
fn Editor(events: Rc<RefCell<Vec<CompositionEvent>>>) -> MountResult<MountPlan> {
    let draft = signal(String::new());
    let shown = memo(move || draft.get());
    let start_log = events.clone();
    let update_log = events.clone();
    let end_log = events.clone();
    let cancel_log = events;

    view! {
        <view>
            <text>{shown}</text>
            <text-input
                value={draft}
                aria:label="editor"
                on:input={move |value: String| draft.set(value)}
                on:compositionstart={move |event: CompositionEvent| {
                    start_log.borrow_mut().push(event);
                }}
                on:compositionupdate={move |event: CompositionEvent| {
                    update_log.borrow_mut().push(event);
                }}
                on:compositionend={move |event: CompositionEvent| {
                    end_log.borrow_mut().push(event);
                }}
                on:compositioncancel={move |event: CompositionEvent| {
                    cancel_log.borrow_mut().push(event);
                }}
            />
        </view>
    }
}

fn editor() -> (Runtime, Rc<RefCell<Vec<CompositionEvent>>>) {
    let events = Rc::new(RefCell::new(Vec::new()));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let events = events.clone();
        move || view! { <Editor events={events} /> }
    })
    .expect("mount");
    (app, events)
}

#[test]
fn window_keydown_during_composition_is_consumed_without_defaults() {
    let events = Rc::new(RefCell::new(Vec::new()));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows({
        let events = events.clone();
        move |catalog| {
            catalog.window(WindowSpec::new("main").primary(), move |_| {
                let events = events.clone();
                view! { <Editor events={events} /> }
            })?;
            Ok(())
        }
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");
    app.focus("editor").expect("focus the composing input");
    app.input("editor", "ab").expect("type the committed text");
    app.compose_start("editor").expect("start composition");
    app.compose_update("editor", "ni").expect("update preedit");

    let report = app
        .dispatch_intent(Intent::keydown_window(
            window,
            Key::Enter,
            Modifiers::default(),
        ))
        .expect("window Enter during composition");
    assert!(
        report.outcome().consumed(),
        "the composing editor consumes Enter"
    );
    assert!(
        !report.changed(),
        "an Enter consumed by the composing editor changes nothing"
    );
    assert_eq!(app.texts(), vec![String::from("ab")]);
    assert_eq!(app.preedit("editor"), Some(String::from("ni")));

    let report = app
        .dispatch_intent(Intent::keydown_window(
            window,
            Key::Backspace,
            Modifiers::default(),
        ))
        .expect("Backspace during composition is not rejected");
    assert!(report.outcome().consumed());
    assert_eq!(app.texts(), vec![String::from("ab")]);
    assert_eq!(app.preedit("editor"), Some(String::from("ni")));
}

#[test]
fn commit_inserts_at_the_local_caret_and_cancel_restores_it() {
    let (mut app, events) = editor();
    app.input("editor", "ab").expect("type the committed text");
    assert_eq!(app.texts(), vec![String::from("ab")]);
    assert!(
        app.set_caret("editor", 1),
        "place the caret between a and b"
    );

    app.compose_start("editor").expect("start");
    app.compose_update("editor", "ni").expect("preedit");
    assert_eq!(app.preedit("editor"), Some(String::from("ni")));
    assert_eq!(
        app.caret("editor"),
        Some(3),
        "the caret follows the preedit end"
    );
    assert_eq!(
        app.texts(),
        vec![String::from("ab")],
        "the model is untouched while composing"
    );

    app.compose_cancel("editor").expect("cancel");
    assert_eq!(app.preedit("editor"), None);
    assert_eq!(app.caret("editor"), Some(1), "cancel restores the caret");
    assert_eq!(app.texts(), vec![String::from("ab")]);

    {
        let events = events.borrow();
        let cancel = events.last().expect("a cancel event");
        assert_eq!(cancel.phase(), CompositionPhase::Cancel);
        assert_eq!(cancel.text(), "ni", "the discarded preedit is reported");
        assert_eq!(cancel.caret(), 1);
        assert_eq!(cancel.selection(), Some((1, 1)));
    }

    events.borrow_mut().clear();
    app.compose_start("editor").expect("start again");
    app.compose_update("editor", "ni").expect("preedit");
    app.compose_commit("editor", "你")
        .expect("confirm the candidate");

    assert_eq!(
        app.texts(),
        vec![String::from("a你b")],
        "the candidate replaces the collapsed caret range"
    );
    assert_eq!(app.caret("editor"), Some(2));
    assert_eq!(app.preedit("editor"), None);

    let events = events.borrow();
    let end = events.last().expect("an end event");
    assert_eq!(end.phase(), CompositionPhase::End);
    assert_eq!(end.text(), "你");
    assert_eq!(end.caret(), 2);
    assert_eq!(end.selection(), None);
}

#[test]
fn composition_requires_a_text_input_and_ordered_phases() {
    let (mut app, _events) = editor();

    assert_eq!(
        app.compose_start("missing").expect_err("unknown target"),
        MountError::Component("composition target not found")
    );
    assert_eq!(
        app.compose_update("editor", "x")
            .expect_err("updates need a started composition"),
        MountError::Component("text input is not composing")
    );
    assert_eq!(
        app.compose_cancel("editor")
            .expect_err("cancels need a started composition"),
        MountError::Component("text input is not composing")
    );

    app.compose_start("editor").expect("start");
    assert_eq!(
        app.compose_start("editor")
            .expect_err("a second start is rejected"),
        MountError::Component("text input is already composing")
    );
    assert!(
        !app.set_caret("editor", 1),
        "the caret is owned by the composition"
    );
    assert_eq!(
        app.input("editor", "plain").expect_err("input is rejected"),
        MountError::Component("text input is composing")
    );
    assert_eq!(app.preedit("editor"), Some(String::new()));

    app.compose_cancel("editor").expect("cancel");
    app.input("editor", "plain")
        .expect("input works after the composition ends");

    #[component]
    fn Plain() -> MountResult<MountPlan> {
        view! {
            <view aria:label="plain">
                <text>"plain"</text>
            </view>
        }
    }

    let mut plain = Runtime::with_clock(FakeClock::new());
    plain.mount(|| view! { <Plain /> }).expect("mount");
    assert_eq!(
        plain
            .compose_start("plain")
            .expect_err("a plain view is not an editor"),
        MountError::Component("composition target is not a text input")
    );
}

#[component]
fn KeyEditor(keydowns: Rc<Cell<u32>>) -> MountResult<MountPlan> {
    let draft = signal(String::new());
    let shown = memo(move || draft.get());
    let handler_count = keydowns.clone();

    view! {
        <view>
            <text>{shown}</text>
            <text-input
                value={draft}
                aria:label="editor"
                on:input={move |value: String| draft.set(value)}
                on:keydown={move |_event: &mut KeyEvent| {
                    handler_count.set(handler_count.get() + 1);
                }}
            />
        </view>
    }
}

#[test]
fn candidate_enter_and_escape_are_consumed_before_the_key_handler() {
    let keydowns = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let keydowns = keydowns.clone();
        move || view! { <KeyEditor keydowns={keydowns} /> }
    })
    .expect("mount");

    app.compose_start("editor").expect("start");
    app.compose_update("editor", "nihao").expect("preedit");
    app.keydown("editor", Key::Enter)
        .expect("candidate confirmation");

    assert_eq!(
        app.preedit("editor"),
        Some(String::from("nihao")),
        "the candidate still belongs to the IME"
    );
    assert_eq!(
        app.texts(),
        vec![String::new()],
        "candidate Enter does not write the pinyin preedit"
    );
    assert_eq!(
        keydowns.get(),
        0,
        "candidate Enter never reaches the key handler"
    );

    app.compose_commit("editor", "你好")
        .expect("the IME confirms the Chinese candidate");
    assert_eq!(app.texts(), vec![String::from("你好")]);
    assert_eq!(app.preedit("editor"), None);

    app.keydown("editor", Key::Enter)
        .expect("a later plain Enter");
    assert_eq!(
        keydowns.get(),
        1,
        "after the composition ends Enter is a normal key event"
    );

    app.compose_start("editor").expect("start again");
    app.compose_update("editor", "取消").expect("preedit");
    app.keydown("editor", Key::Escape)
        .expect("escape cancels the composition");

    assert_eq!(app.preedit("editor"), None);
    assert_eq!(
        app.texts(),
        vec![String::from("你好")],
        "cancel keeps the committed draft"
    );
    assert_eq!(keydowns.get(), 1, "Escape during composition is consumed");

    app.keydown("editor", Key::Escape)
        .expect("a later plain Escape");
    assert_eq!(keydowns.get(), 2);
}

#[component]
fn ExternalReset() -> MountResult<MountPlan> {
    let draft = signal(String::new());
    let shown = memo(move || draft.get());

    view! {
        <view>
            <text>{shown}</text>
            <text-input
                value={draft}
                aria:label="editor"
                on:input={move |value: String| draft.set(value)}
            />
            <view aria:label="reset" on:click={move || draft.set(String::from("x"))} />
        </view>
    }
}

#[test]
fn an_external_value_change_cancels_the_composition() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <ExternalReset /> }).expect("mount");
    app.input("editor", "ab").expect("type the committed text");
    assert!(app.set_caret("editor", 2), "place the caret at the end");

    app.compose_start("editor").expect("start");
    app.compose_update("editor", "ni").expect("preedit");
    app.click_label("reset")
        .expect("an external write replaces the value mid-composition");
    assert_eq!(app.texts(), vec![String::from("x")]);
    assert_eq!(
        app.preedit("editor"),
        None,
        "the external reset cancels the preedit"
    );
    assert_eq!(
        app.caret("editor"),
        Some(1),
        "the caret moves to the end of the replacing value"
    );

    assert_eq!(
        app.compose_commit("editor", "你")
            .expect_err("the reset already ended the composition"),
        MountError::Component("text input is not composing")
    );

    app.compose_start("editor")
        .expect("the editor stays usable for the next composition");
    app.compose_update("editor", "ni").expect("preedit");
    app.compose_commit("editor", "你")
        .expect("commit on the new value");
    assert_eq!(app.texts(), vec![String::from("x你")]);
    assert_eq!(app.caret("editor"), Some(2));
}

#[test]
fn commit_and_cancel_are_mutually_exclusive_terminal_operations() {
    let (mut app, _events) = editor();

    app.compose_start("editor").expect("start");
    app.compose_update("editor", "ni").expect("preedit");
    app.compose_commit("editor", "你").expect("commit");
    assert_eq!(app.preedit("editor"), None);
    assert_eq!(app.texts(), vec![String::from("你")]);
    assert_eq!(
        app.compose_cancel("editor")
            .expect_err("commit already ended the composition"),
        MountError::Component("text input is not composing")
    );

    app.compose_start("editor").expect("start again");
    app.compose_update("editor", "ni").expect("preedit");
    app.compose_cancel("editor").expect("cancel");
    assert_eq!(app.preedit("editor"), None);
    assert_eq!(
        app.texts(),
        vec![String::from("你")],
        "cancel keeps the previously committed text"
    );
    assert_eq!(
        app.compose_commit("editor", "你")
            .expect_err("cancel already ended the composition"),
        MountError::Component("text input is not composing")
    );
}

#[test]
fn preedit_stays_local_until_commit() {
    let (mut app, events) = editor();
    assert_eq!(app.texts(), vec![String::new()]);

    app.compose_start("editor").expect("start composition");
    assert_eq!(app.preedit("editor"), Some(String::new()));
    assert_eq!(
        app.texts(),
        vec![String::new()],
        "starting a composition does not write the model"
    );

    app.compose_update("editor", "ni").expect("update");
    assert_eq!(app.preedit("editor"), Some(String::from("ni")));
    assert_eq!(app.caret("editor"), Some(2));
    assert_eq!(
        app.texts(),
        vec![String::new()],
        "preedit stays local until the candidate is confirmed"
    );

    app.compose_update("editor", "你好").expect("update again");
    assert_eq!(app.preedit("editor"), Some(String::from("你好")));
    assert_eq!(app.caret("editor"), Some(2));

    app.compose_commit("editor", "你好").expect("commit");
    assert_eq!(app.preedit("editor"), None);
    assert_eq!(
        app.texts(),
        vec![String::from("你好")],
        "commit publishes one input to the model"
    );
    assert_eq!(app.caret("editor"), Some(2));

    let events = events.borrow();
    let phases: Vec<CompositionPhase> = events.iter().map(|event| event.phase()).collect();
    assert_eq!(
        phases,
        vec![
            CompositionPhase::Start,
            CompositionPhase::Update,
            CompositionPhase::Update,
            CompositionPhase::End,
        ]
    );
    assert_eq!(events[0].text(), "");
    assert_eq!(events[1].text(), "ni");
    assert_eq!(events[2].text(), "你好");
    assert_eq!(events[3].text(), "你好");
    assert_eq!(events[3].caret(), 2);
    assert_eq!(events[3].selection(), None);
}

#[test]
fn a_panicking_composition_handler_enters_the_report_and_keeps_editing() {
    #[component]
    fn PanicComposition() -> MountResult<MountPlan> {
        view! {
            <view>
                <text-input
                    aria:label="editor"
                    on:compositionstart={move |_event: CompositionEvent| -> () {
                        panic!("composition boom")
                    }}
                />
            </view>
        }
    }

    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <PanicComposition /> }).expect("mount");

    let report = app
        .compose_start("editor")
        .expect("the handler panic is contained in the report");
    assert!(matches!(
        report.errors(),
        [TurnError::HandlerPanicked(panic)] if panic.message() == "composition boom"
    ));
    app.compose_update("editor", "ni")
        .expect("the editor still updates after a contained panic");
    assert_eq!(app.preedit("editor"), Some(String::from("ni")));
    app.compose_cancel("editor")
        .expect("the editor still cancels after a contained panic");
    assert_eq!(app.preedit("editor"), None);
}

#[component]
fn FailingCommitBranch() -> MountResult<MountPlan> {
    Err(MountError::Component("flush boom"))
}

#[component]
fn CommitFlushFailure() -> MountResult<MountPlan> {
    let draft = signal(String::new());
    let open = signal(false);
    let when = memo(move || open.get());
    view! {
        <view>
            <text-input
                aria:label="editor"
                value={draft}
                on:compositionend={move |_event: &mut CompositionEvent| -> Result<(), HandlerError> {
                    // 处理器先写一次合法的事件期状态，再返回 Err；收尾 flush
                    // 打开的 Show 分支挂载失败。
                    open.set(true);
                    Err(HandlerError::new("composition refused"))
                }}
            />
            <Show when={when}><FailingCommitBranch /></Show>
        </view>
    }
}

#[test]
fn compose_commit_keeps_the_composition_handler_report_when_the_flush_fails() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <CommitFlushFailure /> })
        .expect("mount");
    app.focus("editor").expect("focus the editor");
    app.compose_start("editor").expect("start composition");
    app.compose_update("editor", "ni")
        .expect("update the preedit");

    let report = app
        .compose_commit("editor", "你")
        .expect("the failed flush is reported in the turn instead of as an entry error");
    assert_eq!(
        report.errors(),
        [
            TurnError::HandlerFailed(HandlerError::new("composition refused")),
            TurnError::FactoryFailed(MountError::Component("flush boom")),
        ],
        "the composition-end handler report survives the post-composition flush failure"
    );
    // 收尾在提交组合编辑之后才报错：已提交帧不含 preedit，changed/reveal 按
    // 这次提交报告（error 分支不能把 already-committed 帧当成没有发布）。
    assert!(
        report.changed(),
        "the composition edit committed before the factory error"
    );
    assert!(
        report.reveal().composition_changed(),
        "the committed frame dropped the preedit"
    );
    assert_eq!(app.preedit("editor"), None);
}

#[component]
fn CommitFlushOnlyFailure() -> MountResult<MountPlan> {
    let draft = signal(String::new());
    let open = signal(false);
    let when = memo(move || open.get());
    view! {
        <view>
            <text-input
                aria:label="editor"
                value={draft}
                on:compositionend={move |_event: &mut CompositionEvent| -> Result<(), HandlerError> {
                    // 处理器本身成功；失败只来自收尾 flush 打开的 Show 分支。
                    open.set(true);
                    Ok(())
                }}
            />
            <Show when={when}><FailingCommitBranch /></Show>
        </view>
    }
}

#[test]
fn compose_commit_contains_a_flush_failure_without_a_handler_error() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <CommitFlushOnlyFailure /> })
        .expect("mount");
    app.focus("editor").expect("focus the editor");
    app.compose_start("editor").expect("start composition");
    app.compose_update("editor", "ni")
        .expect("update the preedit");

    let report = app
        .compose_commit("editor", "你")
        .expect("the failed flush is contained in the turn report");
    assert_eq!(
        report.errors(),
        [TurnError::FactoryFailed(MountError::Component(
            "flush boom"
        ))],
        "the end-of-turn flush failure is the composition turn's typed error"
    );
    assert!(
        report.changed(),
        "the composition edit committed before the factory error"
    );
    assert!(
        report.reveal().composition_changed(),
        "the committed frame dropped the preedit"
    );
    assert_eq!(app.preedit("editor"), None);
}

#[test]
fn composition_turns_report_the_change_they_commit() {
    let (mut app, _events) = editor();
    app.focus("editor").expect("focus the editor");

    let start = app.compose_start("editor").expect("start composition");
    assert!(
        start.changed(),
        "starting a composition commits the composition range"
    );
    assert!(
        start.reveal().composition_changed(),
        "the start turn reports its composition change"
    );

    let update = app.compose_update("editor", "ni").expect("update preedit");
    assert!(update.changed(), "the preedit update is a committed change");
    assert!(
        update.reveal().composition_changed(),
        "the update turn reports the preedit change"
    );
    assert!(
        update.reveal().caret_changed(),
        "the preedit moves the caret to its end"
    );

    let cancel = app.compose_cancel("editor").expect("cancel composition");
    assert!(
        cancel.changed(),
        "cancelling restores the pre-composition presentation"
    );
    assert!(
        cancel.reveal().composition_changed(),
        "the cancel turn reports the dropped preedit"
    );

    app.compose_start("editor").expect("start again");
    app.compose_update("editor", "ni").expect("preedit again");
    let commit = app.compose_commit("editor", "你").expect("commit");
    assert!(commit.changed(), "the commit writes the candidate text");
    assert!(
        commit.reveal().composition_changed(),
        "the commit turn reports the ended composition"
    );
}

/// 组合确认的 `on:input` 先写入可见状态再 panic：派发被放弃，但已提交帧
/// 仍带这次写入与 preedit 移除，changed/reveal 必须按提交报告。
#[component]
fn CommitPanicWriter() -> MountResult<MountPlan> {
    let value = signal(String::from("ab"));
    let count = signal(0_i32);
    let shown = memo(move || format!("count={}", count.get()));
    view! {
        <view>
            <text aria:label="count">{shown}</text>
            <text-input
                aria:label="editor"
                value={value}
                on:input={move |_next: String| -> () {
                    count.set(count.get() + 1);
                    panic!("commit boom");
                }}
            />
        </view>
    }
}

#[test]
fn a_committing_composition_that_panics_after_a_write_reports_the_committed_frame() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <CommitPanicWriter /> })
        .expect("mount");
    app.focus("editor").expect("focus the editor");
    app.compose_start("editor").expect("start composition");
    app.compose_update("editor", "ni")
        .expect("update the preedit");

    let report = app.compose_commit("editor", "你").expect("contained panic");
    assert!(matches!(
        report.errors(),
        [TurnError::HandlerPanicked(panic)] if panic.message() == "commit boom"
    ));
    assert!(
        report.changed(),
        "the frame committed the handler's write and the preedit removal before the panic"
    );
    assert!(
        report.reveal().composition_changed(),
        "the committed frame dropped the preedit"
    );
    assert_eq!(app.preedit("editor"), None);
    assert_eq!(
        app.presentation()
            .expect("snapshot")
            .find_label("count")
            .expect("count")
            .text(),
        "count=1",
        "the handler's visible write is committed"
    );
}

#[component]
fn SilentCommitPanic() -> MountResult<MountPlan> {
    let value = signal(String::from("ab"));
    view! {
        <text-input
            aria:label="editor"
            value={value}
            on:input={move |_next: String| -> () { panic!("commit silent") }}
        />
    }
}

#[test]
fn a_committing_composition_that_panics_without_writes_still_reports_the_preedit_removal() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <SilentCommitPanic /> })
        .expect("mount");
    app.focus("editor").expect("focus the editor");
    app.compose_start("editor").expect("start composition");
    app.compose_update("editor", "ni")
        .expect("update the preedit");

    let report = app.compose_commit("editor", "你").expect("contained panic");
    assert!(matches!(
        report.errors(),
        [TurnError::HandlerPanicked(panic)] if panic.message() == "commit silent"
    ));
    assert!(
        report.changed(),
        "the committed frame dropped the preedit even though the aborted edit restored the value"
    );
    assert!(
        report.reveal().composition_changed(),
        "the committed frame reports the dropped preedit"
    );
    assert_eq!(app.preedit("editor"), None);
}

/// 处理器在 panic 前留下 Memo 阶段的写故障：收尾在值阶段之前停住，没有
/// 提交新帧。preedit 移除只存在于未发布的本地状态，changed/reveal 保持
/// 沉默。
#[component]
fn FaultingCommitPanic() -> MountResult<MountPlan> {
    let value = signal(String::from("ab"));
    let sink = signal(0_i32);
    let lazy = memo(move || {
        sink.set(1);
        1_i32
    });
    view! {
        <text-input
            aria:label="editor"
            value={value}
            on:input={move |_next: String| -> () {
                let _ = lazy.get();
                panic!("commit fault");
            }}
        />
    }
}

/// 组合确认的 `on:input` 先打开失败分支再 panic：派发被放弃，但收尾仍
/// 提交组合帧并随后报 factory 错误。错误分支同时看到 abandoned 与
/// committed，必须按已提交帧报告 changed/reveal。
#[component]
fn CommitPanicFlushFailure() -> MountResult<MountPlan> {
    let value = signal(String::from("ab"));
    let open = signal(false);
    let when = memo(move || open.get());
    view! {
        <view>
            <text-input
                aria:label="editor"
                value={value}
                on:input={move |_next: String| -> () {
                    open.set(true);
                    panic!("commit flush boom");
                }}
            />
            <Show when={when}><FailingCommitBranch /></Show>
        </view>
    }
}

#[test]
fn an_abandoned_commit_that_commits_then_errors_still_reports_the_frame() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <CommitPanicFlushFailure /> })
        .expect("mount");
    app.focus("editor").expect("focus the editor");
    app.compose_start("editor").expect("start composition");
    app.compose_update("editor", "ni")
        .expect("update the preedit");

    let report = app.compose_commit("editor", "你").expect("contained panic");
    assert!(
        report.errors().iter().any(|error| matches!(
            error,
            TurnError::HandlerPanicked(panic) if panic.message() == "commit flush boom"
        )),
        "the handler panic is reported: {:?}",
        report.errors()
    );
    assert!(
        report.errors().iter().any(|error| matches!(
            error,
            TurnError::FactoryFailed(MountError::Component("flush boom"))
        )),
        "the flush error after the commit is reported: {:?}",
        report.errors()
    );
    assert!(
        report.changed(),
        "the frame committed the preedit removal before the factory error"
    );
    assert!(
        report.reveal().composition_changed(),
        "the committed frame dropped the preedit"
    );
    assert_eq!(app.preedit("editor"), None);
}

#[test]
fn a_committing_composition_whose_flush_never_commits_reports_no_change() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <FaultingCommitPanic /> })
        .expect("mount");
    app.focus("editor").expect("focus the editor");
    app.compose_start("editor").expect("start composition");
    app.compose_update("editor", "ni")
        .expect("update the preedit");
    // 在失败的提交之前取一次已提交快照：随后 revision 不推进，缓存保持
    // 这一帧，而不是从失败的本地状态惰性重建。
    let committed = app
        .presentation()
        .expect("snapshot")
        .find_label("editor")
        .expect("editor")
        .edit()
        .expect("edit state")
        .clone();
    assert_eq!(committed.caret(), 2);
    assert_eq!(committed.preedit(), Some("ni"));

    let report = app.compose_commit("editor", "你").expect("contained panic");
    assert!(
        report.errors().iter().any(|error| matches!(
            error,
            TurnError::HandlerPanicked(panic) if panic.message() == "commit fault"
        )),
        "the handler panic is reported: {:?}",
        report.errors()
    );
    assert!(
        report.errors().iter().any(|error| matches!(
            error,
            TurnError::Reactive(ReactiveError::Context {
                operation: "Signal::set",
                phase: Phase::Memo,
            })
        )),
        "the pre-refresh Memo fault is reported: {:?}",
        report.errors()
    );
    assert!(
        !report.changed(),
        "a flush that stops before the value stage publishes no frame"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "the unpublished preedit removal requests no reveal"
    );
    // 未发布的组合终态从未发布：本地 preedit 恢复到 turn 前，缓存快照
    // 也仍带 preedit 与组合 caret。下一次提交才能看到正确的基线。
    assert_eq!(
        app.preedit("editor"),
        Some(String::from("ni")),
        "the failed commit restores the unpublished preedit"
    );
    let snapshot = app.presentation().expect("snapshot");
    let edit = snapshot
        .find_label("editor")
        .expect("editor")
        .edit()
        .expect("edit state");
    assert_eq!(edit.caret(), 2, "the cached frame keeps the preedit caret");
    assert_eq!(edit.preedit(), Some("ni"));
}

/// Escape 在组合中取消组合；取消 handler 留下 Memo 阶段的写故障，收尾在
/// 刷新之前停住。preedit 移除只存在于未发布的本地状态，changed/reveal 与
/// 缓存快照都必须停在 turn 前。
#[component]
fn CancelFault() -> MountResult<MountPlan> {
    let value = signal(String::from("ab"));
    let sink = signal(0_i32);
    let lazy = memo(move || {
        sink.set(1);
        1_i32
    });
    view! {
        <text-input
            aria:label="cancel-fault"
            value={value}
            on:compositioncancel={move |_event: CompositionEvent| {
                let _ = lazy.get();
            }}
        />
    }
}

#[test]
fn a_cancelling_escape_whose_flush_never_commits_reports_no_change() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <CancelFault /> }).expect("mount");
    app.focus("cancel-fault").expect("focus the input");
    app.compose_start("cancel-fault")
        .expect("start composition");
    app.compose_update("cancel-fault", "ni")
        .expect("update the preedit");
    // 失败之前固定已提交帧；失败的取消不会推进 revision，缓存保持它。
    let committed = app
        .presentation()
        .expect("snapshot")
        .find_label("cancel-fault")
        .expect("editor")
        .edit()
        .expect("edit state")
        .clone();
    let editor = app
        .presentation()
        .expect("snapshot")
        .find_label("cancel-fault")
        .expect("editor")
        .id();

    let report = app
        .keydown_node(editor, Key::Escape)
        .expect("the pre-refresh fault is contained");
    assert_eq!(
        report.errors(),
        [TurnError::Reactive(ReactiveError::Context {
            operation: "Signal::set",
            phase: Phase::Memo,
        })],
        "the cancel handler's Memo fault is the turn's typed error"
    );
    assert!(
        !report.changed(),
        "the cancel commit stopped before the value stage"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "the uncommitted preedit removal requests no reveal"
    );
    assert_eq!(
        app.preedit("cancel-fault"),
        None,
        "the local cancel removed the preedit without publishing it"
    );
    let snapshot = app.presentation().expect("snapshot");
    let edit = snapshot
        .find_label("cancel-fault")
        .expect("editor")
        .edit()
        .expect("edit state");
    assert_eq!(
        edit, &committed,
        "the cached committed frame still carries the preedit and its caret"
    );
    assert_eq!(
        snapshot
            .find_label("cancel-fault")
            .expect("editor")
            .text_value(),
        Some("ab")
    );
}

/// 同一次 pre-refresh 故障经路由 keydown 到达组合分支（`dispatch_intent`
/// 在组合中的输入上直接进入 `keydown_node_inner`）：未提交的 preedit 移除
/// 不得从本地探针复活成 reveal，changed 也必须沉默。公开宿主的窗口目标
/// 与节点目标共用这条路径。
#[test]
fn a_routed_composing_escape_whose_flush_never_commits_reports_no_reveal() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <CancelFault /> }).expect("mount");
    app.focus("cancel-fault").expect("focus the input");
    app.compose_start("cancel-fault")
        .expect("start composition");
    app.compose_update("cancel-fault", "ni")
        .expect("update the preedit");
    let editor = app
        .presentation()
        .expect("snapshot")
        .find_label("cancel-fault")
        .expect("editor")
        .id();
    assert_eq!(app.preedit("cancel-fault"), Some(String::from("ni")));

    let report = app
        .dispatch_intent(Intent::keydown(editor, Key::Escape, Modifiers::default()))
        .expect("the pre-refresh fault is contained");
    assert_eq!(
        report.errors(),
        [TurnError::Reactive(ReactiveError::Context {
            operation: "Signal::set",
            phase: Phase::Memo,
        })],
        "the cancel handler's Memo fault is the turn's typed error"
    );
    assert!(
        !report.changed(),
        "the cancel commit stopped before the value stage"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "the unpublished preedit removal must not reveal through the composing branch"
    );
    assert_eq!(
        app.preedit("cancel-fault"),
        None,
        "the local cancel removed the preedit without publishing it"
    );
    assert_eq!(
        app.presentation()
            .expect("snapshot")
            .find_label("cancel-fault")
            .expect("editor")
            .edit()
            .expect("edit state")
            .preedit(),
        Some("ni"),
        "the committed frame still carries the preedit"
    );
}

/// 一次性的组合提交故障：`on:input` 先留下 Memo 阶段写故障再 panic，
/// 收尾在值阶段之前停住；`Rc<Cell<bool>>` 让重试的那次提交干净通过。
#[component]
fn RetryableCommitPanic(armed: Rc<Cell<bool>>) -> MountResult<MountPlan> {
    let value = signal(String::from("ab"));
    let sink = signal(0_i32);
    let lazy = memo(move || {
        sink.set(1);
        1_i32
    });
    view! {
        <text-input
            aria:label="retry"
            value={value}
            on:input={move |next: String| -> () {
                if armed.get() {
                    let _ = lazy.get();
                    panic!("retry boom");
                }
                value.set(next);
            }}
        />
    }
}

#[test]
fn a_failed_composition_commit_restores_the_preedit_for_the_retry() {
    let armed = Rc::new(Cell::new(true));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let armed = armed.clone();
        move || view! { <RetryableCommitPanic armed={armed} /> }
    })
    .expect("mount");
    app.focus("retry").expect("focus the editor");
    app.compose_start("retry").expect("start composition");
    app.compose_update("retry", "ni")
        .expect("update the preedit");
    assert_eq!(app.preedit("retry"), Some(String::from("ni")));

    let report = app.compose_commit("retry", "你").expect("contained panic");
    assert!(
        report.errors().iter().any(|error| matches!(
            error,
            TurnError::HandlerPanicked(panic) if panic.message() == "retry boom"
        )),
        "the handler panic is reported: {:?}",
        report.errors()
    );
    assert!(
        report.errors().iter().any(|error| matches!(
            error,
            TurnError::Reactive(ReactiveError::Context {
                operation: "Signal::set",
                phase: Phase::Memo,
            })
        )),
        "the pre-refresh Memo fault is reported: {:?}",
        report.errors()
    );
    assert!(
        !report.changed(),
        "a commit that stops before the value stage publishes no frame"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "the unpublished commit requests no reveal"
    );
    assert_eq!(
        app.preedit("retry"),
        Some(String::from("ni")),
        "the failed commit restores the unpublished preedit"
    );
    let snapshot = app.presentation().expect("snapshot");
    let edit = snapshot
        .find_label("retry")
        .expect("editor")
        .edit()
        .expect("edit state")
        .clone();
    assert_eq!(edit.preedit(), Some("ni"));
    assert_eq!(edit.caret(), 2);

    // 恢复后的组合参与之后的提交：无关键收尾发布同一份帧，不能把
    // preedit 移除悄悄写进呈现，也不能因遗留的脏标记推进 revision。
    let revision = app.presentation_revision();
    let input = snapshot.find_label("retry").expect("editor").id();
    let report = app
        .keydown_node(input, Key::Function(5))
        .expect("an unrelated composing key");
    assert!(
        !report.changed(),
        "the restored frame is the committed frame: the composing key must not report a change"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "the committed frame still carries the restored preedit"
    );
    assert!(
        !report.reveal().composition_changed(),
        "the committed frame still carries the restored preedit"
    );
    assert_eq!(app.preedit("retry"), Some(String::from("ni")));
    assert_eq!(
        app.presentation_revision(),
        revision,
        "the unrelated composing key commits no identical revision"
    );

    armed.set(false);
    let report = app
        .compose_commit("retry", "你")
        .expect("the retried commit applies");
    assert!(
        report.changed(),
        "the retried commit writes the candidate text"
    );
    assert!(
        report.reveal().composition_changed(),
        "the retried commit reports the preedit removal against the restored baseline"
    );
    assert_eq!(app.preedit("retry"), None);
    assert_eq!(
        app.presentation()
            .expect("snapshot")
            .find_label("retry")
            .expect("editor")
            .text_value(),
        Some("你ab"),
        "the candidate is inserted at the composition's base caret"
    );
}

#[test]
fn a_repeated_identical_preedit_update_reports_no_change() {
    let (mut app, _events) = editor();
    app.focus("editor").expect("focus the editor");
    app.compose_start("editor").expect("start composition");
    let first = app.compose_update("editor", "ni").expect("first preedit");
    assert!(first.changed(), "the first preedit update commits a change");

    let repeat = app
        .compose_update("editor", "ni")
        .expect("an identical preedit update");
    assert!(
        !repeat.changed(),
        "an identical preedit update commits no new frame"
    );
    assert!(
        !repeat.reveal().needs_reveal(),
        "an identical preedit update requests no reveal"
    );
    assert_eq!(app.preedit("editor"), Some(String::from("ni")));
    assert_eq!(app.caret("editor"), Some(2));
}

#[test]
fn a_compose_update_after_a_failed_commit_reports_no_change() {
    let armed = Rc::new(Cell::new(true));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let armed = armed.clone();
        move || view! { <RetryableCommitPanic armed={armed.clone()} /> }
    })
    .expect("mount");
    app.focus("retry").expect("focus the editor");
    app.compose_start("retry").expect("start composition");
    app.compose_update("retry", "ni")
        .expect("update the preedit");
    let failed = app.compose_commit("retry", "你").expect("contained panic");
    assert!(!failed.changed(), "the failed commit publishes no frame");
    assert_eq!(app.preedit("retry"), Some(String::from("ni")));

    // 恢复后的 preedit 就是已提交帧：重复同样的 update 不改变帧，收尾
    // 不能因为失败的提交留下了脏标记而再提交一次。
    let revision = app.presentation_revision();
    let report = app
        .compose_update("retry", "ni")
        .expect("repeat the restored preedit");
    assert!(
        !report.changed(),
        "an identical preedit update after a failed commit commits no frame"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "an identical preedit update requests no reveal"
    );
    assert_eq!(
        app.presentation_revision(),
        revision,
        "an identical preedit update commits no identical revision"
    );
    assert_eq!(app.preedit("retry"), Some(String::from("ni")));
    assert_eq!(app.caret("retry"), Some(2));
}

/// 组合取消的 handler 留下 Memo 故障：取消已经移除本地 preedit，收尾在
/// 值阶段之前停住。下一次同树的兄弟按钮上的路由 keydown 才提交这份帧；
/// 已提交 preedit 的移除必须由真正提交它的 turn 报告。
#[component]
fn CancelFaultWithSibling() -> MountResult<MountPlan> {
    let value = signal(String::from("ab"));
    let sink = signal(0_i32);
    let lazy = memo(move || {
        sink.set(1);
        1_i32
    });
    view! {
        <view>
            <text-input
                aria:label="cancel-sibling"
                value={value}
                on:compositioncancel={move |_event: CompositionEvent| {
                    let _ = lazy.get();
                }}
            />
            <button aria:label="cancel-idle">"Idle"</button>
        </view>
    }
}

/// 让一次失败的 Escape 取消把 preedit 留在本地：返回仍挂载的输入与按钮。
fn failed_cancel_with_sibling() -> (Runtime, NodeId, NodeId) {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <CancelFaultWithSibling /> })
        .expect("mount");
    app.focus("cancel-sibling").expect("focus the input");
    app.compose_start("cancel-sibling")
        .expect("start the composition");
    app.compose_update("cancel-sibling", "ni")
        .expect("update the preedit");
    let committed = app
        .presentation()
        .expect("snapshot")
        .find_label("cancel-sibling")
        .expect("editor")
        .edit()
        .expect("edit state")
        .clone();
    assert_eq!(committed.caret(), 2);
    assert_eq!(committed.preedit(), Some("ni"));

    let snapshot = app.presentation().expect("snapshot");
    let input = snapshot.find_label("cancel-sibling").expect("editor").id();
    let idle = snapshot.find_label("cancel-idle").expect("idle").id();

    let failed = app
        .keydown_node(input, Key::Escape)
        .expect("the pre-refresh fault is contained");
    assert_eq!(
        failed.errors(),
        [TurnError::Reactive(ReactiveError::Context {
            operation: "Signal::set",
            phase: Phase::Memo,
        })],
        "the cancel handler's Memo fault is the turn's typed error"
    );
    assert!(
        !failed.changed(),
        "the cancel commit stopped before the value stage"
    );
    assert!(
        !failed.reveal().needs_reveal(),
        "the uncommitted preedit removal requests no reveal"
    );
    assert_eq!(
        app.preedit("cancel-sibling"),
        None,
        "the local cancel removed the preedit without publishing it"
    );
    let snapshot = app.presentation().expect("snapshot");
    let edit = snapshot
        .find_label("cancel-sibling")
        .expect("editor")
        .edit()
        .expect("edit state");
    assert_eq!(
        edit.preedit(),
        Some("ni"),
        "the cached committed frame still carries the preedit"
    );
    assert_eq!(edit.caret(), 2);
    (app, input, idle)
}

#[test]
fn a_sibling_routed_keydown_reports_a_kept_preedit_removal() {
    let (mut app, _input, idle) = failed_cancel_with_sibling();

    // 被路由的是同树兄弟按钮：命中元素自己不是文本帧，整棵树的已提交帧
    // 比较才能看到 preedit Some("ni") → None。
    let report = app
        .dispatch_intent(Intent::keydown(
            idle,
            Key::Character('j'),
            Modifiers::default(),
        ))
        .expect("the kept frame commits");
    assert!(
        report.is_ok(),
        "the committing turn reports no error: {:?}",
        report.errors()
    );
    assert!(
        report.changed(),
        "the kept preedit removal is a committed presentation change"
    );
    assert!(
        report.reveal().composition_changed(),
        "the committing turn reports the preedit removal"
    );
    assert!(
        report.reveal().caret_changed(),
        "the cancel restored the composition's base caret"
    );
    assert!(
        !report.reveal().focus_changed(),
        "the routed sibling does not move focus"
    );
    assert_eq!(app.preedit("cancel-sibling"), None);
    let snapshot = app.presentation().expect("snapshot");
    let edit = snapshot
        .find_label("cancel-sibling")
        .expect("editor")
        .edit()
        .expect("edit state");
    assert_eq!(edit.preedit(), None);
    assert_eq!(
        edit.caret(),
        0,
        "the committed frame carries the composition's base caret"
    );
    assert_eq!(
        snapshot
            .find_label("cancel-sibling")
            .expect("editor")
            .text_value(),
        Some("ab")
    );
}

#[test]
fn a_routed_keydown_on_the_input_reports_a_kept_preedit_removal() {
    let (mut app, input, _idle) = failed_cancel_with_sibling();

    // 被路由的输入自己仍挂载但不处于组合中：收尾提交本地移除的 preedit。
    let report = app
        .dispatch_intent(Intent::keydown(
            input,
            Key::Character('j'),
            Modifiers::default(),
        ))
        .expect("the kept frame commits");
    assert!(
        report.changed(),
        "the routed input's committed preedit removal is a presentation change"
    );
    assert!(
        report.reveal().composition_changed(),
        "the routed input reports its committed preedit removal"
    );
    assert!(
        report.reveal().caret_changed(),
        "the routed input's committed caret returns to the composition base"
    );
    assert_eq!(app.preedit("cancel-sibling"), None);
    assert_eq!(
        app.presentation()
            .expect("snapshot")
            .find_label("cancel-sibling")
            .expect("editor")
            .edit()
            .expect("edit state")
            .preedit(),
        None
    );
    assert_eq!(app.caret("cancel-sibling"), Some(0));
}

#[test]
fn a_sibling_keydown_reports_a_kept_preedit_without_focus() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <CancelFaultWithSibling /> })
        .expect("mount");
    // 组合不需要焦点：被路由的兄弟按钮与未聚焦输入都没有可比较的焦点帧，
    // preedit 变化只能靠整棵树的已提交帧比较报告。
    app.compose_start("cancel-sibling")
        .expect("start the composition");
    app.compose_update("cancel-sibling", "ni")
        .expect("update the preedit");
    let committed = app
        .presentation()
        .expect("snapshot")
        .find_label("cancel-sibling")
        .expect("editor")
        .edit()
        .expect("edit state")
        .clone();
    assert_eq!(committed.caret(), 2);
    assert_eq!(committed.preedit(), Some("ni"));

    let snapshot = app.presentation().expect("snapshot");
    let input = snapshot.find_label("cancel-sibling").expect("editor").id();
    let idle = snapshot.find_label("cancel-idle").expect("idle").id();
    let failed = app
        .keydown_node(input, Key::Escape)
        .expect("the pre-refresh fault is contained");
    assert!(!failed.changed(), "the failed cancel publishes no frame");
    assert_eq!(app.preedit("cancel-sibling"), None);

    let report = app
        .dispatch_intent(Intent::keydown(
            idle,
            Key::Character('j'),
            Modifiers::default(),
        ))
        .expect("the kept frame commits");
    assert!(
        report.changed(),
        "the tree-wide committed frame diff sees the kept preedit removal"
    );
    assert!(
        report.reveal().composition_changed(),
        "an unfocused input's committed preedit removal is still a composition change"
    );
    assert!(
        !report.reveal().focus_changed(),
        "the routed sibling moves no focus"
    );
    assert_eq!(app.preedit("cancel-sibling"), None);
    assert_eq!(app.caret("cancel-sibling"), Some(0));
}

/// 同树的兄弟输入保留了一次未发布的文本编辑；组合更新只改变自己的
/// preedit，本地元素帧之外的变化由收尾 flush 提交。changed 与已提交
/// caret 显露必须报告保留帧，即使组合更新本身没有触碰它。
#[component]
fn KeptComposeSibling(armed: Rc<Cell<bool>>) -> MountResult<MountPlan> {
    let sink = signal(0_i32);
    let lazy = memo(move || {
        sink.set(1);
        1_i32
    });
    view! {
        <view>
            <text-input aria:label="compose-update" />
            <text-input
                aria:label="compose-kept"
                on:input={move |_next: String| {
                    if armed.get() {
                        let _ = lazy.get();
                    }
                }}
            />
        </view>
    }
}

#[test]
fn a_compose_update_reports_a_kept_sibling_text_frame() {
    let armed = Rc::new(Cell::new(false));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let armed = armed.clone();
        move || view! { <KeptComposeSibling armed={armed.clone()} /> }
    })
    .expect("mount");
    let kept = app
        .presentation()
        .expect("snapshot")
        .find_label("compose-kept")
        .expect("kept input")
        .id();
    app.compose_start("compose-update")
        .expect("start composition on the sibling");
    app.focus("compose-kept").expect("focus the kept input");
    app.type_text_node(kept, "ab").expect("type the base text");
    assert_eq!(app.caret("compose-kept"), Some(2));

    armed.set(true);
    let failed = app
        .type_text_node(kept, "X")
        .expect("the pre-refresh fault is contained");
    assert!(!failed.changed(), "the failed edit publishes no frame");
    assert_eq!(app.caret("compose-kept"), Some(3));

    armed.set(false);
    let report = app
        .compose_update("compose-update", "ni")
        .expect("the preedit update applies");
    assert!(
        report.is_ok(),
        "the update turn reports no error: {:?}",
        report.errors()
    );
    assert!(
        report.changed(),
        "the update's flush publishes the kept sibling frame"
    );
    assert!(
        report.reveal().caret_changed(),
        "the focused sibling's committed caret moved from 2 to 3"
    );
    assert_eq!(app.preedit("compose-update"), Some(String::from("ni")));
    assert_eq!(
        app.presentation()
            .expect("snapshot")
            .find_label("compose-kept")
            .expect("kept input")
            .text_value(),
        Some("abX"),
        "the committed frame carries the kept edit"
    );
}

/// 一次性的 Memo 阶段写故障：`compose_start` 的 handler 读到故障后收尾停在
/// 值阶段之前。失败的开始没有可恢复的提交前基线，空组合留在本地、从未发布。
#[component]
fn ComposeStartFault(armed: Rc<Cell<bool>>) -> MountResult<MountPlan> {
    let sink = signal(0_i32);
    let lazy = memo(move || {
        sink.set(1);
        1_i32
    });
    view! {
        <text-input
            aria:label="start-fault"
            on:compositionstart={move |_event: CompositionEvent| {
                if armed.get() {
                    let _ = lazy.get();
                }
            }}
        />
    }
}

#[test]
fn a_failed_compose_start_does_not_leave_a_phantom_preedit_reveal() {
    let armed = Rc::new(Cell::new(true));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let armed = armed.clone();
        move || view! { <ComposeStartFault armed={armed.clone()} /> }
    })
    .expect("mount");
    app.focus("start-fault").expect("focus the editor");
    let revision = app.presentation_revision();

    let failed = app
        .compose_start("start-fault")
        .expect("the pre-refresh fault is contained");
    assert_eq!(
        failed.errors(),
        [TurnError::Reactive(ReactiveError::Context {
            operation: "Signal::set",
            phase: Phase::Memo,
        })],
        "the handler's Memo fault is the start turn's typed error"
    );
    assert!(
        !failed.changed(),
        "a start that never commits publishes no frame"
    );
    assert!(
        !failed.reveal().needs_reveal(),
        "the unpublished empty composition requests no reveal"
    );
    assert_eq!(
        app.presentation_revision(),
        revision,
        "the failed start commits no revision"
    );
    assert_eq!(
        app.preedit("start-fault"),
        Some(String::from("")),
        "the failed start keeps its local empty composition"
    );

    // 本地 Some("") 从未发布：取消在同一棵树上提交的已提交帧没有 preedit，
    // 与 turn 开始的影子相同。旧的 live-probe finish_reveal 会把
    // Some("") → None 当成组合变化并谎报 composition_changed。
    let revision = app.presentation_revision();
    let report = app
        .compose_cancel("start-fault")
        .expect("the healthy cancel commits the tree");
    assert_ne!(
        app.presentation_revision(),
        revision,
        "the cancel commits the retained dirty tree"
    );
    assert!(
        !report.changed(),
        "the committed shadow is identical to the turn-start frame"
    );
    assert!(
        !report.reveal().composition_changed(),
        "dropping an unpublished empty preedit is not a committed composition change"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "the commit re-aligns an unpublished local frame, so no reveal is requested"
    );
    assert_eq!(app.preedit("start-fault"), None);
    let snapshot = app.presentation().expect("snapshot");
    let edit = snapshot
        .find_label("start-fault")
        .expect("editor")
        .edit()
        .expect("edit state");
    assert_eq!(edit.preedit(), None, "the committed frame has no preedit");
    assert_eq!(edit.caret(), 0, "the committed caret stays at the base");
}

#[component]
fn CompositionValueProbe() -> MountResult<MountPlan> {
    use crate::todo::{TodoFilter, TodoStore};
    let store = TodoStore::new();
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All).len().to_string())
    };
    let draft = signal(String::new());
    let end_draft = signal(String::new());
    let cancel_draft = signal(String::new());
    let update_store = store.clone();
    let start_store = store.clone();
    let end_store = store.clone();
    let cancel_store = store.clone();
    view! {
        <view>
            <text aria:label="value-rows">{rows}</text>
            <text-input
                aria:label="value-editor"
                value={draft}
                on:input={move |value: String| draft.set(value)}
                on:compositionstart={move |_event: CompositionEvent| -> Result<(), HandlerError> {
                    Err(HandlerError::new("composition start refused"))
                }}
                on:compositionupdate={move |_event: CompositionEvent| -> Result<(), WriteError> {
                    update_store.insert("row")?;
                    Ok(())
                }}
            />
            <text-input
                aria:label="value-end"
                value={end_draft}
                on:input={move |value: String| end_draft.set(value)}
                on:compositionend={move |_event: CompositionEvent| -> Result<(), HandlerError> {
                    Err(HandlerError::new("composition end refused"))
                }}
            />
            <text-input
                aria:label="value-cancel"
                value={cancel_draft}
                on:input={move |value: String| cancel_draft.set(value)}
                on:compositioncancel={move |_event: CompositionEvent| -> Result<(), HandlerError> {
                    Err(HandlerError::new("composition cancel refused"))
                }}
            />
            <text-input
                aria:label="value-start-write"
                on:compositionstart={move |_event: CompositionEvent| -> Result<(), WriteError> {
                    start_store.insert("start-row")?;
                    Ok(())
                }}
            />
            <text-input
                aria:label="value-end-write"
                on:compositionend={move |_event: CompositionEvent| -> Result<(), WriteError> {
                    end_store.insert("end-row")?;
                    Ok(())
                }}
            />
            <text-input
                aria:label="value-cancel-write"
                on:compositioncancel={move |_event: CompositionEvent| -> Result<(), WriteError> {
                    cancel_store.insert("cancel-row")?;
                    Ok(())
                }}
            />
            <text-input
                aria:label="value-update-refuse"
                on:compositionupdate={move |_event: CompositionEvent| -> Result<(), HandlerError> {
                    Err(HandlerError::new("composition update refused"))
                }}
            />
        </view>
    }
}

#[test]
fn by_value_composition_handlers_report_outcomes_and_execute_write_ops() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <CompositionValueProbe /> })
        .expect("mount the composition value probe");

    let report = app.compose_start("value-editor").expect("the start turn");
    assert!(
        matches!(
            report.errors(),
            [TurnError::HandlerFailed(error)] if error.message() == "composition start refused"
        ),
        "the by-value start handler's Err enters the turn report: {:?}",
        report.errors()
    );

    let report = app
        .compose_update("value-editor", "に")
        .expect("the update turn");
    assert!(
        report.is_ok(),
        "the WriteOp is not a handler error: {:?}",
        report.errors()
    );
    let rows = app
        .presentation()
        .expect("snapshot")
        .find_label("value-rows")
        .expect("the row count")
        .text();
    assert_eq!(
        rows, "1",
        "the WriteOp returned by the by-value update handler runs exactly once"
    );
}

#[test]
fn by_value_composition_end_and_cancel_handlers_report_their_err() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <CompositionValueProbe /> })
        .expect("mount the composition value probe");

    app.compose_start("value-end")
        .expect("start the end editor");
    app.compose_update("value-end", "に")
        .expect("update preedit");
    let report = app
        .compose_commit("value-end", "日本")
        .expect("the commit turn");
    assert_eq!(
        report.errors(),
        [TurnError::HandlerFailed(HandlerError::new(
            "composition end refused"
        ))],
        "the by-value end handler's Err is the commit turn's only error"
    );

    app.compose_start("value-cancel")
        .expect("start the cancel editor");
    let report = app.compose_cancel("value-cancel").expect("the cancel turn");
    assert!(
        matches!(
            report.errors(),
            [TurnError::HandlerFailed(error)] if error.message() == "composition cancel refused"
        ),
        "the by-value cancel handler's Err enters the turn report: {:?}",
        report.errors()
    );
}

fn value_rows(app: &Runtime) -> String {
    app.presentation()
        .expect("snapshot")
        .find_label("value-rows")
        .expect("the row count")
        .text()
}

/// 按值组合适配器的 WriteOp 在 start/end/cancel 三个 phase 都立即执行一次。
#[test]
fn by_value_composition_write_ops_run_on_every_phase() {
    let mut start = Runtime::with_clock(FakeClock::new());
    start
        .mount(|| view! { <CompositionValueProbe /> })
        .expect("mount the composition value probe");
    let report = start
        .compose_start("value-start-write")
        .expect("the start turn");
    assert!(
        report.is_ok(),
        "the start WriteOp is not an error: {report:?}"
    );
    assert_eq!(
        value_rows(&start),
        "1",
        "the start handler's WriteOp runs exactly once"
    );

    let mut end = Runtime::with_clock(FakeClock::new());
    end.mount(|| view! { <CompositionValueProbe /> })
        .expect("mount the composition value probe");
    end.compose_start("value-end-write")
        .expect("start the end editor");
    end.compose_update("value-end-write", "に")
        .expect("update preedit");
    let report = end
        .compose_commit("value-end-write", "日本")
        .expect("the commit turn");
    assert!(
        report.is_ok(),
        "the end WriteOp is not an error: {report:?}"
    );
    assert_eq!(
        value_rows(&end),
        "1",
        "the end handler's WriteOp runs exactly once"
    );

    let mut cancel = Runtime::with_clock(FakeClock::new());
    cancel
        .mount(|| view! { <CompositionValueProbe /> })
        .expect("mount the composition value probe");
    cancel
        .compose_start("value-cancel-write")
        .expect("start the cancel editor");
    let report = cancel
        .compose_cancel("value-cancel-write")
        .expect("the cancel turn");
    assert!(
        report.is_ok(),
        "the cancel WriteOp is not an error: {report:?}"
    );
    assert_eq!(
        value_rows(&cancel),
        "1",
        "the cancel handler's WriteOp runs exactly once"
    );
}

/// 按值 update 适配器返回 Err：错误进入更新 turn 的报告，组合本地状态保留。
#[test]
fn a_by_value_composition_update_handler_reports_its_err() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <CompositionValueProbe /> })
        .expect("mount the composition value probe");
    app.compose_start("value-update-refuse")
        .expect("start the update editor");
    let report = app
        .compose_update("value-update-refuse", "に")
        .expect("the update turn");
    assert_eq!(
        report.errors(),
        [TurnError::HandlerFailed(HandlerError::new(
            "composition update refused"
        ))],
        "the by-value update handler's Err is the update turn's only error"
    );
}
