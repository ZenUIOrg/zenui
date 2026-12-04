#![allow(unused_braces)]

use std::cell::Cell;
use std::rc::Rc;

use zenui::prelude::*;

#[component]
fn Form(calls: Rc<Cell<u32>>) -> MountResult<MountPlan> {
    let draft = signal(String::new());
    view! {
        <form aria:label="form" on:submit={move |_event: &mut SubmitEvent| {
            calls.set(calls.get() + 1);
        }}>
            <text-input
                aria:label="draft"
                value={draft}
                on:input={move |next: String| draft.set(next)}
            />
            <button aria:label="submit" type="submit">"Save"</button>
            <button aria:label="plain" on:click={move || {}}>"Plain"</button>
        </form>
    }
}

fn form(calls: &Rc<Cell<u32>>) -> Runtime {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let calls = calls.clone();
        move || view! { <Form calls={calls} /> }
    })
    .expect("mount");
    app
}

fn draft(app: &Runtime) -> NodeId {
    app.presentation()
        .expect("snapshot")
        .find_label("draft")
        .expect("draft")
        .id()
}

#[test]
fn a_submit_button_runs_submit_once_and_a_plain_button_does_not() {
    let calls = Rc::new(Cell::new(0));
    let mut app = form(&calls);

    let report = app.click_label("submit").expect("click the submit button");
    assert!(report.is_ok());
    assert_eq!(calls.get(), 1, "the form submits exactly once");

    app.click_label("plain").expect("click the plain button");
    assert_eq!(
        calls.get(),
        1,
        "a button without type=submit does not submit"
    );
}

#[test]
fn enter_in_a_text_input_submits_once_unless_the_key_is_handled() {
    let calls = Rc::new(Cell::new(0));
    let mut app = form(&calls);
    let input = draft(&app);
    app.focus("draft").expect("focus the draft");
    app.dispatch_intent(Intent::keydown(input, Key::Enter, Modifiers::default()))
        .expect("enter turn");
    assert_eq!(calls.get(), 1, "Enter submits the nearest form once");

    #[component]
    fn Guarded(consume: bool, prevent: bool, calls: Rc<Cell<u32>>) -> MountResult<MountPlan> {
        let draft = signal(String::new());
        view! {
            <form aria:label="form" on:submit={move |_event: &mut SubmitEvent| {
                calls.set(calls.get() + 1);
            }}>
                <text-input
                    aria:label="draft"
                    value={draft}
                    on:input={move |next: String| draft.set(next)}
                    on:keydown={move |event: &mut KeyEvent| {
                        if consume {
                            event.consume();
                        } else if prevent {
                            event.prevent_default();
                        }
                    }}
                />
                <button aria:label="submit" type="submit">"Save"</button>
            </form>
        }
    }

    for (consume, prevent) in [(true, false), (false, true)] {
        let calls = Rc::new(Cell::new(0));
        let mut app = Runtime::with_clock(FakeClock::new());
        app.mount({
            let calls = calls.clone();
            move || view! { <Guarded consume={consume} prevent={prevent} calls={calls} /> }
        })
        .expect("mount");
        let input = draft(&app);
        app.focus("draft").expect("focus");
        app.dispatch_intent(Intent::keydown(input, Key::Enter, Modifiers::default()))
            .expect("handled enter");
        assert_eq!(
            calls.get(),
            0,
            "consume or prevent_default skips the submit default"
        );
    }
}

#[test]
fn submit_can_consume_and_prevent_default_has_no_extra_effect() {
    #[component]
    fn Consuming(mode: u32, calls: Rc<Cell<u32>>) -> MountResult<MountPlan> {
        view! {
            <form aria:label="form" on:submit={move |event: &mut SubmitEvent| {
                calls.set(calls.get() + 1);
                if mode == 0 {
                    event.consume();
                } else {
                    event.prevent_default();
                }
            }}>
                <button aria:label="submit" type="submit">"Save"</button>
            </form>
        }
    }

    let calls = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let calls = calls.clone();
        move || view! { <Consuming mode={0_u32} calls={calls} /> }
    })
    .expect("mount");
    let report = app.click_label("submit").expect("submit");
    assert!(report.outcome().consumed(), "submit can consume the turn");
    assert_eq!(calls.get(), 1, "the handler still runs exactly once");

    let calls = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let calls = calls.clone();
        move || view! { <Consuming mode={1_u32} calls={calls} /> }
    })
    .expect("mount");
    let report = app.click_label("submit").expect("submit");
    assert!(report.outcome().prevent_default());
    assert_eq!(
        calls.get(),
        1,
        "prevent_default is a documented no-op for submit"
    );
}

#[test]
fn the_headless_add_flow_submits_the_demo_form() {
    let mut app = Runtime::with_clock(FakeClock::new());
    zenui_demo::open_todo_window(&mut app).expect("open the todo window");
    app.input("What needs to be done?", "Via submit")
        .expect("fill the draft");
    app.click_text("Add").expect("activate the submit button");

    assert_eq!(app.for_items().len(), 1, "the Add button submits the form");
    assert!(app.texts().iter().any(|text| text == "Via submit"));
}

#[test]
fn submit_reports_the_triggering_source() {
    #[component]
    fn SourceForm(seen: Rc<std::cell::RefCell<Vec<EventSource>>>) -> MountResult<MountPlan> {
        let seen_handler = seen;
        view! {
            <form aria:label="form" on:submit={move |event: &mut SubmitEvent| {
                seen_handler.borrow_mut().push(event.source());
            }}>
                <text-input aria:label="draft" />
                <button aria:label="submit" type="submit">"Save"</button>
            </form>
        }
    }

    let seen = Rc::new(std::cell::RefCell::new(Vec::new()));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let seen = seen.clone();
        move || view! { <SourceForm seen={seen} /> }
    })
    .expect("mount");
    let draft = app
        .presentation()
        .expect("snapshot")
        .find_label("draft")
        .expect("the input")
        .id();
    let form = app
        .presentation()
        .expect("snapshot")
        .find_label("form")
        .expect("the form")
        .id();

    app.click_label("submit").expect("a pointer submit");
    app.focus("draft").expect("focus the input");
    app.dispatch_intent(Intent::keydown(draft, Key::Enter, Modifiers::default()))
        .expect("a keyboard submit");
    app.submit_node(form).expect("a direct submit");

    assert_eq!(
        *seen.borrow(),
        [
            EventSource::Pointer,
            EventSource::Keyboard,
            EventSource::Accessibility
        ]
    );
}

/// 空 submit handler 不写任何状态；它的收尾 flush 仍会发布同树输入保留的
/// 文本编辑。changed 必须报告这份已提交帧。
#[component]
fn KeptSubmitSibling(armed: Rc<Cell<bool>>) -> MountResult<MountPlan> {
    let sink = signal(0_i32);
    let lazy = memo(move || {
        sink.set(1);
        1_i32
    });
    view! {
        <view>
            <form
                aria:label="kept-form"
                on:submit={move |_event: &mut SubmitEvent| {}}
            >
                <button aria:label="kept-submit" type="submit">"Save"</button>
            </form>
            <text-input
                aria:label="submit-kept"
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
fn a_submit_reports_the_kept_text_frame_its_flush_publishes() {
    let armed = Rc::new(Cell::new(false));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let armed = armed.clone();
        move || view! { <KeptSubmitSibling armed={armed.clone()} /> }
    })
    .expect("mount");
    let snapshot = app.presentation().expect("snapshot");
    let form = snapshot.find_label("kept-form").expect("form").id();
    let kept = snapshot.find_label("submit-kept").expect("input").id();
    app.focus("submit-kept").expect("focus the kept input");
    app.type_text_node(kept, "ab").expect("type the base text");
    assert_eq!(app.caret("submit-kept"), Some(2));

    armed.set(true);
    let failed = app
        .type_text_node(kept, "X")
        .expect("the pre-refresh fault is contained");
    assert!(!failed.changed());
    assert_eq!(app.caret("submit-kept"), Some(3));

    armed.set(false);
    let report = app
        .submit_node(form)
        .expect("the empty submit is contained");
    assert!(
        report.changed(),
        "the submit's flush publishes the kept text edit"
    );
    assert!(
        report.reveal().caret_changed(),
        "the committed caret moved from 2 to 3 even though the local probe moved earlier"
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
