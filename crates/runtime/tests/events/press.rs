#![allow(unused_braces)]

use std::cell::Cell;
use std::rc::Rc;

use zenui_macro::{component, view};
use zenui_runtime::prelude::*;

fn node_id(app: &Runtime, label: &str) -> NodeId {
    app.presentation()
        .expect("snapshot")
        .find_label(label)
        .expect("the labelled element")
        .id()
}

#[test]
fn press_focuses_the_nearest_focusable_ancestor() {
    #[component]
    fn Tree(focused: Rc<Cell<u32>>) -> MountResult<MountPlan> {
        view! {
            <view>
                <button aria:label="before">"Before"</button>
                <view aria:label="row" on:focus={move |_event: FocusEvent| {
                    focused.set(focused.get() + 1);
                }}>
                    <view aria:label="child"><text>"Child"</text></view>
                </view>
            </view>
        }
    }

    let focused = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let focused = focused.clone();
        move || view! { <Tree focused={focused} /> }
    })
    .expect("mount");
    let before = node_id(&app, "before");
    app.focus("before").expect("focus before");
    let child = node_id(&app, "child");
    let row = node_id(&app, "row");

    let report = app
        .dispatch_intent(Intent::press(child, None))
        .expect("press the child");
    assert!(report.is_ok());
    assert!(report.changed());
    let snapshot = app.presentation().expect("snapshot");
    assert_eq!(
        snapshot.focus(),
        Some(row),
        "the nearest focusable ancestor receives focus"
    );
    assert_eq!(focused.get(), 1, "the focus handler runs once");

    app.dispatch_intent(Intent::press(before, None))
        .expect("press the button");
    assert_eq!(
        app.presentation().expect("snapshot").focus(),
        Some(before),
        "an inherently focusable target receives focus directly"
    );
}

#[test]
fn press_skips_disabled_targets_and_rejects_hidden_ones() {
    #[component]
    fn Tree() -> MountResult<MountPlan> {
        view! {
            <view>
                <button aria:label="live">"Live"</button>
                <button aria:label="blocked" disabled={true}>"Blocked"</button>
            </view>
        }
    }

    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <Tree /> }
        })
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");
    let live = app
        .presentation_of(window)
        .expect("snapshot")
        .find_label("live")
        .expect("live")
        .id();
    let blocked = app
        .presentation_of(window)
        .expect("snapshot")
        .find_label("blocked")
        .expect("blocked")
        .id();
    app.focus_node(live).expect("focus live");

    let report = app
        .dispatch_intent(Intent::press(blocked, None))
        .expect("press the disabled button");
    assert!(!report.changed());
    assert_eq!(
        app.presentation_of(window).expect("snapshot").focus(),
        Some(live),
        "a disabled target leaves focus alone"
    );

    app.hide(window).expect("hide the window");
    assert_eq!(
        app.dispatch_intent(Intent::press(live, None)),
        Err(DispatchError::Hidden(live)),
        "a hidden target cannot take focus"
    );
}

#[test]
fn press_places_the_caret_at_the_host_offset_including_non_bmp_text() {
    #[component]
    fn Editor() -> MountResult<MountPlan> {
        let value = signal(String::from("a🙂bc"));
        view! {
            <text-input
                aria:label="emoji"
                value={value}
                on:input={move |next: String| value.set(next)}
            />
        }
    }

    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <Editor /> }).expect("mount");
    let input = node_id(&app, "emoji");

    // 第一次按压移动焦点并放置 caret：显露来自这次提交的已提交帧，
    // 换了焦点时 caret 数值没有可比性，只报告焦点变化。
    let report = app
        .dispatch_intent(Intent::press(input, Some(2)))
        .expect("press after the emoji");
    assert!(
        report.changed(),
        "the press commits the focus and the caret"
    );
    assert!(report.reveal().focus_changed(), "the press moves focus");
    assert!(
        !report.reveal().caret_changed(),
        "a focus change suppresses the caret flag"
    );
    let snapshot = app.presentation().expect("snapshot");
    let edit = snapshot.node(input).expect("input").edit().expect("edit");
    assert_eq!(snapshot.focus(), Some(input));
    assert_eq!(edit.caret(), 2, "the caret counts scalar values");
    assert_eq!(edit.anchor(), 2);
    assert_eq!(edit.selection(), Some((2, 2)));

    // 焦点已经在输入上：第二次按压只移动已提交的 caret，`caret_changed`
    // 必须来自两次已提交帧的差异。
    let report = app
        .dispatch_intent(Intent::press(input, Some(99)))
        .expect("press past the end");
    assert!(report.changed(), "the press commits the moved caret");
    assert!(
        !report.reveal().focus_changed(),
        "the press keeps the focused input"
    );
    assert!(
        report.reveal().caret_changed(),
        "the committed caret moved from 2 to 4"
    );
    let snapshot = app.presentation().expect("snapshot");
    let edit = snapshot.node(input).expect("input").edit().expect("edit");
    assert_eq!(edit.caret(), 4, "the host offset is clamped to the value");
}

#[test]
fn controlled_checkboxes_align_to_the_binding_after_one_change() {
    #[component]
    fn Controlled(calls: Rc<Cell<u32>>) -> MountResult<MountPlan> {
        let checked = signal(false);
        let writes = calls.clone();
        view! {
            <view>
                <button
                    aria:label="external"
                    on:click={move || checked.set(true)}
                >"External"</button>
                <checkbox
                    aria:label="controlled"
                    checked={checked}
                    on:change={move |next: bool| {
                        writes.set(writes.get() + 1);
                        checked.set(next);
                    }}
                />
            </view>
        }
    }

    let calls = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let calls = calls.clone();
        move || view! { <Controlled calls={calls} /> }
    })
    .expect("mount");
    let checkbox = node_id(&app, "controlled");

    let report = app.change_node(checkbox, true).expect("user change");
    assert!(report.changed());
    assert_eq!(calls.get(), 1, "one user change runs on:change once");
    assert_eq!(app.checked("controlled"), Some(true));

    app.click_label("external").expect("programmatic write");
    assert_eq!(
        calls.get(),
        1,
        "programmatic binding writes do not dispatch on:change"
    );
    assert_eq!(app.checked("controlled"), Some(true));
}

#[test]
fn a_controlled_checkbox_realigns_when_the_handler_does_not_accept() {
    #[component]
    fn Controlled() -> MountResult<MountPlan> {
        let checked = signal(false);
        view! {
            <checkbox
                aria:label="controlled"
                checked={checked}
                on:change={move |_next: bool| {}}
            />
        }
    }

    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <Controlled /> }).expect("mount");
    let checkbox = node_id(&app, "controlled");

    let report = app.change_node(checkbox, true).expect("user change");
    assert!(!report.changed());
    assert_eq!(
        app.checked("controlled"),
        Some(false),
        "the checked binding remains authoritative"
    );
}

#[test]
fn an_uncontrolled_checkbox_toggles_without_a_handler() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <checkbox aria:label="bare" /> })
        .expect("mount");
    let checkbox = node_id(&app, "bare");
    assert_eq!(app.checked("bare"), Some(false));

    let report = app.change_node(checkbox, true).expect("local toggle");
    assert!(report.changed());
    assert_eq!(app.checked("bare"), Some(true));
}

#[test]
fn a_controlled_checkbox_without_a_handler_does_not_toggle() {
    #[component]
    fn Controlled() -> MountResult<MountPlan> {
        let checked = signal(false);
        view! { <checkbox aria:label="controlled" checked={checked} /> }
    }

    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <Controlled /> }).expect("mount");
    let checkbox = node_id(&app, "controlled");

    let report = app.change_node(checkbox, true).expect("user change");
    assert!(!report.changed());
    assert_eq!(
        app.checked("controlled"),
        Some(false),
        "the binding remains authoritative without a handler"
    );

    // 同一条规则适用于 click/keydown 默认：没有处理器写入时，本地切换被
    // 受控绑定对齐，外层路由不能把这次提交算成呈现变化。
    let report = app.click_label("controlled").expect("user click");
    assert!(
        !report.changed(),
        "the click default's re-aligned local toggle is not a presentation change"
    );
    assert_eq!(app.checked("controlled"), Some(false));
}

#[component]
fn PressFlushBomb() -> MountResult<MountPlan> {
    Err(MountError::Component("press flush boom"))
}

#[component]
fn PressFlushFailure() -> MountResult<MountPlan> {
    let open = signal(false);
    let when = memo(move || open.get());
    view! {
        <view>
            <button aria:label="before">"Before"</button>
            <view
                aria:label="row"
                on:focus={move |_event: FocusEvent| open.set(true)}
            >
                <view aria:label="child"><text>"Child"</text></view>
            </view>
            <Show when={when}><PressFlushBomb /></Show>
        </view>
    }
}

#[test]
fn a_press_focus_flush_failure_is_contained_in_the_turn_report() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <PressFlushFailure /> })
        .expect("mount");
    let child = node_id(&app, "child");
    let row = node_id(&app, "row");
    app.focus("before").expect("focus before");

    let report = app
        .dispatch_intent(Intent::press(child, None))
        .expect("the press flush failure is returned as a turn report");
    assert_eq!(
        report.errors(),
        [TurnError::FactoryFailed(MountError::Component(
            "press flush boom"
        ))],
        "the focus handler's failing branch is the press turn's typed error"
    );
    assert!(
        report.changed(),
        "the failed flush committed the focus revision before reporting the factory error"
    );
    // 失败的结构刷新仍提交了树的 revision，焦点随提交进入 presentation；
    // changed 与 reveal 描述的都是这份已提交状态，而不是未发布的帧。
    assert_eq!(
        app.presentation().expect("snapshot").focus(),
        Some(row),
        "the failed flush still commits the settled focus to the presentation"
    );
    assert!(
        report.reveal().focus_changed(),
        "reveal describes the committed focus, not an unpublished frame"
    );

    // 下一次按压仍能派发；破损分支的错误继续留在报告里，不结束调用方。
    let report = app
        .dispatch_intent(Intent::press(child, None))
        .expect("the next press still dispatches");
    assert_eq!(
        report.errors(),
        [TurnError::FactoryFailed(MountError::Component(
            "press flush boom"
        ))],
        "the persistent branch failure is reported once per turn"
    );
}

#[component]
fn PressBlurFlushFailure() -> MountResult<MountPlan> {
    let open = signal(false);
    let when = memo(move || open.get());
    view! {
        <view>
            <button
                aria:label="first"
                on:blur={move |_event: BlurEvent| open.set(true)}
            >"First"</button>
            <button aria:label="second">"Second"</button>
            <Show when={when}><PressFlushBomb /></Show>
        </view>
    }
}

#[test]
fn a_press_blur_handler_failure_is_contained_in_the_turn_report() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <PressBlurFlushFailure /> })
        .expect("mount");
    app.focus("first").expect("focus the first button");
    let second = node_id(&app, "second");

    let report = app
        .dispatch_intent(Intent::press(second, None))
        .expect("the blur flush failure is returned as a turn report");
    assert_eq!(
        report.errors(),
        [TurnError::FactoryFailed(MountError::Component(
            "press flush boom"
        ))],
        "the blur handler's failing branch is the press turn's typed error"
    );
    assert!(
        report.changed(),
        "the failed blur flush still committed the moved focus before reporting the factory error"
    );
    // changed 不能只由 handler 写入证明：这里同时固定已提交焦点与 reveal，
    // 让“焦点真的移动”成为 changed 的独立证据。
    assert!(
        report.reveal().focus_changed(),
        "the press turn reports the committed focus reveal"
    );
    assert_eq!(
        app.presentation().expect("snapshot").focus(),
        Some(second),
        "the committed frame carries the focus moved off the blur handler's tree"
    );
}

#[component]
fn PressCaretFlushFailure() -> MountResult<MountPlan> {
    let open = signal(false);
    let when = memo(move || open.get());
    let draft = signal(String::from("hello"));
    view! {
        <view>
            <button aria:label="before">"Before"</button>
            <text-input
                aria:label="editor"
                value={draft}
                on:focus={move |_event: FocusEvent| open.set(true)}
            />
            <Show when={when}><PressFlushBomb /></Show>
        </view>
    }
}

#[test]
fn a_press_flush_failure_does_not_place_the_caret() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <PressCaretFlushFailure /> })
        .expect("mount");
    app.focus("before").expect("focus the before button");
    let editor = node_id(&app, "editor");
    assert!(app.set_caret("editor", 1), "place a committed caret");

    let report = app
        .dispatch_intent(Intent::press(editor, Some(3)))
        .expect("the press flush failure is returned as a turn report");
    assert_eq!(
        report.errors(),
        [TurnError::FactoryFailed(MountError::Component(
            "press flush boom"
        ))],
        "the focus handler's failing branch is the press turn's typed error"
    );
    assert!(
        report.changed(),
        "the failed flush still committed the moved focus"
    );
    assert_eq!(
        app.caret("editor"),
        Some(1),
        "the failed flush skipped the caret write; the caret keeps its committed position"
    );
}

/// 焦点处理器写入一个活信号，再在被拒绝的 Memo 写入上留下 Context fault：
/// 收尾在刷新之前停住，补发刷新发布焦点与信号写入。
#[component]
fn PressStalledRetry() -> MountResult<MountPlan> {
    let ticks = signal(0_i32);
    let sink = signal(0_i32);
    let shown = memo(move || format!("tick={}", ticks.get()));
    let lazy = memo(move || {
        sink.set(1);
        1_i32
    });
    view! {
        <view>
            <text>{shown}</text>
            <button aria:label="before">"Before"</button>
            <view
                aria:label="row"
                on:focus={move |_event: FocusEvent| {
                    ticks.set(1);
                    let _ = lazy.get();
                }}
            >
                <view aria:label="child"><text>"Child"</text></view>
            </view>
        </view>
    }
}

#[test]
fn a_stalled_press_retry_publishes_and_reports_changed() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <PressStalledRetry /> })
        .expect("mount");
    app.focus("before").expect("focus before");
    let child = node_id(&app, "child");

    let report = app
        .dispatch_intent(Intent::press(child, None))
        .expect("the stalled press is returned as a turn report");
    assert_eq!(
        report.errors(),
        [TurnError::Reactive(ReactiveError::Context {
            operation: "Signal::set",
            phase: Phase::Memo,
        })],
        "the pre-refresh Memo fault is the press turn's typed error"
    );
    assert!(
        report.changed(),
        "the Stalled retry published the focus and the live signal write"
    );
    assert!(
        app.texts().iter().any(|text| text == "tick=1"),
        "the retry published the handler's live write"
    );
    let snapshot = app.presentation().expect("snapshot");
    let row = snapshot.find_label("row").expect("row").id();
    assert_eq!(
        snapshot.focus(),
        Some(row),
        "the retry published the focus it moved"
    );
}

/// 焦点处理器让一个值绑定 memo 变脏；刷新在树阶段之前结算它时记录
/// Context fault 并结束本轮刷新。没有新 revision，焦点移动不在宿主的
/// 已提交帧里，按压不能为它请求显露。
#[component]
fn PressPreRefreshFault() -> MountResult<MountPlan> {
    let open = signal(false);
    let when = memo(move || open.get());
    let armed = signal(false);
    let tick = signal(0_i32);
    let sink = signal(0_i32);
    let poisoned = memo(move || {
        let value = tick.get();
        if armed.get() {
            sink.set(value);
        }
        format!("tick={value}")
    });
    view! {
        <view>
            <text>{poisoned}</text>
            <button aria:label="before">"Before"</button>
            <view
                aria:label="row"
                on:focus={move |_event: FocusEvent| {
                    armed.set(true);
                    tick.set(1);
                    open.set(true);
                }}
            >
                <view aria:label="child"><text>"Child"</text></view>
            </view>
            <Show when={when}><PressFlushBomb /></Show>
        </view>
    }
}

#[test]
fn a_press_pre_refresh_failure_requests_no_reveal_for_the_unpublished_frame() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <PressPreRefreshFault /> })
        .expect("mount");
    app.focus("before").expect("focus the before button");
    let before = node_id(&app, "before");
    let cached = app.presentation().expect("snapshot");
    assert_eq!(cached.focus(), Some(before));
    let child = node_id(&app, "child");

    let report = app
        .dispatch_intent(Intent::press(child, None))
        .expect("the pre-refresh failure is returned as a turn report");
    assert_eq!(
        report.errors(),
        [TurnError::Reactive(ReactiveError::Context {
            operation: "Signal::set",
            phase: Phase::Memo,
        })],
        "the pre-refresh Memo fault is the press turn's typed error"
    );
    assert!(!report.changed());
    assert!(
        !report.reveal().needs_reveal(),
        "no reveal is requested for the unpublished focus"
    );
    assert_eq!(
        app.presentation().expect("cached frame").focus(),
        Some(before),
        "the pre-refresh failure did not commit the focus move"
    );
}

/// 一次性的 Memo 阶段写故障：焦点处理器只写一个 live memo 的源信号，
/// 故障在收尾的错误阶段出现，刷新在提交任何树之前停住。
#[component]
fn PressFocusFault(armed: Rc<Cell<bool>>) -> MountResult<MountPlan> {
    let trigger = signal(0_i32);
    let sink = signal(0_i32);
    let shown = memo(move || {
        let value = trigger.get();
        // 挂载时 value 为 0，不触发故障；焦点处理器写 1 后才在结算里故障。
        // 文本是常量：这次写入不是可见变化，之后的空按压没有真实帧变化。
        if value == 1 && armed.get() {
            armed.set(false);
            sink.set(value);
        }
        String::from("tick")
    });
    view! {
        <view>
            <text aria:label="press-tick">{shown}</text>
            <button aria:label="press-first">"First"</button>
            <button
                aria:label="press-second"
                on:focus={move |_event: FocusEvent| trigger.set(1)}
            >"Second"</button>
        </view>
    }
}

#[test]
fn a_press_after_a_failed_focus_move_reports_no_change() {
    let armed = Rc::new(Cell::new(true));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let armed = armed.clone();
        move || view! { <PressFocusFault armed={armed.clone()} /> }
    })
    .expect("mount");
    app.focus("press-first").expect("focus the first button");
    let failed = app
        .focus("press-second")
        .expect("the pre-refresh fault is contained");
    assert!(
        !failed.changed(),
        "the unpublished focus move publishes no change"
    );

    // 恢复后的本地焦点就是已提交焦点：按压它不移动焦点，也不改变 caret。
    // 收尾若因失败的 turn 留下的脏标记提交同一棵树，已提交影子相同使
    // changed 仍然沉默，但会推进 revision；空的按压必须连 revision 都不推进。
    let revision = app.presentation_revision();
    let first = node_id(&app, "press-first");
    let report = app
        .dispatch_intent(Intent::press(first, None))
        .expect("press the already focused button");
    assert!(
        !report.changed(),
        "an empty press after a failed focus move commits no identical frame"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "the empty press requests no reveal"
    );
    assert_eq!(
        app.presentation_revision(),
        revision,
        "the empty press commits no identical revision"
    );
    assert_eq!(
        app.presentation().expect("snapshot").focus(),
        Some(first),
        "the committed frame keeps the restored focus"
    );
}

/// 已聚焦的按压目标不移动焦点、没有 handler；它的收尾 flush 仍会发布
/// 同树输入保留的文本编辑。changed 必须报告这份已提交帧。
#[component]
fn PressPublishesKeptEdit(armed: Rc<Cell<bool>>) -> MountResult<MountPlan> {
    let sink = signal(0_i32);
    let lazy = memo(move || {
        sink.set(1);
        1_i32
    });
    view! {
        <view>
            <button aria:label="press-keep-target">"Press"</button>
            <text-input
                aria:label="press-kept"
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
fn a_press_reports_the_kept_text_frame_its_flush_publishes() {
    let armed = Rc::new(Cell::new(false));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let armed = armed.clone();
        move || view! { <PressPublishesKeptEdit armed={armed.clone()} /> }
    })
    .expect("mount");
    let target = node_id(&app, "press-keep-target");
    let kept = node_id(&app, "press-kept");
    app.focus("press-keep-target")
        .expect("focus the press target");
    app.type_text_node(kept, "ab").expect("type the base text");
    assert_eq!(app.caret("press-kept"), Some(2));

    armed.set(true);
    let failed = app
        .type_text_node(kept, "X")
        .expect("the pre-refresh fault is contained");
    assert!(!failed.changed());
    assert_eq!(app.caret("press-kept"), Some(3));

    // 目标已经是焦点：这次按压不派发焦点事件、不移动 caret，只是让收尾
    // flush 发布保留的文本编辑。
    armed.set(false);
    let report = app
        .dispatch_intent(Intent::press(target, None))
        .expect("the empty press is contained");
    assert!(
        report.changed(),
        "the press's flush publishes the kept text edit"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "the press moves no focus, caret or preedit"
    );
    assert_eq!(
        app.presentation()
            .expect("snapshot")
            .find_label("press-kept")
            .expect("input")
            .text_value(),
        Some("abX"),
        "the committed frame carries the kept edit"
    );
}

/// 受控输入在一次失败的编辑 turn 里留下待结算的 `abX`/caret 3（已提交仍是
/// `ab`/2）。失败的命令不放弃派发：宿主在同一输入上按压到 caret 2 时，收尾
/// 按投递滞后保留 `abX` 并把它发布为已提交帧，changed 按这次文本帧差报告，
/// caret 落在已提交位置所以不请求显露。再按压一次时帧不再变化。
#[component]
fn KeptCaretPress(mode: Rc<Cell<u8>>) -> MountResult<MountPlan> {
    let sink = signal(0_i32);
    let lazy = memo(move || {
        sink.set(1);
        1_i32
    });
    let controlled = signal(String::from("ab"));
    view! {
        <view>
            <text-input
                aria:label="press-kept-editor"
                value={controlled}
                on:input={move |next: String| match mode.get() {
                    1 => {
                        let _ = lazy.get();
                    }
                    2 => {}
                    _ => controlled.set(next),
                }}
            />
        </view>
    }
}

#[test]
fn a_press_publishes_a_kept_frame_then_a_repeat_reports_no_change() {
    let mode = Rc::new(Cell::new(0_u8));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let mode = mode.clone();
        move || view! { <KeptCaretPress mode={mode.clone()} /> }
    })
    .expect("mount");
    let input = node_id(&app, "press-kept-editor");
    app.focus("press-kept-editor").expect("focus the editor");
    app.set_caret_node(input, 2).expect("caret at the end");
    assert_eq!(
        app.presentation()
            .expect("snapshot")
            .find_label("press-kept-editor")
            .expect("editor")
            .text_value(),
        Some("ab")
    );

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
        app.caret("press-kept-editor"),
        Some(3),
        "the failed edit keeps the local caret"
    );

    // 目标已经是焦点：这次按压不移动焦点，只把本地 caret 放到 2；收尾把
    // 待结算的本地文本发布为已提交帧。
    mode.set(2);
    let revision = app.presentation_revision();
    let report = app
        .dispatch_intent(Intent::press(input, Some(2)))
        .expect("the press is contained");
    assert_ne!(
        app.presentation_revision(),
        revision,
        "the caret placement commits the tree"
    );
    assert!(
        report.changed(),
        "the press publishes the kept local text frame"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "the committed caret did not move, so the press requests no caret reveal"
    );
    assert_eq!(app.caret("press-kept-editor"), Some(2));
    let snapshot = app.presentation().expect("snapshot");
    let editor = snapshot.find_label("press-kept-editor").expect("editor");
    assert_eq!(editor.text_value(), Some("abX"));
    assert_eq!(editor.edit().expect("edit state").caret(), 2);

    // 已提交帧与前一次相同：重复按压保持静默。
    let report = app
        .dispatch_intent(Intent::press(input, Some(2)))
        .expect("the repeating press is contained");
    assert!(
        !report.changed(),
        "a repeated press onto the committed frame is not a change"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "the repeated press requests no reveal"
    );
}
