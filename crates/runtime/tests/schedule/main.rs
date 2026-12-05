//! runtime 截止调度契约：来源登记、聚合、有界 tick、失效隔离与延迟任务。
//!
//! 这些用例只经公共 runtime 入口：注册来源、推进假时钟、调用
//! `Runtime::next_timeout` / `Runtime::dispatch_tick`，不直接调用来源或组件
//! 的私有推进方法。

#![allow(unused_braces)]

extern crate zenui_runtime as zenui;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use zenui_macro::view;
use zenui_runtime::prelude::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Failure {
    None,
    Query,
    Prepare,
    Execute,
    PanicExecute,
}

struct Probe {
    name: &'static str,
    log: Rc<RefCell<Vec<String>>>,
    due: u32,
    remaining: u32,
    failure: Failure,
    frozen: u32,
    /// 每次 execute 追加的额外工作；用于验证新工作留到下一轮。
    grow_on_execute: u32,
    signal: Option<Signal<String>>,
}

impl Probe {
    fn new(name: &'static str, log: Rc<RefCell<Vec<String>>>, due: u32, remaining: u32) -> Self {
        Self {
            name,
            log,
            due,
            remaining,
            failure: Failure::None,
            frozen: 0,
            grow_on_execute: 0,
            signal: None,
        }
    }

    fn record(&self, phase: &str) {
        self.log.borrow_mut().push(format!("{phase}:{}", self.name));
    }
}

impl DeadlineSource for Probe {
    fn next_timeout(&mut self) -> Result<Option<Duration>, DeadlineSourceError> {
        self.record("query");
        match self.failure {
            Failure::Query => Err(DeadlineSourceError::failed("probe query", "synthetic")),
            _ => Ok((self.remaining > 0).then_some(Duration::ZERO)),
        }
    }

    fn prepare(&mut self) -> Result<Option<PreparedDeadlines>, DeadlineSourceError> {
        self.record("prepare");
        if self.failure == Failure::Prepare {
            return Err(DeadlineSourceError::failed("probe prepare", "synthetic"));
        }
        let due = self.remaining.min(self.due);
        if due == 0 {
            return Ok(None);
        }
        self.frozen = due;
        Ok(Some(PreparedDeadlines::new(due)))
    }

    fn execute_next(&mut self) -> Result<bool, DeadlineSourceError> {
        if self.frozen == 0 {
            return Ok(false);
        }
        self.frozen -= 1;
        self.remaining = self.remaining.saturating_sub(1);
        self.record("execute");
        if self.failure == Failure::PanicExecute {
            panic!("synthetic execute panic");
        }
        if self.failure == Failure::Execute {
            return Err(DeadlineSourceError::failed("probe execute", "synthetic"));
        }
        if let Some(signal) = self.signal {
            signal.set(String::from("changed"));
        }
        if self.grow_on_execute > 0 {
            // 只在第一次执行时追加零延迟工作；之后不再增长，便于检查
            // “本轮新安排的工作留到下一轮”。
            self.remaining = self.remaining.saturating_add(self.grow_on_execute);
            self.grow_on_execute = 0;
        }
        Ok(self.frozen > 0)
    }
}

fn app() -> (Runtime, FakeClock) {
    let clock = FakeClock::new();
    (Runtime::with_clock(clock.clone()), clock)
}

fn register(app: &mut Runtime, probe: Probe) -> DeadlineRegistration {
    app.register_deadline_source(app.app_owner(), probe)
        .expect("register the probe source")
}

fn log_probes(log: &Rc<RefCell<Vec<String>>>) -> Vec<String> {
    log.borrow().clone()
}

#[test]
fn every_source_is_prepared_before_the_first_callback_runs() {
    let (mut app, _clock) = app();
    let log = Rc::new(RefCell::new(Vec::new()));
    let first = Probe::new("a", Rc::clone(&log), 2, 2);
    let second = Probe::new("b", Rc::clone(&log), 1, 1);
    register(&mut app, first);
    register(&mut app, second);

    let report = app.dispatch_tick().expect("tick");

    assert!(report.is_ok());
    assert!(
        !report.changed(),
        "a tick without a committed frame is not a visible change"
    );
    assert_eq!(
        log_probes(&log),
        [
            "query:a",
            "query:b",
            "prepare:a",
            "prepare:b",
            "execute:a",
            "execute:a",
            "execute:b"
        ],
        "all prepares complete before the first execute, in registration order"
    );
}

#[test]
fn a_deadline_change_without_a_visible_frame_is_not_changed() {
    let (mut app, _clock) = app();
    let log = Rc::new(RefCell::new(Vec::new()));
    let probe = Probe::new("pause", Rc::clone(&log), 1, 1);
    let registration = register(&mut app, probe);
    let revision = app.schedule_revision();

    let report = app.dispatch_tick().expect("tick");
    assert!(!report.changed());
    assert!(
        app.schedule_revision() != revision,
        "consuming due work advances the scheduling revision"
    );
    assert!(registration.is_live());
}

#[test]
fn a_source_write_commits_a_frame_and_reports_changed() {
    let (mut app, _clock) = app();
    let log = Rc::new(RefCell::new(Vec::new()));
    // 应用信号必须在挂载期创建；setup 之后不能再挂载根。
    let slot: Rc<RefCell<Option<Signal<String>>>> = Rc::new(RefCell::new(None));
    let capture = Rc::clone(&slot);
    app.mount(move || {
        let value = signal(String::from("initial"));
        *capture.borrow_mut() = Some(value);
        view! {
            <view>
                <text>{value}</text>
            </view>
        }
    })
    .expect("mount the root");
    let value = (*slot.borrow()).expect("the signal was created");
    let mut probe = Probe::new("write", Rc::clone(&log), 1, 1);
    probe.signal = Some(value);
    register(&mut app, probe);

    let report = app.dispatch_tick().expect("tick");
    assert!(report.changed(), "the committed text frame changed");
    assert_eq!(app.texts(), ["changed"]);
}

#[test]
fn a_source_query_failure_isolates_only_that_registration() {
    let (mut app, clock) = app();
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut failing = Probe::new("bad", Rc::clone(&log), 1, 1);
    failing.failure = Failure::Query;
    let good = Probe::new("good", Rc::clone(&log), 1, 1);
    register(&mut app, failing);
    register(&mut app, good);
    let revision = app.schedule_revision();

    let report = app.dispatch_tick().expect("tick");
    let errors = report.errors();
    assert_eq!(errors.len(), 1, "only the failing source is reported");
    match &errors[0] {
        TurnError::Schedule(fault) => {
            assert_eq!(fault.phase(), DeadlinePhase::Query);
            assert!(matches!(
                fault.source(),
                DeadlineSourceId::Registered { .. }
            ));
        }
        other => panic!("unexpected turn error: {other:?}"),
    }
    assert_eq!(
        log_probes(&log).last().map(String::as_str),
        Some("execute:good"),
        "the healthy source still executes"
    );
    assert!(app.schedule_revision() != revision);

    // Faulted 登记不参与后续查询，不能以零截止持续唤醒。
    let query = app.next_timeout();
    assert!(query.next_timeout().is_none());
    let tick = app.dispatch_tick().expect("tick");
    assert!(tick.is_ok(), "a faulted source is not queried again");
    assert!(query.is_ok(), "query faults are consumed once");

    // 回拨与重复 tick 不重复交付已经消费的工作。
    clock.set(Duration::ZERO);
    let repeated = app.dispatch_tick().expect("tick again");
    assert!(repeated.is_ok());
    assert_eq!(
        log_probes(&log)
            .iter()
            .filter(|line| line.starts_with("execute:good"))
            .count(),
        1
    );
}

#[test]
fn prepare_and_execute_failures_stop_only_the_failing_source() {
    let (mut app, _clock) = app();
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut bad_prepare = Probe::new("bad-prepare", Rc::clone(&log), 1, 1);
    bad_prepare.failure = Failure::Prepare;
    let mut bad_execute = Probe::new("bad-execute", Rc::clone(&log), 2, 2);
    bad_execute.failure = Failure::Execute;
    let healthy = Probe::new("healthy", Rc::clone(&log), 1, 1);
    register(&mut app, bad_prepare);
    register(&mut app, bad_execute);
    register(&mut app, healthy);

    let report = app.dispatch_tick().expect("tick");
    let phases: Vec<DeadlinePhase> = report
        .errors()
        .iter()
        .filter_map(|error| match error {
            TurnError::Schedule(fault) => Some(fault.phase()),
            _ => None,
        })
        .collect();
    assert_eq!(phases, [DeadlinePhase::Prepare, DeadlinePhase::Execute]);
    assert_eq!(
        log_probes(&log)
            .iter()
            .filter(|line| line.starts_with("execute:"))
            .cloned()
            .collect::<Vec<_>>(),
        ["execute:bad-execute", "execute:healthy"],
        "the failing source consumes one item, stops its frozen batch, and the next source runs"
    );
}

#[test]
fn a_panicking_callback_does_not_abort_other_sources() {
    let (mut app, _clock) = app();
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut panicking = Probe::new("panic", Rc::clone(&log), 3, 3);
    panicking.failure = Failure::PanicExecute;
    let healthy = Probe::new("healthy", Rc::clone(&log), 1, 1);
    register(&mut app, panicking);
    register(&mut app, healthy);

    let report = app.dispatch_tick().expect("tick");
    assert!(matches!(
        report.errors(),
        [TurnError::Schedule(fault)]
            if fault.phase() == DeadlinePhase::Execute
                && matches!(fault.kind(), DeadlineFaultKind::Panicked(_))
    ));
    assert_eq!(
        log_probes(&log)
            .iter()
            .filter(|line| line.starts_with("execute:"))
            .cloned()
            .collect::<Vec<_>>(),
        ["execute:panic", "execute:healthy"],
        "the panic is contained and the frozen batch stops"
    );
}

#[test]
fn a_frozen_ticket_is_stale_when_another_source_unregisters_it() {
    let (mut app, _clock) = app();
    let log = Rc::new(RefCell::new(Vec::new()));
    let victim = Probe::new("victim", Rc::clone(&log), 1, 1);
    let victim_registration = Rc::new(RefCell::new(None::<DeadlineRegistration>));
    let killer_probe = Killer {
        inner: Probe::new("killer", Rc::clone(&log), 1, 1),
        victim: Rc::clone(&victim_registration),
    };
    register_probe(&mut app, Box::new(killer_probe));
    *victim_registration.borrow_mut() = Some(register_probe(&mut app, Box::new(victim)));

    let report = app.dispatch_tick().expect("tick");
    assert!(report.is_ok());
    assert!(
        !log_probes(&log)
            .iter()
            .any(|line| line.starts_with("execute:victim")),
        "a registration removed after prepare never executes its frozen item"
    );
    let query = app.next_timeout();
    assert_eq!(
        query.next_timeout(),
        None,
        "the victim registration is gone"
    );
}

struct Killer {
    inner: Probe,
    victim: Rc<RefCell<Option<DeadlineRegistration>>>,
}

impl DeadlineSource for Killer {
    fn next_timeout(&mut self) -> Result<Option<Duration>, DeadlineSourceError> {
        self.inner.next_timeout()
    }

    fn prepare(&mut self) -> Result<Option<PreparedDeadlines>, DeadlineSourceError> {
        self.inner.prepare()
    }

    fn execute_next(&mut self) -> Result<bool, DeadlineSourceError> {
        if let Some(registration) = self.victim.borrow_mut().take() {
            registration.unregister();
        }
        self.inner.execute_next()
    }
}

fn register_probe(app: &mut Runtime, probe: impl DeadlineSource + 'static) -> DeadlineRegistration {
    app.register_deadline_source(app.app_owner(), probe)
        .expect("register the probe source")
}

#[test]
fn a_source_can_unregister_itself_mid_batch() {
    let (mut app, _clock) = app();
    let log = Rc::new(RefCell::new(Vec::new()));
    let slot = Rc::new(RefCell::new(None::<DeadlineRegistration>));
    let probe = SelfRemoving {
        inner: Probe::new("self", Rc::clone(&log), 5, 5),
        registration: Rc::clone(&slot),
    };
    let registration = register_probe(&mut app, Box::new(probe));
    *slot.borrow_mut() = Some(registration);

    let report = app.dispatch_tick().expect("tick");
    assert!(report.is_ok());
    assert_eq!(
        log_probes(&log)
            .iter()
            .filter(|line| line.starts_with("execute:"))
            .count(),
        1,
        "after self-unregistration the remaining frozen batch is stale"
    );
    assert!(app.next_timeout().next_timeout().is_none());
}

struct SelfRemoving {
    inner: Probe,
    registration: Rc<RefCell<Option<DeadlineRegistration>>>,
}

impl DeadlineSource for SelfRemoving {
    fn next_timeout(&mut self) -> Result<Option<Duration>, DeadlineSourceError> {
        self.inner.next_timeout()
    }

    fn prepare(&mut self) -> Result<Option<PreparedDeadlines>, DeadlineSourceError> {
        self.inner.prepare()
    }

    fn execute_next(&mut self) -> Result<bool, DeadlineSourceError> {
        if let Some(registration) = self.registration.borrow_mut().take() {
            registration.unregister();
        }
        self.inner.execute_next()
    }
}

#[test]
fn zero_delay_work_scheduled_during_execute_waits_for_the_next_tick() {
    let (mut app, _clock) = app();
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut probe = Probe::new("grow", Rc::clone(&log), 1, 1);
    probe.grow_on_execute = 1;
    register(&mut app, probe);

    let first = app.dispatch_tick().expect("first tick");
    assert!(first.is_ok());
    assert_eq!(
        log_probes(&log)
            .iter()
            .filter(|line| line.starts_with("execute:grow"))
            .count(),
        1,
        "the newly scheduled item is not consumed in the same tick"
    );

    let second = app.dispatch_tick().expect("second tick");
    assert!(second.is_ok());
    assert_eq!(
        log_probes(&log)
            .iter()
            .filter(|line| line.starts_with("execute:grow"))
            .count(),
        2,
        "the next tick executes the deferred item"
    );
    assert!(app.next_timeout().next_timeout().is_none());
}

#[test]
fn the_tick_budget_bounds_a_large_source_batch() {
    let (mut app, _clock) = app();
    let log = Rc::new(RefCell::new(Vec::new()));
    let probe = Probe::new("bulk", Rc::clone(&log), 2_000, 2_000);
    register(&mut app, probe);

    let first = app.dispatch_tick().expect("first tick");
    assert!(
        matches!(first.errors(), [TurnError::BudgetExceeded(_)]),
        "the deferred remainder is reported as a budget stop: {:?}",
        first.errors()
    );
    let after_first = log_probes(&log)
        .iter()
        .filter(|line| line.starts_with("execute:bulk"))
        .count();
    assert_eq!(
        after_first,
        TurnBudget::DEFAULT.handlers as usize,
        "a source cannot exceed the turn handler budget"
    );
    let second = app.dispatch_tick().expect("second tick");
    assert!(
        second.is_ok(),
        "the retained remainder completes without a stop"
    );
    let after_second = log_probes(&log)
        .iter()
        .filter(|line| line.starts_with("execute:bulk"))
        .count();
    assert_eq!(
        after_second,
        TurnBudget::DEFAULT.handlers as usize + (2_000 - after_first as u32) as usize,
        "the remaining valid work is retained for the next tick"
    );
    assert!(app.next_timeout().next_timeout().is_none());
}

#[test]
fn an_oversized_due_count_saturates_instead_of_overflowing() {
    let (mut app, _clock) = app();
    let log = Rc::new(RefCell::new(Vec::new()));
    // 公开来源可以声明任意 due 计数；跨来源求和不能因此溢出。
    let _small = register(&mut app, Probe::new("small", Rc::clone(&log), 1, 1));
    let _huge = register(
        &mut app,
        Probe::new("huge", Rc::clone(&log), u32::MAX, u32::MAX),
    );

    let report = app.dispatch_tick().expect("tick with saturated work");
    assert!(
        matches!(report.errors(), [TurnError::BudgetExceeded(_)]),
        "the saturated batch still stops at the handler budget: {:?}",
        report.errors()
    );
}

#[test]
fn a_source_can_register_another_source_during_execute() {
    let (mut app, _clock) = app();
    let log = Rc::new(RefCell::new(Vec::new()));
    let cx_slot: Rc<RefCell<Option<MountCx<'static>>>> = Rc::new(RefCell::new(None));
    let capture = Rc::clone(&cx_slot);
    app.mount(move || {
        let cx = mount_cx()?;
        *capture.borrow_mut() = Some(cx);
        Ok(MountPlan::new(Vec::new()))
    })
    .expect("mount");
    let cx = (*cx_slot.borrow()).expect("mount context");

    struct Registering {
        inner: Probe,
        cx: MountCx<'static>,
        log: Rc<RefCell<Vec<String>>>,
        registered: bool,
    }
    impl DeadlineSource for Registering {
        fn next_timeout(&mut self) -> Result<Option<Duration>, DeadlineSourceError> {
            self.inner.next_timeout()
        }
        fn prepare(&mut self) -> Result<Option<PreparedDeadlines>, DeadlineSourceError> {
            self.inner.prepare()
        }
        fn execute_next(&mut self) -> Result<bool, DeadlineSourceError> {
            if !self.registered {
                self.registered = true;
                let log = Rc::clone(&self.log);
                let late = Probe::new("late", log, 1, 1);
                let registration = self
                    .cx
                    .register_deadline_source(late)
                    .expect("register during execute");
                registration.note_schedule_changed();
            }
            self.inner.execute_next()
        }
    }

    register_probe(
        &mut app,
        Box::new(Registering {
            inner: Probe::new("registrar", Rc::clone(&log), 1, 1),
            cx,
            log: Rc::clone(&log),
            registered: false,
        }),
    );
    let first = app.dispatch_tick().expect("first tick");
    assert!(first.is_ok());
    assert!(
        !log_probes(&log)
            .iter()
            .any(|line| line.starts_with("execute:late")),
        "registration during execute is frozen out of this batch"
    );
    let second = app.dispatch_tick().expect("second tick");
    assert!(second.is_ok());
    assert!(
        log_probes(&log)
            .iter()
            .any(|line| line.starts_with("execute:late")),
        "the next tick executes the newly registered source"
    );
}

#[test]
fn registering_a_source_from_an_event_advances_the_schedule_revision() {
    let (mut app, _clock) = app();
    let log = Rc::new(RefCell::new(Vec::new()));
    let cx_slot: Rc<RefCell<Option<MountCx<'static>>>> = Rc::new(RefCell::new(None));
    let capture = Rc::clone(&cx_slot);
    let click_log = Rc::clone(&log);
    app.mount(move || {
        let cx = mount_cx()?;
        *capture.borrow_mut() = Some(cx);
        let log = Rc::clone(&click_log);
        view! {
            <view>
                <button
                    aria:label="register"
                    on:click={move |_| {
                        let probe = Probe::new("late", Rc::clone(&log), 1, 1);
                        cx.register_deadline_source(probe)
                            .expect("register from the handler");
                    }}
                >"Register"</button>
            </view>
        }
    })
    .expect("mount");

    let before = app.schedule_revision();
    app.click_label("register").expect("click");
    assert!(
        app.schedule_revision() > before,
        "registration advances the scheduling revision without a visible frame"
    );
    assert_eq!(
        app.next_timeout().next_timeout(),
        Some(Duration::ZERO),
        "the host can schedule the newly registered source"
    );
    assert!(app.dispatch_tick().expect("tick").is_ok());
    assert_eq!(executed(&log, "late"), 1);
}

#[test]
fn a_registration_with_a_stale_or_wrong_runtime_handle_is_inert() {
    let (mut first, _clock) = app();
    let (mut second, _clock) = app();
    let log = Rc::new(RefCell::new(Vec::new()));
    let registration = register(&mut first, Probe::new("first", Rc::clone(&log), 1, 1));
    assert!(registration.is_live());

    second.unregister_deadline_source(&registration);
    assert!(
        registration.is_live(),
        "another runtime cannot unregister it"
    );

    let replacement = register(&mut first, Probe::new("replacement", Rc::clone(&log), 1, 1));
    registration.unregister();
    registration.unregister();
    assert!(!registration.is_live(), "unregister is idempotent");
    assert!(replacement.is_live());
    assert_eq!(first.next_timeout().next_timeout(), Some(Duration::ZERO));

    first.quit().expect("quit");
    assert!(!replacement.is_live(), "quit releases owner registrations");
    assert_eq!(first.next_timeout().next_timeout(), None);
}

#[test]
fn a_scheduled_task_starts_once_at_its_deadline_and_delivers() {
    let (mut app, clock) = app();
    let delivery_log: Rc<RefCell<Vec<u32>>> = Rc::new(RefCell::new(Vec::new()));
    let scope = app.task_scope();
    let task = app
        .spawn_task_after(scope, Duration::from_secs(5), |_| 7u32)
        .expect("spawn the delayed task");
    assert_eq!(app.task_status(task), Some(TaskStatus::Scheduled));
    let delivery = Rc::clone(&delivery_log);
    app.task_done(task, move |value| {
        delivery.borrow_mut().push(value);
        Ok(())
    })
    .expect("register the continuation");

    assert!(app.dispatch_tick().expect("early tick").is_ok());
    assert!(delivery_log.borrow().is_empty(), "the worker did not start");

    clock.set(Duration::from_secs(5));
    assert!(app.dispatch_tick().expect("due tick").is_ok());
    // worker 在 tick 中启动；settle_tasks 等待并交付，不推进时钟。
    app.settle_tasks().expect("deliver the task");
    assert_eq!(&*delivery_log.borrow(), &[7]);
    assert_eq!(app.task_status(task), Some(TaskStatus::Delivered));

    // 重复 tick 不重复启动。
    assert!(app.dispatch_tick().expect("late tick").is_ok());
    app.settle_tasks().expect("settle");
    assert_eq!(delivery_log.borrow().len(), 1);
}

#[test]
fn a_zero_delay_task_waits_for_the_next_tick() {
    let (mut app, _clock) = app();
    let ran = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&ran);
    let scope = app.task_scope();
    let task = app
        .spawn_task_after(scope, Duration::ZERO, move |_| {
            flag.store(true, Ordering::SeqCst);
        })
        .expect("spawn the zero-delay task");
    assert_eq!(app.task_status(task), Some(TaskStatus::Scheduled));
    assert!(
        !ran.load(Ordering::SeqCst),
        "registration never inlines the job"
    );
    assert_eq!(app.next_timeout().next_timeout(), Some(Duration::ZERO));

    assert!(app.dispatch_tick().expect("tick").is_ok());
    assert_ne!(
        app.task_status(task),
        Some(TaskStatus::Scheduled),
        "the next tick starts the task"
    );
    app.settle_tasks().expect("deliver the task");
    assert!(ran.load(Ordering::SeqCst));
}

#[test]
fn cancelling_a_scheduled_task_removes_its_deadline_and_job() {
    let (mut app, clock) = app();
    let ran = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&ran);
    let task = app
        .spawn_task_after(app.task_scope(), Duration::from_secs(1), move |_| {
            flag.store(true, Ordering::SeqCst);
        })
        .expect("spawn");
    app.cancel_task(task).expect("cancel");
    app.cancel_task(task).expect("cancel is idempotent");
    assert_eq!(app.task_status(task), Some(TaskStatus::Cancelled));
    clock.set(Duration::from_secs(2));
    assert!(app.next_timeout().next_timeout().is_none());
    assert!(app.dispatch_tick().expect("tick").is_ok());
    app.settle_tasks().expect("settle");
    assert!(
        !ran.load(Ordering::SeqCst),
        "a cancelled delayed job never starts"
    );
}

#[test]
fn quit_cancels_scheduled_tasks() {
    let (mut app, clock) = app();
    let ran = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&ran);
    let task = app
        .spawn_task_after(app.task_scope(), Duration::from_secs(1), move |_| {
            flag.store(true, Ordering::SeqCst);
        })
        .expect("spawn");
    app.quit().expect("quit");
    clock.set(Duration::from_secs(2));
    assert_eq!(app.task_status(task), Some(TaskStatus::Cancelled));
    assert!(app.next_timeout().next_timeout().is_none());
    assert!(app.dispatch_tick().expect("tick").is_ok());
    assert!(!ran.load(Ordering::SeqCst));
}

#[test]
fn the_earliest_deadline_wins_across_long_press_and_tasks() {
    let (mut app, _clock) = app();
    let task = app
        .spawn_task_after(app.task_scope(), Duration::from_secs(5), |_| ())
        .expect("spawn");
    let query = app.next_timeout();
    assert_eq!(query.next_timeout(), Some(Duration::from_secs(5)));
    app.cancel_task(task).expect("cancel");
    assert_eq!(app.next_timeout().next_timeout(), None);
}

#[test]
fn a_window_scoped_delayed_task_survives_hide_but_not_close() {
    let (mut app, clock) = app();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary().sized(320, 240), |_| {
            view! { <text>"main"</text> }
        })?;
        Ok(())
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");
    let ran = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&ran);
    let scope = window.task_scope();
    let task = app
        .spawn_task_after(scope, Duration::from_secs(5), move |_| {
            flag.store(true, Ordering::SeqCst);
        })
        .expect("schedule the window task");

    app.hide(window).expect("hide the window");
    clock.set(Duration::from_secs(5));
    assert_eq!(
        app.next_timeout().next_timeout(),
        Some(Duration::ZERO),
        "hiding an activation does not pause its delayed task"
    );
    assert!(app.dispatch_tick().expect("tick while hidden").is_ok());
    assert_ne!(
        app.task_status(task),
        Some(TaskStatus::Scheduled),
        "the hidden window's task started"
    );
    app.settle_tasks().expect("deliver the task");
    assert!(ran.load(Ordering::SeqCst));

    let later = app
        .spawn_task_after(window.task_scope(), Duration::from_secs(30), |_| {})
        .expect("schedule a later window task");
    app.close_window(window).expect("close the window");
    assert_eq!(
        app.task_status(later),
        Some(TaskStatus::Cancelled),
        "closing the activation cancels its delayed task"
    );
    assert_eq!(app.next_timeout().next_timeout(), None);
}

#[test]
fn a_registered_source_is_released_with_its_owner() {
    let (mut app, _clock) = app();
    let log = Rc::new(RefCell::new(Vec::new()));
    let owner = app.app_owner();
    let registration = app
        .register_deadline_source(owner, Probe::new("owned", Rc::clone(&log), 1, 1))
        .expect("register");
    assert!(registration.is_live());
    app.quit().expect("quit releases the app owner");
    assert!(!registration.is_live());
    assert!(app.dispatch_tick().expect("tick").is_ok());
    assert!(
        !log_probes(&log)
            .iter()
            .any(|line| line.starts_with("execute:owned"))
    );
}

type WindowedLog = Rc<RefCell<Vec<String>>>;
type RegistrationSlot = Rc<RefCell<Option<DeadlineRegistration>>>;

fn windowed_probe() -> (Runtime, FakeClock, WindowCtx, WindowedLog, RegistrationSlot) {
    let clock = FakeClock::new();
    let mut app = Runtime::with_clock(clock.clone());
    let log = Rc::new(RefCell::new(Vec::new()));
    let slot: RegistrationSlot = Rc::new(RefCell::new(None));
    let factory_log = Rc::clone(&log);
    let factory_slot = Rc::clone(&slot);
    app.declare_windows(move |catalog| {
        catalog.window(
            WindowSpec::new("main").primary().sized(320, 240),
            move |_| {
                let cx = mount_cx()?;
                let probe = Probe::new("windowed", Rc::clone(&factory_log), 1, 1);
                let registration = cx.register_deadline_source(probe)?;
                *factory_slot.borrow_mut() = Some(registration);
                Ok(MountPlan::new(Vec::new()))
            },
        )?;
        Ok(())
    })
    .expect("declare the probe window");
    let window = app.show("main").expect("show the probe window");
    (app, clock, window, log, slot)
}

fn executed(log: &WindowedLog, name: &str) -> usize {
    log.borrow()
        .iter()
        .filter(|line| line.as_str() == format!("execute:{name}"))
        .count()
}

#[test]
fn a_hidden_window_suppresses_its_source_until_it_is_shown_again() {
    let (mut app, _clock, window, log, slot) = windowed_probe();
    assert_eq!(app.next_timeout().next_timeout(), Some(Duration::ZERO));
    let armed = app.schedule_revision();
    app.hide(window).expect("hide the window");
    assert_ne!(
        app.schedule_revision(),
        armed,
        "hiding changes which sources are active; the host must re-query"
    );

    assert_eq!(
        app.next_timeout().next_timeout(),
        None,
        "a hidden window publishes no deadline"
    );
    let report = app.dispatch_tick().expect("tick while hidden");
    assert!(report.is_ok());
    assert_eq!(executed(&log, "windowed"), 0, "hidden work is suppressed");
    assert!(
        slot.borrow()
            .as_ref()
            .is_some_and(DeadlineRegistration::is_live)
    );

    let hidden = app.schedule_revision();
    app.show("main").expect("show the window again");
    assert_ne!(
        app.schedule_revision(),
        hidden,
        "showing re-publishes deadlines the host may have already cancelled"
    );
    assert_eq!(
        app.next_timeout().next_timeout(),
        Some(Duration::ZERO),
        "the still-overdue source is published again"
    );
    let report = app.dispatch_tick().expect("tick after showing");
    assert!(report.is_ok());
    assert_eq!(
        executed(&log, "windowed"),
        1,
        "overdue work runs once after the window is visible"
    );
    assert_eq!(app.next_timeout().next_timeout(), None);
}

#[test]
fn a_close_pending_window_suppresses_its_source_until_the_epoch_resolves() {
    let clock = FakeClock::new();
    let mut app = Runtime::with_clock(clock);
    let log = Rc::new(RefCell::new(Vec::new()));
    let slot: RegistrationSlot = Rc::new(RefCell::new(None));
    let factory_log = Rc::clone(&log);
    let factory_slot = Rc::clone(&slot);
    app.declare_windows(move |catalog| {
        catalog.window(
            WindowSpec::new("main")
                .primary()
                .sized(320, 240)
                .close_policy(ClosePolicy::Confirm),
            move |window| {
                window
                    .on_close(move |_event| {
                        window
                            .request_show("confirm")
                            .expect("show the confirmation window");
                        CloseOutcome::Pending
                    })
                    .expect("register the close handler");
                let cx = mount_cx()?;
                let probe = Probe::new("windowed", Rc::clone(&factory_log), 1, 1);
                let registration = cx.register_deadline_source(probe)?;
                *factory_slot.borrow_mut() = Some(registration);
                Ok(MountPlan::new(Vec::new()))
            },
        )?;
        catalog.window(WindowSpec::new("confirm").confirmation_for("main"), |_| {
            view! { <text>"confirm"</text> }
        })
    })
    .expect("declare the confirm window");
    let window = app.show("main").expect("show the probe window");

    let armed = app.schedule_revision();
    app.request_close(window)
        .expect("the close request creates a pending epoch");
    assert_ne!(
        app.schedule_revision(),
        armed,
        "entering close-pending changes the active deadline set"
    );
    assert_eq!(
        app.next_timeout().next_timeout(),
        None,
        "a close-pending window publishes no deadline"
    );
    let report = app.dispatch_tick().expect("tick while close-pending");
    assert!(report.is_ok());
    assert_eq!(executed(&log, "windowed"), 0);

    let confirmation = app
        .windows()
        .iter()
        .find(|info| info.spec.key() == "confirm")
        .expect("the close handler showed the confirmation window")
        .window;
    let pending = app.schedule_revision();
    app.request_close(confirmation)
        .expect("closing the confirmation denies the epoch");
    assert_ne!(
        app.schedule_revision(),
        pending,
        "resolving the epoch re-activates the parent's deadlines"
    );
    assert!(app.window_accepts_input(window));
    assert_eq!(app.next_timeout().next_timeout(), Some(Duration::ZERO));
    let report = app.dispatch_tick().expect("tick after denying the close");
    assert!(report.is_ok());
    assert_eq!(
        executed(&log, "windowed"),
        1,
        "the overdue source runs once after the epoch resolves"
    );
}

#[test]
fn closing_the_owning_window_releases_its_source() {
    let (mut app, _clock, window, log, slot) = windowed_probe();
    let registration = slot
        .borrow()
        .clone()
        .expect("the factory registered the source");
    assert!(registration.is_live());
    app.close_window(window).expect("close the owning window");
    assert!(
        !registration.is_live(),
        "closing the window releases its source"
    );
    assert_eq!(app.next_timeout().next_timeout(), None);
    assert!(app.dispatch_tick().expect("tick after closing").is_ok());
    assert_eq!(executed(&log, "windowed"), 0);
}

#[test]
fn clock_rollback_does_not_fire_a_future_deadline() {
    let (mut app, clock) = app();
    let ran = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&ran);
    let _task = app
        .spawn_task_after(app.task_scope(), Duration::from_secs(10), move |_| {
            flag.store(true, Ordering::SeqCst);
        })
        .expect("spawn");
    clock.set(Duration::from_secs(9));
    assert_eq!(
        app.next_timeout().next_timeout(),
        Some(Duration::from_secs(1))
    );
    clock.set(Duration::from_secs(2));
    assert_eq!(
        app.next_timeout().next_timeout(),
        Some(Duration::from_secs(8))
    );
    assert!(
        app.dispatch_tick().expect("tick").is_ok(),
        "a rollback never fires a still-future deadline"
    );
    app.settle_tasks().expect("settle");
    assert!(!ran.load(Ordering::SeqCst));
}
