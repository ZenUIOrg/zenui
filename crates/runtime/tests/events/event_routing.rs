//! Event routing: disabled subtrees, checkbox defaults, turn-change reporting,
//! and duplicate handler rejection.
//!
//! These are the runtime-side halves. The native host click path is
//! covered by `crates/windows/src/host.rs` tests.

#![allow(unused_braces)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use zenui_macro::{component, view};
use zenui_runtime::prelude::*;

#[component]
fn Guarded(clicks: Rc<Cell<u32>>, changes: Rc<Cell<u32>>) -> MountResult<MountPlan> {
    let locked = signal(false);
    let group_disabled = memo(move || locked.get());
    let delete_clicks = clicks.clone();
    let check_changes = changes.clone();
    view! {
        <view>
            <view aria:label="lock" on:click={move || locked.set(!locked.get())}>"Lock"</view>
            <button aria:label="before" on:click={move || {}}>"Before"</button>
            <view aria:label="group" disabled={group_disabled}>
                <button
                    aria:label="delete"
                    on:click={move || delete_clicks.set(delete_clicks.get() + 1)}
                >"Delete"</button>
                <checkbox
                    aria:label="check"
                    on:change={move |_next: bool| check_changes.set(check_changes.get() + 1)}
                />
            </view>
            <button aria:label="after" on:click={move || {}}>"After"</button>
        </view>
    }
}

fn guarded() -> (Runtime, Rc<Cell<u32>>, Rc<Cell<u32>>) {
    let clicks = Rc::new(Cell::new(0));
    let changes = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let clicks = clicks.clone();
        let changes = changes.clone();
        move || view! { <Guarded clicks={clicks} changes={changes} /> }
    })
    .expect("mount the guarded tree");
    (app, clicks, changes)
}

fn node(app: &Runtime, label: &str) -> NodeId {
    app.presentation()
        .expect("snapshot")
        .find_label(label)
        .expect("element by label")
        .id()
}

#[test]
fn a_disabled_ancestor_blocks_click_change_focus_and_tab() {
    let (mut app, clicks, changes) = guarded();
    let delete = node(&app, "delete");
    let check = node(&app, "check");

    app.click_label("lock").expect("lock the group");

    let report = app.activate_node(delete).expect("routed activate");
    assert!(!report.changed(), "a disabled target is a no-op");
    assert_eq!(clicks.get(), 0, "the child button never runs");
    let report = app.click_node(delete).expect("direct click");
    assert!(!report.changed());
    assert_eq!(clicks.get(), 0, "direct click is blocked too");
    let report = app.click_label("delete").expect("label click");
    assert!(!report.changed());
    assert_eq!(clicks.get(), 0, "label dispatch shares the same rule");

    let report = app.change_node(check, true).expect("change on a child");
    assert!(!report.changed());
    assert_eq!(changes.get(), 0, "the child checkbox never changes");
    assert_eq!(app.checked("check"), Some(false));

    assert!(
        app.focus("delete").is_err(),
        "focus cannot enter a disabled subtree"
    );
    assert!(
        app.focus("check").is_err(),
        "Tab/focus candidates skip disabled descendants"
    );

    app.focus("before").expect("focus before the group");
    app.focus_next().expect("tab forward");
    assert_eq!(
        app.focused().and_then(|info| info.label),
        Some(String::from("after")),
        "Tab skips both disabled descendants"
    );
    app.focus_previous().expect("tab backward");
    assert_eq!(
        app.focused().and_then(|info| info.label),
        Some(String::from("before")),
        "Shift+Tab skips them in the other direction"
    );
}

#[component]
fn Checkboxes(changes: Rc<Cell<u32>>) -> MountResult<MountPlan> {
    view! {
        <checkbox
            aria:label="box"
            on:change={move |_next: bool| changes.set(changes.get() + 1)}
        />
    }
}

#[test]
fn enter_and_space_both_toggle_a_focused_checkbox() {
    let changes = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let changes = changes.clone();
        move || view! { <Checkboxes changes={changes} /> }
    })
    .expect("mount");
    let box_id = node(&app, "box");
    app.focus("box").expect("focus the checkbox");

    app.dispatch_intent(Intent::keydown(box_id, Key::Enter, Modifiers::default()))
        .expect("Enter on the checkbox");
    assert_eq!(app.checked("box"), Some(true));
    assert_eq!(changes.get(), 1, "Enter runs on:change once");

    app.dispatch_intent(Intent::keydown(box_id, Key::Space, Modifiers::default()))
        .expect("Space on the checkbox");
    assert_eq!(app.checked("box"), Some(false));
    assert_eq!(changes.get(), 2, "Space runs on:change once");
}

#[component]
fn PanickingChange() -> MountResult<MountPlan> {
    view! {
        <checkbox
            aria:label="boom"
            on:change={move |_next: bool| -> () { panic!("change boom") }}
        />
    }
}

#[test]
fn a_panicking_change_handler_does_not_apply_the_proposed_value() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <PanickingChange /> }).expect("mount");
    let box_id = node(&app, "boom");

    let report = app
        .change_node(box_id, true)
        .expect("the handler panic is contained in the report");
    assert!(matches!(
        report.errors(),
        [TurnError::HandlerPanicked(panic)] if panic.message() == "change boom"
    ));
    assert_eq!(
        app.checked("boom"),
        Some(false),
        "the proposed toggle is not applied when the handler fails"
    );
}

#[component]
fn RejectingChange() -> MountResult<MountPlan> {
    view! {
        <checkbox
            aria:label="reject"
            on:change={move |_next: bool| {
                HandlerOutcome::Err(HandlerError::new("rejected"))
            }}
        />
    }
}

#[test]
fn a_rejected_change_handler_leaves_the_checkbox_unchecked() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <RejectingChange /> }).expect("mount");
    let box_id = node(&app, "reject");

    let report = app.change_node(box_id, true).expect("contained error");
    assert!(matches!(
        report.errors(),
        [TurnError::HandlerFailed(error)] if error.message() == "rejected"
    ));
    assert_eq!(app.checked("reject"), Some(false));
    assert!(!report.changed());
}

#[component]
fn ChangeOnlyWriter() -> MountResult<MountPlan> {
    let status = signal(String::from("idle"));
    let shown = memo(move || status.get());
    view! {
        <view>
            <text aria:label="status">{shown}</text>
            <checkbox
                aria:label="gate"
                on:change={move |event: &mut ChangeEvent| {
                    status.set(String::from("changed"));
                    event.consume();
                }}
            />
        </view>
    }
}

#[test]
fn a_change_handler_write_without_the_default_reports_changed() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <ChangeOnlyWriter /> }).expect("mount");
    let gate = node(&app, "gate");

    let report = app.change_node(gate, true).expect("contained change");
    assert!(report.outcome().consumed());
    assert!(
        report.changed(),
        "a visible handler write is a presentation change even without the toggle"
    );
    assert_eq!(app.texts(), [String::from("changed")]);
    assert_eq!(
        app.checked("gate"),
        Some(false),
        "consume skips the local toggle"
    );
}

#[test]
fn a_change_to_the_current_value_reports_no_change() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <checkbox aria:label="bare" /> })
        .expect("mount");
    let bare = node(&app, "bare");

    let report = app
        .change_node(bare, false)
        .expect("propose the current value");
    assert!(
        !report.changed(),
        "a default that proposes the current value changes nothing"
    );
    assert!(!report.reveal().needs_reveal());
    assert_eq!(app.checked("bare"), Some(false));
}

/// 受控复选框的 on:change 只写一个可见状态，既不消费事件也不接受切换：
/// 默认切换随后被 `checked` 绑定对齐回原值。本地默认的临时脏标记不能
/// 掩盖处理器的可见写入。
#[component]
fn NonConsumingChangeWriter() -> MountResult<MountPlan> {
    let status = signal(String::from("idle"));
    let shown = memo(move || status.get());
    let checked = signal(false);
    view! {
        <view>
            <text aria:label="status">{shown}</text>
            <checkbox
                aria:label="gate"
                checked={checked}
                on:change={move |_next: bool| {
                    status.set(String::from("changed"));
                }}
            />
        </view>
    }
}

#[test]
fn a_non_consuming_handler_write_on_a_controlled_checkbox_reports_changed() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <NonConsumingChangeWriter /> })
        .expect("mount");
    let gate = node(&app, "gate");

    let report = app.change_node(gate, true).expect("contained change");
    assert!(!report.outcome().consumed(), "the handler keeps the event");
    assert!(
        report.changed(),
        "the handler's visible write is a presentation change even though the controlled binding re-aligns the toggle"
    );
    assert_eq!(app.texts(), [String::from("changed")]);
    assert_eq!(
        app.checked("gate"),
        Some(false),
        "the checked binding remains authoritative"
    );
}

#[test]
fn a_click_route_change_with_a_non_consuming_handler_write_reports_changed() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <NonConsumingChangeWriter /> })
        .expect("mount");

    let report = app.click_label("gate").expect("click the checkbox");
    assert!(
        report.changed(),
        "the click route reports the handler's visible write even though the toggle re-aligns"
    );
    assert_eq!(app.texts(), [String::from("changed")]);
    assert_eq!(app.checked("gate"), Some(false));
}

/// 受控复选框的 `on:click` 写入可见状态，随后节点默认在自己的 change turn
/// 里提交这次写入并把本地切换对齐回绑定值。外层 click 收尾看不到 revision
/// 差，changed 仍必须报告这次已提交的写入。
#[component]
fn ClickStatusWriter() -> MountResult<MountPlan> {
    let count = signal(0_i32);
    let shown = memo(move || format!("count={}", count.get()));
    let checked = signal(false);
    view! {
        <view>
            <text aria:label="status">{shown}</text>
            <checkbox
                aria:label="gate"
                checked={checked}
                on:click={move || count.set(count.get() + 1)}
            />
        </view>
    }
}

#[test]
fn a_click_handler_write_committed_by_the_checkbox_default_reports_changed() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <ClickStatusWriter /> })
        .expect("mount");

    let report = app.click_label("gate").expect("click the checkbox");
    assert!(
        report.changed(),
        "the nested change turn committed the click handler's visible write"
    );
    assert_eq!(app.texts(), [String::from("count=1")]);
    assert_eq!(
        app.checked("gate"),
        Some(false),
        "the checked binding remains authoritative"
    );

    // 直接 click 原语执行同一节点默认，也必须报告这次提交。
    let gate = node(&app, "gate");
    let report = app.click_node(gate).expect("direct click");
    assert!(
        report.changed(),
        "the direct click primitive reports the nested commit too"
    );
    assert_eq!(app.texts(), [String::from("count=2")]);
}

/// 多跳 memo 链：`signal → memo → … → binding`。只有最后一跳直接服务
/// 已挂载绑定；中间跳必须在自己重算出不同值时传播，写入证据也要跟到
/// 收尾 flush 之后才能看见它们。
fn chained_count_text(count: Signal<i32>, depth: u8) -> Memo<String> {
    let mut text = memo(move || count.get().to_string());
    for _ in 1..depth {
        let previous = text;
        text = memo(move || previous.get());
    }
    text
}

#[component]
fn ChainedChangeWriter(depth: u8) -> MountResult<MountPlan> {
    let count = signal(0_i32);
    let shown = chained_count_text(count, depth);
    let checked = signal(false);
    view! {
        <view>
            <text aria:label="status">{shown}</text>
            <checkbox
                aria:label="gate"
                checked={checked}
                on:change={move |_next: bool| count.set(count.get() + 1)}
            />
        </view>
    }
}

#[test]
fn a_change_handler_write_through_two_and_three_memo_hops_reports_changed() {
    for depth in [2_u8, 3] {
        let mut app = Runtime::with_clock(FakeClock::new());
        app.mount({ move || view! { <ChainedChangeWriter depth={depth} /> } })
            .expect("mount");
        let gate = node(&app, "gate");

        let report = app.change_node(gate, true).expect("contained change");
        assert!(
            report.changed(),
            "the handler write propagated through {depth} memo hops"
        );
        assert_eq!(app.texts(), [String::from("1")]);
        assert_eq!(app.checked("gate"), Some(false));
    }
}

#[component]
fn ChainedClickWriter(depth: u8) -> MountResult<MountPlan> {
    let count = signal(0_i32);
    let shown = chained_count_text(count, depth);
    let checked = signal(false);
    view! {
        <view>
            <text aria:label="status">{shown}</text>
            <checkbox
                aria:label="gate"
                checked={checked}
                on:click={move || count.set(count.get() + 1)}
            />
        </view>
    }
}

#[test]
fn a_routed_click_write_through_two_and_three_memo_hops_reports_changed() {
    for depth in [2_u8, 3] {
        let mut app = Runtime::with_clock(FakeClock::new());
        app.mount({ move || view! { <ChainedClickWriter depth={depth} /> } })
            .expect("mount");

        let report = app.click_label("gate").expect("click the checkbox");
        assert!(
            report.changed(),
            "the nested change commit carried the {depth}-hop handler write"
        );
        assert_eq!(app.texts(), [String::from("1")]);
        assert_eq!(app.checked("gate"), Some(false));
    }
}

/// 处理器写入的信号没有绑定读取：失效命中不了任何已挂载消费者，因此
/// 不进入写入证据。受控本地默认仍推进一次 revision，changed 必须保持
/// 沉默——否则每个“只写内部状态”的 handler 都会让宿主重建场景。
#[component]
fn UnobservedChangeWriter() -> MountResult<MountPlan> {
    let checked = signal(false);
    let unobserved = signal(0_i32);
    view! {
        <checkbox
            aria:label="gate"
            checked={checked}
            on:change={move |_next: bool| unobserved.set(unobserved.get() + 1)}
        />
    }
}

#[test]
fn a_handler_write_with_no_mounted_consumer_reports_no_change() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <UnobservedChangeWriter /> })
        .expect("mount");
    let gate = node(&app, "gate");
    let revision = app.presentation_revision();

    let report = app.change_node(gate, true).expect("change turn");
    assert_ne!(
        app.presentation_revision(),
        revision,
        "the controlled local default still commits a revision"
    );
    assert!(
        !report.changed(),
        "a write that no mounted binding reads is not a presentation change"
    );
    assert_eq!(
        app.checked("gate"),
        Some(false),
        "the checked binding remains authoritative"
    );
}

/// 处理器写入一个被 memo 读取的信号，但 memo 重算出的值与旧值相等：
/// 绑定不会被标脏，写入没有传播到呈现。旧的“memo 边存在即计数”近似会
/// 在这里谎报 changed；真实规则只在重算出不同值时记账。
#[component]
fn EqualMemoWriter() -> MountResult<MountPlan> {
    let checked = signal(false);
    let flag = signal(false);
    let constant = memo(move || {
        let _ = flag.get();
        String::from("same")
    });
    view! {
        <view>
            <text aria:label="status">{constant}</text>
            <checkbox
                aria:label="gate"
                checked={checked}
                on:change={move |_next: bool| flag.set(!flag.get())}
            />
        </view>
    }
}

#[test]
fn a_handler_write_that_a_memo_maps_to_the_same_value_reports_no_change() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <EqualMemoWriter /> }).expect("mount");
    let gate = node(&app, "gate");
    let revision = app.presentation_revision();

    let report = app.change_node(gate, true).expect("change turn");
    assert_ne!(
        app.presentation_revision(),
        revision,
        "the controlled local default still commits a revision"
    );
    assert!(
        !report.changed(),
        "the memo recomputed to an equal value, so no visible write propagated"
    );
    assert_eq!(app.texts(), [String::from("same")]);
    assert_eq!(app.checked("gate"), Some(false));
}

#[component]
fn Writer() -> MountResult<MountPlan> {
    let value = signal(String::from("a"));
    let shown = memo(move || value.get());
    view! {
        <view>
            <text>{shown}</text>
            <button aria:label="write" on:click={move || value.set(String::from("b"))}>
                "Write"
            </button>
            <form aria:label="silent" on:submit={move |_event: &mut SubmitEvent| {}}>
                <text-input aria:label="draft" />
            </form>
        </view>
    }
}

#[component]
fn SubmitBranchBomb() -> MountResult<MountPlan> {
    Err(MountError::Component("submit flush boom"))
}

/// submit handler 写入一个值绑定（值阶段提交文本补丁）并打开失败分支：
/// 收尾在结构阶段报错，但树 revision 已经在值阶段之后提交。
/// `FinishOutcome::into_committed` 必须把 `committed` 穿过错误留给报告。
#[component]
fn SubmitFlushHost() -> MountResult<MountPlan> {
    let status = signal(String::from("idle"));
    let shown = memo(move || status.get());
    let open = signal(false);
    let when = memo(move || open.get());
    view! {
        <view>
            <text aria:label="status">{shown}</text>
            <form
                aria:label="form"
                on:submit={move |_event: &mut SubmitEvent| {
                    status.set(String::from("changed"));
                    open.set(true);
                }}
            >
                <text-input aria:label="draft" />
            </form>
            <Show when={when}><SubmitBranchBomb /></Show>
        </view>
    }
}

#[test]
fn a_submit_whose_finalize_commits_then_errors_reports_changed() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <SubmitFlushHost /> }).expect("mount");
    let form = node(&app, "form");

    let report = app
        .submit_node(form)
        .expect("the factory error is contained in the report");
    assert_eq!(
        report.errors(),
        [TurnError::FactoryFailed(MountError::Component(
            "submit flush boom"
        ))]
    );
    assert!(
        report.changed(),
        "the finalize committed the handler write before the factory error; the shared wrapper must keep it"
    );
    assert_eq!(
        app.presentation()
            .expect("snapshot")
            .find_label("status")
            .expect("status")
            .text(),
        "changed",
        "the committed frame carries the value patch from before the factory error"
    );
}

#[test]
fn click_and_submit_report_changed_only_when_a_revision_advanced() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <Writer /> }).expect("mount");

    let report = app.click_label("write").expect("write the value");
    assert!(report.changed(), "a handler write advances the revision");
    let report = app.click_label("write").expect("write the same value");
    assert!(!report.changed(), "an equal write does not advance it");

    let silent = node(&app, "silent");
    let report = app.submit_node(silent).expect("silent submit");
    assert!(
        !report.changed(),
        "a submit handler with no writes is not a presentation change"
    );
}

/// 已聚焦输入保留一次未发布的文本编辑；空 handler 的 submit 收尾 flush
/// 发布它。changed 与已提交 caret 显露都必须来自这份已提交帧。
#[component]
fn SubmitPublishesKeptEdit(armed: Rc<Cell<bool>>) -> MountResult<MountPlan> {
    let sink = signal(0_i32);
    let lazy = memo(move || {
        sink.set(1);
        1_i32
    });
    view! {
        <view>
            <text-input
                aria:label="submit-kept"
                on:input={move |_next: String| {
                    if armed.get() {
                        let _ = lazy.get();
                    }
                }}
            />
            <form
                aria:label="submit-idle"
                on:submit={move |_event: &mut SubmitEvent| {}}
            >
                <text>"Idle"</text>
            </form>
        </view>
    }
}

#[test]
fn a_submit_reports_the_kept_text_frame_its_flush_publishes() {
    let armed = Rc::new(Cell::new(false));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let armed = armed.clone();
        move || view! { <SubmitPublishesKeptEdit armed={armed.clone()} /> }
    })
    .expect("mount");
    let input = node(&app, "submit-kept");
    let form = node(&app, "submit-idle");
    app.focus("submit-kept").expect("focus the input");
    app.type_text_node(input, "ab").expect("type the base text");
    assert_eq!(app.caret("submit-kept"), Some(2));

    armed.set(true);
    let failed = app
        .type_text_node(input, "X")
        .expect("the pre-refresh fault is contained");
    assert!(!failed.changed(), "the failed edit publishes no frame");
    assert_eq!(
        app.caret("submit-kept"),
        Some(3),
        "the unbound input keeps the unpublished local edit"
    );

    // 空 handler 的 submit 不写任何状态；它的收尾 flush 发布保留的文本
    // 编辑并提交已移动的 caret，报告必须按这份已提交帧置位。
    armed.set(false);
    let report = app
        .submit_node(form)
        .expect("the silent submit is contained");
    assert!(
        report.is_ok(),
        "the submit turn reports no error: {:?}",
        report.errors()
    );
    assert!(
        report.changed(),
        "the submit's flush publishes the kept text edit"
    );
    assert!(
        report.reveal().caret_changed(),
        "the committed caret moved from 2 to 3"
    );
    assert!(
        !report.reveal().focus_changed(),
        "the submit keeps the focused input"
    );
    assert_eq!(
        app.presentation()
            .expect("snapshot")
            .find_label("submit-kept")
            .expect("input")
            .text_value(),
        Some("abX"),
        "the committed frame carries the kept edit"
    );
}

#[test]
fn tab_with_no_other_focusable_control_does_not_report_a_change() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <button aria:label="only">"Only"</button> }
        })?;
        Ok(())
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");
    let only = node(&app, "only");
    app.focus("only").expect("focus the only control");

    let report = app
        .dispatch_intent(Intent::keydown_window(
            window,
            Key::Tab,
            Modifiers::default(),
        ))
        .expect("tab turn");
    assert!(
        !report.changed(),
        "focus staying on the same NodeId is not a presentation change"
    );
    assert_eq!(
        app.presentation_of(window).expect("snapshot").focus(),
        Some(only)
    );
}

#[test]
fn programmatic_duplicate_event_handlers_are_rejected_at_mount() {
    let plan = zenui_runtime::view::element(
        "button",
        vec![
            zenui_runtime::view::on_click0(|| {}),
            zenui_runtime::view::on_click0(|| {}),
        ],
        Vec::new(),
    );
    let mut app = Runtime::with_clock(FakeClock::new());
    let failure = app
        .mount(move || Ok(MountPlan::new(vec![plan])))
        .expect_err("the duplicate handler is rejected");
    assert_eq!(failure, MountError::DuplicateHandler("click"));
}

type Log = Rc<RefCell<Vec<&'static str>>>;

fn record(log: &Log, entry: &'static str) {
    log.borrow_mut().push(entry);
}

#[test]
fn click_capture_and_bubble_use_the_fixed_anchor_order() {
    let log: Log = Rc::new(RefCell::new(Vec::new()));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let log = log.clone();
        move || {
            let root_capture = log.clone();
            let root_bubble = log.clone();
            let mid_capture = log.clone();
            let mid_bubble = log.clone();
            let target = log.clone();
            view! {
                <view
                    aria:label="root"
                    on:click_capture={move |_event: &mut ClickEvent| {
                        record(&root_capture, "root-capture")
                    }}
                    on:click_bubble={move |_event: &mut ClickEvent| {
                        record(&root_bubble, "root-bubble")
                    }}
                >
                    <view
                        aria:label="mid"
                        on:click_capture={move |_event: &mut ClickEvent| {
                            record(&mid_capture, "mid-capture")
                        }}
                        on:click_bubble={move |_event: &mut ClickEvent| {
                            record(&mid_bubble, "mid-bubble")
                        }}
                    >
                        <button
                            aria:label="target"
                            on:click={move |_event: &mut ClickEvent| {
                                record(&target, "target")
                            }}
                        >"Go"</button>
                    </view>
                </view>
            }
        }
    })
    .expect("mount");

    app.click_label("target").expect("the routed click");
    assert_eq!(
        *log.borrow(),
        [
            "root-capture",
            "mid-capture",
            "target",
            "mid-bubble",
            "root-bubble"
        ],
        "capture runs root→hit, then the closest handler, then bubble hit-parent→root"
    );
}

#[test]
fn a_double_click_runs_the_nearest_dblclick_handler_after_the_click_handler() {
    let log: Log = Rc::new(RefCell::new(Vec::new()));
    let counts = Rc::new(Cell::new(0_u8));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let log = log.clone();
        let counts = counts.clone();
        move || {
            let click = log.clone();
            let dbl = log.clone();
            let counts = counts.clone();
            view! {
                <view aria:label="row">
                    <button
                        aria:label="twice"
                        on:click={move |event: &mut ClickEvent| {
                            counts.set(event.click_count());
                            record(&click, "click");
                        }}
                        on:dblclick={move |event: &mut ClickEvent| {
                            assert_eq!(event.click_count(), 2);
                            record(&dbl, "dbl");
                        }}
                    >"Twice"</button>
                </view>
            }
        }
    })
    .expect("mount");
    let node = node(&app, "twice");
    app.dispatch_intent(Intent::click_detailed(
        node,
        None,
        None,
        2,
        Some(PointerType::Mouse),
        Modifiers::default(),
    ))
    .expect("the double-click intent");
    assert_eq!(counts.get(), 2, "the click payload carries the count");
    assert_eq!(*log.borrow(), ["click", "dbl"]);
}

#[test]
fn a_click_handler_can_prevent_the_submit_default() {
    #[component]
    fn BlockedSubmit(submits: Rc<Cell<u32>>) -> MountResult<MountPlan> {
        view! {
            <form aria:label="form" on:submit={move |_event: &mut SubmitEvent| {
                submits.set(submits.get() + 1);
            }}>
                <button
                    aria:label="save"
                    type="submit"
                    on:click={move |event: &mut ClickEvent| {
                        event.prevent_default();
                    }}
                >"Save"</button>
            </form>
        }
    }

    let submits = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let submits = submits.clone();
        move || view! { <BlockedSubmit submits={submits} /> }
    })
    .expect("mount");
    let report = app.click_label("save").expect("the click turn");
    assert!(report.outcome().prevent_default());
    assert_eq!(submits.get(), 0, "prevent_default skips the submit default");
}

#[test]
fn a_submit_button_publishes_a_click_action_and_a_direct_click_submits() {
    #[component]
    fn PlainSubmit(submits: Rc<Cell<u32>>) -> MountResult<MountPlan> {
        view! {
            <form aria:label="form" on:submit={move |_event: &mut SubmitEvent| {
                submits.set(submits.get() + 1);
            }}>
                <button aria:label="save" type="submit">"Save"</button>
            </form>
        }
    }

    let submits = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let submits = submits.clone();
        move || view! { <PlainSubmit submits={submits} /> }
    })
    .expect("mount");

    // 提交按钮没有 click 处理器，内建默认仍然激活它；快照如实记录 Click
    // 动作，辅助技术的 Invoke 才有可发布、可执行的语义。
    let save = node(&app, "save");
    let snapshot = app.presentation().expect("snapshot");
    let element = snapshot.node(save).expect("the submit button");
    assert!(
        element.semantics().has_action(SnapshotAction::Click),
        "a submit button publishes a click action"
    );

    app.click_node(save).expect("the direct click");
    assert_eq!(submits.get(), 1, "the direct primitive submits the form");
}

#[test]
fn label_clicks_route_to_the_closest_handler_while_node_clicks_run_only_the_target() {
    #[component]
    fn Row(clicks: Rc<Cell<u32>>) -> MountResult<MountPlan> {
        let clicks = clicks.clone();
        view! {
            <view
                aria:label="row"
                on:click={move |_event: &mut ClickEvent| clicks.set(clicks.get() + 1)}
            >
                <text aria:label="caption">"Row text"</text>
            </view>
        }
    }

    let clicks = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let clicks = clicks.clone();
        move || view! { <Row clicks={clicks} /> }
    })
    .expect("mount");

    app.click_text("Row text").expect("the routed click");
    assert_eq!(clicks.get(), 1, "click_text reaches the closest handler");

    let caption = node(&app, "caption");
    assert_eq!(
        app.click_node(caption),
        Err(DispatchError::WrongKind {
            node: caption,
            operation: NodeOperation::Click,
        }),
        "click_node is a direct primitive, not a routing helper"
    );
    assert_eq!(
        clicks.get(),
        1,
        "click_node does not fall back to ancestors"
    );
}

#[test]
fn a_direct_click_honors_prevent_default_before_the_checkbox_toggle() {
    #[component]
    fn GuardedToggle(clicks: Rc<Cell<u32>>, changes: Rc<Cell<u32>>) -> MountResult<MountPlan> {
        let clicked = clicks.clone();
        let changed = changes.clone();
        view! {
            <checkbox
                aria:label="guarded"
                on:click={move |event: &mut ClickEvent| {
                    clicked.set(clicked.get() + 1);
                    event.prevent_default();
                }}
                on:change={move |_event: &mut ChangeEvent| {
                    changed.set(changed.get() + 1);
                }}
            />
        }
    }

    let clicks = Rc::new(Cell::new(0));
    let changes = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let clicks = clicks.clone();
        let changes = changes.clone();
        move || view! { <GuardedToggle clicks={clicks} changes={changes} /> }
    })
    .expect("mount");
    let guarded = node(&app, "guarded");

    let report = app.click_node(guarded).expect("the direct click");
    assert_eq!(
        clicks.get(),
        1,
        "the direct primitive runs the target handler"
    );
    assert!(report.outcome().prevent_default());
    assert_eq!(
        app.checked("guarded"),
        Some(false),
        "click_node skips the toggle when the handler prevents the default"
    );
    assert_eq!(changes.get(), 0, "no change is dispatched");

    let report = app.activate_node(guarded).expect("the routed activation");
    assert_eq!(clicks.get(), 2);
    assert!(report.outcome().prevent_default());
    assert_eq!(
        app.checked("guarded"),
        Some(false),
        "routed activation applies the same gate"
    );
    assert_eq!(changes.get(), 0);
}

#[test]
fn a_double_click_does_not_cross_a_nested_interactive_control() {
    #[component]
    fn Row(
        row_clicks: Rc<Cell<u32>>,
        row_doubles: Rc<Cell<u32>>,
        nested_clicks: Rc<Cell<u32>>,
        inner_doubles: Rc<Cell<u32>>,
    ) -> MountResult<MountPlan> {
        let row_click = row_clicks;
        let row_double = row_doubles;
        let nested_click = nested_clicks;
        let inner_double = inner_doubles;
        view! {
            <view
                aria:label="row"
                on:click={move |_event: &mut ClickEvent| {
                    row_click.set(row_click.get() + 1);
                }}
                on:dblclick={move |_event: &mut ClickEvent| {
                    row_double.set(row_double.get() + 1);
                }}
            >
                <button
                    aria:label="nested"
                    on:click={move |_event: &mut ClickEvent| {
                        nested_click.set(nested_click.get() + 1);
                    }}
                >"Nested"</button>
                <button
                    aria:label="inner"
                    on:dblclick={move |_event: &mut ClickEvent| {
                        inner_double.set(inner_double.get() + 1);
                    }}
                >"Inner"</button>
                <text-input aria:label="field" value={once("abc")} />
            </view>
        }
    }

    let row_clicks = Rc::new(Cell::new(0));
    let row_doubles = Rc::new(Cell::new(0));
    let nested_clicks = Rc::new(Cell::new(0));
    let inner_doubles = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let row_clicks = row_clicks.clone();
        let row_doubles = row_doubles.clone();
        let nested_clicks = nested_clicks.clone();
        let inner_doubles = inner_doubles.clone();
        move || {
            view! {
                <Row
                    row_clicks={row_clicks.clone()}
                    row_doubles={row_doubles.clone()}
                    nested_clicks={nested_clicks.clone()}
                    inner_doubles={inner_doubles.clone()}
                />
            }
        }
    })
    .expect("mount");
    let nested = node(&app, "nested");
    let inner = node(&app, "inner");
    let field = node(&app, "field");

    app.dispatch_intent(Intent::click_detailed(
        nested,
        None,
        None,
        2,
        Some(PointerType::Mouse),
        Modifiers::default(),
    ))
    .expect("double-click the nested button");
    assert_eq!(
        nested_clicks.get(),
        1,
        "the nested click handler still runs"
    );
    assert_eq!(
        row_doubles.get(),
        0,
        "the button without a dblclick handler stops closest-wins"
    );

    app.dispatch_intent(Intent::click_detailed(
        field,
        None,
        None,
        2,
        Some(PointerType::Mouse),
        Modifiers::default(),
    ))
    .expect("double-click the text input");
    assert_eq!(
        row_doubles.get(),
        0,
        "the text input is interactive even without a handler"
    );

    app.dispatch_intent(Intent::click_detailed(
        inner,
        None,
        None,
        2,
        Some(PointerType::Mouse),
        Modifiers::default(),
    ))
    .expect("double-click the inner button");
    assert_eq!(inner_doubles.get(), 1, "the nearest dblclick handler wins");
    assert_eq!(row_doubles.get(), 0, "the row handler is not crossed");
    assert_eq!(row_clicks.get(), 0, "no click handler was crossed either");
}

#[test]
fn the_press_target_helpers_separate_click_and_dblclick_resolution() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| {
        view! {
            <view
                aria:label="row"
                on:dblclick={move |_event: &mut ClickEvent| {}}
            >
                <text aria:label="caption">"Row text"</text>
                <button aria:label="nested">"Nested"</button>
                <button
                    aria:label="inner"
                    on:dblclick={move |_event: &mut ClickEvent| {}}
                >"Inner"</button>
                <text-input
                    aria:label="field"
                    value={once("abc")}
                    on:dblclick={move |_event: &mut ClickEvent| {}}
                />
            </view>
        }
    })
    .expect("mount");

    let row = node(&app, "row");
    let caption = node(&app, "caption");
    let nested = node(&app, "nested");
    let inner = node(&app, "inner");
    let field = node(&app, "field");

    assert_eq!(
        app.click_target(caption).expect("resolve the click target"),
        None,
        "a plain view with only on:dblclick is not a click target"
    );
    assert_eq!(
        app.dblclick_target(caption)
            .expect("resolve the dblclick target"),
        Some(row),
        "the press helper finds the plain view's dblclick target"
    );
    assert_eq!(
        app.dblclick_target(nested)
            .expect("resolve the dblclick target"),
        None,
        "a button without a dblclick handler stops closest-wins"
    );
    assert_eq!(
        app.dblclick_target(inner)
            .expect("resolve the dblclick target"),
        Some(inner),
        "the nearest dblclick handler wins"
    );
    assert_eq!(
        app.click_target(field).expect("resolve the click target"),
        None,
        "a text input with only on:dblclick has no click target"
    );
    assert_eq!(
        app.dblclick_target(field)
            .expect("resolve the dblclick target"),
        Some(field),
        "the text input's own dblclick is its target"
    );
}

#[test]
fn click_and_change_sources_distinguish_pointer_keyboard_and_uia() {
    #[component]
    fn Sources(seen: Rc<RefCell<Vec<EventSource>>>) -> MountResult<MountPlan> {
        let clicked = seen.clone();
        let changed = seen;
        view! {
            <view>
                <button
                    aria:label="source"
                    on:click={move |event: &mut ClickEvent| {
                        clicked.borrow_mut().push(event.source());
                    }}
                >"Source"</button>
                <checkbox
                    aria:label="check"
                    on:change={move |event: &mut ChangeEvent| {
                        changed.borrow_mut().push(event.source());
                    }}
                />
            </view>
        }
    }

    let seen = Rc::new(RefCell::new(Vec::new()));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let seen = seen.clone();
        move || view! { <Sources seen={seen} /> }
    })
    .expect("mount");
    let source = node(&app, "source");
    let check = node(&app, "check");

    app.click_label("source").expect("a pointer click");
    app.focus("source").expect("focus the button");
    app.dispatch_intent(Intent::keydown(source, Key::Enter, Modifiers::default()))
        .expect("a keyboard activation");
    app.click_node(source).expect("a direct/UIA click");
    app.focus("check").expect("focus the checkbox");
    app.dispatch_intent(Intent::keydown(check, Key::Enter, Modifiers::default()))
        .expect("a keyboard toggle");

    assert_eq!(
        *seen.borrow(),
        [
            EventSource::Pointer,
            EventSource::Keyboard,
            EventSource::Accessibility,
            EventSource::Keyboard
        ]
    );
}

/// 一次性的 Memo 阶段写故障，外加一个静默表单：用于验证失败的焦点移动
/// 只回滚本地帧，不会让之后的 submit/Enter 默认提交同一棵树。
#[component]
fn FocusFaultThenForm(armed: Rc<Cell<bool>>, submits: Rc<Cell<u32>>) -> MountResult<MountPlan> {
    let trigger = signal(0_i32);
    let sink = signal(0_i32);
    let shown = memo(move || {
        let value = trigger.get();
        // 挂载时 value 为 0，不触发故障；焦点处理器写 1 后才在结算里故障。
        // 文本是常量：这次写入不是可见变化，之后的空 submit 没有真实帧变化。
        if value == 1 && armed.get() {
            armed.set(false);
            sink.set(value);
        }
        String::from("tick")
    });
    view! {
        <view>
            <text aria:label="form-tick">{shown}</text>
            <button aria:label="form-first">"First"</button>
            <button
                aria:label="form-second"
                on:focus={move |_event: FocusEvent| trigger.set(1)}
            >"Second"</button>
            <form
                aria:label="silent-form"
                on:submit={move |_event: &mut SubmitEvent| {
                    submits.set(submits.get() + 1);
                }}
            >
                <text-input aria:label="form-draft" />
            </form>
        </view>
    }
}

fn focus_fault_form() -> (Runtime, Rc<Cell<u32>>, NodeId) {
    let armed = Rc::new(Cell::new(true));
    let submits = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let armed = armed.clone();
        let submits = submits.clone();
        move || view! { <FocusFaultThenForm armed={armed.clone()} submits={submits.clone()} /> }
    })
    .expect("mount");
    app.focus("form-first").expect("focus the first button");
    let failed = app
        .focus("form-second")
        .expect("the pre-refresh fault is contained");
    assert!(
        !failed.changed(),
        "the unpublished focus move publishes no change"
    );
    let form = node(&app, "silent-form");
    (app, submits, form)
}

#[test]
fn a_silent_submit_after_a_failed_focus_move_reports_no_change() {
    let (mut app, submits, form) = focus_fault_form();
    let revision = app.presentation_revision();

    let report = app.submit_node(form).expect("silent submit");
    assert_eq!(submits.get(), 1, "the submit handler ran once");
    assert!(
        !report.changed(),
        "a submit that commits the restored frame is not a presentation change"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "the silent submit requests no reveal"
    );
    assert_eq!(
        app.presentation_revision(),
        revision,
        "the silent submit commits no identical revision"
    );
}

#[test]
fn an_enter_default_after_a_failed_focus_move_reports_no_change() {
    let (mut app, submits, _form) = focus_fault_form();
    let draft = app
        .presentation()
        .expect("snapshot")
        .find_label("form-draft")
        .expect("draft")
        .id();

    // 节点目标的 Enter 默认会嵌套一次 submit；嵌套 turn 的收尾不能把失败
    // 焦点 turn 遗留的脏树提交进外层报告。
    let revision = app.presentation_revision();
    let report = app
        .dispatch_intent(Intent::keydown(draft, Key::Enter, Modifiers::default()))
        .expect("the Enter default submits the form");
    assert_eq!(
        submits.get(),
        1,
        "the Enter default reached the submit handler"
    );
    assert!(
        !report.changed(),
        "the Enter default absorbed a no-op submit and committed no identical frame"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "the Enter default requests no reveal"
    );
    assert_eq!(
        app.presentation_revision(),
        revision,
        "the Enter default commits no identical revision"
    );
}

/// 未绑定输入的文本编辑在 `on:input` 读到 Memo 阶段故障后保留在本地：
/// 收尾在值阶段之前停住，已提交快照仍是旧文本，本地帧却是新文本。
/// 之后一次受控（无 handler）的复选框切换在自己的收尾里发布这份保留帧；
/// 切换本身被绑定对齐回原值，但同一 flush 提交的文本帧已经是呈现变化。
#[component]
fn KeptEditThenControlledChange(armed: Rc<Cell<bool>>) -> MountResult<MountPlan> {
    let sink = signal(0_i32);
    let lazy = memo(move || {
        sink.set(1);
        1_i32
    });
    let checked = signal(false);
    view! {
        <view>
            <text-input
                aria:label="kept-change"
                on:input={move |_next: String| {
                    if armed.get() {
                        let _ = lazy.get();
                    }
                }}
            />
            <checkbox aria:label="kept-change-box" checked={checked} />
        </view>
    }
}

#[test]
fn a_controlled_change_reports_the_kept_text_frame_it_publishes() {
    let armed = Rc::new(Cell::new(false));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let armed = armed.clone();
        move || view! { <KeptEditThenControlledChange armed={armed.clone()} /> }
    })
    .expect("mount");
    let input = node(&app, "kept-change");
    app.focus("kept-change").expect("focus the input");
    app.type_text_node(input, "ab").expect("type the base text");
    assert_eq!(app.caret("kept-change"), Some(2));
    // 在失败的编辑之前固定已提交快照：失败的 turn 不推进 revision，
    // 缓存保持这一帧。
    assert_eq!(
        app.presentation()
            .expect("snapshot")
            .find_label("kept-change")
            .expect("input")
            .text_value(),
        Some("ab"),
        "pin the committed frame before the failed edit"
    );

    armed.set(true);
    let failed = app
        .type_text_node(input, "X")
        .expect("the pre-refresh fault is contained");
    assert!(!failed.changed(), "the failed finalize publishes no edit");
    assert!(
        !failed.reveal().needs_reveal(),
        "the unpublished edit requests no reveal"
    );
    assert_eq!(
        app.presentation()
            .expect("snapshot")
            .find_label("kept-change")
            .expect("input")
            .text_value(),
        Some("ab"),
        "the committed frame keeps the pre-turn text"
    );
    assert_eq!(
        app.caret("kept-change"),
        Some(3),
        "the unbound input keeps the unpublished local edit"
    );

    // 受控复选框没有 handler：本地切换被 `checked` 绑定对齐回原值。
    // 同一收尾 flush 发布保留的文本编辑，changed 与已提交的 caret 显露
    // 都必须报告这份帧，即使变化不在被切换的复选元素上。
    armed.set(false);
    let checkbox = node(&app, "kept-change-box");
    let report = app
        .change_node(checkbox, true)
        .expect("the controlled change is contained");
    assert!(
        report.is_ok(),
        "the change turn reports no error: {:?}",
        report.errors()
    );
    assert!(
        report.changed(),
        "the same flush publishes the kept text edit"
    );
    assert!(
        report.reveal().caret_changed(),
        "the committed caret moved from 2 to 3 even though the local frame moved earlier"
    );
    assert_eq!(
        app.presentation()
            .expect("snapshot")
            .find_label("kept-change")
            .expect("input")
            .text_value(),
        Some("abX"),
        "the committed frame carries the kept edit"
    );
    assert_eq!(
        app.checked("kept-change-box"),
        Some(false),
        "the checked binding remains authoritative"
    );
}

/// 受控复选框在一次失败的 change 里保留了未发布的本地复选值（已提交帧仍
/// 是 false）。下一次 change 的收尾把本地值对齐回绑定或直接消费事件，已
/// 提交帧没有变化：本地的临时切换与 `!default_applied` 都不是呈现变化证据。
///
/// 同树的受控输入在一次失败的编辑 turn 里留下待结算的本地文本与 caret。
/// 失败的命令不放弃派发：之后的 change 收尾按投递滞后保留 `abX`/caret 3，
/// 并把这份本地帧发布为已提交帧，changed 与 caret 显露按这次真实的帧差
/// 报告。再下一次 change 只把临时切换对齐回绑定，已提交帧相同，保持静默。
#[component]
fn KeptControlledToggle(mode: Rc<Cell<u8>>) -> MountResult<MountPlan> {
    let box_sink = signal(0_i32);
    let box_lazy = memo(move || {
        box_sink.set(1);
        1_i32
    });
    let input_sink = signal(0_i32);
    let input_lazy = memo(move || {
        input_sink.set(1);
        1_i32
    });
    let checked = signal(false);
    let draft = signal(String::from("ab"));
    let input_mode = mode.clone();
    view! {
        <view>
            <text-input
                aria:label="realign-input"
                value={draft}
                on:input={move |_next: String| {
                    if input_mode.get() == 1 {
                        let _ = input_lazy.get();
                    }
                }}
            />
            <checkbox
                aria:label="realign-box"
                checked={checked}
                on:change={move |event: &mut ChangeEvent| match mode.get() {
                    1 => {
                        let _ = box_lazy.get();
                    }
                    2 => event.consume(),
                    _ => {}
                }}
            />
        </view>
    }
}

#[test]
fn a_change_that_realigns_a_kept_toggle_reports_no_change() {
    for mode in [0_u8, 2] {
        let armed = Rc::new(Cell::new(1_u8));
        let mut app = Runtime::with_clock(FakeClock::new());
        app.mount({
            let armed = armed.clone();
            move || view! { <KeptControlledToggle mode={armed.clone()} /> }
        })
        .expect("mount");
        let box_id = node(&app, "realign-box");
        let input_id = node(&app, "realign-input");
        app.focus("realign-input")
            .expect("focus the controlled input");
        app.set_caret_node(input_id, 2)
            .expect("commit the caret at the end");
        // 先构建一次与当前 revision 匹配的快照；失败 turn 不推进 revision，
        // 缓存因此保持 turn 前的已提交帧，而不是从失败的本地状态惰性重建。
        app.presentation().expect("snapshot");
        let failed = app
            .change_node(box_id, true)
            .expect("the pre-refresh fault is contained");
        assert!(!failed.changed(), "the failed finalize publishes no toggle");
        assert!(
            !failed.reveal().needs_reveal(),
            "the unpublished toggle requests no reveal"
        );
        assert_eq!(
            app.checked("realign-box"),
            Some(true),
            "the failed change keeps the local toggle"
        );
        assert_eq!(
            app.presentation()
                .expect("snapshot")
                .find_label("realign-box")
                .expect("box")
                .checked(),
            Some(false),
            "the cached committed frame stays unchecked"
        );

        // 未发布的本地编辑：本地 `abX`/caret 3，已提交帧仍是 `ab`/caret 2。
        // 下一次 change 的收尾让 `value` 绑定把输入对齐回已提交帧。
        let failed = app
            .type_text_node(input_id, "X")
            .expect("the pre-refresh edit fault is contained");
        assert!(!failed.changed(), "the failed edit publishes no frame");
        assert_eq!(app.caret("realign-input"), Some(3));
        assert_eq!(
            app.presentation()
                .expect("snapshot")
                .find_label("realign-input")
                .expect("input")
                .edit()
                .expect("edit state")
                .caret(),
            2,
            "the cached committed frame keeps the pre-turn caret"
        );

        armed.set(mode);
        let revision = app.presentation_revision();
        let report = app
            .change_node(box_id, true)
            .expect("the re-aligning change is contained");
        assert_ne!(
            app.presentation_revision(),
            revision,
            "mode {mode}: the finalize commits the tree"
        );
        assert!(
            report.changed(),
            "mode {mode}: the finalize publishes the kept local text frame"
        );
        assert!(
            report.reveal().caret_changed(),
            "mode {mode}: the committed caret moves from 2 to 3 with the kept text"
        );
        assert_eq!(
            app.checked("realign-box"),
            Some(false),
            "mode {mode}: the checked binding remains authoritative"
        );
        assert_eq!(
            app.caret("realign-input"),
            Some(3),
            "mode {mode}: the failed edit's pending text keeps its caret (delivery lag)"
        );
        assert_eq!(
            app.presentation()
                .expect("snapshot")
                .find_label("realign-box")
                .expect("box")
                .checked(),
            Some(false),
            "mode {mode}: the committed frame realigns the toggle"
        );
        assert_eq!(
            app.presentation()
                .expect("snapshot")
                .find_label("realign-input")
                .expect("input")
                .text_value(),
            Some("abX"),
            "mode {mode}: the committed frame carries the kept edit"
        );

        // 再对齐一次：本地临时切换与已提交帧相同，不报告变化。
        let report = app
            .change_node(box_id, true)
            .expect("the second re-aligning change is contained");
        assert!(
            !report.changed(),
            "mode {mode}: a re-aligned kept toggle is not a committed change"
        );
        assert!(
            !report.reveal().needs_reveal(),
            "mode {mode}: the committed focus frame keeps the caret at 3; \
             a live probe would report a phantom caret reveal"
        );
        assert_eq!(
            app.caret("realign-input"),
            Some(3),
            "mode {mode}: the pending text still keeps its caret"
        );
        assert_eq!(
            app.presentation()
                .expect("snapshot")
                .find_label("realign-input")
                .expect("input")
                .text_value(),
            Some("abX"),
            "mode {mode}: the committed frame is unchanged"
        );
    }
}

/// 空 click 没有处理器与节点默认，但它的收尾 flush 会发布同树输入保留的
/// 文本编辑；已提交影子的差异必须进入这次 click 的报告。
#[component]
fn KeptEditThenPlainButton(armed: Rc<Cell<bool>>) -> MountResult<MountPlan> {
    let sink = signal(0_i32);
    let lazy = memo(move || {
        sink.set(1);
        1_i32
    });
    view! {
        <view>
            <text-input
                aria:label="kept-click"
                on:input={move |_next: String| {
                    if armed.get() {
                        let _ = lazy.get();
                    }
                }}
            />
            <button aria:label="kept-click-idle">"Idle"</button>
        </view>
    }
}

#[test]
fn a_plain_click_reports_the_kept_text_frame_its_flush_publishes() {
    let armed = Rc::new(Cell::new(false));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let armed = armed.clone();
        move || view! { <KeptEditThenPlainButton armed={armed.clone()} /> }
    })
    .expect("mount");
    let input = node(&app, "kept-click");
    let idle = node(&app, "kept-click-idle");
    app.focus("kept-click").expect("focus the input");
    app.type_text_node(input, "ab").expect("type the base text");

    armed.set(true);
    let failed = app
        .type_text_node(input, "X")
        .expect("the pre-refresh fault is contained");
    assert!(!failed.changed());
    assert_eq!(app.caret("kept-click"), Some(3));

    armed.set(false);
    let report = app
        .dispatch_intent(Intent::click(idle))
        .expect("the plain click is contained");
    assert!(
        report.changed(),
        "the click's finalize publishes the kept text edit"
    );
    assert!(
        report.reveal().caret_changed(),
        "the committed caret moved from 2 to 3 even though the local probe moved earlier"
    );
    assert_eq!(
        app.presentation()
            .expect("snapshot")
            .find_label("kept-click")
            .expect("input")
            .text_value(),
        Some("abX"),
        "the committed frame carries the kept edit"
    );
}

/// 事件处理器支持零参数或一参数。零参数形式在宏展开期
/// 按槽位的 payload 类型包装，运行时派发时不传递 payload，也不能控制 flow。
/// 本用例只走公开入口，逐一运行每个非 click 事件槽。
#[test]
fn zero_argument_event_handlers_run_on_every_public_slot() {
    #[component]
    fn ZeroArguments(events: Rc<RefCell<Vec<&'static str>>>) -> MountResult<MountPlan> {
        let draft = signal(String::from("abc"));
        let click = events.clone();
        let double = events.clone();
        let change = events.clone();
        let input = events.clone();
        let key = events.clone();
        let focus = events.clone();
        let blur = events.clone();
        let submit = events.clone();
        view! {
            <view>
                <button
                    aria:label="zero-click"
                    on:click={move || click.borrow_mut().push("click")}
                    on:dblclick={move || double.borrow_mut().push("dblclick")}
                >"Click"</button>
                <checkbox
                    aria:label="zero-check"
                    on:change={move || change.borrow_mut().push("change")}
                />
                <form aria:label="zero-form" on:submit={move || submit.borrow_mut().push("submit")}>
                    <text-input
                        aria:label="zero-editor"
                        value={draft}
                        on:input={move || input.borrow_mut().push("input")}
                        on:keydown={move || key.borrow_mut().push("keydown")}
                        on:focus={move || focus.borrow_mut().push("focus")}
                        on:blur={move || blur.borrow_mut().push("blur")}
                    />
                    <button aria:label="zero-submit" type="submit">"Save"</button>
                </form>
            </view>
        }
    }

    let events = Rc::new(RefCell::new(Vec::new()));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let events = events.clone();
        move || view! { <ZeroArguments events={events} /> }
    })
    .expect("mount the zero-argument handlers");
    let count = |name: &str| {
        events
            .borrow()
            .iter()
            .filter(|entry| **entry == name)
            .count()
    };

    let button = node(&app, "zero-click");
    let check = node(&app, "zero-check");
    let editor = node(&app, "zero-editor");

    app.click_node(button).expect("the zero-argument click");
    assert_eq!(count("click"), 1, "the zero-argument click ran");

    app.dispatch_intent(Intent::click_detailed(
        button,
        None,
        None,
        2,
        Some(PointerType::Mouse),
        Modifiers::default(),
    ))
    .expect("the zero-argument double-click");
    assert_eq!(count("dblclick"), 1, "the zero-argument dblclick ran");

    app.change_node(check, true)
        .expect("the zero-argument change");
    assert_eq!(count("change"), 1, "the zero-argument change ran");

    app.focus_node(editor).expect("the zero-argument focus");
    assert_eq!(count("focus"), 1, "the zero-argument focus ran");

    app.type_text_node(editor, "X")
        .expect("the zero-argument input");
    assert_eq!(count("input"), 1, "the zero-argument input ran");

    app.keydown_node(editor, Key::ArrowLeft)
        .expect("the zero-argument keydown");
    assert_eq!(count("keydown"), 1, "the zero-argument keydown ran");

    app.blur_node(editor).expect("the zero-argument blur");
    assert_eq!(count("blur"), 1, "the zero-argument blur ran");

    app.click_label("zero-submit")
        .expect("the zero-argument submit");
    assert_eq!(count("submit"), 1, "the form submits exactly once");
}

#[component]
fn ChangeSubjectProbe(seen: Rc<Cell<Option<ChangeSubject>>>) -> MountResult<MountPlan> {
    view! {
        <view
            aria:label="subject-item"
            selected={false}
            on:change={move |event: &mut ChangeEvent| {
                seen.set(Some(event.subject()));
            }}
        />
    }
}

#[test]
fn change_node_with_subject_reports_the_typed_state() {
    let seen = Rc::new(Cell::new(None));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let seen = seen.clone();
        move || view! { <ChangeSubjectProbe seen={seen} /> }
    })
    .expect("mount the subject probe");
    let item = node(&app, "subject-item");

    app.change_node_with_subject(item, true, ChangeSubject::Selected)
        .expect("dispatch a selected change");
    assert_eq!(seen.get(), Some(ChangeSubject::Selected));

    app.change_node(item, true)
        .expect("dispatch an intrinsic toggle");
    assert_eq!(
        seen.get(),
        Some(ChangeSubject::Toggle),
        "the plain change primitive keeps the intrinsic subject"
    );
}
