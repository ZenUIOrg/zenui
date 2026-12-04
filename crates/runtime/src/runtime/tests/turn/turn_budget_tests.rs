#![allow(unused_braces)]

use crate::prelude::*;
use crate::runtime::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// 值析构 panic：信号槽释放时会穿过生命周期入口。
#[derive(Clone, PartialEq)]
struct PanicOnDrop;

impl Drop for PanicOnDrop {
    fn drop(&mut self) {
        panic!("signal value drop boom");
    }
}

#[component]
fn PanicDropWindow(slot: Rc<RefCell<Option<Signal<PanicOnDrop>>>>) -> MountResult<MountPlan> {
    *slot.borrow_mut() = Some(signal(PanicOnDrop));
    view! { <text>"panic drop"</text> }
}

#[test]
fn direct_primitives_reject_reentry_during_an_event_turn() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| {
        view! {
            <view>
                <button aria:label="go" on:click={|| {}}>"Go"</button>
            </view>
        }
    })
    .expect("mount");
    let node = app
        .presentation()
        .expect("snapshot")
        .find_label("go")
        .expect("the button")
        .id();

    app.state.borrow_mut().phase = Phase::Event;
    assert_eq!(
        app.click_node(node),
        Err(DispatchError::Reentrant),
        "a direct primitive cannot run inside an active turn"
    );
    assert_eq!(app.change_node(node, true), Err(DispatchError::Reentrant));
    app.state.borrow_mut().phase = Phase::Idle;
    app.click_node(node).expect("an Idle entry is legal");
}

#[test]
fn a_handler_loop_cannot_queue_more_than_the_request_budget() {
    #[component]
    fn Probe(
        window: WindowCtx,
        accepted: Rc<Cell<u32>>,
        rejected: Rc<Cell<u32>>,
    ) -> MountResult<MountPlan> {
        let click_accepted = accepted.clone();
        let click_rejected = rejected.clone();
        view! {
            <view>
                <button
                    aria:label="shower"
                    on:click={move || {
                        for _ in 0..100 {
                            match window.request_show("details") {
                                Ok(()) => {
                                    click_accepted.set(click_accepted.get() + 1);
                                }
                                Err(WindowError::BudgetExceeded) => {
                                    click_rejected.set(click_rejected.get() + 1);
                                }
                                Err(_) => {}
                            }
                        }
                    }}
                >"Show"</button>
            </view>
        }
    }

    let accepted = Rc::new(Cell::new(0));
    let rejected = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows({
        let accepted = accepted.clone();
        let rejected = rejected.clone();
        move |catalog| {
            let accepted = accepted.clone();
            let rejected = rejected.clone();
            catalog.window(WindowSpec::new("main").primary(), move |window| {
                let accepted = accepted.clone();
                let rejected = rejected.clone();
                view! {
                    <Probe window={window} accepted={accepted} rejected={rejected} />
                }
            })?;
            catalog.window(WindowSpec::new("details"), |_| view! { <view /> })
        }
    })
    .expect("declare the windows");
    let main = app.show("main").expect("show main");
    let report = app.click_label("shower").expect("the click turn");
    assert!(
        report
            .errors()
            .iter()
            .any(|error| matches!(error, TurnError::BudgetExceeded(_))),
        "the overflow is a turn diagnostic: {:?}",
        report.errors()
    );
    assert_eq!(report.errors().len(), 1, "one budget error per turn");
    assert_eq!(accepted.get(), 64, "the first 64 requests are accepted");
    assert_eq!(
        rejected.get(),
        36,
        "the remaining requests are typed errors"
    );
    app.apply_window_requests()
        .expect("settle the accepted requests");
    assert!(app.window_alive(main));
    assert!(
        app.windows()
            .iter()
            .any(|info| info.spec.key() == "details"),
        "the accepted requests still open the window"
    );
}

#[test]
fn nested_intents_run_after_the_outer_turn_in_fifo_order() {
    let log = Rc::new(std::cell::RefCell::new(Vec::new()));
    let root_log = log.clone();
    let a_log = log.clone();
    let b_log = log.clone();
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(move || {
        let root_log = root_log.clone();
        let a_log = a_log.clone();
        let b_log = b_log.clone();
        view! {
            <view>
                <button
                    aria:label="root"
                    on:click={move || root_log.borrow_mut().push("root")}
                >"Root"</button>
                <button
                    aria:label="a"
                    on:click={move || a_log.borrow_mut().push("a")}
                >"A"</button>
                <button
                    aria:label="b"
                    on:click={move || b_log.borrow_mut().push("b")}
                >"B"</button>
            </view>
        }
    })
    .expect("mount");
    let snapshot = app.presentation().expect("snapshot");
    let a = snapshot.find_label("a").expect("a").id();
    let b = snapshot.find_label("b").expect("b").id();

    // 模拟处理器内再次派发：turn 不是 Idle 时 Intent 进入 FIFO 队列。
    app.state.borrow_mut().phase = Phase::Event;
    app.dispatch_intent(Intent::click(a))
        .expect("queue the first intent");
    app.dispatch_intent(Intent::click(b))
        .expect("queue the second intent");
    app.state.borrow_mut().phase = Phase::Idle;

    app.click_label("root").expect("the outer click turn");
    assert_eq!(
        *log.borrow(),
        ["root", "a", "b"],
        "queued intents run after the outer turn in FIFO order"
    );
}

#[test]
fn an_abandoned_direct_turn_keeps_intents_queued_by_an_earlier_delivery_batch() {
    let runs = Rc::new(Cell::new(0_u32));
    let click_runs = runs.clone();

    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(move || {
        view! {
            <view aria:label="container">
                <button aria:label="root" on:click={|| {}}>"Root"</button>
                <button
                    aria:label="queued"
                    on:click={move || click_runs.set(click_runs.get() + 1)}
                >"Queued"</button>
            </view>
        }
    })
    .expect("mount the queued-intent probe");

    let snapshot = app.presentation().expect("snapshot");
    let queued = snapshot.find_label("queued").expect("queued button").id();
    let container = snapshot.find_label("container").expect("container").id();

    // 模拟一个在批次末 drain 之前中止的 Delivery 批次：`drive_tasks`
    // 会在 `finish_delivery_turn` 之后 drain，但进程级中断或测试注入
    // 可以留下队列项。被放弃的直接原语只能结束自己的 turn，不能连带
    // 清掉这些 Intent。
    {
        let mut state = app.state.borrow_mut();
        state.begin_turn();
        state.phase = Phase::Delivery;
    }
    app.dispatch_intent(Intent::click(queued))
        .expect("queue the intent in the delivery batch");
    app.state.borrow_mut().phase = Phase::Idle;
    let errors = app.state.borrow_mut().finish_delivery_turn();
    assert!(
        errors.is_empty(),
        "the simulated delivery batch has no errors: {errors:?}"
    );

    // 提前返回的直接原语只结束自己的 turn，不能连带清掉上一批的 Intent。
    let error = app
        .click_node(container)
        .expect_err("a plain container has no direct click handler");
    assert!(
        matches!(error, DispatchError::WrongKind { node, .. } if node == container),
        "the container is rejected as a wrong kind: {error:?}"
    );
    assert_eq!(
        runs.get(),
        0,
        "the abandoned turn did not run the queued intent"
    );

    // 下一次带收尾报告的 turn 仍然 drain 那个 Intent，且只执行一次。
    app.click_label("root").expect("the finishing turn");
    assert_eq!(
        runs.get(),
        1,
        "the delivery-batch intent is not silently dropped"
    );
    app.click_label("root").expect("a later turn");
    assert_eq!(runs.get(), 1, "the queued intent runs exactly once");
}

#[component]
fn QueuedBombHost() -> MountResult<MountPlan> {
    let armed = signal(false);
    let bomb = memo(move || {
        if armed.get() {
            panic!("queued boom");
        }
        String::from("ok")
    });
    view! {
        <view>
            <button aria:label="root" on:click={|| {}}>"Root"</button>
            <button aria:label="arm" on:click={move || armed.set(true)}>"Arm"</button>
            <text>{bomb}</text>
        </view>
    }
}

#[test]
fn a_queued_intent_reports_its_binding_faults_in_the_outer_turn() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <QueuedBombHost /> }).expect("mount");
    assert!(app.texts().iter().any(|text| text == "ok"));
    let arm = app
        .presentation()
        .expect("snapshot")
        .find_label("arm")
        .expect("arm button")
        .id();

    // 模拟处理器内再次派发：turn 不是 Idle 时 Intent 进入 FIFO 队列。
    app.state.borrow_mut().phase = Phase::Event;
    app.dispatch_intent(Intent::click(arm))
        .expect("queue the intent");
    app.state.borrow_mut().phase = Phase::Idle;

    let report = app.click_label("root").expect("the outer click turn");
    assert!(
        report
            .errors()
            .iter()
            .any(|error| matches!(error, TurnError::FieldFault(ReadFault::ComputedPanicked))),
        "a queued intent owns its own turn's binding fault: {:?}",
        report.errors()
    );
    assert!(
        app.texts().iter().any(|text| text == "ok"),
        "the queued turn keeps the last committed text"
    );
}

#[test]
fn a_contained_value_drop_restores_the_diagnostic_window() {
    let slot: Rc<RefCell<Option<Signal<PanicOnDrop>>>> = Rc::new(RefCell::new(None));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows({
        let slot = Rc::clone(&slot);
        move |catalog| {
            let slot = Rc::clone(&slot);
            catalog.window(WindowSpec::new("main").primary(), move |_| {
                let slot = Rc::clone(&slot);
                view! { <PanicDropWindow slot={slot} /> }
            })?;
            Ok(())
        }
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");
    assert!(slot.borrow().is_some(), "the window owns the value");

    // 关闭释放 signal 槽位；值析构 panic 由释放批次收敛，
    // close 正常返回。无论收尾路径如何，诊断归属都不能把 "main"
    // 永久留在 diagnostic_window。
    app.close_window(window)
        .expect("the value destructor panic is contained by the close");
    assert!(
        app.take_diagnostics().iter().any(|diagnostic| matches!(
            diagnostic,
            crate::RuntimeDiagnostic::CleanupPanicked(panic)
                if panic.message() == "signal value drop boom"
        )),
        "the contained destructor panic is reported as a cleanup diagnostic"
    );
    assert_eq!(
        app.state.borrow().diagnostic_window,
        None,
        "the close does not leave its window key behind"
    );
}

/// 关闭的 cleanup 返回 typed `CreationError`（Err 路径，不是 panic）时，
/// 生命周期入口也要恢复诊断归属。
#[test]
fn a_close_cleanup_creation_error_restores_the_diagnostic_window() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            on_cleanup(|| {
                let _rejected = signal(1_u32);
            });
            view! { <view /> }
        })?;
        Ok(())
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");

    let error = app
        .close_window(window)
        .expect_err("the cleanup creation rejection is reported");
    assert!(
        matches!(error, WindowError::Creation(CreationError::Cleanup)),
        "unexpected close error: {error:?}"
    );
    assert!(
        !app.window_alive(window),
        "the window is released despite the typed cleanup error"
    );
    assert_eq!(
        app.state.borrow().diagnostic_window,
        None,
        "the typed close error does not leave its window key behind"
    );
}
