#![allow(dead_code, unused_braces)]

use std::cell::Cell;
use std::rc::Rc;

use zenui_macro::{component, view};
use zenui_runtime::prelude::*;

#[component]
fn Editor(inputs: Rc<Cell<u32>>) -> MountResult<MountPlan> {
    let draft = signal(String::from("abcd"));
    let short = signal(String::from("ab"));
    let count = inputs.clone();
    let shown = memo(move || draft.get());

    view! {
        <view>
            <text-input
                aria:label="editor"
                value={draft}
                on:input={move |value: String| {
                    count.set(count.get() + 1);
                    draft.set(value);
                }}
            />
            <text-input
                aria:label="short"
                value={short}
                on:input={move |value: String| {
                    short.set(value.chars().take(2).collect());
                }}
            />
            <text-input
                aria:label="off"
                value={once(String::from("off"))}
                disabled={true}
                on:input={move |_value: String| {}}
            />
            <button aria:label="plain">"Plain"</button>
            <text>{shown}</text>
        </view>
    }
}

fn editor() -> (Runtime, Rc<Cell<u32>>, NodeId) {
    let inputs = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let inputs = inputs.clone();
        move || view! { <Editor inputs={inputs} /> }
    })
    .expect("mount");
    let editor = node(&app, "editor");
    (app, inputs, editor)
}

fn node(app: &Runtime, label: &str) -> NodeId {
    app.presentation()
        .expect("snapshot")
        .find_label(label)
        .unwrap_or_else(|| panic!("no element labelled {label}"))
        .id()
}

fn value(app: &Runtime, label: &str) -> String {
    app.presentation()
        .expect("snapshot")
        .find_label(label)
        .unwrap_or_else(|| panic!("no element labelled {label}"))
        .text_value()
        .unwrap_or_default()
        .to_owned()
}

fn edit(app: &Runtime, label: &str) -> (usize, Option<(usize, usize)>, Option<String>) {
    let snapshot = app.presentation().expect("snapshot");
    let edit = snapshot
        .find_label(label)
        .unwrap_or_else(|| panic!("no element labelled {label}"))
        .edit()
        .expect("a text input carries edit state");
    (
        edit.caret(),
        edit.selection(),
        edit.preedit().map(str::to_owned),
    )
}

/// 输入在处理器里关闭自己：结算卸载原输入并挂载 fallback 输入。
#[component]
fn SelfClosingEditor() -> MountResult<MountPlan> {
    let editing = signal(true);
    let draft = signal(String::from("old"));
    let other = signal(String::new());

    view! {
        <view>
            <Show
                when={editing}
                fallback={move || view! {
                    <text-input
                        aria:label="other"
                        value={other}
                        on:input={move |value: String| other.set(value)}
                    />
                }}
            >
                <text-input
                    aria:label="draft"
                    value={draft}
                    on:input={move |value: String| {
                        draft.set(value);
                        editing.set(false);
                    }}
                />
            </Show>
            <text aria:label="state">{memo(move || if editing.get() {
                String::from("editing")
            } else {
                String::from("closed")
            })}</text>
        </view>
    }
}

#[test]
fn an_input_unmounted_by_its_own_handler_keeps_the_next_editor_clean() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <SelfClosingEditor /> })
        .expect("mount the self-closing editor");
    let draft = node(&app, "draft");

    let report = app
        .replace_text_node(draft, "typed")
        .expect("the closing edit still settles");
    assert!(report.is_ok());
    assert!(report.changed());
    assert!(
        app.presentation()
            .expect("snapshot")
            .find_label("draft")
            .is_none(),
        "the gated input is unmounted by its own handler"
    );

    let other = node(&app, "other");
    let before = app.presentation().expect("snapshot");
    app.undo_node(other)
        .expect("undo on the replacement input is silent");
    assert_eq!(
        app.presentation().expect("snapshot"),
        before,
        "the retired editor's history entry did not follow the slot"
    );
}

#[test]
fn insert_replaces_the_selection_and_moves_the_caret() {
    let (mut app, inputs, editor) = editor();
    app.set_caret_node(editor, 2).expect("place the caret");
    assert_eq!(edit(&app, "editor"), (2, Some((2, 2)), None));

    app.insert_text_node(editor, "XY").expect("insert");
    assert_eq!(value(&app, "editor"), "abXYcd");
    assert_eq!(edit(&app, "editor"), (4, None, None));
    assert_eq!(inputs.get(), 1, "one edit dispatches one on:input");

    app.set_selection_node(editor, 1, 3)
        .expect("select a range");
    app.insert_text_node(editor, "Z")
        .expect("replace the range");
    assert_eq!(value(&app, "editor"), "aZYcd");
    assert_eq!(edit(&app, "editor").0, 2);
    assert_eq!(inputs.get(), 2);

    app.select_all_node(editor).expect("select all");
    app.insert_text_node(editor, "all")
        .expect("replace everything");
    assert_eq!(value(&app, "editor"), "all");
    assert_eq!(edit(&app, "editor"), (3, None, None));
    assert_eq!(inputs.get(), 3);
}

#[test]
fn the_caret_is_reconciled_with_the_value_the_handler_committed() {
    let (mut app, _inputs, _editor) = editor();
    let short = node(&app, "short");

    app.set_caret_node(short, 2).expect("caret at the end");
    app.insert_text_node(short, "XYZ").expect("insert");
    assert_eq!(
        value(&app, "short"),
        "ab",
        "the handler truncated the value"
    );
    assert_eq!(
        edit(&app, "short").0,
        2,
        "the caret is clamped to the committed value"
    );
}

#[test]
fn backspace_and_delete_forward_respect_caret_and_selection() {
    let (mut app, inputs, editor) = editor();
    app.set_caret_node(editor, 2).expect("caret");
    app.backspace_node(editor).expect("backspace");
    assert_eq!(value(&app, "editor"), "acd");
    assert_eq!(edit(&app, "editor"), (1, None, None));
    assert_eq!(inputs.get(), 1);

    app.backspace_node(editor).expect("backspace again");
    assert_eq!(value(&app, "editor"), "cd");
    assert_eq!(edit(&app, "editor").0, 0);
    assert_eq!(inputs.get(), 2);

    app.backspace_node(editor).expect("start is a no-op");
    assert_eq!(value(&app, "editor"), "cd");
    assert_eq!(inputs.get(), 2, "a no-op edit dispatches no on:input");

    app.set_selection_node(editor, 0, 2).expect("select all");
    app.delete_forward_node(editor)
        .expect("delete the selection");
    assert_eq!(value(&app, "editor"), "");
    assert_eq!(inputs.get(), 3);

    app.delete_forward_node(editor).expect("end is a no-op");
    assert_eq!(inputs.get(), 3);

    app.set_caret_node(editor, 0).expect("caret");
    app.insert_text_node(editor, "xy").expect("insert");
    app.set_caret_node(editor, 0).expect("caret");
    app.delete_forward_node(editor).expect("delete forward");
    assert_eq!(value(&app, "editor"), "y");
    assert_eq!(edit(&app, "editor").0, 0);
    assert_eq!(inputs.get(), 5);
}

#[component]
fn CjkEditor(inputs: Rc<Cell<u32>>) -> MountResult<MountPlan> {
    let text = signal(String::from("你好世界"));
    let count = inputs.clone();

    view! {
        <text-input
            aria:label="cjk"
            value={text}
            on:input={move |value: String| {
                count.set(count.get() + 1);
                text.set(value);
            }}
        />
    }
}

#[test]
fn cjk_values_are_edited_at_character_boundaries() {
    let inputs = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let inputs = inputs.clone();
        move || view! { <CjkEditor inputs={inputs} /> }
    })
    .expect("mount");
    let cjk = node(&app, "cjk");

    app.set_caret_node(cjk, 2).expect("caret between 好 and 世");
    app.backspace_node(cjk).expect("backspace");
    assert_eq!(value(&app, "cjk"), "你世界");
    assert_eq!(edit(&app, "cjk").0, 1);

    app.insert_text_node(cjk, "🙂").expect("insert an emoji");
    assert_eq!(value(&app, "cjk"), "你🙂世界");
    assert_eq!(edit(&app, "cjk").0, 2);
    assert_eq!(inputs.get(), 2);
}

#[test]
fn movement_clamps_offsets_and_dispatches_no_input() {
    let (mut app, inputs, editor) = editor();

    app.set_caret_node(editor, 99).expect("clamped caret");
    assert_eq!(edit(&app, "editor"), (4, Some((4, 4)), None));

    app.set_selection_node(editor, 3, 1)
        .expect("normalized selection");
    assert_eq!(edit(&app, "editor"), (1, Some((1, 3)), None));
    let snapshot = app.presentation().expect("snapshot");
    let state = snapshot
        .find_label("editor")
        .expect("editor")
        .edit()
        .expect("edit state");
    assert_eq!(
        state.anchor(),
        3,
        "the anchor keeps the selection direction"
    );
    assert_eq!(state.caret(), 1, "the caret stays at the focus end");

    app.select_all_node(editor).expect("select all");
    assert_eq!(edit(&app, "editor"), (4, Some((0, 4)), None));

    assert_eq!(inputs.get(), 0, "movement dispatches no on:input");
    assert_eq!(value(&app, "editor"), "abcd");
}

#[test]
fn composition_commit_is_one_edit_and_cancel_restores_state() {
    let (mut app, inputs, editor) = editor();
    app.set_selection_node(editor, 1, 3)
        .expect("select a range");

    app.compose_start_node(editor).expect("start");
    app.compose_update_node(editor, "ni").expect("preedit");
    assert_eq!(
        edit(&app, "editor"),
        (3, None, Some(String::from("ni"))),
        "the snapshot carries the preedit"
    );
    assert_eq!(
        app.insert_text_node(editor, "x"),
        Err(DispatchError::Rejected {
            node: editor,
            operation: NodeOperation::InsertText,
            reason: "text input is composing",
        })
    );
    assert_eq!(
        app.set_caret_node(editor, 0),
        Err(DispatchError::Rejected {
            node: editor,
            operation: NodeOperation::SetCaret,
            reason: "text input is composing",
        })
    );
    app.compose_cancel_node(editor).expect("cancel");
    assert_eq!(value(&app, "editor"), "abcd", "cancel writes no model");
    assert_eq!(
        edit(&app, "editor"),
        (3, Some((1, 3)), None),
        "cancel restores the pre-edit caret and selection"
    );
    assert_eq!(inputs.get(), 0);

    app.compose_start_node(editor).expect("start again");
    app.compose_update_node(editor, "ni").expect("preedit");
    app.compose_commit_node(editor, "你").expect("commit");
    assert_eq!(value(&app, "editor"), "a你d");
    assert_eq!(edit(&app, "editor"), (2, None, None));
    assert_eq!(inputs.get(), 1, "the commit is exactly one edit");
}

#[component]
fn DisabledDuringComposition() -> MountResult<MountPlan> {
    let disabled = signal(false);
    let text = signal(String::from("ab"));
    let when = memo(move || disabled.get());

    view! {
        <text-input
            aria:label="victim"
            value={text}
            disabled={when}
            on:input={move |value: String| text.set(value)}
            on:compositionupdate={move |_event: CompositionEvent| disabled.set(true)}
        />
    }
}

#[test]
fn a_composition_can_always_be_cancelled_even_if_the_input_becomes_disabled() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <DisabledDuringComposition /> })
        .expect("mount");
    assert!(
        app.take_diagnostics().is_empty(),
        "a Memo on disabled is not a Memo value binding"
    );
    let victim = node(&app, "victim");

    app.set_caret_node(victim, 1).expect("caret");
    app.compose_start_node(victim).expect("start");
    app.compose_update_node(victim, "ni")
        .expect("disables the input");

    let snapshot = app.presentation().expect("snapshot");
    assert!(
        snapshot.find_label("victim").expect("the input").disabled(),
        "the input is disabled mid-composition"
    );
    assert_eq!(
        app.compose_commit_node(victim, "你"),
        Err(DispatchError::Rejected {
            node: victim,
            operation: NodeOperation::CompositionCommit,
            reason: "text input is disabled",
        }),
        "a disabled input cannot commit"
    );
    app.compose_cancel_node(victim)
        .expect("cancel still recovers");
    assert_eq!(edit(&app, "victim").2, None, "the preedit is gone");
    assert_eq!(edit(&app, "victim").0, 1, "the caret is restored");
    assert_eq!(value(&app, "victim"), "ab");
}

#[test]
fn disabled_inputs_and_wrong_kinds_reject_edits_and_composition() {
    let (mut app, inputs, _editor) = editor();
    let off = node(&app, "off");
    let plain = node(&app, "plain");

    let rejected = [
        app.insert_text_node(off, "x").map(|_| ()),
        app.backspace_node(off).map(|_| ()),
        app.delete_forward_node(off).map(|_| ()),
        app.set_caret_node(off, 1).map(|_| ()),
        app.set_selection_node(off, 0, 1).map(|_| ()),
        app.select_all_node(off).map(|_| ()),
        app.compose_start_node(off).map(|_| ()),
        app.compose_update_node(off, "x").map(|_| ()),
        app.compose_commit_node(off, "x").map(|_| ()),
    ];
    for result in rejected {
        match result {
            Err(DispatchError::Rejected { reason, .. }) => {
                assert_eq!(reason, "text input is disabled");
            }
            other => panic!("expected a disabled rejection, got {other:?}"),
        }
    }
    assert_eq!(
        app.compose_cancel_node(off),
        Err(DispatchError::Rejected {
            node: off,
            operation: NodeOperation::CompositionCancel,
            reason: "text input is not composing",
        }),
        "cancel does not reject a disabled input; it only needs a composition"
    );
    assert_eq!(value(&app, "off"), "off", "the value is untouched");
    assert_eq!(inputs.get(), 0, "no handler ran");

    assert_eq!(
        app.insert_text_node(plain, "x"),
        Err(DispatchError::WrongKind {
            node: plain,
            operation: NodeOperation::InsertText,
        })
    );
    assert_eq!(
        app.set_caret_node(plain, 0),
        Err(DispatchError::WrongKind {
            node: plain,
            operation: NodeOperation::SetCaret,
        })
    );
    assert_eq!(
        app.compose_start_node(plain),
        Err(DispatchError::WrongKind {
            node: plain,
            operation: NodeOperation::CompositionStart,
        })
    );
}

#[test]
fn label_helpers_keep_their_whole_value_replacement() {
    let (mut app, inputs, editor) = editor();
    app.set_caret_node(editor, 2).expect("caret");

    app.input("editor", "replaced").expect("label input");
    assert_eq!(value(&app, "editor"), "replaced");
    assert_eq!(
        edit(&app, "editor").0,
        8,
        "the label helper places the caret at the end"
    );
    assert_eq!(inputs.get(), 1);

    assert!(app.set_caret("editor", 2));
    assert_eq!(edit(&app, "editor"), (2, Some((2, 2)), None));
    assert_eq!(inputs.get(), 1, "set_caret dispatches no input");
    assert!(!app.set_caret("missing", 2));
}

#[test]
fn undo_and_redo_report_the_change_they_publish() {
    let (mut app, _inputs, editor) = editor();
    app.focus("editor").expect("focus the editor");
    app.set_caret_node(editor, 4).expect("caret at the end");
    app.type_text_node(editor, "X").expect("type");

    let undo = app.undo_node(editor).expect("undo the insertion");
    assert!(
        undo.changed(),
        "undo writes the previous value through one on:input"
    );
    assert!(
        undo.reveal().caret_changed(),
        "undo restores the pre-edit caret"
    );

    let empty = app.undo_node(editor).expect("undo without entries");
    assert!(!empty.changed(), "an empty undo stack is a silent no-op");
    assert!(!empty.reveal().needs_reveal());

    let redo = app.redo_node(editor).expect("redo the insertion");
    assert!(redo.changed(), "redo writes the committed value again");
    assert!(redo.reveal().caret_changed());
}

#[test]
fn a_no_op_edit_reports_no_change() {
    let (mut app, _inputs, editor) = editor();
    app.set_caret_node(editor, 0).expect("caret at the start");
    // 归约器无操作会在派发前返回；这条测试固定“被拒绝的归约不报告变化”，
    // 收尾提交的守卫由下面的 fault / panic / flush 用例覆盖。
    let report = app.backspace_node(editor).expect("start is a no-op");
    assert!(!report.changed(), "a rejected reducer is not a change");
    assert!(!report.reveal().needs_reveal());
}

#[test]
fn a_whole_value_replacement_reports_the_change_it_commits() {
    let (mut app, _inputs, _editor) = editor();
    app.focus("editor").expect("focus the editor");

    let report = app.input("editor", "replaced").expect("replace the value");
    assert!(
        report.changed(),
        "the replacement commits a new presentation revision"
    );
    assert_eq!(value(&app, "editor"), "replaced");
    assert!(
        report.reveal().caret_changed(),
        "the replacement moves the caret to the end"
    );
}

#[component]
fn FaultingInput() -> MountResult<MountPlan> {
    let draft = signal(String::from("ab"));
    let sink = signal(0_i32);
    let lazy = memo(move || {
        sink.set(1);
        1_i32
    });
    view! {
        <text-input
            aria:label="faulting"
            value={draft}
            on:input={move |_next: String| {
                let _ = lazy.get();
            }}
        />
    }
}

#[test]
fn an_input_turn_whose_flush_commits_nothing_reports_no_change() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <FaultingInput /> }).expect("mount");
    // 必须聚焦编辑器，reveal 探针才非空：失败的收尾留下未结算的本地替换与
    // caret，若错误地请求显露，caret/组合差异会在这里暴露。
    app.focus("faulting").expect("focus the input");
    let committed_edit = edit(&app, "faulting");

    let report = app
        .input("faulting", "ZZ")
        .expect("the pre-refresh fault is contained in the turn report");
    assert_eq!(
        report.errors(),
        [TurnError::Reactive(ReactiveError::Context {
            operation: "Signal::set",
            phase: Phase::Memo,
        })],
        "the handler's Memo fault is the turn's typed error"
    );
    assert!(
        !report.changed(),
        "a flush that stops before committing publishes no change"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "no reveal is requested for the uncommitted replacement"
    );
    // 未发布的本地替换已经回到 turn 前的帧；缓存的已提交快照也仍是旧帧。
    assert_eq!(value(&app, "faulting"), "ab");
    assert_eq!(
        edit(&app, "faulting"),
        committed_edit,
        "the cached committed snapshot keeps the pre-turn text frame"
    );
    assert_eq!(
        app.caret("faulting"),
        Some(0),
        "the uncommitted replacement is not left as the next baseline"
    );
}

#[test]
fn a_failed_finalize_does_not_leave_a_stale_baseline_for_the_next_input() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <FaultingInput /> }).expect("mount");
    app.focus("faulting").expect("focus the input");

    let failed = app.input("faulting", "ZZ").expect("contained fault");
    assert!(!failed.changed());
    assert_eq!(value(&app, "faulting"), "ab");
    assert_eq!(app.caret("faulting"), Some(0));

    // 第二个替换被绑定丢弃；提交帧与 turn 前完全一致。基线若读未发布的
    // "ZZ"，这里会谎报变化与 caret 显露。
    let report = app
        .input("faulting", "")
        .expect("the cached memo no longer faults");
    assert!(
        report.is_ok(),
        "the retried turn has no pending fault: {:?}",
        report.errors()
    );
    assert!(
        !report.changed(),
        "the discarded replacement restores the identical committed frame"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "an identical committed frame requests no reveal"
    );
    assert_eq!(value(&app, "faulting"), "ab");
    let (caret, selection, preedit) = edit(&app, "faulting");
    assert_eq!((caret, selection, preedit), (0, None, None));
}

#[test]
fn a_text_edit_whose_flush_commits_nothing_reports_no_change() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <FaultingInput /> }).expect("mount");
    let input = node(&app, "faulting");
    app.focus("faulting").expect("focus the input");
    app.set_caret_node(input, 2).expect("caret at the end");
    let committed_edit = edit(&app, "faulting");
    assert_eq!(
        committed_edit,
        (2, Some((2, 2)), None),
        "the set-caret turn committed the trailing caret"
    );

    let report = app
        .type_text_node(input, "X")
        .expect("the pre-refresh fault is contained in the turn report");
    assert_eq!(
        report.errors(),
        [TurnError::Reactive(ReactiveError::Context {
            operation: "Signal::set",
            phase: Phase::Memo,
        })],
        "the handler's Memo fault is the turn's typed error"
    );
    assert!(
        !report.changed(),
        "a flush that stops before committing publishes no change"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "no reveal is requested for the uncommitted edit"
    );
    // 未结算的本地编辑没有发布：缓存的已提交快照停在 turn 前；本地文本
    // 按既有语义保留（下一次外部替换仍按 ExternalReset 分类）。
    assert_eq!(value(&app, "faulting"), "ab");
    assert_eq!(
        edit(&app, "faulting"),
        committed_edit,
        "the cached committed snapshot keeps the pre-turn caret and text"
    );
    assert_eq!(
        app.caret("faulting"),
        Some(3),
        "the uncommitted local edit stays local instead of being published"
    );
}

#[component]
fn EditBranchBomb() -> MountResult<MountPlan> {
    Err(MountError::Component("edit flush boom"))
}

/// 非 panic 的编辑收尾：handler 提交编辑并打开失败分支。刷新先提交编辑帧，
/// 再在结构阶段报错；错误分支必须保留这次提交的 changed/reveal。
#[component]
fn CommittingEditFlushFailure() -> MountResult<MountPlan> {
    let value = signal(String::from("ab"));
    let open = signal(false);
    let when = memo(move || open.get());
    view! {
        <view>
            <text-input
                aria:label="editor"
                value={value}
                on:input={move |next: String| {
                    value.set(next);
                    open.set(true);
                }}
            />
            <Show when={when}><EditBranchBomb /></Show>
        </view>
    }
}

#[test]
fn a_text_edit_whose_finalize_commits_then_errors_reports_the_committed_change() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <CommittingEditFlushFailure /> })
        .expect("mount");
    let editor = node(&app, "editor");
    app.focus("editor").expect("focus the editor");
    app.set_caret_node(editor, 2).expect("caret at the end");

    let report = app
        .type_text_node(editor, "X")
        .expect("the factory error is contained in the report");
    assert_eq!(
        report.errors(),
        [TurnError::FactoryFailed(MountError::Component(
            "edit flush boom"
        ))]
    );
    assert!(
        report.changed(),
        "the edit committed before the factory error"
    );
    assert!(
        report.reveal().caret_changed(),
        "the committed edit carries the moved caret"
    );
    assert_eq!(value(&app, "editor"), "abX");
}

#[component]
fn PanicWriter() -> MountResult<MountPlan> {
    let value = signal(String::from("ab"));
    let count = signal(0_i32);
    let shown = memo(move || format!("count={}", count.get()));
    view! {
        <view>
            <text aria:label="count">{shown}</text>
            <text-input
                aria:label="panic-write"
                value={value}
                on:input={move |_next: String| -> () {
                    count.set(count.get() + 1);
                    panic!("input boom");
                }}
            />
        </view>
    }
}

#[test]
fn a_panicking_input_handler_that_wrote_first_reports_its_committed_write_via_type_text() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <PanicWriter /> }).expect("mount");
    let input = node(&app, "panic-write");
    app.focus("panic-write").expect("focus the input");
    app.set_caret_node(input, 2).expect("caret at the end");

    let report = app.type_text_node(input, "X").expect("contained panic");
    assert!(matches!(
        report.errors(),
        [TurnError::HandlerPanicked(panic)] if panic.message() == "input boom"
    ));
    assert!(
        report.changed(),
        "the counter write committed before the panic is a presentation change"
    );
    assert_eq!(
        app.presentation()
            .expect("snapshot")
            .find_label("count")
            .expect("count text")
            .text(),
        "count=1",
        "the committed frame carries the handler's visible write"
    );
    assert_eq!(
        value(&app, "panic-write"),
        "ab",
        "the aborted local edit leaves the editor at the committed value"
    );
}

#[test]
fn a_panicking_input_handler_that_wrote_first_reports_its_committed_write_via_input() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <PanicWriter /> }).expect("mount");

    let report = app.input("panic-write", "XYZ").expect("contained panic");
    assert!(matches!(
        report.errors(),
        [TurnError::HandlerPanicked(panic)] if panic.message() == "input boom"
    ));
    assert!(
        report.changed(),
        "the counter write committed before the panic is a presentation change"
    );
    assert_eq!(
        app.presentation()
            .expect("snapshot")
            .find_label("count")
            .expect("count text")
            .text(),
        "count=1"
    );
    assert_eq!(
        value(&app, "panic-write"),
        "ab",
        "the binding re-aligns the discarded replacement"
    );
}

/// 多跳 memo 链：`signal → memo → … → binding`。只有最后一跳直接服务
/// 已挂载绑定，中间跳必须在自己重算出不同值时传播。
fn chained_text(count: Signal<i32>, depth: u8) -> Memo<String> {
    let mut text = memo(move || count.get().to_string());
    for _ in 1..depth {
        let previous = text;
        text = memo(move || previous.get());
    }
    text
}

#[component]
fn PanicChainWriter(depth: u8) -> MountResult<MountPlan> {
    let value = signal(String::from("ab"));
    let count = signal(0_i32);
    let shown = chained_text(count, depth);
    view! {
        <view>
            <text aria:label="count">{shown}</text>
            <text-input
                aria:label="panic-chain"
                value={value}
                on:input={move |_next: String| -> () {
                    count.set(count.get() + 1);
                    panic!("chain boom");
                }}
            />
        </view>
    }
}

#[test]
fn a_panicking_text_edit_write_through_memo_hops_reports_changed() {
    for depth in [2_u8, 3] {
        let mut app = Runtime::with_clock(FakeClock::new());
        app.mount({ move || view! { <PanicChainWriter depth={depth} /> } })
            .expect("mount");
        let input = node(&app, "panic-chain");
        app.focus("panic-chain").expect("focus the input");
        app.set_caret_node(input, 2).expect("caret at the end");

        let report = app.type_text_node(input, "X").expect("contained panic");
        assert!(matches!(
            report.errors(),
            [TurnError::HandlerPanicked(panic)] if panic.message() == "chain boom"
        ));
        assert!(
            report.changed(),
            "the handler write propagated through {depth} memo hops"
        );
        assert_eq!(
            app.presentation()
                .expect("snapshot")
                .find_label("count")
                .expect("count")
                .text(),
            "1",
            "the committed frame carries the {depth}-hop write"
        );
        assert_eq!(value(&app, "panic-chain"), "ab");
    }
}

#[test]
fn a_panicking_input_write_through_memo_hops_reports_changed() {
    for depth in [2_u8, 3] {
        let mut app = Runtime::with_clock(FakeClock::new());
        app.mount({ move || view! { <PanicChainWriter depth={depth} /> } })
            .expect("mount");
        let input = node(&app, "panic-chain");
        app.focus("panic-chain").expect("focus the input");
        app.set_caret_node(input, 2).expect("caret at the end");

        let report = app.input("panic-chain", "XYZ").expect("contained panic");
        assert!(matches!(
            report.errors(),
            [TurnError::HandlerPanicked(panic)] if panic.message() == "chain boom"
        ));
        assert!(
            report.changed(),
            "the handler write propagated through {depth} memo hops"
        );
        assert_eq!(
            app.presentation()
                .expect("snapshot")
                .find_label("count")
                .expect("count")
                .text(),
            "1"
        );
        assert_eq!(value(&app, "panic-chain"), "ab");
    }
}

#[component]
fn UnboundPanic() -> MountResult<MountPlan> {
    view! {
        <text-input
            aria:label="unbound-panic"
            on:input={move |_next: String| -> () { panic!("unbound boom") }}
        />
    }
}

#[test]
fn an_unbound_text_edit_panic_publishes_the_typed_text_and_reports_it() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <UnboundPanic /> }).expect("mount");
    let input = node(&app, "unbound-panic");
    app.focus("unbound-panic").expect("focus the input");

    let report = app.type_text_node(input, "X").expect("contained panic");
    assert!(matches!(
        report.errors(),
        [TurnError::HandlerPanicked(panic)] if panic.message() == "unbound boom"
    ));
    assert!(
        report.changed(),
        "without a value binding the typed text is the committed frame"
    );
    assert!(
        report.reveal().caret_changed(),
        "the committed caret follows the typed text"
    );
    assert_eq!(value(&app, "unbound-panic"), "X");
    assert_eq!(app.caret("unbound-panic"), Some(1));
    assert_eq!(edit(&app, "unbound-panic").0, 1);
}

#[test]
fn a_controlled_panic_edit_rolls_back_the_caret_it_never_committed() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <SilentPanic /> }).expect("mount");
    let input = node(&app, "silent-panic");
    app.focus("silent-panic").expect("focus the input");
    assert_eq!(edit(&app, "silent-panic").0, 0);

    let report = app.type_text_node(input, "X").expect("contained panic");
    assert!(
        !report.changed(),
        "the value binding restores the committed text and the pre-edit caret"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "a full rollback requests no reveal"
    );
    assert_eq!(value(&app, "silent-panic"), "ab");
    assert_eq!(app.caret("silent-panic"), Some(0));
    assert_eq!(edit(&app, "silent-panic").0, 0);
}

#[component]
fn SilentPanic() -> MountResult<MountPlan> {
    let value = signal(String::from("ab"));
    view! {
        <text-input
            aria:label="silent-panic"
            value={value}
            on:input={move |_next: String| -> () { panic!("silent boom") }}
        />
    }
}

#[test]
fn a_handler_panic_without_a_committed_write_reports_no_change() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <SilentPanic /> }).expect("mount");
    let input = node(&app, "silent-panic");
    app.focus("silent-panic").expect("focus the input");
    app.set_caret_node(input, 2).expect("caret at the end");

    let report = app.type_text_node(input, "X").expect("contained panic");
    assert!(matches!(
        report.errors(),
        [TurnError::HandlerPanicked(panic)] if panic.message() == "silent boom"
    ));
    assert!(
        !report.changed(),
        "the aborted edit restores the committed value; only commits count"
    );
    // 放弃的派发在收尾里已经结算回已提交值，收尾之后的 reveal 探针与
    // turn 前相同；这里只能固定已提交状态，不能从探针再区分“错误地请求
    // 显露”。可观察的 reveal 断言放在 flush 未结算的失败路径里。
    assert_eq!(value(&app, "silent-panic"), "ab");
    assert_eq!(app.caret("silent-panic"), Some(2));
}

#[component]
fn IgnoringControlledInput() -> MountResult<MountPlan> {
    let value = signal(String::from("ab"));
    view! {
        <text-input
            aria:label="controlled"
            value={value}
            on:input={move |_next: String| {}}
        />
    }
}

#[component]
fn AcceptingControlledInput() -> MountResult<MountPlan> {
    let value = signal(String::from("ab"));
    view! {
        <text-input
            aria:label="accepted"
            value={value}
            on:input={move |next: String| value.set(next)}
        />
    }
}

#[component]
fn UnboundInput() -> MountResult<MountPlan> {
    view! {
        <text-input aria:label="unbound" on:input={move |_next: String| {}} />
    }
}

#[test]
fn a_controlled_input_replacement_that_the_binding_discards_reports_its_caret() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <IgnoringControlledInput /> })
        .expect("mount");
    app.focus("controlled").expect("focus the input");
    assert_eq!(edit(&app, "controlled").0, 0, "the fresh caret starts at 0");

    let report = app
        .input("controlled", "XYZ")
        .expect("the ignoring handler accepts the turn");
    assert!(
        report.changed(),
        "the binding discards the text but the committed frame carries the clamped trailing caret"
    );
    assert!(
        report.reveal().caret_changed(),
        "the committed caret movement is revealed"
    );
    assert_eq!(value(&app, "controlled"), "ab");
    assert_eq!(
        edit(&app, "controlled").0,
        2,
        "the committed frame keeps the replacement's caret clamped to the committed text"
    );
}

#[test]
fn a_discarded_replacement_with_an_identical_committed_frame_reports_no_change() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <IgnoringControlledInput /> })
        .expect("mount");
    app.focus("controlled").expect("focus the input");
    let input = node(&app, "controlled");
    app.set_caret_node(input, 2).expect("caret at the end");

    let report = app
        .input("controlled", "XYZ")
        .expect("the ignoring handler accepts the turn");
    assert!(
        !report.changed(),
        "the binding discards the replacement and the committed frame is identical"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "an identical committed frame requests no reveal"
    );
    assert_eq!(value(&app, "controlled"), "ab");
    assert_eq!(edit(&app, "controlled").0, 2);
}

#[test]
fn a_silent_panic_input_replacement_that_the_binding_discards_reports_no_change() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <SilentPanic /> }).expect("mount");
    app.focus("silent-panic").expect("focus the input");
    let input = node(&app, "silent-panic");
    app.set_caret_node(input, 2).expect("caret at the end");

    let report = app.input("silent-panic", "XYZ").expect("contained panic");
    assert!(matches!(
        report.errors(),
        [TurnError::HandlerPanicked(panic)] if panic.message() == "silent boom"
    ));
    assert!(
        !report.changed(),
        "the panic writes nothing and the committed frame keeps the text and caret"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "the committed frame is identical, so nothing is revealed"
    );
    assert_eq!(value(&app, "silent-panic"), "ab");
    assert_eq!(edit(&app, "silent-panic").0, 2);
}

#[test]
fn a_controlled_input_replacement_that_the_binding_accepts_reports_the_change() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <AcceptingControlledInput /> })
        .expect("mount");
    app.focus("accepted").expect("focus the input");

    let report = app.input("accepted", "XYZ").expect("accepted replacement");
    assert!(
        report.changed(),
        "the handler commits the replacement through the value binding"
    );
    assert!(
        report.reveal().caret_changed(),
        "the committed frame carries the replacement and its trailing caret"
    );
    assert_eq!(value(&app, "accepted"), "XYZ");
}

#[test]
fn an_unbound_input_replacement_reports_the_change() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <UnboundInput /> }).expect("mount");
    app.focus("unbound").expect("focus the input");

    let report = app.input("unbound", "XYZ").expect("external replacement");
    assert!(
        report.changed(),
        "without a binding the replacement itself is the committed frame"
    );
    assert_eq!(value(&app, "unbound"), "XYZ");
}

#[test]
fn an_equal_value_input_replacement_moves_the_caret_and_reports_it() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <IgnoringControlledInput /> })
        .expect("mount");
    app.focus("controlled").expect("focus the input");
    assert_eq!(edit(&app, "controlled").0, 0);

    let report = app
        .input("controlled", "ab")
        .expect("an equal replacement is accepted");
    assert!(
        report.changed(),
        "the equal replacement commits a new caret at the end of the text"
    );
    assert!(
        report.reveal().caret_changed(),
        "the committed caret placement is revealed"
    );
    assert_eq!(value(&app, "controlled"), "ab");
    assert_eq!(edit(&app, "controlled").0, 2);
}

#[test]
fn an_equal_value_input_replacement_at_the_end_reports_no_change() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <IgnoringControlledInput /> })
        .expect("mount");
    app.focus("controlled").expect("focus the input");
    let input = node(&app, "controlled");
    app.set_caret_node(input, 2).expect("caret at the end");

    let report = app
        .input("controlled", "ab")
        .expect("an equal replacement is accepted");
    assert!(
        !report.changed(),
        "replacing the text with the same value leaves the committed frame identical"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "an identical committed frame requests no reveal"
    );
    assert_eq!(value(&app, "controlled"), "ab");
    assert_eq!(edit(&app, "controlled").0, 2);
}

#[component]
fn ExplodingBranch() -> MountResult<MountPlan> {
    Err(MountError::Component("undo flush boom"))
}

#[component]
fn UndoFlushFailure() -> MountResult<MountPlan> {
    let value = signal(String::from("a"));
    let open = signal(false);
    let when = memo(move || open.get());
    let shown = memo(move || value.get());
    view! {
        <view>
            <text aria:label="draft">{shown}</text>
            <text-input
                aria:label="editor"
                value={value}
                on:input={move |next: String| {
                    let undo_target = next == "a";
                    value.set(next);
                    if undo_target {
                        open.set(true);
                    }
                }}
            />
            <Show when={when}><ExplodingBranch /></Show>
        </view>
    }
}

#[test]
fn undo_and_redo_follow_the_committed_revision_when_the_flush_fails() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <UndoFlushFailure /> }).expect("mount");
    let editor = node(&app, "editor");
    app.focus("editor").expect("focus the editor");
    app.set_caret_node(editor, 1).expect("caret at the end");
    app.type_text_node(editor, "X")
        .expect("type the accepted edit");
    assert_eq!(value(&app, "editor"), "aX");

    let undo = app
        .undo_node(editor)
        .expect("the failing flush is contained in the undo report");
    assert_eq!(
        undo.errors(),
        [TurnError::FactoryFailed(MountError::Component(
            "undo flush boom"
        ))],
        "the opened Show branch is the undo turn's typed error"
    );
    assert!(
        undo.changed(),
        "the undo value was committed before the flush reported the factory error"
    );
    assert_eq!(value(&app, "editor"), "a");

    let redo = app
        .redo_node(editor)
        .expect("the still-broken flush is contained in the redo report");
    assert_eq!(
        redo.errors(),
        [TurnError::FactoryFailed(MountError::Component(
            "undo flush boom"
        ))],
        "the retried branch stays the redo turn's typed error"
    );
    assert!(
        redo.changed(),
        "the redo commit is reported even though the retried flush fails again"
    );
    assert_eq!(value(&app, "editor"), "aX");
}

/// 受控输入的 handler 把编辑写回旧值：收尾提交一次 revision，但完整帧
/// （值、caret、selection）与 turn 前相同。
#[component]
fn WriteBackInput() -> MountResult<MountPlan> {
    let value = signal(String::from("ab"));
    view! {
        <text-input
            aria:label="write-back"
            value={value}
            on:input={move |_next: String| value.set(String::from("ab"))}
        />
    }
}

#[test]
fn a_write_back_edit_with_an_identical_committed_frame_reports_no_change() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <WriteBackInput /> }).expect("mount");
    let input = node(&app, "write-back");
    app.focus("write-back").expect("focus the input");
    app.set_caret_node(input, 2).expect("caret at the end");
    let committed = edit(&app, "write-back");
    assert_eq!(committed, (2, Some((2, 2)), None));

    let report = app
        .type_text_node(input, "X")
        .expect("the write-back edit is accepted");
    assert!(
        report.is_ok(),
        "the handler accepts the turn: {:?}",
        report.errors()
    );
    assert!(
        !report.changed(),
        "the binding writes the old value back and the committed frame is identical"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "an identical committed frame requests no reveal"
    );
    assert_eq!(value(&app, "write-back"), "ab");
    let (caret, selection, preedit) = edit(&app, "write-back");
    assert_eq!((caret, preedit), (2, None));
    // 折叠选择的 `Some((c, c))` 与 `None` 是同一呈现位置。
    assert!(selection.is_none() || selection == Some((2, 2)));
    assert_eq!(app.caret("write-back"), Some(2));
}

#[test]
fn an_empty_click_after_a_failed_input_replacement_reports_no_change() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <FaultingInput /> }).expect("mount");
    app.focus("faulting").expect("focus the input");
    let input = node(&app, "faulting");

    let failed = app.input("faulting", "ZZ").expect("contained fault");
    assert!(!failed.changed());
    assert_eq!(value(&app, "faulting"), "ab");

    // 失败的替换已经回到已提交帧：树级脏标记也必须回滚。已提交影子相同
    // 使等值提交不谎报 changed，但会推进 revision；空的 click 必须连
    // revision 都不推进。
    let revision = app.presentation_revision();
    let report = app
        .dispatch_intent(Intent::click(input))
        .expect("an empty click");
    assert!(
        !report.changed(),
        "an empty click after a failed replacement commits no identical frame"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "the empty click requests no reveal"
    );
    assert_eq!(
        app.presentation_revision(),
        revision,
        "an empty click after a failed replacement commits no identical revision"
    );
    assert_eq!(value(&app, "faulting"), "ab");
    assert_eq!(app.caret("faulting"), Some(0));
}

/// 受控输入的 `on:input` 先读取一个在 Memo 阶段写信号的故障 memo，再
/// panic：派发被放弃、本地编辑恢复到 turn 前帧，收尾在刷新之前停住。
///
/// 后续的空 click 用 `presentation_revision` 固定“失败的 turn 没有提交脏
/// 树”。这依赖 Memo 故障让收尾停在刷新之前；若只保留 panic，收尾仍会
/// 跑完值阶段并提交这棵树，revision 断言就不再固定恢复路径。
#[component]
fn PanicFaultInput(armed: Rc<Cell<bool>>) -> MountResult<MountPlan> {
    let draft = signal(String::from("ab"));
    let sink = signal(0_i32);
    let lazy = memo(move || {
        sink.set(1);
        1_i32
    });
    view! {
        <text-input
            aria:label="panic-fault"
            value={draft}
            on:input={move |_next: String| {
                if armed.get() {
                    let _ = lazy.get();
                    panic!("edit boom");
                }
                draft.set(String::from("ab"));
            }}
        />
    }
}

#[test]
fn an_empty_click_after_a_failed_panicking_edit_reports_no_change() {
    let armed = Rc::new(Cell::new(true));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let armed = armed.clone();
        move || view! { <PanicFaultInput armed={armed.clone()} /> }
    })
    .expect("mount");
    app.focus("panic-fault").expect("focus the input");
    let input = node(&app, "panic-fault");

    let report = app
        .type_text_node(input, "X")
        .expect("the panic and fault are contained");
    assert!(
        report
            .errors()
            .iter()
            .any(|error| matches!(error, TurnError::HandlerPanicked(_))),
        "the handler panic is reported: {:?}",
        report.errors()
    );
    assert!(
        !report.changed(),
        "the aborted edit never published a frame"
    );
    assert_eq!(value(&app, "panic-fault"), "ab");

    armed.set(false);
    let revision = app.presentation_revision();
    let report = app
        .dispatch_intent(Intent::click(input))
        .expect("an empty click");
    assert!(
        !report.changed(),
        "an empty click after a failed panicking edit commits no identical frame"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "the empty click requests no reveal"
    );
    assert_eq!(
        app.presentation_revision(),
        revision,
        "an empty click after a failed panicking edit commits no identical revision"
    );
}

/// 同树的兄弟输入保留了一次未发布的文本编辑；受控输入的 handler 把本次
/// 编辑写回旧值，本元素的完整帧与 turn 前相同。收尾 flush 在同一个提交
/// 里发布兄弟输入的保留帧：changed 与已提交的 caret 显露都必须报告它，
/// 而不是只比较被编辑元素的本地帧。
#[component]
fn KeptSiblingEdit(armed: Rc<Cell<bool>>) -> MountResult<MountPlan> {
    let sink = signal(0_i32);
    let lazy = memo(move || {
        sink.set(1);
        1_i32
    });
    let controlled = signal(String::from("ab"));
    view! {
        <view>
            <text-input
                aria:label="kept-sibling"
                on:input={move |_next: String| {
                    if armed.get() {
                        let _ = lazy.get();
                    }
                }}
            />
            <text-input
                aria:label="write-back-sibling"
                value={controlled}
                on:input={move |_next: String| controlled.set(String::from("ab"))}
            />
        </view>
    }
}

#[test]
fn a_write_back_edit_reports_a_kept_sibling_text_frame() {
    let armed = Rc::new(Cell::new(false));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let armed = armed.clone();
        move || view! { <KeptSiblingEdit armed={armed.clone()} /> }
    })
    .expect("mount");
    let kept = node(&app, "kept-sibling");
    let write_back = node(&app, "write-back-sibling");
    app.focus("kept-sibling").expect("focus the kept input");
    app.type_text_node(kept, "ab").expect("type the base text");
    assert_eq!(app.caret("kept-sibling"), Some(2));
    // 把受控输入的 caret 放到末尾：写回时值、caret 与 selection 都回到
    // turn 前，本元素的已提交帧完全相同。
    app.set_caret_node(write_back, 2).expect("caret at the end");
    // 在失败的编辑之前固定已提交快照；失败的 turn 不推进 revision。
    assert_eq!(value(&app, "kept-sibling"), "ab");
    assert_eq!(value(&app, "write-back-sibling"), "ab");

    armed.set(true);
    let failed = app
        .type_text_node(kept, "X")
        .expect("the pre-refresh fault is contained");
    assert!(!failed.changed(), "the failed edit publishes no frame");
    assert_eq!(
        value(&app, "kept-sibling"),
        "ab",
        "the committed frame keeps the pre-turn text"
    );
    assert_eq!(app.caret("kept-sibling"), Some(3));

    // 宿主在受控输入上键入：本地 abX 被 handler 写回 ab，绑定在收尾里
    // 把编辑器对齐回 turn 前帧；同一 flush 发布 kept-sibling 的保留帧。
    armed.set(false);
    let report = app
        .type_text_node(write_back, "X")
        .expect("the write-back edit is accepted");
    assert!(
        report.is_ok(),
        "the write-back turn reports no error: {:?}",
        report.errors()
    );
    assert!(
        report.changed(),
        "the flush publishes the kept sibling frame even though this element's frame is identical"
    );
    assert!(
        report.reveal().caret_changed(),
        "the focused sibling's committed caret moved from 2 to 3"
    );
    assert_eq!(value(&app, "write-back-sibling"), "ab");
    assert_eq!(edit(&app, "write-back-sibling").0, 2);
    assert_eq!(value(&app, "kept-sibling"), "abX");
}

/// 受控输入让绑定丢弃编辑；上一次失败的编辑留下了未发布的本地文本与
/// caret。下一次编辑的收尾把本地帧对齐回绑定，已提交帧与 turn 前相同：
/// 不能用派发前的本地快照比较。
#[component]
fn KeptDiscardEditor(mode: Rc<Cell<u8>>) -> MountResult<MountPlan> {
    let sink = signal(0_i32);
    let lazy = memo(move || {
        sink.set(1);
        1_i32
    });
    let controlled = signal(String::from("ab"));
    view! {
        <view>
            <text-input
                aria:label="discard-editor"
                value={controlled}
                on:input={move |next: String| match mode.get() {
                    1 => {
                        let _ = lazy.get();
                    }
                    // 写回旧值：等值写入让收尾把这次编辑结算回已提交帧。
                    2 => controlled.set(String::from("ab")),
                    _ => controlled.set(next),
                }}
            />
        </view>
    }
}

/// 建立已提交的 `ab`/caret 2，再制造一次保留在本地、从未发布的 `abX`/
/// caret 3（收尾在值阶段之前读到 Memo 故障）。
fn kept_discard_editor() -> (Runtime, Rc<Cell<u8>>, NodeId) {
    let mode = Rc::new(Cell::new(0_u8));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let mode = mode.clone();
        move || view! { <KeptDiscardEditor mode={mode.clone()} /> }
    })
    .expect("mount");
    let input = node(&app, "discard-editor");
    app.focus("discard-editor").expect("focus the editor");
    app.set_caret_node(input, 2).expect("caret at the end");
    assert_eq!(value(&app, "discard-editor"), "ab");
    assert_eq!(edit(&app, "discard-editor").0, 2);

    mode.set(1);
    let failed = app
        .type_text_node(input, "X")
        .expect("the pre-refresh fault is contained");
    assert!(!failed.changed(), "the failed edit publishes no frame");
    assert!(
        !failed.reveal().needs_reveal(),
        "the unpublished edit requests no reveal"
    );
    assert_eq!(
        app.caret("discard-editor"),
        Some(3),
        "the failed edit keeps the local caret"
    );
    assert_eq!(
        value(&app, "discard-editor"),
        "ab",
        "the committed frame keeps the pre-turn text"
    );
    assert_eq!(edit(&app, "discard-editor").0, 2);
    (app, mode, input)
}

#[test]
fn a_text_edit_that_discards_a_kept_frame_reports_no_change() {
    let (mut app, mode, input) = kept_discard_editor();

    // 绑定丢弃这次编辑：本地文本与 caret 在收尾里对齐回已提交帧。
    mode.set(2);
    let revision = app.presentation_revision();
    let report = app
        .type_text_node(input, "Y")
        .expect("the discarded edit is accepted");
    assert_ne!(
        app.presentation_revision(),
        revision,
        "the finalize commits the realigned tree"
    );
    assert!(
        !report.changed(),
        "the discarded edit commits an identical frame"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "the discarded edit requests no caret reveal"
    );
    assert_eq!(
        app.caret("discard-editor"),
        Some(2),
        "the binding clamps the local caret"
    );
    assert_eq!(value(&app, "discard-editor"), "ab");
    assert_eq!(edit(&app, "discard-editor"), (2, None, None));
}

#[test]
fn an_input_replacement_that_discards_a_kept_frame_reports_no_change() {
    let (mut app, mode, _input) = kept_discard_editor();

    // 整体替换同样被绑定丢弃：已提交帧与 turn 前相同。
    mode.set(2);
    let revision = app.presentation_revision();
    let report = app
        .input("discard-editor", "ZZ")
        .expect("the discarded replacement is accepted");
    assert_ne!(
        app.presentation_revision(),
        revision,
        "the finalize commits the realigned tree"
    );
    assert!(
        !report.changed(),
        "the discarded replacement commits an identical frame"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "the discarded replacement requests no reveal"
    );
    assert_eq!(app.caret("discard-editor"), Some(2));
    assert_eq!(value(&app, "discard-editor"), "ab");
    assert_eq!(edit(&app, "discard-editor"), (2, None, None));
}
