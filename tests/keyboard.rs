#![allow(unused_braces)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use zenui::prelude::*;

type Log = Rc<RefCell<Vec<&'static str>>>;

fn record(log: &Log, entry: &'static str) {
    log.borrow_mut().push(entry);
}

#[test]
fn keydown_runs_capture_target_and_bubble_in_path_order() {
    let log: Log = Rc::new(RefCell::new(Vec::new()));
    let mut app = Runtime::new();
    app.mount({
        let log = log.clone();
        move || {
            let panel_capture = log.clone();
            let panel_target = log.clone();
            let panel_bubble = log.clone();
            let target_capture = log.clone();
            let target_target = log.clone();
            let target_bubble = log.clone();
            view! {
                <view
                    aria:label="panel"
                    on:keydown_capture={move |_event: &mut KeyEvent| {
                        record(&panel_capture, "panel-capture")
                    }}
                    on:keydown={move |_event: &mut KeyEvent| record(&panel_target, "panel-target")}
                    on:keydown_bubble={move |_event: &mut KeyEvent| {
                        record(&panel_bubble, "panel-bubble")
                    }}
                >
                    <button
                        aria:label="target"
                        on:keydown_capture={move |_event: &mut KeyEvent| {
                            record(&target_capture, "target-capture")
                        }}
                        on:keydown={move |_event: &mut KeyEvent| {
                            record(&target_target, "target-target")
                        }}
                        on:keydown_bubble={move |_event: &mut KeyEvent| {
                            record(&target_bubble, "target-bubble")
                        }}
                    >"Target"</button>
                </view>
            }
        }
    })
    .expect("mount");
    let target = app
        .presentation()
        .expect("snapshot")
        .find_label("target")
        .expect("target")
        .id();
    app.focus("target").expect("focus the target");

    let report = app
        .dispatch_intent(Intent::keydown(target, Key::Enter, Modifiers::default()))
        .expect("keydown turn");
    assert!(report.is_ok());
    assert_eq!(
        *log.borrow(),
        [
            "panel-capture",
            "target-capture",
            "target-target",
            "panel-bubble"
        ],
        "capture runs root→hit, target runs once, bubble runs from the hit parent"
    );
}

#[test]
fn enter_and_space_activate_a_focused_button_through_the_default() {
    let clicks: Rc<RefCell<Vec<&'static str>>> = Rc::new(RefCell::new(Vec::new()));
    let mut app = Runtime::new();
    app.mount({
        let clicks = clicks.clone();
        move || {
            let enter = clicks.clone();
            let space = clicks.clone();
            view! {
                <view>
                    <button aria:label="enter" on:click={move || record(&enter, "enter")}>
                        "Enter"
                    </button>
                    <button aria:label="space" on:click={move || record(&space, "space")}>
                        "Space"
                    </button>
                </view>
            }
        }
    })
    .expect("mount");
    let snapshot = app.presentation().expect("snapshot");
    let enter = snapshot.find_label("enter").expect("enter").id();
    let space = snapshot.find_label("space").expect("space").id();

    app.focus("enter").expect("focus enter");
    app.dispatch_intent(Intent::keydown(enter, Key::Enter, Modifiers::default()))
        .expect("enter turn");
    app.focus("space").expect("focus space");
    app.dispatch_intent(Intent::keydown(space, Key::Space, Modifiers::default()))
        .expect("space turn");

    assert_eq!(*clicks.borrow(), ["enter", "space"]);
}

#[test]
fn consuming_keydown_stops_the_default_action() {
    let clicks: Rc<RefCell<Vec<&'static str>>> = Rc::new(RefCell::new(Vec::new()));
    let mut app = Runtime::new();
    app.mount({
        let clicks = clicks.clone();
        move || {
            let click = clicks.clone();
            let key = clicks.clone();
            view! {
                <view>
                    <button
                        aria:label="button"
                        on:keydown={move |event: &mut KeyEvent| {
                            record(&key, "keydown");
                            event.consume();
                        }}
                        on:click={move || record(&click, "click")}
                    >"Button"</button>
                </view>
            }
        }
    })
    .expect("mount");
    let button = app
        .presentation()
        .expect("snapshot")
        .find_label("button")
        .expect("button")
        .id();
    app.focus("button").expect("focus the button");

    let report = app
        .dispatch_intent(Intent::keydown(button, Key::Enter, Modifiers::default()))
        .expect("keydown turn");
    assert!(report.outcome().consumed());
    assert_eq!(
        *clicks.borrow(),
        ["keydown"],
        "the click default is skipped"
    );
}

#[test]
fn editing_keys_update_the_committed_text_input() {
    #[component]
    fn Draft() -> MountResult<MountPlan> {
        let value = signal(String::from("abc"));
        view! {
            <text-input
                aria:label="draft"
                value={value}
                on:input={move |next: String| value.set(next)}
            />
        }
    }

    let mut app = Runtime::new();
    app.mount(|| view! { <Draft /> }).expect("mount");
    let input = app
        .presentation()
        .expect("snapshot")
        .find_label("draft")
        .expect("input")
        .id();
    app.focus("draft").expect("focus the input");
    app.set_caret_node(input, 3).expect("caret at the end");

    app.dispatch_intent(Intent::keydown(input, Key::Backspace, Modifiers::default()))
        .expect("backspace turn");
    assert_eq!(
        app.presentation()
            .expect("snapshot")
            .find_label("draft")
            .expect("input")
            .text_value(),
        Some("ab"),
        "the runtime applies the editing default and emits one input"
    );

    app.dispatch_intent(Intent::keydown(input, Key::Home, Modifiers::default()))
        .expect("home turn");
    app.dispatch_intent(Intent::keydown(input, Key::Delete, Modifiers::default()))
        .expect("delete turn");
    assert_eq!(
        app.presentation()
            .expect("snapshot")
            .find_label("draft")
            .expect("input")
            .text_value(),
        Some("b"),
        "Home moves the caret and Delete removes the first character"
    );
}

/// keydown handler 读一个在 Memo 阶段写入的 memo，留下刷新前故障；随后
/// Arrow/Home/End 默认移动 caret。收尾在值阶段之前停住，没有提交 caret
/// 帧，changed/reveal 必须沉默。
#[component]
fn ArrowFault() -> MountResult<MountPlan> {
    let sink = signal(0_i32);
    let lazy = memo(move || {
        sink.set(1);
        1_i32
    });
    view! {
        <text-input
            aria:label="arrow-fault"
            value={once(String::from("ab"))}
            on:keydown={move |_event: &mut KeyEvent| {
                let _ = lazy.get();
            }}
        />
    }
}

#[test]
fn an_arrow_default_whose_flush_never_commits_reports_no_change() {
    for key in [Key::ArrowRight, Key::End] {
        let mut app = Runtime::new();
        app.mount(|| view! { <ArrowFault /> }).expect("mount");
        let input = app
            .presentation()
            .expect("snapshot")
            .find_label("arrow-fault")
            .expect("input")
            .id();
        app.focus("arrow-fault").expect("focus the input");
        // 失败之前固定已提交快照；失败的刷新不推进 revision，缓存保持它。
        let committed_caret = app
            .presentation()
            .expect("snapshot")
            .find_label("arrow-fault")
            .expect("input")
            .edit()
            .expect("edit state")
            .caret();

        let report = app
            .dispatch_intent(Intent::keydown(input, key, Modifiers::default()))
            .expect("the pre-refresh fault is contained");
        assert_eq!(
            report.errors(),
            [TurnError::Reactive(ReactiveError::Context {
                operation: "Signal::set",
                phase: Phase::Memo,
            })],
            "the handler's Memo fault is the keydown turn's typed error"
        );
        assert!(
            !report.changed(),
            "{key:?} moved only the unpublished local caret"
        );
        assert!(
            !report.reveal().needs_reveal(),
            "no reveal is requested for the uncommitted caret move"
        );
        let snapshot = app.presentation().expect("snapshot");
        assert_eq!(
            snapshot
                .find_label("arrow-fault")
                .expect("input")
                .edit()
                .expect("edit state")
                .caret(),
            committed_caret,
            "the cached committed frame keeps the pre-turn caret"
        );
        assert_eq!(
            app.caret("arrow-fault"),
            Some(committed_caret),
            "the uncommitted local caret move is not left as the next baseline"
        );
        assert_eq!(committed_caret, 0);
    }
}

#[test]
fn a_rejected_default_edit_restores_the_idle_phase() {
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view>
                <text-input aria:label="field" value="hello" />
            </view>
        }
    })
    .expect("mount");
    let field = app
        .presentation()
        .expect("snapshot")
        .find_label("field")
        .expect("field")
        .id();
    app.focus("field").expect("focus the field");

    app.set_caret_node(field, 5).expect("caret at the end");
    assert_eq!(
        app.dispatch_intent(Intent::keydown(field, Key::Backspace, Modifiers::default())),
        Err(DispatchError::WrongKind {
            node: field,
            operation: NodeOperation::Backspace,
        }),
        "the editing default has no on:input handler to dispatch"
    );
    app.focus_node(field)
        .expect("a direct primitive runs after the rejected Backspace default");

    app.set_caret_node(field, 0).expect("caret at the start");
    assert_eq!(
        app.dispatch_intent(Intent::keydown(field, Key::Delete, Modifiers::default())),
        Err(DispatchError::WrongKind {
            node: field,
            operation: NodeOperation::DeleteForward,
        }),
        "the editing default has no on:input handler to dispatch"
    );
    app.focus_node(field)
        .expect("a direct primitive runs after the rejected Delete default");

    assert_eq!(
        app.presentation()
            .expect("snapshot")
            .find_label("field")
            .expect("field")
            .text_value(),
        Some("hello"),
        "the rejected defaults leave the committed value untouched"
    );
}

#[test]
fn tab_traverses_focus_inside_the_window() {
    let mut app = Runtime::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! {
                <view>
                    <button aria:label="first">"First"</button>
                    <button aria:label="second">"Second"</button>
                </view>
            }
        })
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");
    app.focus("first").expect("focus first");
    let first = app
        .presentation_of(window)
        .expect("snapshot")
        .find_label("first")
        .expect("first")
        .id();

    app.dispatch_intent(Intent::keydown(first, Key::Tab, Modifiers::default()))
        .expect("tab turn");
    let snapshot = app.presentation_of(window).expect("snapshot");
    assert_eq!(
        snapshot
            .focus()
            .and_then(|focus| snapshot.node(focus))
            .and_then(|element| element.label()),
        Some("second"),
        "Tab moves focus to the next control"
    );

    let second = snapshot.find_label("second").expect("second").id();
    app.dispatch_intent(Intent::keydown(
        second,
        Key::Tab,
        Modifiers::new(true, false, false, false),
    ))
    .expect("shift-tab turn");
    let snapshot = app.presentation_of(window).expect("snapshot");
    assert_eq!(
        snapshot
            .focus()
            .and_then(|focus| snapshot.node(focus))
            .and_then(|element| element.label()),
        Some("first"),
        "Shift+Tab moves focus backwards"
    );
}

#[test]
fn window_keydown_is_the_fallback_without_focus() {
    let log: Log = Rc::new(RefCell::new(Vec::new()));
    let mut app = Runtime::new();
    app.declare_windows({
        let log = log.clone();
        move |catalog| {
            catalog.window(WindowSpec::new("main").primary(), move |window| {
                let log = log.clone();
                window
                    .on_keydown(move |event: &mut KeyEvent| {
                        record(&log, "window");
                        if event.key() == Key::Escape {
                            event.consume();
                        }
                        HandlerOutcome::Ok
                    })
                    .expect("register the window keydown fallback");
                view! { <view><text>"main"</text></view> }
            })
        }
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");

    let report = app
        .dispatch_intent(Intent::keydown_window(
            window,
            Key::Enter,
            Modifiers::default(),
        ))
        .expect("window keydown turn");
    assert!(!report.outcome().consumed());
    assert_eq!(*log.borrow(), ["window"]);

    let report = app
        .dispatch_intent(Intent::keydown_window(
            window,
            Key::Escape,
            Modifiers::default(),
        ))
        .expect("window escape turn");
    assert!(report.outcome().consumed());
    assert_eq!(*log.borrow(), ["window", "window"]);
}

#[test]
fn a_window_keydown_panic_is_a_typed_turn_error_and_the_slot_stays_usable() {
    let calls = Rc::new(Cell::new(0));
    let mut app = Runtime::new();
    app.declare_windows({
        let calls = calls.clone();
        move |catalog| {
            catalog.window(WindowSpec::new("main").primary(), move |window| {
                let calls = calls.clone();
                window
                    .on_keydown(move |_event: &mut KeyEvent| {
                        calls.set(calls.get() + 1);
                        panic!("window keydown boom");
                    })
                    .expect("register the panicking keydown");
                view! { <view><text>"main"</text></view> }
            })
        }
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");

    for expected in [1, 2] {
        let report = app
            .dispatch_intent(Intent::keydown_window(
                window,
                Key::Enter,
                Modifiers::default(),
            ))
            .expect("the panic is contained in the turn");
        assert!(matches!(
            report.errors(),
            [TurnError::HandlerPanicked(panic)] if panic.message() == "window keydown boom"
        ));
        assert_eq!(calls.get(), expected, "the handler slot is reusable");
    }
}

#[test]
fn reopening_a_window_requires_fresh_keydown_registration() {
    let calls = Rc::new(Cell::new(0));
    let first = Rc::new(Cell::new(true));
    let mut app = Runtime::new();
    app.declare_windows({
        let calls = calls.clone();
        let first = first.clone();
        move |catalog| {
            let calls = calls.clone();
            let first = first.clone();
            catalog.window(WindowSpec::new("main").primary(), move |window| {
                if first.replace(false) {
                    let calls = calls.clone();
                    window
                        .on_keydown(move |_event: &mut KeyEvent| {
                            calls.set(calls.get() + 1);
                            HandlerOutcome::Ok
                        })
                        .expect("register the first activation's handler");
                }
                view! { <view><text>"main"</text></view> }
            })
        }
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");
    app.dispatch_intent(Intent::keydown_window(
        window,
        Key::Enter,
        Modifiers::default(),
    ))
    .expect("first activation keydown");
    assert_eq!(calls.get(), 1);

    app.close_window(window).expect("close the window");
    let reopened = app.show("main").expect("reopen the window");
    app.dispatch_intent(Intent::keydown_window(
        reopened,
        Key::Enter,
        Modifiers::default(),
    ))
    .expect("second activation keydown");
    assert_eq!(
        calls.get(),
        1,
        "closing released the old activation's keydown handler"
    );
}

#[test]
fn keydown_into_a_disabled_subtree_runs_no_stage_or_default() {
    let log: Log = Rc::new(RefCell::new(Vec::new()));
    let clicks = Rc::new(Cell::new(0));
    let inputs = Rc::new(Cell::new(0));
    let submits = Rc::new(Cell::new(0));
    let mut app = Runtime::new();
    app.mount({
        let log = log.clone();
        let clicks = clicks.clone();
        let inputs = inputs.clone();
        let submits = submits.clone();
        move || {
            let root_capture = log.clone();
            let root_target = log.clone();
            let root_bubble = log.clone();
            let locked_capture = log.clone();
            let locked_target = log.clone();
            let locked_bubble = log.clone();
            let blocked_target = log.clone();
            let clicks = clicks.clone();
            let inputs = inputs.clone();
            let submits = submits.clone();
            view! {
                <view
                    aria:label="root"
                    on:keydown_capture={move |_event: &mut KeyEvent| {
                        record(&root_capture, "root-capture")
                    }}
                    on:keydown={move |_event: &mut KeyEvent| {
                        record(&root_target, "root-target")
                    }}
                    on:keydown_bubble={move |_event: &mut KeyEvent| {
                        record(&root_bubble, "root-bubble")
                    }}
                >
                    <view
                        aria:label="locked"
                        disabled={true}
                        on:keydown_capture={move |_event: &mut KeyEvent| {
                            record(&locked_capture, "locked-capture")
                        }}
                        on:keydown={move |_event: &mut KeyEvent| {
                            record(&locked_target, "locked-target")
                        }}
                        on:keydown_bubble={move |_event: &mut KeyEvent| {
                            record(&locked_bubble, "locked-bubble")
                        }}
                    >
                        <button
                            aria:label="blocked"
                            on:keydown={move |_event: &mut KeyEvent| {
                                record(&blocked_target, "blocked-target")
                            }}
                            on:click={move || clicks.set(clicks.get() + 1)}
                        >"Blocked"</button>
                        <form
                            aria:label="locked-form"
                            on:submit={move |_event: &mut SubmitEvent| {
                                submits.set(submits.get() + 1);
                            }}
                        >
                            <text-input
                                aria:label="locked-editor"
                                value={once("abc")}
                                on:input={move |_value: String| {
                                    inputs.set(inputs.get() + 1)
                                }}
                            />
                        </form>
                    </view>
                </view>
            }
        }
    })
    .expect("mount");
    let blocked = app
        .presentation()
        .expect("snapshot")
        .find_label("blocked")
        .expect("blocked button")
        .id();
    let editor = app
        .presentation()
        .expect("snapshot")
        .find_label("locked-editor")
        .expect("blocked editor")
        .id();

    for key in [Key::Enter, Key::Space] {
        let report = app
            .dispatch_intent(Intent::keydown(blocked, key, Modifiers::default()))
            .expect("a disabled target is a no-op, not an error");
        assert!(report.is_ok());
        assert!(!report.outcome().consumed());
        assert!(!report.outcome().prevent_default());
    }
    assert!(
        log.borrow().is_empty(),
        "capture, target and bubble stages all skip a disabled subtree: {:?}",
        log.borrow()
    );
    assert_eq!(clicks.get(), 0, "the button activation default is skipped");

    let report = app
        .dispatch_intent(Intent::keydown(
            editor,
            Key::Backspace,
            Modifiers::default(),
        ))
        .expect("the edit default is skipped without an error");
    assert!(report.is_ok());
    assert_eq!(inputs.get(), 0, "no edit reaches on:input");
    assert_eq!(
        app.presentation()
            .expect("snapshot")
            .find_label("locked-editor")
            .expect("blocked editor")
            .text_value(),
        Some("abc"),
        "the disabled editor keeps its value"
    );

    let report = app
        .dispatch_intent(Intent::keydown(editor, Key::Enter, Modifiers::default()))
        .expect("the submit default is skipped");
    assert!(report.is_ok());
    assert_eq!(submits.get(), 0, "Enter does not submit the disabled form");
    assert!(
        log.borrow().is_empty(),
        "the later keys still run no stage handler: {:?}",
        log.borrow()
    );
}

#[test]
fn keydown_exposes_modifiers_physical_code_and_repeat() {
    let control = Rc::new(Cell::new(false));
    let physical = Rc::new(Cell::new(false));
    let repeating = Rc::new(Cell::new(false));
    let target = Rc::new(Cell::new(None));

    #[component]
    fn Probe(
        control: Rc<Cell<bool>>,
        physical: Rc<Cell<bool>>,
        repeating: Rc<Cell<bool>>,
        target: Rc<Cell<Option<NodeId>>>,
    ) -> MountResult<MountPlan> {
        view! {
            <view>
                <button
                    aria:label="keys"
                    on:keydown={move |event: &mut KeyEvent| {
                        control.set(event.modifiers().control());
                        physical.set(event.code() == Code::Key('k'));
                        repeating.set(event.repeat());
                        target.set(event.target().node());
                    }}
                >"Keys"</button>
            </view>
        }
    }

    let mut app = Runtime::new();
    app.mount({
        let control = control.clone();
        let physical = physical.clone();
        let repeating = repeating.clone();
        let target = target.clone();
        move || {
            view! {
                <Probe
                    control={control.clone()}
                    physical={physical.clone()}
                    repeating={repeating.clone()}
                    target={target.clone()}
                />
            }
        }
    })
    .expect("mount");
    let node = app
        .presentation()
        .expect("snapshot")
        .find_label("keys")
        .expect("the button")
        .id();
    app.dispatch_intent(Intent::keydown_with(
        node,
        Key::Character('k'),
        Code::Key('k'),
        Modifiers::new(false, true, false, false),
        true,
    ))
    .expect("the keydown turn");

    assert!(control.get(), "Ctrl is observable in the handler");
    assert!(physical.get(), "the physical code is observable");
    assert!(repeating.get(), "key repeat is observable");
    assert_eq!(target.get(), Some(node), "target is the resolved node");
}

#[component]
fn TabFlushBomb() -> MountResult<MountPlan> {
    Err(MountError::Component("tab flush boom"))
}

#[component]
fn TabFlushFailure() -> MountResult<MountPlan> {
    let open = signal(false);
    let when = memo(move || open.get());
    view! {
        <view>
            <button
                aria:label="first"
                on:focus={move |_event: FocusEvent| open.set(true)}
            >"First"</button>
            <button aria:label="second">"Second"</button>
            <Show when={when}><TabFlushBomb /></Show>
        </view>
    }
}

#[test]
fn tab_focus_flush_failure_is_reported_once_in_the_keydown_turn() {
    let mut app = Runtime::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <TabFlushFailure /> }
        })
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");

    let report = app
        .dispatch_intent(Intent::keydown_window(
            window,
            Key::Tab,
            Modifiers::default(),
        ))
        .expect("the tab flush failure is contained in the turn report");
    assert_eq!(
        report.errors(),
        [TurnError::FactoryFailed(MountError::Component(
            "tab flush boom"
        ))],
        "the keydown turn reports the failing branch factory exactly once"
    );

    let report = app
        .dispatch_intent(Intent::keydown_window(
            window,
            Key::Tab,
            Modifiers::default(),
        ))
        .expect("the next tab still dispatches");
    assert_eq!(
        report.errors(),
        [TurnError::FactoryFailed(MountError::Component(
            "tab flush boom"
        ))],
        "the persistent branch failure is reported once per keydown turn"
    );
}

/// Tab 的焦点处理器写入一个活信号，再在被拒绝的 Memo 写入上留下 Context
/// fault：收尾在刷新之前停住，补发刷新发布焦点与信号写入。route_keydown
/// 跳过了自己的 finish_turn，changed 必须由这次补发结算。
#[component]
fn TabStalledRetry() -> MountResult<MountPlan> {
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
            <button
                aria:label="first"
                on:focus={move |_event: FocusEvent| {
                    ticks.set(1);
                    let _ = lazy.get();
                }}
            >"First"</button>
            <button aria:label="second">"Second"</button>
        </view>
    }
}

#[test]
fn a_stalled_tab_retry_reports_its_published_change() {
    let mut app = Runtime::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <TabStalledRetry /> }
        })
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");

    let report = app
        .dispatch_intent(Intent::keydown_window(
            window,
            Key::Tab,
            Modifiers::default(),
        ))
        .expect("the stalled tab turn is contained");
    assert_eq!(
        report.errors(),
        [TurnError::Reactive(ReactiveError::Context {
            operation: "Signal::set",
            phase: Phase::Memo,
        })],
        "the pre-refresh Memo fault is the keydown turn's typed error"
    );
    assert!(
        report.changed(),
        "the Stalled retry published the focus and the live write"
    );
    assert!(
        app.texts().iter().any(|text| text == "tick=1"),
        "the retry published the handler's live write"
    );
}

#[component]
fn KeyWriteHost() -> MountResult<MountPlan> {
    let count = signal(0_i32);
    let shown = memo(move || format!("count={}", count.get()));
    view! {
        <view>
            <text aria:label="count">{shown}</text>
            <button
                aria:label="writer"
                on:keydown={move |_event: &mut KeyEvent| count.set(count.get() + 1)}
            >"Writer"</button>
        </view>
    }
}

fn count_text(app: &Runtime) -> String {
    app.presentation()
        .expect("snapshot")
        .find_label("count")
        .expect("count text")
        .text()
}

#[test]
fn a_keydown_handler_that_writes_visible_presentation_reports_changed() {
    let mut app = Runtime::new();
    app.mount(|| view! { <KeyWriteHost /> }).expect("mount");
    let writer = app
        .presentation()
        .expect("snapshot")
        .find_label("writer")
        .expect("writer")
        .id();

    let report = app
        .dispatch_intent(Intent::keydown(
            writer,
            Key::Character('k'),
            Modifiers::default(),
        ))
        .expect("keydown turn");
    assert!(
        report.changed(),
        "a handler write that advances the revision is a presentation change"
    );
    assert_eq!(count_text(&app), "count=1");

    let report = app
        .dispatch_intent(Intent::keydown(
            writer,
            Key::Character('k'),
            Modifiers::default(),
        ))
        .expect("second keydown turn");
    assert!(report.changed(), "the second visible write changes again");
    assert_eq!(count_text(&app), "count=2");
}

#[test]
fn a_direct_keydown_reports_the_same_target_and_change_as_the_routed_path() {
    let target = Rc::new(Cell::new(None));
    let mut app = Runtime::new();
    app.mount({
        let target = target.clone();
        move || view! { <KeyWriter target={target.clone()} /> }
    })
    .expect("mount");
    let writer = app
        .presentation()
        .expect("snapshot")
        .find_label("writer")
        .expect("writer")
        .id();
    app.focus_node(writer).expect("focus the writer");

    let direct = app
        .keydown_node(writer, Key::Character('k'))
        .expect("direct keydown turn");
    assert_eq!(
        target.get(),
        Some(EventTarget::Node(writer)),
        "the direct primitive targets the dispatched node"
    );
    assert!(
        direct.changed(),
        "the direct primitive reports the handler's visible write"
    );
    assert_eq!(count_text(&app), "count=1");

    let routed = app
        .dispatch_intent(Intent::keydown(
            writer,
            Key::Character('k'),
            Modifiers::default(),
        ))
        .expect("routed keydown turn");
    assert_eq!(
        target.get(),
        Some(EventTarget::Node(writer)),
        "the routed path targets the routed node"
    );
    assert!(
        routed.changed(),
        "the routed path reports the same visible write"
    );
    assert_eq!(count_text(&app), "count=2");
}

#[component]
fn KeyWriter(target: Rc<Cell<Option<EventTarget>>>) -> MountResult<MountPlan> {
    let count = signal(0_i32);
    let shown = memo(move || format!("count={}", count.get()));
    let seen = target;
    view! {
        <view>
            <text aria:label="count">{shown}</text>
            <button
                aria:label="writer"
                on:keydown={move |event: &mut KeyEvent| {
                    seen.set(Some(event.target()));
                    count.set(count.get() + 1);
                }}
            >"Writer"</button>
        </view>
    }
}

#[test]
fn a_direct_keydown_without_writes_reports_no_change() {
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view>
                <button
                    aria:label="idle"
                    on:keydown={move |_event: &mut KeyEvent| {}}
                >"Idle"</button>
            </view>
        }
    })
    .expect("mount");
    let idle = app
        .presentation()
        .expect("snapshot")
        .find_label("idle")
        .expect("idle")
        .id();

    let report = app
        .keydown_node(idle, Key::Character('k'))
        .expect("direct keydown turn");
    assert!(
        !report.changed(),
        "a handler with no writes commits no presentation change"
    );
    assert!(!report.reveal().needs_reveal());
}

#[test]
fn an_unhandled_keydown_reports_no_change() {
    let mut app = Runtime::new();
    app.mount(|| view! { <view><button aria:label="plain">"Plain"</button></view> })
        .expect("mount");
    let plain = app
        .presentation()
        .expect("snapshot")
        .find_label("plain")
        .expect("plain")
        .id();

    let report = app
        .dispatch_intent(Intent::keydown(plain, Key::Escape, Modifiers::default()))
        .expect("keydown turn");
    assert!(!report.changed(), "an unhandled key commits no revision");
    assert!(!report.reveal().needs_reveal());
}

#[test]
fn a_window_keydown_with_focus_targets_the_focused_node() {
    let target = Rc::new(Cell::new(None));
    let mut app = Runtime::new();
    app.declare_windows({
        let target = target.clone();
        move |catalog| {
            let target = target.clone();
            catalog.window(WindowSpec::new("main").primary(), move |_| {
                let target = target.clone();
                view! {
                    <view>
                        <button
                            aria:label="focused"
                            on:keydown={move |event: &mut KeyEvent| {
                                target.set(Some(event.target()));
                            }}
                        >"Focused"</button>
                        <button aria:label="second">"Second"</button>
                    </view>
                }
            })
        }
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");
    let focused = app
        .presentation_of(window)
        .expect("snapshot")
        .find_label("focused")
        .expect("focused")
        .id();
    app.focus_node(focused).expect("focus the button");

    let report = app
        .dispatch_intent(Intent::keydown_window(
            window,
            Key::Character('k'),
            Modifiers::default(),
        ))
        .expect("window keydown turn");
    assert_eq!(
        target.get(),
        Some(EventTarget::Node(focused)),
        "a window-target keydown exposes the focused node as the target"
    );
    assert!(
        !report.changed(),
        "recording a target changes no presentation"
    );
}

#[test]
fn a_window_keydown_without_focus_targets_the_window() {
    let target = Rc::new(Cell::new(None));
    let mut app = Runtime::new();
    app.declare_windows({
        let target = target.clone();
        move |catalog| {
            let target = target.clone();
            catalog.window(WindowSpec::new("main").primary(), move |window| {
                let target = target.clone();
                window
                    .on_keydown(move |event: &mut KeyEvent| {
                        target.set(Some(event.target()));
                        HandlerOutcome::Ok
                    })
                    .expect("register the window keydown");
                view! { <view><button aria:label="only">"Only"</button></view> }
            })
        }
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");

    let report = app
        .dispatch_intent(Intent::keydown_window(
            window,
            Key::Enter,
            Modifiers::default(),
        ))
        .expect("window keydown turn");
    assert_eq!(
        target.get(),
        Some(EventTarget::Window(window)),
        "Window is the fallback target only when no node has focus"
    );
    assert!(!report.changed());
}

#[test]
fn a_window_tab_move_reports_changed_and_its_focus_reveal() {
    let mut app = Runtime::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! {
                <view>
                    <button aria:label="first">"First"</button>
                    <button aria:label="second">"Second"</button>
                </view>
            }
        })
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");
    app.focus("first").expect("focus first");

    let report = app
        .dispatch_intent(Intent::keydown_window(
            window,
            Key::Tab,
            Modifiers::default(),
        ))
        .expect("tab turn");
    assert!(
        report.changed(),
        "a Tab that moves focus commits a presentation change"
    );
    assert!(
        report.reveal().focus_changed(),
        "the same Tab reports the focus reveal"
    );
    let snapshot = app.presentation_of(window).expect("snapshot");
    assert_eq!(
        snapshot
            .focus()
            .and_then(|focus| snapshot.node(focus))
            .and_then(|element| element.label()),
        Some("second"),
        "the committed frame carries the moved focus"
    );
}

/// 唯一的可聚焦控件已经持有焦点：Tab 的遍历默认不移动焦点，但它在自己的
/// 收尾里提交了 keydown handler 的可见写入。外层 keydown 收尾看不到
/// revision 差，changed 仍必须报告这次已提交的写入。
#[component]
fn TabWriterHost() -> MountResult<MountPlan> {
    let count = signal(0_i32);
    let shown = memo(move || format!("count={}", count.get()));
    view! {
        <view>
            <text aria:label="count">{shown}</text>
            <button
                aria:label="only"
                on:keydown={move |_event: &mut KeyEvent| count.set(count.get() + 1)}
            >"Only"</button>
        </view>
    }
}

#[test]
fn a_window_tab_that_keeps_focus_reports_the_committed_keydown_write() {
    let mut app = Runtime::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <TabWriterHost /> }
        })
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");
    app.focus("only").expect("focus the only control");

    let report = app
        .dispatch_intent(Intent::keydown_window(
            window,
            Key::Tab,
            Modifiers::default(),
        ))
        .expect("tab turn");
    assert!(
        report.changed(),
        "the traversal default committed the handler's visible write even though focus stayed"
    );
    assert_eq!(count_text(&app), "count=1");
    let snapshot = app.presentation_of(window).expect("snapshot");
    assert_eq!(
        snapshot
            .focus()
            .and_then(|focus| snapshot.node(focus))
            .and_then(|element| element.label()),
        Some("only"),
        "the committed frame keeps the only control focused"
    );
}

#[component]
fn ControlledEnterWriter() -> MountResult<MountPlan> {
    let status = signal(String::from("idle"));
    let shown = memo(move || status.get());
    let checked = signal(false);
    view! {
        <view>
            <text aria:label="status">{shown}</text>
            <checkbox
                aria:label="gate"
                checked={checked}
                on:keydown={move |_event: &mut KeyEvent| status.set(String::from("changed"))}
            />
        </view>
    }
}

#[test]
fn an_enter_default_reports_the_keydown_handler_write_on_a_controlled_checkbox() {
    let mut app = Runtime::new();
    app.mount(|| view! { <ControlledEnterWriter /> })
        .expect("mount");
    let gate = app
        .presentation()
        .expect("snapshot")
        .find_label("gate")
        .expect("gate")
        .id();

    let report = app
        .dispatch_intent(Intent::keydown(gate, Key::Enter, Modifiers::default()))
        .expect("node-target Enter turn");
    assert!(
        report.changed(),
        "the nested change turn committed the keydown handler's visible write"
    );
    assert_eq!(app.texts(), ["changed"]);
    assert_eq!(
        app.checked("gate"),
        Some(false),
        "the checked binding remains authoritative"
    );

    let mut app = Runtime::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <ControlledEnterWriter /> }
        })
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");
    app.focus("gate").expect("focus the checkbox");
    let report = app
        .dispatch_intent(Intent::keydown_window(
            window,
            Key::Enter,
            Modifiers::default(),
        ))
        .expect("window-target Enter turn");
    assert!(
        report.changed(),
        "the window-target Enter turn also reports the committed handler write"
    );
    assert_eq!(app.texts(), ["changed"]);
    assert_eq!(app.checked("gate"), Some(false));
}

/// 多跳 memo 链：`signal → memo → … → binding`。中间跳只有在自己重算出
/// 不同值时传播；写入证据必须跟到收尾 flush 之后才能看见它们。
fn chained_count(count: Signal<i32>, depth: u8) -> Memo<String> {
    let mut text = memo(move || format!("count={}", count.get()));
    for _ in 1..depth {
        let previous = text;
        text = memo(move || previous.get());
    }
    text
}

#[component]
fn TabChainWriter(depth: u8) -> MountResult<MountPlan> {
    let count = signal(0_i32);
    let shown = chained_count(count, depth);
    view! {
        <view>
            <text aria:label="count">{shown}</text>
            <button
                aria:label="only"
                on:keydown={move |_event: &mut KeyEvent| count.set(count.get() + 1)}
            >"Only"</button>
        </view>
    }
}

#[test]
fn a_window_tab_write_through_two_and_three_memo_hops_reports_changed() {
    for depth in [2_u8, 3] {
        let mut app = Runtime::new();
        app.declare_windows({
            move |catalog| {
                catalog.window(WindowSpec::new("main").primary(), move |_| {
                    view! { <TabChainWriter depth={depth} /> }
                })
            }
        })
        .expect("declare the window");
        let window = app.show("main").expect("show the window");
        app.focus("only").expect("focus the only control");

        let report = app
            .dispatch_intent(Intent::keydown_window(
                window,
                Key::Tab,
                Modifiers::default(),
            ))
            .expect("tab turn");
        assert!(
            report.changed(),
            "the traversal default committed the {depth}-hop handler write"
        );
        assert_eq!(count_text(&app), "count=1");
    }
}

/// 受控复选框的 Enter 默认在自己的 change turn 里提交一次 revision；keydown
/// 处理器只写没有绑定读取的内部信号。写入证据必须保持为空，changed 沉默。
#[component]
fn ControlledEnterUnobservedWriter() -> MountResult<MountPlan> {
    let checked = signal(false);
    let unobserved = signal(0_i32);
    view! {
        <checkbox
            aria:label="gate"
            checked={checked}
            on:keydown={move |_event: &mut KeyEvent| unobserved.set(unobserved.get() + 1)}
        />
    }
}

#[test]
fn a_keydown_handler_write_with_no_mounted_consumer_reports_no_change() {
    let mut app = Runtime::new();
    app.mount(|| view! { <ControlledEnterUnobservedWriter /> })
        .expect("mount");
    let gate = app
        .presentation()
        .expect("snapshot")
        .find_label("gate")
        .expect("gate")
        .id();
    let revision = app.presentation_revision();

    let report = app
        .dispatch_intent(Intent::keydown(gate, Key::Enter, Modifiers::default()))
        .expect("node-target Enter turn");
    assert_ne!(
        app.presentation_revision(),
        revision,
        "the controlled local default still commits a revision"
    );
    assert!(
        !report.changed(),
        "the keydown handler's unobserved write is not presentation evidence"
    );
    assert_eq!(app.checked("gate"), Some(false));
}

#[component]
fn NodeTargetHost(target: Rc<Cell<Option<EventTarget>>>) -> MountResult<MountPlan> {
    view! {
        <view>
            <button aria:label="focused">"Focused"</button>
            <button
                aria:label="routed"
                on:keydown={move |event: &mut KeyEvent| {
                    target.set(Some(event.target()));
                }}
            >"Routed"</button>
        </view>
    }
}

#[test]
fn a_node_target_keydown_keeps_the_dispatched_node_when_another_node_has_focus() {
    let target = Rc::new(Cell::new(None));
    let mut app = Runtime::new();
    app.mount({
        let target = target.clone();
        move || view! { <NodeTargetHost target={target.clone()} /> }
    })
    .expect("mount");
    let focused = app
        .presentation()
        .expect("snapshot")
        .find_label("focused")
        .expect("focused")
        .id();
    let routed = app
        .presentation()
        .expect("snapshot")
        .find_label("routed")
        .expect("routed")
        .id();
    app.focus_node(focused).expect("focus the other node");

    let report = app
        .dispatch_intent(Intent::keydown(
            routed,
            Key::Character('k'),
            Modifiers::default(),
        ))
        .expect("node-target keydown turn");
    assert_eq!(
        target.get(),
        Some(EventTarget::Node(routed)),
        "a node-target routed keydown targets the dispatched node, not the focused node"
    );
    assert!(
        !report.changed(),
        "recording a target changes no presentation"
    );
}

#[component]
fn RoutedDraft() -> MountResult<MountPlan> {
    let value = signal(String::from("abc"));
    view! {
        <text-input
            aria:label="draft"
            value={value}
            on:input={move |next: String| value.set(next)}
        />
    }
}

#[test]
fn a_routed_no_op_backspace_and_delete_report_no_change() {
    let mut app = Runtime::new();
    app.mount(|| view! { <RoutedDraft /> }).expect("mount");
    let input = app
        .presentation()
        .expect("snapshot")
        .find_label("draft")
        .expect("draft")
        .id();
    app.focus("draft").expect("focus the input");
    app.set_caret_node(input, 0).expect("caret at the start");

    let report = app
        .dispatch_intent(Intent::keydown(input, Key::Backspace, Modifiers::default()))
        .expect("backspace at the start is a no-op");
    assert!(
        !report.changed(),
        "a reducer no-op does not commit a presentation revision"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "a rejected reducer moves no caret"
    );

    app.set_caret_node(input, 3).expect("caret at the end");
    let report = app
        .dispatch_intent(Intent::keydown(input, Key::Delete, Modifiers::default()))
        .expect("delete at the end is a no-op");
    assert!(
        !report.changed(),
        "a reducer no-op does not commit a presentation revision"
    );
    assert!(!report.reveal().needs_reveal());

    let report = app
        .dispatch_intent(Intent::keydown(input, Key::Backspace, Modifiers::default()))
        .expect("a real backspace");
    assert!(
        report.changed(),
        "a real edit commits the presentation revision"
    );
    assert!(
        report.reveal().caret_changed(),
        "the real edit reports the moved caret"
    );
}

/// 一次性的 Memo 阶段写故障：第一次 keydown 读到故障 memo，随后被清除；
/// Arrow 默认只移动本地 caret，收尾在值阶段之前停住。
#[component]
fn ArrowFaultOnce(armed: Rc<Cell<bool>>) -> MountResult<MountPlan> {
    let sink = signal(0_i32);
    let lazy = memo(move || {
        sink.set(1);
        1_i32
    });
    view! {
        <text-input
            aria:label="arrow-once"
            value={once(String::from("ab"))}
            on:keydown={move |_event: &mut KeyEvent| {
                if armed.get() {
                    let _ = lazy.get();
                }
            }}
        />
    }
}

#[test]
fn a_failed_arrow_move_does_not_turn_the_caret_round_trip_into_a_change() {
    let armed = Rc::new(Cell::new(true));
    let mut app = Runtime::new();
    app.mount({
        let armed = armed.clone();
        move || view! { <ArrowFaultOnce armed={armed} /> }
    })
    .expect("mount");
    let input = app
        .presentation()
        .expect("snapshot")
        .find_label("arrow-once")
        .expect("input")
        .id();
    app.focus("arrow-once").expect("focus the input");
    app.set_caret_node(input, 2).expect("caret at the end");
    assert_eq!(app.caret("arrow-once"), Some(2));

    let report = app
        .dispatch_intent(Intent::keydown(input, Key::ArrowLeft, Modifiers::default()))
        .expect("the pre-refresh fault is contained");
    assert_eq!(
        report.errors(),
        [TurnError::Reactive(ReactiveError::Context {
            operation: "Signal::set",
            phase: Phase::Memo,
        })],
        "the handler's Memo fault is the keydown turn's typed error"
    );
    assert!(
        !report.changed(),
        "the unpublished caret move publishes no change"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "the unpublished caret move requests no reveal"
    );
    assert_eq!(
        app.caret("arrow-once"),
        Some(2),
        "the local caret returns to the committed position"
    );

    // 回到已提交位置的第二次移动：若基线停在未发布的 caret 1，这一 turn
    // 会提交一个与已提交帧相同的帧并谎报 changed + caret 显露。
    armed.set(false);
    let report = app
        .dispatch_intent(Intent::keydown(
            input,
            Key::ArrowRight,
            Modifiers::default(),
        ))
        .expect("the retried keydown turn");
    assert!(
        !report.changed(),
        "moving back to the committed caret is not a presentation change"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "an identical committed frame requests no reveal"
    );
    assert_eq!(app.caret("arrow-once"), Some(2));
    assert_eq!(
        app.presentation()
            .expect("snapshot")
            .find_label("arrow-once")
            .expect("input")
            .edit()
            .expect("edit state")
            .caret(),
        2,
        "the committed frame keeps the pre-turn caret"
    );
}

#[test]
fn a_direct_keydown_after_a_failed_arrow_move_reports_no_change() {
    let armed = Rc::new(Cell::new(true));
    let mut app = Runtime::new();
    app.mount({
        let armed = armed.clone();
        move || view! { <ArrowFaultOnce armed={armed.clone()} /> }
    })
    .expect("mount");
    let input = app
        .presentation()
        .expect("snapshot")
        .find_label("arrow-once")
        .expect("input")
        .id();
    app.focus("arrow-once").expect("focus the input");
    app.set_caret_node(input, 2).expect("caret at the end");

    let failed = app
        .dispatch_intent(Intent::keydown(input, Key::ArrowLeft, Modifiers::default()))
        .expect("the pre-refresh fault is contained");
    assert!(
        !failed.changed(),
        "the unpublished caret move publishes nothing"
    );
    assert_eq!(app.caret("arrow-once"), Some(2));

    // 失败的默认只把本地 caret 恢复到已提交位置；树的脏标记也必须一并
    // 回滚，否则下一次直接 keydown 的收尾会提交一棵与 turn 前相同的树。
    armed.set(false);
    let report = app
        .keydown_node(input, Key::Function(5))
        .expect("an unrelated direct key");
    assert!(
        !report.changed(),
        "a direct keydown on the restored frame commits no change"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "a restored frame requests no reveal"
    );
    assert_eq!(app.caret("arrow-once"), Some(2));
    assert_eq!(
        app.presentation()
            .expect("snapshot")
            .find_label("arrow-once")
            .expect("input")
            .edit()
            .expect("edit state")
            .caret(),
        2,
        "the committed frame keeps the pre-turn caret"
    );
}

/// 路由 keydown 的 handler 先写入模型值，再读一个在 Memo 阶段写入的
/// 故障 memo：收尾在值阶段之前停住，模型写入了新值但呈现仍是旧帧。
#[component]
fn DeferredModelWrite(armed: Rc<Cell<bool>>) -> MountResult<MountPlan> {
    let value = signal(String::from("ab"));
    let sink = signal(0_i32);
    let lazy = memo(move || {
        sink.set(1);
        1_i32
    });
    view! {
        <text-input
            aria:label="deferred"
            value={value}
            on:input={move |next: String| value.set(next)}
            on:keydown={move |_event: &mut KeyEvent| {
                if armed.get() {
                    value.set(String::from("xy"));
                    let _ = lazy.get();
                }
            }}
        />
    }
}

#[test]
fn a_routed_keydown_publishes_a_deferred_model_write_as_a_change() {
    let armed = Rc::new(Cell::new(true));
    let mut app = Runtime::new();
    app.mount({
        let armed = armed.clone();
        move || view! { <DeferredModelWrite armed={armed.clone()} /> }
    })
    .expect("mount");
    let input = app
        .presentation()
        .expect("snapshot")
        .find_label("deferred")
        .expect("input")
        .id();
    app.focus("deferred").expect("focus the input");

    let first = app
        .dispatch_intent(Intent::keydown(
            input,
            Key::Character('k'),
            Modifiers::default(),
        ))
        .expect("the pre-refresh Memo fault is contained");
    assert!(!first.changed(), "the pre-refresh fault publishes no frame");
    assert_eq!(
        app.presentation()
            .expect("snapshot")
            .find_label("deferred")
            .expect("input")
            .text_value(),
        Some("ab"),
        "the failed turn keeps the committed editor text"
    );

    // 下一 turn 的值阶段才发布上一 turn 的模型写入（ab → xy）。提交的是
    // 编辑器的文本值，而 RevealProbe 里没有值，帧探针必须包含它。
    armed.set(false);
    let report = app
        .dispatch_intent(Intent::keydown(
            input,
            Key::Character('j'),
            Modifiers::default(),
        ))
        .expect("the deferred write settles");
    assert!(
        report.changed(),
        "a value-stage commit that changes the editor text is a presentation change"
    );
    assert_eq!(
        app.presentation()
            .expect("snapshot")
            .find_label("deferred")
            .expect("input")
            .text_value(),
        Some("xy"),
        "the committed frame carries the deferred model write"
    );
    assert_eq!(
        app.caret("deferred"),
        Some(0),
        "the external replacement clamps the local caret, it does not move it to the end"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "a value-only publish moves no focus, caret or preedit"
    );
}

/// 焦点停在按钮上，keydown 却按节点目标路由到文本输入：End 默认移动并
/// 提交的是被路由输入的 caret，不是焦点元素的探针。
#[component]
fn FocusedButtonAndRoutedInput() -> MountResult<MountPlan> {
    let value = signal(String::from("ab"));
    view! {
        <view>
            <button aria:label="holder">"Holder"</button>
            <text-input
                aria:label="routed-end"
                value={value}
                on:input={move |next: String| value.set(next)}
            />
        </view>
    }
}

#[test]
fn a_node_target_end_default_reports_the_routed_input_caret() {
    let mut app = Runtime::new();
    app.mount(|| view! { <FocusedButtonAndRoutedInput /> })
        .expect("mount");
    let input = app
        .presentation()
        .expect("snapshot")
        .find_label("routed-end")
        .expect("input")
        .id();
    app.focus("holder").expect("focus the button");
    assert_eq!(app.caret("routed-end"), Some(0));

    let report = app
        .dispatch_intent(Intent::keydown(input, Key::End, Modifiers::default()))
        .expect("the node-target End default");
    assert!(
        report.changed(),
        "the routed input's committed caret move is a presentation change"
    );
    assert!(
        report.reveal().caret_changed(),
        "the routed input reports its committed caret move"
    );
    assert!(
        !report.reveal().focus_changed(),
        "the node-target default does not move focus"
    );
    assert_eq!(app.caret("routed-end"), Some(2));
    assert_eq!(
        app.presentation()
            .expect("snapshot")
            .find_label("routed-end")
            .expect("input")
            .edit()
            .expect("edit state")
            .caret(),
        2,
        "the committed frame carries the routed caret"
    );
}
