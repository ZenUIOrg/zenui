#![allow(unused_braces)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use zenui_macro::{component, view};
use zenui_runtime::prelude::*;

type Log = Rc<RefCell<Vec<&'static str>>>;

fn record(log: &Log, entry: &'static str) {
    log.borrow_mut().push(entry);
}

#[test]
fn keydown_runs_capture_target_and_bubble_in_path_order() {
    let log: Log = Rc::new(RefCell::new(Vec::new()));
    let mut app = Runtime::with_clock(FakeClock::new());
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
    let mut app = Runtime::with_clock(FakeClock::new());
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
        .expect("space down turn");
    assert_eq!(
        *clicks.borrow(),
        ["enter"],
        "Space keydown enters press state without activating before keyup"
    );
    assert_eq!(app.keyboard_pressed_node(None), Some(space));
    app.dispatch_keyup_node(space, Key::Space, Code::Space, Modifiers::default())
        .expect("space up turn");
    assert_eq!(app.keyboard_pressed_node(None), None);

    assert_eq!(*clicks.borrow(), ["enter", "space"]);
}

#[test]
fn space_press_cancels_on_blur_or_escape_and_aria_disabled_blocks_activation_but_keeps_focus() {
    let clicks: Rc<RefCell<Vec<&'static str>>> = Rc::new(RefCell::new(Vec::new()));
    let submitted = Rc::new(std::cell::Cell::new(0u32));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let clicks = clicks.clone();
        let submitted = submitted.clone();
        move || {
            let c1 = clicks.clone();
            let c2 = clicks.clone();
            let sub = submitted.clone();
            view! {
                <form on:submit={move |_| sub.set(sub.get() + 1)}>
                    <button aria:label="first" on:click={move || record(&c1, "first")}>
                        "First"
                    </button>
                    <button
                        aria:label="aria-disabled-submit"
                        aria:disabled={true}
                        type="submit"
                        access-key="s"
                        on:click={move || record(&c2, "aria-disabled")}
                    >
                        "Aria Disabled Submit"
                    </button>
                </form>
            }
        }
    })
    .expect("mount");
    let snap = app.presentation().expect("snap");
    let first = snap.find_label("first").expect("first").id();
    let aria_dis = snap
        .find_label("aria-disabled-submit")
        .expect("aria-disabled-submit")
        .id();

    // 1) Space keydown -> Escape -> Space keyup must cancel without activating.
    app.focus_node(first).expect("focus first");
    app.dispatch_intent(Intent::keydown(first, Key::Space, Modifiers::default()))
        .expect("space down");
    assert_eq!(app.keyboard_pressed_node(None), Some(first));
    app.dispatch_intent(Intent::keydown(first, Key::Escape, Modifiers::default()))
        .expect("escape cancels space press");
    assert_eq!(app.keyboard_pressed_node(None), None);
    app.dispatch_keyup_node(first, Key::Space, Code::Space, Modifiers::default())
        .expect("space up after escape");
    assert!(clicks.borrow().is_empty());

    // 2) Space keydown -> Blur (focus another button) -> Space keyup must cancel without activating.
    app.dispatch_intent(Intent::keydown(first, Key::Space, Modifiers::default()))
        .expect("space down");
    assert_eq!(app.keyboard_pressed_node(None), Some(first));
    app.focus_node(aria_dis)
        .expect("aria-disabled button stays focusable");
    assert_eq!(app.keyboard_pressed_node(None), None);
    app.dispatch_keyup_node(aria_dis, Key::Space, Code::Space, Modifiers::default())
        .expect("space up on other button");
    assert!(clicks.borrow().is_empty());

    // 3) aria-disabled button blocks click, Enter, Space, Alt+s access-key, and form submit.
    assert_eq!(
        app.presentation().expect("snap").focus(),
        Some(aria_dis),
        "aria-disabled keeps keyboard focus"
    );
    app.click_node(aria_dis).expect("direct click blocked");
    app.dispatch_intent(Intent::keydown(aria_dis, Key::Enter, Modifiers::default()))
        .expect("enter blocked");
    app.dispatch_intent(Intent::keydown(aria_dis, Key::Space, Modifiers::default()))
        .expect("space down blocked");
    assert_eq!(app.keyboard_pressed_node(None), None);
    app.dispatch_keyup_node(aria_dis, Key::Space, Code::Space, Modifiers::default())
        .expect("space up blocked");
    app.dispatch_intent(Intent::keydown(
        aria_dis,
        Key::Character('s'),
        Modifiers::new(false, false, true, false),
    ))
    .expect("access key blocked");
    assert!(clicks.borrow().is_empty());
    assert_eq!(submitted.get(), 0);
}

#[test]
fn consuming_keydown_stops_the_default_action() {
    let clicks: Rc<RefCell<Vec<&'static str>>> = Rc::new(RefCell::new(Vec::new()));
    let mut app = Runtime::with_clock(FakeClock::new());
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

    let mut app = Runtime::with_clock(FakeClock::new());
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
        let mut app = Runtime::with_clock(FakeClock::new());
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
    let mut app = Runtime::with_clock(FakeClock::new());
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
    let mut app = Runtime::with_clock(FakeClock::new());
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
    let mut app = Runtime::with_clock(FakeClock::new());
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
    let mut app = Runtime::with_clock(FakeClock::new());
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
    let mut app = Runtime::with_clock(FakeClock::new());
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
    let mut app = Runtime::with_clock(FakeClock::new());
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

    let mut app = Runtime::with_clock(FakeClock::new());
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
    let mut app = Runtime::with_clock(FakeClock::new());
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
    let mut app = Runtime::with_clock(FakeClock::new());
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
    let mut app = Runtime::with_clock(FakeClock::new());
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
    let mut app = Runtime::with_clock(FakeClock::new());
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
    let mut app = Runtime::with_clock(FakeClock::new());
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
    let mut app = Runtime::with_clock(FakeClock::new());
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
    let mut app = Runtime::with_clock(FakeClock::new());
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
    let mut app = Runtime::with_clock(FakeClock::new());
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
        Some(EventTarget::from(window)),
        "Window is the fallback target only when no node has focus"
    );
    assert!(!report.changed());
}

#[test]
fn a_window_tab_move_reports_changed_and_its_focus_reveal() {
    let mut app = Runtime::with_clock(FakeClock::new());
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
    let mut app = Runtime::with_clock(FakeClock::new());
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
    let mut app = Runtime::with_clock(FakeClock::new());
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

    let mut app = Runtime::with_clock(FakeClock::new());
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
        let mut app = Runtime::with_clock(FakeClock::new());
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
    let mut app = Runtime::with_clock(FakeClock::new());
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
    let mut app = Runtime::with_clock(FakeClock::new());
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
    let mut app = Runtime::with_clock(FakeClock::new());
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
    let mut app = Runtime::with_clock(FakeClock::new());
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

    // 回到已提交位置的第二次移动：v5 的本地 caret 恢复让这一 turn 不再提交
    // 未发布的 caret；已提交影子相同使 changed/reveal 保持静默。若基线停在
    // 未发布的 caret 1，收尾会提交一份等值帧，旧 live probe 会谎报 caret 显露。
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
    let mut app = Runtime::with_clock(FakeClock::new());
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
    // 已提交影子相同使那次提交不谎报 changed，但会推进 revision；这里固定
    // 无关 keydown 连 revision 都不推进。
    armed.set(false);
    let revision = app.presentation_revision();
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
    assert_eq!(
        app.presentation_revision(),
        revision,
        "a direct keydown on the restored frame commits no identical revision"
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
    let mut app = Runtime::with_clock(FakeClock::new());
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
    let mut app = Runtime::with_clock(FakeClock::new());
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

/// 焦点输入在 keydown 里写入模型值，随后读到故障 memo：收尾在值阶段
/// 之前停住。下一 turn 的路由 keydown 落在同树的兄弟按钮上，值阶段才
/// 发布这次写入；已提交帧在命中元素之外变化，报告必须置位。
#[component]
fn DeferredModelWriteSibling(armed: Rc<Cell<bool>>) -> MountResult<MountPlan> {
    let value = signal(String::from("ab"));
    let sink = signal(0_i32);
    let lazy = memo(move || {
        sink.set(1);
        1_i32
    });
    view! {
        <view>
            <text-input
                aria:label="deferred-sibling"
                value={value}
                on:input={move |next: String| value.set(next)}
                on:keydown={move |_event: &mut KeyEvent| {
                    if armed.get() {
                        value.set(String::from("xy"));
                        let _ = lazy.get();
                    }
                }}
            />
            <button aria:label="deferred-idle">"Idle"</button>
        </view>
    }
}

#[test]
fn a_sibling_routed_keydown_reports_the_deferred_value_publish() {
    let armed = Rc::new(Cell::new(true));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let armed = armed.clone();
        move || view! { <DeferredModelWriteSibling armed={armed.clone()} /> }
    })
    .expect("mount");
    let snapshot = app.presentation().expect("snapshot");
    let input = snapshot.find_label("deferred-sibling").expect("input").id();
    let idle = snapshot.find_label("deferred-idle").expect("idle").id();
    app.focus("deferred-sibling").expect("focus the input");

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
            .find_label("deferred-sibling")
            .expect("input")
            .text_value(),
        Some("ab"),
        "the failed turn keeps the committed editor text"
    );

    // 值阶段在下一 turn 的收尾里才发布上一 turn 的模型写入（ab → xy）。
    // 被路由的是同树的兄弟按钮：命中元素自己的帧没有变化，比较必须覆盖
    // 整棵树的已提交帧。
    armed.set(false);
    let report = app
        .dispatch_intent(Intent::keydown(
            idle,
            Key::Character('j'),
            Modifiers::default(),
        ))
        .expect("the deferred write settles");
    assert!(
        report.is_ok(),
        "the settling turn reports no error: {:?}",
        report.errors()
    );
    assert!(
        report.changed(),
        "a value-stage publish outside the routed element is a presentation change"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "a value-only publish moves no focus, caret or preedit"
    );
    assert_eq!(
        app.presentation()
            .expect("snapshot")
            .find_label("deferred-sibling")
            .expect("input")
            .text_value(),
        Some("xy"),
        "the committed frame carries the deferred model write"
    );
    assert_eq!(
        app.caret("deferred-sibling"),
        Some(0),
        "the external replacement clamps the local caret, it does not move it to the end"
    );
}

/// 非 panic 的文本编辑在 handler 留下 Memo 故障时保留本地文本：收尾在
/// 值阶段之前失败，输入没有 value 绑定，本地帧就是未发布的编辑。下一次
/// 同树兄弟按钮上的路由 keydown 才提交它；已提交的值与 caret 必须报告。
#[component]
fn KeptEditFault(armed: Rc<Cell<bool>>) -> MountResult<MountPlan> {
    let sink = signal(0_i32);
    let lazy = memo(move || {
        sink.set(1);
        1_i32
    });
    view! {
        <view>
            <text-input
                aria:label="kept-edit"
                on:input={move |_next: String| {
                    if armed.get() {
                        let _ = lazy.get();
                    }
                }}
            />
            <button aria:label="kept-idle">"Idle"</button>
        </view>
    }
}

#[test]
fn a_sibling_routed_keydown_reports_a_kept_text_edit() {
    let armed = Rc::new(Cell::new(false));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let armed = armed.clone();
        move || view! { <KeptEditFault armed={armed.clone()} /> }
    })
    .expect("mount");
    let snapshot = app.presentation().expect("snapshot");
    let input = snapshot.find_label("kept-edit").expect("input").id();
    let idle = snapshot.find_label("kept-idle").expect("idle").id();
    app.focus("kept-edit").expect("focus the input");
    app.type_text_node(input, "ab").expect("type the base text");
    assert_eq!(app.caret("kept-edit"), Some(2));
    // 固定已提交快照：失败的编辑不推进 revision，缓存保持这一帧。
    assert_eq!(
        app.presentation()
            .expect("snapshot")
            .find_label("kept-edit")
            .expect("input")
            .text_value(),
        Some("ab")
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
            .find_label("kept-edit")
            .expect("input")
            .text_value(),
        Some("ab"),
        "the committed frame keeps the pre-turn text"
    );
    assert_eq!(
        app.caret("kept-edit"),
        Some(3),
        "the unbound input keeps the unpublished local edit"
    );

    // 未发布的编辑留在本地：下一次落在兄弟按钮上的无 handler keydown
    // 才提交它。
    armed.set(false);
    let report = app
        .dispatch_intent(Intent::keydown(
            idle,
            Key::Character('j'),
            Modifiers::default(),
        ))
        .expect("the kept edit settles");
    assert!(
        report.changed(),
        "the committing turn reports the kept text edit"
    );
    assert!(
        report.reveal().caret_changed(),
        "the kept edit moved the committed caret"
    );
    assert!(
        !report.reveal().composition_changed(),
        "a text edit is not a composition change"
    );
    assert_eq!(
        app.presentation()
            .expect("snapshot")
            .find_label("kept-edit")
            .expect("input")
            .text_value(),
        Some("abX"),
        "the committed frame carries the kept edit"
    );
    assert_eq!(app.caret("kept-edit"), Some(3));
    assert_eq!(
        app.presentation()
            .expect("snapshot")
            .find_label("kept-edit")
            .expect("input")
            .edit()
            .expect("edit state")
            .caret(),
        3,
        "the committed frame carries the kept caret"
    );
}

thread_local! {
    /// 一次性 Show 工厂故障开关；分支工厂在运行时的结构阶段读取。
    static RETRY_BRANCH_FAILS: Cell<bool> = const { Cell::new(false) };
}

/// 一次即失败的 Show 分支工厂；开关由测试清除。
#[component]
fn RetryBranch() -> MountResult<MountPlan> {
    if RETRY_BRANCH_FAILS.with(Cell::get) {
        return Err(MountError::Component("retry boom"));
    }
    view! { <text aria:label="retry-branch">"Branch"</text> }
}

/// keydown 处理器打开 Show 触发；收尾的结构阶段真正运行到分支工厂。工厂
/// 第一次失败时旧分支保持挂载，结构节点留给之后的收尾重试。
#[component]
fn FaultedShowRetry(armed: Rc<Cell<bool>>) -> MountResult<MountPlan> {
    let open = signal(false);
    view! {
        <view>
            <button
                aria:label="show-toggle"
                on:keydown={move |_event: &mut KeyEvent| {
                    if armed.get() {
                        open.set(true);
                    }
                }}
            >"Toggle"</button>
            <button aria:label="show-idle">"Idle"</button>
            <Show when={open}><RetryBranch /></Show>
        </view>
    }
}

#[test]
fn a_sibling_routed_keydown_reports_a_retried_show_branch() {
    let armed = Rc::new(Cell::new(true));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let armed = armed.clone();
        move || view! { <FaultedShowRetry armed={armed.clone()} /> }
    })
    .expect("mount");
    let snapshot = app.presentation().expect("snapshot");
    let toggle = snapshot.find_label("show-toggle").expect("toggle").id();
    let idle = snapshot.find_label("show-idle").expect("idle").id();
    assert!(
        snapshot.find_label("retry-branch").is_none(),
        "the branch starts hidden"
    );

    // 第一次打开：结构阶段运行工厂并失败，旧分支保持挂载，没有新帧。
    RETRY_BRANCH_FAILS.with(|fail| fail.set(true));
    let failed = app
        .dispatch_intent(Intent::keydown(
            toggle,
            Key::Character('k'),
            Modifiers::default(),
        ))
        .expect("the failed factory is contained");
    assert!(
        failed.errors().iter().any(|error| matches!(
            error,
            TurnError::FactoryFailed(MountError::Component("retry boom"))
        )),
        "the failed factory is reported: {:?}",
        failed.errors()
    );
    assert!(
        !failed.changed(),
        "the rejected branch publishes no new frame"
    );
    assert!(
        !failed.reveal().needs_reveal(),
        "the rejected branch requests no reveal"
    );
    assert!(
        app.presentation()
            .expect("snapshot")
            .find_label("retry-branch")
            .is_none(),
        "the committed frame keeps the old structure"
    );

    // 清掉工厂故障：无 handler 的兄弟 keydown 的收尾重试同一个结构节点，
    // 挂载分支。结构指纹变化必须报告 changed，即使没有文本帧或焦点移动。
    RETRY_BRANCH_FAILS.with(|fail| fail.set(false));
    let report = app
        .dispatch_intent(Intent::keydown(
            idle,
            Key::Character('j'),
            Modifiers::default(),
        ))
        .expect("the retried Show commits");
    assert!(
        report.is_ok(),
        "the retried branch reports no error: {:?}",
        report.errors()
    );
    assert!(
        report.changed(),
        "the mounted Show branch is a committed presentation change"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "mounting a branch moves no focus, caret or preedit"
    );
    let snapshot = app.presentation().expect("snapshot");
    assert!(
        snapshot.find_label("retry-branch").is_some(),
        "the committed frame carries the retried branch"
    );
}

/// 失败的 change turn 保留未提交的本地复选值（没有 `checked` 绑定可对齐）；
/// 下一次同树兄弟按钮上的路由 keydown 才提交它。已提交复选值的变化必须
/// 由真正提交它的 turn 报告。
#[component]
fn KeptToggleFault(armed: Rc<Cell<bool>>) -> MountResult<MountPlan> {
    let sink = signal(0_i32);
    let lazy = memo(move || {
        sink.set(1);
        1_i32
    });
    view! {
        <view>
            <checkbox
                aria:label="kept-box"
                on:change={move |_next: bool| {
                    if armed.get() {
                        let _ = lazy.get();
                    }
                }}
            />
            <button aria:label="kept-box-idle">"Idle"</button>
        </view>
    }
}

#[test]
fn a_sibling_routed_keydown_reports_a_kept_checkbox_toggle() {
    let armed = Rc::new(Cell::new(true));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let armed = armed.clone();
        move || view! { <KeptToggleFault armed={armed.clone()} /> }
    })
    .expect("mount");
    let snapshot = app.presentation().expect("snapshot");
    let checkbox = snapshot.find_label("kept-box").expect("box").id();
    let idle = snapshot.find_label("kept-box-idle").expect("idle").id();
    assert_eq!(
        snapshot.find_label("kept-box").expect("box").checked(),
        Some(false),
        "the committed frame starts unchecked"
    );

    let failed = app
        .change_node(checkbox, true)
        .expect("the pre-refresh fault is contained");
    assert!(!failed.changed(), "the failed finalize publishes no toggle");
    assert!(
        !failed.reveal().needs_reveal(),
        "the unpublished toggle requests no reveal"
    );
    assert_eq!(
        app.checked("kept-box"),
        Some(true),
        "the failed change keeps the local toggle"
    );
    assert_eq!(
        app.presentation()
            .expect("snapshot")
            .find_label("kept-box")
            .expect("box")
            .checked(),
        Some(false),
        "the cached committed frame stays unchecked"
    );

    armed.set(false);
    let report = app
        .dispatch_intent(Intent::keydown(
            idle,
            Key::Character('j'),
            Modifiers::default(),
        ))
        .expect("the kept toggle settles");
    assert!(
        report.is_ok(),
        "the committing turn reports no error: {:?}",
        report.errors()
    );
    assert!(
        report.changed(),
        "the committing turn reports the kept checkbox toggle"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "a checkbox toggle moves no focus, caret or preedit"
    );
    let snapshot = app.presentation().expect("snapshot");
    assert_eq!(
        snapshot.find_label("kept-box").expect("box").checked(),
        Some(true),
        "the committed frame carries the kept toggle"
    );
}

/// 跨窗口的未结算模型写入：焦点输入在 keydown 里写入新值后读到故障 memo，
/// 收尾在值阶段之前停住。之后另一个窗口的 keydown 收尾会刷新所有树并发布
/// 这次写入；`changed` 描述整次 turn 已提交的呈现，必须报告它。
#[component]
fn CrossWindowDeferredInput(
    value: Signal<String>,
    armed: Rc<Cell<bool>>,
) -> MountResult<MountPlan> {
    let sink = signal(0_i32);
    let lazy = memo(move || {
        sink.set(1);
        1_i32
    });
    view! {
        <text-input
            aria:label="cross-input"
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
fn a_keydown_in_one_window_reports_a_deferred_publish_in_another() {
    let armed = Rc::new(Cell::new(true));
    let mut app = Runtime::with_clock(FakeClock::new());
    let value = app
        .setup(|| signal(String::from("ab")))
        .expect("application setup");
    app.declare_windows({
        let armed = armed.clone();
        move |catalog| {
            catalog.window(WindowSpec::new("alpha").primary(), |_| {
                view! { <view><button aria:label="alpha-idle">"Idle"</button></view> }
            })?;
            catalog.window(WindowSpec::new("beta"), {
                let armed = armed.clone();
                move |_| {
                    let armed = armed.clone();
                    view! { <CrossWindowDeferredInput value={value} armed={armed} /> }
                }
            })?;
            Ok(())
        }
    })
    .expect("declare the windows");
    let alpha = app.show("alpha").expect("show alpha");
    let beta = app.show("beta").expect("show beta");
    let input = app
        .presentation_of(beta)
        .expect("beta snapshot")
        .find_label("cross-input")
        .expect("input")
        .id();
    let idle = app
        .presentation_of(alpha)
        .expect("alpha snapshot")
        .find_label("alpha-idle")
        .expect("idle")
        .id();
    app.focus_node(input).expect("focus the beta input");

    let failed = app
        .dispatch_intent(Intent::keydown(
            input,
            Key::Character('k'),
            Modifiers::default(),
        ))
        .expect("the pre-refresh Memo fault is contained");
    assert!(!failed.changed(), "the failed turn publishes no frame");
    assert_eq!(
        app.presentation_of(beta)
            .expect("beta snapshot")
            .find_label("cross-input")
            .expect("input")
            .text_value(),
        Some("ab"),
        "the failed turn keeps beta's committed text"
    );

    // alpha 的 keydown 收尾刷新所有树，beta 的值阶段才发布 ab → xy。
    armed.set(false);
    let report = app
        .dispatch_intent(Intent::keydown(
            idle,
            Key::Character('j'),
            Modifiers::default(),
        ))
        .expect("the deferred write settles");
    assert!(
        report.changed(),
        "a committed frame in another window is part of this turn's presentation"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "a value-only publish in another window requests no reveal"
    );
    assert_eq!(
        app.presentation_of(beta)
            .expect("beta snapshot")
            .find_label("cross-input")
            .expect("input")
            .text_value(),
        Some("xy"),
        "beta's committed frame carries the deferred write"
    );
}

/// 窗口化 `For` 的行带元数据：keydown 处理器插入新行后留下 Memo 故障，
/// 失败 turn 不运行结构阶段。下一次兄弟 keydown 的收尾重算行集：已挂载
/// 窗口不变，但总行数与底部 spacer 高度变化，行带是已提交呈现的一部分。
#[component]
fn WindowedGrowFault(store: Store, armed: Rc<Cell<bool>>) -> MountResult<MountPlan> {
    // 直接以 Signal<RowSet> 为行集来源：写入命中 For 的结构消费者（本 turn
    // 记入写入证据），收尾重试本身不经过 memo 跳，只由结构指纹报告。
    let rows = signal(store.rows(Filter::All));
    let sink = signal(0_i32);
    let lazy = memo(move || {
        sink.set(1);
        1_i32
    });
    let seed = move || {
        let mut transaction = Transaction::new();
        for index in 0..30 {
            transaction = transaction.write(store.insert(format!("r{index}")));
        }
        let _ = transaction.finish();
        rows.set(store.rows(Filter::All));
    };
    view! {
        <view>
            <button aria:label="grow-seed" on:click={move || seed()}>"Seed"</button>
            <button
                aria:label="grow-fault"
                on:keydown={move |_event: &mut KeyEvent| {
                    if armed.get() {
                        let mut transaction = Transaction::new();
                        for index in 0..5 {
                            transaction = transaction.write(store.insert(format!("n{index}")));
                        }
                        let _ = transaction.finish();
                        rows.set(store.rows(Filter::All));
                        let _ = lazy.get();
                    }
                }}
            >"Grow"</button>
            <button aria:label="grow-idle">"Idle"</button>
            <For
                each={rows}
                store={store}
                key={|row: &TodoRow| row.id}
                row-height={px(20.0)}
            >
                {move |row: RowView<TodoRow>| {
                    let title = row.get().title.clone();
                    view! { <text aria:label={once(format!("row {title}"))}>{once(title)}</text> }
                }}
            </For>
        </view>
    }
}

#[test]
fn a_sibling_routed_keydown_reports_a_windowed_for_band_change() {
    let armed = Rc::new(Cell::new(true));
    let mut app = Runtime::with_clock(FakeClock::new());
    let store = app.setup(Store::new).expect("application setup");
    app.declare_windows({
        let armed = armed.clone();
        move |catalog| {
            catalog.window(WindowSpec::new("main").primary(), {
                let armed = armed.clone();
                move |_| {
                    let armed = armed.clone();
                    view! { <WindowedGrowFault store={store} armed={armed} /> }
                }
            })?;
            Ok(())
        }
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");
    app.click_label("grow-seed").expect("seed the rows");
    let band = app.presentation_of(window).expect("snapshot").row_bands()[0].key();
    app.set_row_window(window, band, 0, 5)
        .expect("mount the first five rows");
    let committed = app.presentation_of(window).expect("snapshot");
    assert_eq!(committed.row_bands()[0].total_rows(), 30);
    assert_eq!(committed.row_bands()[0].first_row(), 0);
    let fault = committed
        .find_label("grow-fault")
        .expect("fault button")
        .id();
    let idle = committed.find_label("grow-idle").expect("idle button").id();

    let failed = app
        .dispatch_intent(Intent::keydown(
            fault,
            Key::Character('k'),
            Modifiers::default(),
        ))
        .expect("the pre-refresh Memo fault is contained");
    assert!(
        !failed.changed(),
        "the failed turn runs no structure stage and publishes no band"
    );
    assert_eq!(
        app.presentation_of(window).expect("snapshot").row_bands()[0].total_rows(),
        30,
        "the committed band keeps the pre-turn row count"
    );

    armed.set(false);
    let report = app
        .dispatch_intent(Intent::keydown(
            idle,
            Key::Character('j'),
            Modifiers::default(),
        ))
        .expect("the retried structure commits");
    assert!(
        report.changed(),
        "the committed row band total is a presentation change even though the mounted window is unchanged"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "a row-band change moves no focus, caret or preedit"
    );
    let committed = app.presentation_of(window).expect("snapshot");
    assert_eq!(
        committed.row_bands()[0].total_rows(),
        35,
        "the committed band carries the inserted rows"
    );
    assert_eq!(committed.row_bands()[0].first_row(), 0);
}

thread_local! {
    /// 失败 factory 的执行次数。工厂体里写 Signal 本身是结构写入
    /// （`StructureWriteRejected`），计数因此用线程本地值；每个测试线程
    /// 各自递增，循环的每个 key 前重置。
    static ACTIVATION_BOMB_RUNS: Cell<u32> = const { Cell::new(0) };
}

/// 每次挂载执行一次、总是失败的 factory：用来数同一次 keydown turn 里
/// 结构失败被重跑了几次。
#[component]
fn CountedActivationBomb() -> MountResult<MountPlan> {
    ACTIVATION_BOMB_RUNS.with(|runs| runs.set(runs.get() + 1));
    Err(MountError::Component("activation boom"))
}

/// 普通按钮的激活默认：click handler 打开一个失败分支。
#[component]
fn ActivationBombHost(activations: Rc<Cell<u32>>) -> MountResult<MountPlan> {
    let open = signal(false);
    let when = memo(move || open.get());
    let clicked = Rc::clone(&activations);
    view! {
        <view>
            <button
                aria:label="gate"
                on:click={move || {
                    clicked.set(clicked.get() + 1);
                    open.set(true);
                }}
            >"Gate"</button>
            <Show when={when}><CountedActivationBomb /></Show>
        </view>
    }
}

/// 提交按钮的激活默认：`on:submit` 打开一个失败分支。
#[component]
fn SubmitBombHost(submits: Rc<Cell<u32>>) -> MountResult<MountPlan> {
    let open = signal(false);
    let when = memo(move || open.get());
    let submitted = Rc::clone(&submits);
    view! {
        <view>
            <form
                aria:label="form"
                on:submit={move |_event: &mut SubmitEvent| {
                    submitted.set(submitted.get() + 1);
                    open.set(true);
                }}
            >
                <button aria:label="send" type="submit">"Send"</button>
            </form>
            <Show when={when}><CountedActivationBomb /></Show>
        </view>
    }
}

/// 复选框的激活默认：`on:change` 打开一个失败分支。
#[component]
fn ChangeBombHost(changes: Rc<Cell<u32>>) -> MountResult<MountPlan> {
    let open = signal(false);
    let when = memo(move || open.get());
    let changed = Rc::clone(&changes);
    let checked = signal(false);
    view! {
        <view>
            <checkbox
                aria:label="gate"
                checked={checked}
                on:change={move |next: bool| {
                    changed.set(changed.get() + 1);
                    checked.set(next);
                    open.set(true);
                }}
            />
            <Show when={when}><CountedActivationBomb /></Show>
        </view>
    }
}

/// Enter/Space 的激活默认在自己的 click turn 里收尾；route_keydown 不得再
/// 跑一次收尾。修复前失败的 Show 分支仍带 dirty 标记，第二次收尾会重跑
/// factory 并追加一条相同的 FactoryFailed（按钮 2 次、提交 3 次、复选 3 次）。
#[test]
fn enter_and_space_activation_defaults_finalize_the_turn_exactly_once() {
    for key in [Key::Enter, Key::Space] {
        ACTIVATION_BOMB_RUNS.with(|runs| runs.set(0));
        let activations = Rc::new(Cell::new(0));
        let mut app = Runtime::with_clock(FakeClock::new());
        app.mount({
            let activations = Rc::clone(&activations);
            move || view! { <ActivationBombHost activations={activations.clone()} /> }
        })
        .expect("mount the activation host");
        let gate = app
            .presentation()
            .expect("snapshot")
            .find_label("gate")
            .expect("gate")
            .id();

        let report = if key == Key::Space {
            let down = app
                .dispatch_intent(Intent::keydown(gate, key, Modifiers::default()))
                .expect("space keydown starts press");
            assert!(down.errors().is_empty());
            assert_eq!(activations.get(), 0, "Space waits for keyup to activate");
            app.dispatch_keyup_node(gate, Key::Space, Code::Space, Modifiers::default())
                .expect("the Space activation failure is contained")
        } else {
            app.dispatch_intent(Intent::keydown(gate, key, Modifiers::default()))
                .expect("the activation failure is contained")
        };
        assert_eq!(
            report.errors(),
            [TurnError::FactoryFailed(MountError::Component(
                "activation boom"
            ))],
            "{key:?}: one nested finalize reports the failing factory once"
        );
        assert_eq!(activations.get(), 1, "{key:?}: the click runs once");
        assert_eq!(
            ACTIVATION_BOMB_RUNS.with(Cell::get),
            1,
            "{key:?}: the failed factory is not retried by a second finalize"
        );
    }
}

#[test]
fn enter_and_space_submit_defaults_finalize_the_turn_exactly_once() {
    for key in [Key::Enter, Key::Space] {
        ACTIVATION_BOMB_RUNS.with(|runs| runs.set(0));
        let submits = Rc::new(Cell::new(0));
        let mut app = Runtime::with_clock(FakeClock::new());
        app.mount({
            let submits = Rc::clone(&submits);
            move || view! { <SubmitBombHost submits={submits.clone()} /> }
        })
        .expect("mount the submit host");
        let send = app
            .presentation()
            .expect("snapshot")
            .find_label("send")
            .expect("send")
            .id();

        let report = if key == Key::Space {
            let down = app
                .dispatch_intent(Intent::keydown(send, key, Modifiers::default()))
                .expect("space keydown starts press");
            assert!(down.errors().is_empty());
            assert_eq!(submits.get(), 0, "Space waits for keyup to submit");
            app.dispatch_keyup_node(send, Key::Space, Code::Space, Modifiers::default())
                .expect("the Space submit failure is contained")
        } else {
            app.dispatch_intent(Intent::keydown(send, key, Modifiers::default()))
                .expect("the submit failure is contained")
        };
        assert_eq!(
            report.errors(),
            [TurnError::FactoryFailed(MountError::Component(
                "activation boom"
            ))],
            "{key:?}: the submit turn reports the failing factory once"
        );
        assert_eq!(submits.get(), 1, "{key:?}: the form submits once");
        assert_eq!(
            ACTIVATION_BOMB_RUNS.with(Cell::get),
            1,
            "{key:?}: the failed factory is not retried by a second finalize"
        );
    }
}

#[test]
fn enter_and_space_change_defaults_finalize_the_turn_exactly_once() {
    for key in [Key::Enter, Key::Space] {
        ACTIVATION_BOMB_RUNS.with(|runs| runs.set(0));
        let changes = Rc::new(Cell::new(0));
        let mut app = Runtime::with_clock(FakeClock::new());
        app.mount({
            let changes = Rc::clone(&changes);
            move || view! { <ChangeBombHost changes={changes.clone()} /> }
        })
        .expect("mount the change host");
        let gate = app
            .presentation()
            .expect("snapshot")
            .find_label("gate")
            .expect("gate")
            .id();

        let report = app
            .dispatch_intent(Intent::keydown(gate, key, Modifiers::default()))
            .expect("the change failure is contained");
        assert_eq!(
            report.errors(),
            [TurnError::FactoryFailed(MountError::Component(
                "activation boom"
            ))],
            "{key:?}: the nested change turn reports the failing factory once"
        );
        assert_eq!(changes.get(), 1, "{key:?}: the change handler runs once");
        assert_eq!(
            ACTIVATION_BOMB_RUNS.with(Cell::get),
            1,
            "{key:?}: the failed factory is not retried by a second finalize"
        );
    }
}
