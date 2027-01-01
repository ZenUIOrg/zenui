#![allow(unused_braces)]

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::rc::Rc;

use zenui_macro::{component, view};
use zenui_runtime::prelude::*;

fn panic_message(error: MountError) -> String {
    match error {
        MountError::Panic(panic) | MountError::FactoryPanicked(panic) => panic.message().to_owned(),
        other => panic!("expected a contained panic, got {other:?}"),
    }
}

fn report_panic_message(report: &TurnReport) -> String {
    match report.errors() {
        [TurnError::FactoryPanicked(panic) | TurnError::HandlerPanicked(panic)] => {
            panic.message().to_owned()
        }
        other => panic!("expected a contained panic, got {other:?}"),
    }
}

/// 析构即 panic 的 panic payload。
///
/// payload 的 `Drop` 是用户代码；它若能从收敛边界逃逸，运行时的阶段与 turn
/// 归属就再也回不到可用状态。这里的类型只通过 `panic_any` 进入用户处理器。
struct PanickingPayload(&'static str);

impl Drop for PanickingPayload {
    fn drop(&mut self) {
        panic!("{}", self.0);
    }
}

/// 断言公开入口没有 unwind 逃逸，并让失败证据保持可读。
///
/// 逃逸的 payload 若在这里再析构一次，会在断言展开期间触发第二个 panic，
/// 把测试进程直接 abort；先遗忘它，失败才表现为一条稳定的断言消息。
fn contained<T>(what: &str, result: std::thread::Result<T>) -> T {
    match result {
        Ok(value) => value,
        Err(payload) => {
            std::mem::forget(payload);
            panic!("{what}");
        }
    }
}

#[test]
fn a_panicking_click_handler_leaves_the_event_slot_reusable() {
    #[component]
    fn Targets(armed: Rc<Cell<bool>>, clicks: Rc<Cell<u32>>) -> MountResult<MountPlan> {
        let click_armed = armed.clone();
        let click_count = clicks.clone();
        let other_count = clicks.clone();
        view! {
            <view>
                <button on:click={move || {
                    click_count.set(click_count.get() + 1);
                    if click_armed.replace(false) {
                        panic!("click boom");
                    }
                }}>"Target"</button>
                <button on:click={move || other_count.set(other_count.get() + 10)}>"Other"</button>
            </view>
        }
    }

    let armed = Rc::new(Cell::new(true));
    let clicks = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let armed = armed.clone();
        let clicks = clicks.clone();
        move || view! { <Targets armed={armed} clicks={clicks} /> }
    })
    .expect("mount");

    let report = app
        .click_text("Target")
        .expect("the click turn contains the handler panic");
    assert!(
        matches!(
            report.errors(),
            [TurnError::HandlerPanicked(panic)] if panic.message() == "click boom"
        ),
        "the handler panic is reported in the turn"
    );
    assert_eq!(clicks.get(), 1, "writes before the panic are preserved");

    app.click_text("Target")
        .expect("the event slot is reusable after a panic");
    assert_eq!(clicks.get(), 2);
    app.click_text("Other")
        .expect("other event slots still work");
    assert_eq!(clicks.get(), 12);
}

#[test]
fn a_panicking_memo_keeps_its_last_value_until_a_dependency_changes() {
    #[component]
    fn Derived(armed: Rc<Cell<bool>>) -> MountResult<MountPlan> {
        let source = signal(1_u32);
        let shown = signal(String::from("clean"));
        let compute_armed = armed.clone();
        let derived = memo(move || {
            let value = source.get();
            if compute_armed.get() {
                panic!("memo boom");
            }
            format!("value={value}")
        });
        let break_armed = armed.clone();
        let heal_armed = armed.clone();
        view! {
            <view>
                <text>{derived}</text>
                <button on:click={move || {
                    break_armed.set(true);
                    source.set(source.get() + 1);
                }}>"Break"</button>
                <button on:click={move || {
                    heal_armed.set(false);
                    source.set(source.get() + 1);
                }}>"Heal"</button>
                <button on:click={move || {
                    shown.set(match derived.last_panic() {
                        Some(panic) => panic.message().to_owned(),
                        None => String::from("clean"),
                    });
                }}>"Probe"</button>
                <text>{shown}</text>
            </view>
        }
    }

    let armed = Rc::new(Cell::new(false));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let armed = armed.clone();
        move || view! { <Derived armed={armed} /> }
    })
    .expect("mount");
    assert!(app.texts().iter().any(|text| text == "value=1"));

    let turn = app
        .click_text("Break")
        .expect("the poisoned memo is not fatal");
    assert!(
        turn.errors()
            .iter()
            .any(|error| matches!(error, TurnError::FieldFault(ReadFault::ComputedPanicked))),
        "the turn reports the poisoned binding as a typed fault: {:?}",
        turn.errors()
    );
    assert!(
        app.texts().iter().any(|text| text == "value=1"),
        "the last committed value stays visible"
    );
    let report = app.refresh().expect("refresh reports the poison fault");
    assert!(
        report.is_ok(),
        "a typed binding fault is not a failed tree: {:?}",
        report.errors()
    );
    assert!(
        report.faults().contains(&ReadFault::ComputedPanicked),
        "a poisoned memo with a last value is still a typed binding fault: {:?}",
        report.faults()
    );

    app.click_text("Probe").expect("probe");
    assert!(
        app.texts().iter().any(|text| text == "memo boom"),
        "the poison is exposed as a typed diagnostic"
    );

    app.click_text("Heal")
        .expect("dependency change heals the memo");
    assert!(
        app.texts().iter().any(|text| text == "value=3"),
        "a dependency change recomputes the poisoned memo"
    );
    app.click_text("Probe").expect("probe after recovery");
    assert!(app.texts().iter().any(|text| text == "clean"));
}

#[test]
fn a_panicking_show_factory_keeps_the_old_branch_and_releases_the_owner() {
    #[component]
    fn ShowHost(when: Memo<bool>, then: ChildrenFactory) -> MountResult<MountPlan> {
        Ok(MountPlan::new(vec![zenui_runtime::view::show(
            when, then, None,
        )]))
    }

    #[component]
    fn Switch(armed: Rc<Cell<bool>>) -> MountResult<MountPlan> {
        let expanded = signal(false);
        let when = memo(move || expanded.get());
        let then: ChildrenFactory = ChildrenFactory::from({
            let factory_armed = armed.clone();
            move || {
                if factory_armed.get() {
                    let _probe = signal(1);
                    panic!("show factory boom");
                }
                view! { <text>"open"</text> }
            }
        });
        view! {
            <view>
                <ShowHost when={when} then={then} />
                <button on:click={move || expanded.set(!expanded.get())}>"Toggle"</button>
                <button on:click={move || armed.set(false)}>"Disarm"</button>
            </view>
        }
    }

    let armed = Rc::new(Cell::new(true));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let armed = armed.clone();
        move || view! { <Switch armed={armed} /> }
    })
    .expect("mount");
    let signals = app.live_signals();
    assert!(!app.texts().iter().any(|text| text == "open"));

    let report = app
        .click_text("Toggle")
        .expect("the show factory panic is contained");
    assert_eq!(report_panic_message(&report), "show factory boom");
    assert!(
        !app.texts().iter().any(|text| text == "open"),
        "the old branch stays mounted"
    );
    assert_eq!(
        app.live_signals(),
        signals,
        "the proposed branch owner released its resources"
    );

    app.click_text("Disarm").expect("the runtime stays usable");
    app.click_text("Toggle").expect("toggle back");
    app.click_text("Toggle")
        .expect("the disarmed factory mounts");
    assert!(app.texts().iter().any(|text| text == "open"));
}

#[test]
fn a_panicking_for_factory_keeps_old_rows_and_releases_the_proposed_owner() {
    #[component]
    fn Rows(armed: Rc<Cell<bool>>) -> MountResult<MountPlan> {
        use crate::todo::{TodoFilter, TodoRow, TodoStore};
        let store = TodoStore::new();
        let rows = {
            let store = store.clone();
            memo(move || store.rows(TodoFilter::All))
        };
        let item_armed = armed.clone();
        let seed_store = store.clone();
        view! {
            <view>
                <button on:click={move || {
                    let _ = seed_store.insert("A");
                }}>"Seed"</button>
                <button on:click={move || armed.set(false)}>"Disarm"</button>
                <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                    {move |row: RowView<TodoRow>| {
                        if item_armed.get() {
                            let _probe = signal(1);
                            panic!("for factory boom");
                        }
                        view! { <text>{once(format!("row {}", row.key().raw()))}</text> }
                    }}
                </For>
            </view>
        }
    }

    let armed = Rc::new(Cell::new(true));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let armed = armed.clone();
        move || view! { <Rows armed={armed} /> }
    })
    .expect("mount");
    let signals = app.live_signals();

    let report = app
        .click_text("Seed")
        .expect("the item factory panic is contained");
    assert_eq!(report_panic_message(&report), "for factory boom");
    assert!(app.for_items().is_empty(), "no partial row was mounted");
    assert_eq!(
        app.live_signals(),
        signals,
        "the proposed row owner released its resources"
    );

    app.click_text("Disarm")
        .expect("the runtime stays usable after the panic");
    assert_eq!(
        app.for_items().len(),
        1,
        "the next refresh mounts the pending row"
    );
}

#[test]
fn a_panicking_component_setup_releases_resources_and_mount_can_retry() {
    #[component]
    fn Bomb() -> MountResult<MountPlan> {
        let _probe = signal(1);
        panic!("component setup boom");
    }

    #[component]
    fn Calm() -> MountResult<MountPlan> {
        view! { <text>"calm"</text> }
    }

    let mut app = Runtime::with_clock(FakeClock::new());
    assert_eq!(
        panic_message(
            app.mount(|| view! { <Bomb /> })
                .expect_err("component setup panic is contained")
        ),
        "component setup boom"
    );
    assert_eq!(
        app.live_signals(),
        0,
        "the failed setup released its signal"
    );

    app.mount(|| view! { <Calm /> })
        .expect("the runtime can mount after a failed setup");
    assert!(app.texts().iter().any(|text| text == "calm"));
}

#[test]
fn a_memo_cycle_becomes_a_graph_cycle_binding_fault() {
    #[component]
    fn Cycle() -> MountResult<MountPlan> {
        let a_slot: Rc<RefCell<Option<Memo<String>>>> = Rc::new(RefCell::new(None));
        let b_slot: Rc<RefCell<Option<Memo<String>>>> = Rc::new(RefCell::new(None));
        let a = {
            let b_slot = b_slot.clone();
            memo(move || b_slot.borrow().expect("b").get())
        };
        let b = {
            let a_slot = a_slot.clone();
            memo(move || a_slot.borrow().expect("a").get())
        };
        *a_slot.borrow_mut() = Some(a);
        *b_slot.borrow_mut() = Some(b);
        view! { <text>{a}</text> }
    }

    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <Cycle /> }).expect("mount");
    let report = app.refresh().expect("the cycle is a binding fault");
    assert!(
        report.is_ok(),
        "a typed binding fault is not a failed tree: {:?}",
        report.errors()
    );
    assert!(
        report.faults().contains(&ReadFault::GraphCycle),
        "the cycle is reported as GraphCycle, not a panic: {:?}",
        report.faults()
    );
    assert!(
        app.texts().iter().all(|text| !text.contains("cycle")),
        "no poisoned content is rendered"
    );
}

#[test]
fn a_virgin_memo_panic_becomes_a_binding_fault_instead_of_a_mount_panic() {
    #[component]
    fn ShowHost(when: Memo<bool>, then: ChildrenFactory) -> MountResult<MountPlan> {
        Ok(MountPlan::new(vec![zenui_runtime::view::show(
            when, then, None,
        )]))
    }

    #[component]
    fn Host() -> MountResult<MountPlan> {
        let expanded = signal(false);
        let when = memo(move || expanded.get());
        let failing: Memo<String> = memo(|| panic!("virgin memo boom"));
        let then = ChildrenFactory::from(move || view! { <text>{failing}</text> });
        view! {
            <view>
                <ShowHost when={when} then={then} />
                <button on:click={move || expanded.set(!expanded.get())}>"Toggle"</button>
            </view>
        }
    }

    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <Host /> }).expect("mount");

    app.click_text("Toggle")
        .expect("the memo fault stays inside the binding");
    let report = app.refresh().expect("refresh reports the fault");
    assert!(
        report.is_ok(),
        "a typed binding fault is not a failed tree: {:?}",
        report.errors()
    );
    assert!(
        report.faults().contains(&ReadFault::ComputedPanicked),
        "the poisoned virgin memo is a typed binding fault: {:?}",
        report.faults()
    );
    assert!(
        app.texts()
            .iter()
            .all(|text| !text.contains("virgin memo boom")),
        "the poison message is not rendered as content"
    );
    app.click_text("Toggle")
        .expect("the runtime stays usable after the memo fault");
}

#[test]
fn a_panicking_window_factory_is_typed_and_the_activation_can_retry() {
    let armed = Rc::new(Cell::new(true));
    let mut app = Runtime::with_clock(FakeClock::new());
    {
        let armed = armed.clone();
        app.declare_windows(move |catalog| {
            catalog.window(WindowSpec::new("main").primary(), move |_| {
                if armed.get() {
                    let _probe = signal(1);
                    panic!("window factory boom");
                }
                view! { <text>"main"</text> }
            })?;
            Ok(())
        })
        .expect("declare the window");
    }

    let error = app
        .show("main")
        .expect_err("the factory panic is contained");
    match error {
        WindowError::Mount(MountError::Panic(panic)) => {
            assert_eq!(panic.message(), "window factory boom");
        }
        other => panic!("expected a contained window panic, got {other:?}"),
    }
    assert_eq!(
        app.live_signals(),
        0,
        "the aborted activation released its factory resources"
    );

    armed.set(false);
    app.show("main")
        .expect("the next activation retries the factory");
    assert!(app.texts().iter().any(|text| text == "main"));
}

#[test]
fn a_panicking_input_payload_drop_is_contained_and_the_runtime_stays_usable() {
    let armed = Rc::new(Cell::new(true));
    let inputs = Rc::new(Cell::new(0_u32));
    let mut app = Runtime::with_clock(FakeClock::new());
    {
        let armed = Rc::clone(&armed);
        let inputs = Rc::clone(&inputs);
        app.mount(move || {
            view! {
                <view>
                    <text-input
                        aria:label="note"
                        on:input={move |_value: String| {
                            inputs.set(inputs.get() + 1);
                            if armed.replace(false) {
                                std::panic::panic_any(PanickingPayload(
                                    "input payload drop boom",
                                ));
                            }
                        }}
                    />
                    <button aria:label="probe" on:click={|| {}}>"Probe"</button>
                </view>
            }
        })
        .expect("mount");
    }

    let report = contained(
        "the input handler payload drop escaped containment",
        catch_unwind(AssertUnwindSafe(|| app.input("note", "boom"))),
    )
    .expect("the handler panic is contained in the report");
    assert_eq!(report_panic_message(&report), "non-string panic payload");
    assert_eq!(inputs.get(), 1, "the handler ran once before panicking");

    // 事件槽与阶段都回到了可用状态：同一条 input 再次派发并重新运行
    // handler，而不是 `input target not found` 或重入 turn 错误。
    let report = app
        .input("note", "after")
        .expect("the event slot is reusable after the payload drop panic");
    assert!(
        report.errors().is_empty(),
        "the second turn is clean: {:?}",
        report.errors()
    );
    assert_eq!(inputs.get(), 2);
    app.click_label("probe")
        .expect("a direct primitive runs outside the Event phase");
}

#[test]
fn a_panicking_change_payload_drop_is_contained_and_the_runtime_stays_usable() {
    let armed = Rc::new(Cell::new(true));
    let changes = Rc::new(Cell::new(0_u32));
    let mut app = Runtime::with_clock(FakeClock::new());
    {
        let armed = Rc::clone(&armed);
        let changes = Rc::clone(&changes);
        app.mount(move || {
            view! {
                <view>
                    <checkbox
                        aria:label="done"
                        on:change={move |_next: bool| {
                            changes.set(changes.get() + 1);
                            if armed.replace(false) {
                                std::panic::panic_any(PanickingPayload(
                                    "change payload drop boom",
                                ));
                            }
                        }}
                    />
                    <button aria:label="probe" on:click={|| {}}>"Probe"</button>
                </view>
            }
        })
        .expect("mount");
    }

    let report = contained(
        "the change handler payload drop escaped containment",
        catch_unwind(AssertUnwindSafe(|| app.change("done", true))),
    )
    .expect("the handler panic is contained in the report");
    assert_eq!(report_panic_message(&report), "non-string panic payload");
    assert_eq!(changes.get(), 1, "the handler ran once before panicking");
    assert_eq!(
        app.checked("done"),
        Some(false),
        "the panic stops the local default toggle"
    );

    let report = app
        .change("done", true)
        .expect("the event slot is reusable after the payload drop panic");
    assert!(
        report.errors().is_empty(),
        "the second turn is clean: {:?}",
        report.errors()
    );
    assert_eq!(changes.get(), 2);
    assert_eq!(app.checked("done"), Some(true));
    app.click_label("probe")
        .expect("a direct primitive runs outside the Event phase");
}

#[test]
fn a_panicking_command_payload_drop_is_contained_and_the_runtime_stays_usable() {
    let armed = Rc::new(Cell::new(true));
    let runs = Rc::new(Cell::new(0_u32));
    let mut app = Runtime::with_clock(FakeClock::new());
    let status = app
        .setup(|| signal(String::from("idle")))
        .expect("application setup");
    {
        let armed = Rc::clone(&armed);
        let runs = Rc::clone(&runs);
        app.declare_windows(move |catalog| {
            catalog.window(WindowSpec::new("main").primary(), move |window| {
                let handler_armed = Rc::clone(&armed);
                let handler_runs = Rc::clone(&runs);
                window
                    .on_command("boom", move |_| {
                        handler_runs.set(handler_runs.get() + 1);
                        if handler_armed.replace(false) {
                            std::panic::panic_any(PanickingPayload("command payload drop boom"));
                        }
                    })
                    .expect("register boom");
                window
                    .on_command("ok", move |_| status.set(String::from("ok")))
                    .expect("register ok");
                view! { <view><text aria:label="status">{status}</text></view> }
            })?;
            catalog.menu(
                "main",
                MenuSpec::new().command("boom", "Boom").command("ok", "OK"),
            )?;
            Ok(())
        })
        .expect("catalog");
    }
    let main = app.show("main").expect("show main");

    let report = contained(
        "the command handler payload drop escaped containment",
        catch_unwind(AssertUnwindSafe(|| {
            app.dispatch_command(main, "boom", CommandSource::MenuBar)
        })),
    )
    .expect("the handler panic is contained in the report");
    assert_eq!(report_panic_message(&report), "non-string panic payload");
    assert_eq!(runs.get(), 1, "the handler ran once before panicking");

    let report = app
        .dispatch_command(main, "ok", CommandSource::MenuBar)
        .expect("the command handler is reusable after the payload drop panic");
    assert!(
        report.errors().is_empty(),
        "the second command turn is clean: {:?}",
        report.errors()
    );
    assert_eq!(runs.get(), 1, "only the panicking command ran");
    assert!(
        app.texts().iter().any(|text| text == "ok"),
        "the follow-up command committed its write"
    );
}

#[test]
fn a_panicking_app_command_payload_drop_is_contained_without_a_tree() {
    let armed = Rc::new(Cell::new(true));
    let runs = Rc::new(Cell::new(0_u32));
    let mut app = Runtime::with_clock(FakeClock::new());
    {
        let armed = Rc::clone(&armed);
        let runs = Rc::clone(&runs);
        app.on_app_command("boom", move |_| {
            runs.set(runs.get() + 1);
            if armed.replace(false) {
                std::panic::panic_any(PanickingPayload("app command payload drop boom"));
            }
        })
        .expect("register boom");
    }
    {
        let runs = Rc::clone(&runs);
        app.on_app_command("ok", move |_| runs.set(runs.get() + 1))
            .expect("register ok");
    }

    let report = contained(
        "the app command payload drop escaped containment",
        catch_unwind(AssertUnwindSafe(|| {
            app.dispatch_app_command("boom", CommandSource::Tray, None)
        })),
    )
    .expect("the handler panic is contained in the report");
    assert_eq!(report_panic_message(&report), "non-string panic payload");
    assert_eq!(runs.get(), 1, "the handler ran once before panicking");

    let report = app
        .dispatch_app_command("ok", CommandSource::Tray, None)
        .expect("the app command path is usable after the payload drop panic");
    assert!(
        report.errors().is_empty(),
        "the second app command turn is clean: {:?}",
        report.errors()
    );
    assert_eq!(runs.get(), 2);
}

#[test]
fn a_panicking_drop_payload_drop_is_contained_and_the_window_stays_usable() {
    let armed = Rc::new(Cell::new(true));
    let drops = Rc::new(Cell::new(0_u32));
    let mut app = Runtime::with_clock(FakeClock::new());
    {
        let armed = Rc::clone(&armed);
        let drops = Rc::clone(&drops);
        app.declare_windows(move |catalog| {
            catalog.window(WindowSpec::new("main").primary(), move |window| {
                let handler_armed = Rc::clone(&armed);
                let handler_drops = Rc::clone(&drops);
                window
                    .on_drop(move |_| {
                        handler_drops.set(handler_drops.get() + 1);
                        if handler_armed.replace(false) {
                            std::panic::panic_any(PanickingPayload("file drop payload drop boom"));
                        }
                    })
                    .expect("register the drop handler");
                view! { <view><button aria:label="probe" on:click={|| {}}>"Probe"</button></view> }
            })?;
            Ok(())
        })
        .expect("declare windows");
    }
    let main = app.show("main").expect("show main");

    let report = contained(
        "the drop handler payload drop escaped containment",
        catch_unwind(AssertUnwindSafe(|| {
            app.drop_files(main, vec![PathBuf::from("first.txt")])
        })),
    )
    .expect("the handler panic is contained in the report");
    assert_eq!(report_panic_message(&report), "non-string panic payload");
    assert_eq!(drops.get(), 1, "the handler ran once before panicking");

    let report = app
        .drop_files(main, vec![PathBuf::from("second.txt")])
        .expect("the drop handler is reusable after the payload drop panic");
    assert!(
        report.errors().is_empty(),
        "the second drop turn is clean: {:?}",
        report.errors()
    );
    assert_eq!(drops.get(), 2);
    app.click_label("probe")
        .expect("a direct primitive runs outside the Event phase");
}

#[test]
fn a_panicking_close_payload_drop_is_contained_and_the_window_stays_open() {
    let armed = Rc::new(Cell::new(true));
    let runs = Rc::new(Cell::new(0_u32));
    let mut app = Runtime::with_clock(FakeClock::new());
    {
        let armed = Rc::clone(&armed);
        let runs = Rc::clone(&runs);
        app.declare_windows(move |catalog| {
            catalog.window(
                WindowSpec::new("main")
                    .primary()
                    .close_policy(ClosePolicy::Confirm),
                move |window| {
                    let handler_armed = Rc::clone(&armed);
                    let handler_runs = Rc::clone(&runs);
                    window
                        .on_close(move |_| {
                            handler_runs.set(handler_runs.get() + 1);
                            if handler_armed.replace(false) {
                                std::panic::panic_any(PanickingPayload("close payload drop boom"));
                            }
                            CloseOutcome::Allow
                        })
                        .expect("register the close handler");
                    view! {
                        <view>
                            <button aria:label="probe" on:click={|| {}}>"Probe"</button>
                        </view>
                    }
                },
            )?;
            catalog.window(
                WindowSpec::new("confirm").confirmation_for("main"),
                |_| view! { <view>"Confirm"</view> },
            )?;
            Ok(())
        })
        .expect("declare windows");
    }
    let main = app.show("main").expect("show main");

    let error = contained(
        "the close handler payload drop escaped containment",
        catch_unwind(AssertUnwindSafe(|| app.request_close(main))),
    )
    .expect_err("the close handler panic is a typed close failure");
    let WindowError::Close(CloseError::HandlerPanicked {
        window,
        panic,
        report,
    }) = &error
    else {
        panic!("unexpected error: {error:?}");
    };
    assert_eq!(*window, "main");
    assert_eq!(panic.message(), "non-string panic payload");
    assert_eq!(report_panic_message(report), "non-string panic payload");
    assert_eq!(runs.get(), 1, "the close handler ran once before panicking");
    assert!(
        app.window_alive(main),
        "the aborted epoch keeps the window open"
    );
    assert!(
        app.window_accepts_input(main),
        "the close epoch was aborted"
    );

    app.click_label("probe")
        .expect("a direct primitive runs outside the Event phase");
    app.request_close(main)
        .expect("the aborted epoch can run the close handler again");
    assert_eq!(runs.get(), 2);
    assert!(
        !app.window_alive(main),
        "the retried close handler closes the window"
    );
}

#[test]
fn strict_poison_memo_fails_closed_in_same_turn_and_heals_on_equal_recovery() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| {
        let should_panic = signal(false);
        let upstream = memo(move || {
            if should_panic.get() {
                panic!("strict poison boom");
            }
            false
        });
        // 同时覆盖直接 Memo::try_get 与类型擦除 Read::read_tracked 的严格 Outcome-as-a-Value 语义。
        let direct_guard = memo(move || {
            if upstream.try_get().unwrap_or(true) {
                String::from("direct=closed")
            } else {
                String::from("direct=open")
            }
        });
        let read_source = Read::from(upstream);
        let erased_guard = memo(move || {
            if read_source.read_tracked().unwrap_or(true) {
                String::from("erased=closed")
            } else {
                String::from("erased=open")
            }
        });
        view! {
            <view>
                <text>{direct_guard}</text>
                <text>{erased_guard}</text>
                <button aria:label="poison" on:click={move || should_panic.set(true)}>"Poison"</button>
                <button aria:label="heal" on:click={move || should_panic.set(false)}>"Heal"</button>
            </view>
        }
    })
    .expect("mount");

    assert!(app.texts().iter().any(|t| t == "direct=open"));
    assert!(app.texts().iter().any(|t| t == "erased=open"));

    // 上游毒化后，严格读包装 memo 在同一 turn 立即进入失败关闭态（不返回旧缓存 false）。
    app.click_label("poison").expect("poison upstream memo");
    assert!(
        app.texts().iter().any(|t| t == "direct=closed"),
        "direct strict memo must fail closed on poison: {:?}",
        app.texts()
    );
    assert!(
        app.texts().iter().any(|t| t == "erased=closed"),
        "erased Read strict memo must fail closed on poison: {:?}",
        app.texts()
    );

    // 上游恢复到与毒化前相同的值 `false`（changed == false, was_poisoned == true）：
    // 严格读下游仍须保留依赖边并在同一 turn 自动恢复为 open。
    app.click_label("heal").expect("heal upstream memo");
    assert!(
        app.texts().iter().any(|t| t == "direct=open"),
        "direct strict memo must heal back to open when poison clears: {:?}",
        app.texts()
    );
    assert!(
        app.texts().iter().any(|t| t == "erased=open"),
        "erased Read strict memo must heal back to open when poison clears: {:?}",
        app.texts()
    );
}

#[test]
fn virgin_panicking_memo_retains_partial_deps_and_first_cycle_read_reports_graph_cycle() {
    let first_strict = Rc::new(RefCell::new(None));
    let first_plain = Rc::new(RefCell::new(None));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let first_strict = Rc::clone(&first_strict);
        let first_plain = Rc::clone(&first_plain);
        move || {
            let watched = element_ref();
            let flag = signal(true);
            // 首次求值即在读取 `flag` 与 `track_subtree_structure` 后 panic（无旧缓存值）。
            let gate = memo(move || {
                watched.track_subtree_structure();
                if flag.get() {
                    panic!("virgin poison boom");
                }
                false
            });
            let safe = memo(move || {
                if gate.try_get().unwrap_or(true) {
                    String::from("gate=closed")
                } else {
                    String::from("gate=open")
                }
            });

            // 环路 memo 首次求值（严格读与非严格读均须报告 GraphCycle 而非 ComputedPanicked）。
            let s1: Rc<RefCell<Option<Memo<bool>>>> = Rc::new(RefCell::new(None));
            let s2: Rc<RefCell<Option<Memo<bool>>>> = Rc::new(RefCell::new(None));
            let cyc_strict = {
                let s2 = Rc::clone(&s2);
                memo(move || s2.borrow().expect("s2").get())
            };
            let cyc_b = {
                let s1 = Rc::clone(&s1);
                memo(move || s1.borrow().expect("s1").get())
            };
            *s1.borrow_mut() = Some(cyc_strict);
            *s2.borrow_mut() = Some(cyc_b);

            let p1: Rc<RefCell<Option<Memo<bool>>>> = Rc::new(RefCell::new(None));
            let p2: Rc<RefCell<Option<Memo<bool>>>> = Rc::new(RefCell::new(None));
            let cyc_plain = {
                let p2 = Rc::clone(&p2);
                memo(move || p2.borrow().expect("p2").get())
            };
            let cyc_pb = {
                let p1 = Rc::clone(&p1);
                memo(move || p1.borrow().expect("p1").get())
            };
            *p1.borrow_mut() = Some(cyc_plain);
            *p2.borrow_mut() = Some(cyc_pb);

            let fs = Rc::clone(&first_strict);
            let fp = Rc::clone(&first_plain);
            view! {
                <view ref={watched}>
                    <text>{safe}</text>
                    <button aria:label="heal-virgin" on:click={move || flag.set(false)}>"Heal"</button>
                    <button
                        aria:label="probe-cycles"
                        on:click={move || {
                            *fs.borrow_mut() = Some(cyc_strict.try_get_once());
                            *fp.borrow_mut() = Some(cyc_plain.try_get_once());
                        }}
                    >"ProbeCycles"</button>
                </view>
            }
        }
    })
    .expect("mount");

    assert!(
        app.texts().iter().any(|t| t == "gate=closed"),
        "virgin panicking memo must start fail-closed: {:?}",
        app.texts()
    );
    app.click_label("heal-virgin").expect("heal virgin memo");
    assert!(
        app.texts().iter().any(|t| t == "gate=open"),
        "virgin panicking memo must retain partial deps and recover when flag flips: {:?}",
        app.texts()
    );

    app.click_label("probe-cycles").expect("probe cycles");
    assert_eq!(
        *first_strict.borrow(),
        Some(Err(ReadFault::GraphCycle)),
        "first strict read of cyclic memo must classify as GraphCycle, not ComputedPanicked"
    );
    assert_eq!(
        *first_plain.borrow(),
        Some(Err(ReadFault::GraphCycle)),
        "first non-strict read of cyclic memo must classify as GraphCycle, not ComputedPanicked"
    );
}

#[test]
fn cyclic_memo_clears_cycle_flag_on_retry_and_recovers_downstream() {
    let probe_mode0: Rc<RefCell<Option<Result<i32, ReadFault>>>> = Rc::new(RefCell::new(None));
    let probe_mode1: Rc<RefCell<Option<Result<i32, ReadFault>>>> = Rc::new(RefCell::new(None));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let probe_mode0 = Rc::clone(&probe_mode0);
        let probe_mode1 = Rc::clone(&probe_mode1);
        move || {
            let mode = signal(0_u8);
            let show_safe = signal(false);
            let a_slot: Rc<RefCell<Option<Memo<i32>>>> = Rc::new(RefCell::new(None));
            let b_slot: Rc<RefCell<Option<Memo<i32>>>> = Rc::new(RefCell::new(None));
            let m_a = {
                let b_slot = Rc::clone(&b_slot);
                memo(move || match mode.get() {
                    0 => b_slot.borrow().expect("b").get(),
                    1 => panic!("ordinary panic after cycle"),
                    _ => 42,
                })
            };
            let m_b = {
                let a_slot = Rc::clone(&a_slot);
                memo(move || a_slot.borrow().expect("a").get())
            };
            *a_slot.borrow_mut() = Some(m_a);
            *b_slot.borrow_mut() = Some(m_b);

            let safe = memo(move || match m_a.try_get() {
                Ok(v) => format!("val={v}"),
                Err(ReadFault::GraphCycle) => String::from("fault=cycle"),
                Err(ReadFault::ComputedPanicked) => String::from("fault=panic"),
                Err(other) => format!("fault={other:?}"),
            });

            let p0 = Rc::clone(&probe_mode0);
            let p1 = Rc::clone(&probe_mode1);
            view! {
                <view>
                    <Show when={show_safe}>
                        <text>{safe}</text>
                    </Show>
                    <button
                        aria:label="step0"
                        on:click={move || {
                            *p0.borrow_mut() = Some(m_a.try_get_once());
                        }}
                    >"S0"</button>
                    <button
                        aria:label="step1"
                        on:click={move || {
                            mode.set(1);
                            show_safe.set(true);
                            *p1.borrow_mut() = Some(m_a.try_get_once());
                        }}
                    >"S1"</button>
                    <button
                        aria:label="step2"
                        on:click={move || {
                            mode.set(2);
                        }}
                    >"S2"</button>
                </view>
            }
        }
    })
    .expect("mount");

    app.click_label("step0").expect("mode 0 cycle");
    assert_eq!(*probe_mode0.borrow(), Some(Err(ReadFault::GraphCycle)));

    app.click_label("step1").expect("mode 1 ordinary panic");
    assert_eq!(
        *probe_mode1.borrow(),
        Some(Err(ReadFault::ComputedPanicked)),
        "retrying after cycle into an ordinary panic must clear stale CYCLE and return ComputedPanicked"
    );
    assert!(
        app.texts().iter().any(|t| t == "fault=panic"),
        "downstream strict memo must observe ComputedPanicked, not stale GraphCycle: {:?}",
        app.texts()
    );

    app.click_label("step2").expect("mode 2 heal");
    assert!(
        app.texts().iter().any(|t| t == "val=42"),
        "downstream strict memo must retain its upstream Memo dependency edge and recover when memo heals: {:?}",
        app.texts()
    );
}

#[test]
fn non_cycle_strict_downstream_recovers_after_transient_upstream_cycle() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| {
        let mode = signal(2_u8);
        let a_slot: Rc<RefCell<Option<Memo<i32>>>> = Rc::new(RefCell::new(None));
        let b_slot: Rc<RefCell<Option<Memo<i32>>>> = Rc::new(RefCell::new(None));
        let m_a = {
            let b_slot = Rc::clone(&b_slot);
            memo(move || match mode.get() {
                0 => b_slot.borrow().expect("b").get(),
                1 => panic!("ordinary panic after cycle"),
                _ => 42,
            })
        };
        let m_b = {
            let a_slot = Rc::clone(&a_slot);
            memo(move || a_slot.borrow().expect("a").get())
        };
        *a_slot.borrow_mut() = Some(m_a);
        *b_slot.borrow_mut() = Some(m_b);

        // 从初始挂载就保持存活的环外严格读下游（模拟 fail-closed 安全门控包装 memo）。
        let safe = memo(move || match m_a.try_get() {
            Ok(v) => format!("safe={v}"),
            Err(ReadFault::GraphCycle) => String::from("safe=cycle"),
            Err(ReadFault::ComputedPanicked) => String::from("safe=panic"),
            Err(other) => format!("safe={other:?}"),
        });

        view! {
            <view>
                <text>{safe}</text>
                <button aria:label="to-cycle" on:click={move || mode.set(0)}>"Cycle"</button>
                <button aria:label="to-panic" on:click={move || mode.set(1)}>"Panic"</button>
                <button aria:label="to-heal" on:click={move || mode.set(2)}>"Heal"</button>
            </view>
        }
    })
    .expect("mount");

    assert!(app.texts().iter().any(|t| t == "safe=42"));

    // 1. 正常 -> 上游瞬态成环 -> 直接恢复：环外 strict 下游不得被染成 cycle，也不得丢失依赖边。
    app.click_label("to-cycle").expect("enter cycle");
    assert!(
        app.texts().iter().any(|t| t == "safe=cycle"),
        "downstream strict memo must fail closed on upstream GraphCycle: {:?}",
        app.texts()
    );
    app.click_label("to-heal").expect("heal from cycle");
    assert!(
        app.texts().iter().any(|t| t == "safe=42"),
        "non-cycle downstream strict memo must automatically recover after transient upstream cycle: {:?}",
        app.texts()
    );

    // 2. 再次成环 -> 切到普通 panic -> 恢复：全链路分类准确且自动恢复。
    app.click_label("to-cycle").expect("re-enter cycle");
    assert!(app.texts().iter().any(|t| t == "safe=cycle"));
    app.click_label("to-panic").expect("switch to panic");
    assert!(app.texts().iter().any(|t| t == "safe=panic"));
    app.click_label("to-heal").expect("heal after panic");
    assert!(app.texts().iter().any(|t| t == "safe=42"));

    // 3. 三节点套索环 `safe -> m_a -> m_b -> m_c -> m_a` 多次成环/恢复均保持精确分类与自动恢复。
    let mut lasso_app = Runtime::with_clock(FakeClock::new());
    lasso_app
        .mount(|| {
            let mode = signal(2_u8);
            let a_slot: Rc<RefCell<Option<Memo<i32>>>> = Rc::new(RefCell::new(None));
            let b_slot: Rc<RefCell<Option<Memo<i32>>>> = Rc::new(RefCell::new(None));
            let c_slot: Rc<RefCell<Option<Memo<i32>>>> = Rc::new(RefCell::new(None));
            let m_a = {
                let b_slot = Rc::clone(&b_slot);
                memo(move || match mode.get() {
                    0 => b_slot.borrow().expect("b").get(),
                    _ => 7,
                })
            };
            let m_b = {
                let c_slot = Rc::clone(&c_slot);
                memo(move || c_slot.borrow().expect("c").get())
            };
            let m_c = {
                let a_slot = Rc::clone(&a_slot);
                memo(move || a_slot.borrow().expect("a").get())
            };
            *a_slot.borrow_mut() = Some(m_a);
            *b_slot.borrow_mut() = Some(m_b);
            *c_slot.borrow_mut() = Some(m_c);
            let safe = memo(move || match m_a.try_get() {
                Ok(v) => format!("lasso={v}"),
                Err(ReadFault::GraphCycle) => String::from("lasso=cycle"),
                Err(other) => format!("lasso={other:?}"),
            });
            view! {
                <view>
                    <text>{safe}</text>
                    <button aria:label="l-cycle" on:click={move || mode.set(0)}>"C"</button>
                    <button aria:label="l-heal" on:click={move || mode.set(2)}>"H"</button>
                </view>
            }
        })
        .expect("mount lasso");

    assert!(lasso_app.texts().iter().any(|t| t == "lasso=7"));
    for _ in 0..2 {
        lasso_app.click_label("l-cycle").expect("lasso cycle");
        assert!(lasso_app.texts().iter().any(|t| t == "lasso=cycle"));
        lasso_app.click_label("l-heal").expect("lasso heal");
        assert!(lasso_app.texts().iter().any(|t| t == "lasso=7"));
    }
}

#[test]
fn cycle_settling_preserves_selectors_last_value_and_clean_downstream_behind_cached_poison() {
    // 1. 已有缓存值的双节点环在无关 turn 中不得反复重算、不得丢失 last_panic、
    //    不得阻断更高 ID 的 KeySelector 结算；换分支再次成环不返回旧缓存，恢复后全部复原。
    let a_runs = Rc::new(Cell::new(0_u32));
    let b_runs = Rc::new(Cell::new(0_u32));
    let probe_panics: Rc<RefCell<Option<(bool, bool)>>> = Rc::new(RefCell::new(None));
    let probe_b_healed: Rc<RefCell<Option<Result<i32, ReadFault>>>> = Rc::new(RefCell::new(None));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let a_runs = Rc::clone(&a_runs);
        let b_runs = Rc::clone(&b_runs);
        let probe_panics = Rc::clone(&probe_panics);
        let probe_b_healed = Rc::clone(&probe_b_healed);
        move || {
            let mode = signal(2_u8);
            let a_slot: Rc<RefCell<Option<Memo<i32>>>> = Rc::new(RefCell::new(None));
            let b_slot: Rc<RefCell<Option<Memo<i32>>>> = Rc::new(RefCell::new(None));
            let m_a = {
                let b_slot = Rc::clone(&b_slot);
                let a_runs = Rc::clone(&a_runs);
                memo(move || {
                    a_runs.set(a_runs.get() + 1);
                    match mode.get() {
                        0 | 3 => b_slot.borrow().expect("b").get(),
                        _ => 42,
                    }
                })
            };
            let m_b = {
                let a_slot = Rc::clone(&a_slot);
                let b_runs = Rc::clone(&b_runs);
                memo(move || {
                    b_runs.set(b_runs.get() + 1);
                    a_slot.borrow().expect("a").get()
                })
            };
            *a_slot.borrow_mut() = Some(m_a);
            *b_slot.borrow_mut() = Some(m_b);
            // 预先把 m_a 和 m_b 都求值并写入缓存值 42。
            assert_eq!(m_b.try_get_once(), Ok(42));

            let safe = memo(move || match m_a.try_get() {
                Ok(v) => format!("safe={v}"),
                Err(ReadFault::GraphCycle) => String::from("safe=cycle"),
                Err(other) => format!("safe={other:?}"),
            });

            // 更高 ID 的独立 KeySelector：环路存在期间也必须在无关 turn 中正常结算。
            let sel_sig = signal(Some(0_u32));
            let sel_src = memo(move || sel_sig.get());
            let selector = zenui_runtime::key_selector(sel_src);
            let is_one = selector.watch(1);
            let sel_one = memo(move || format!("sel1={}", is_one.get()));

            let pp = Rc::clone(&probe_panics);
            let pbh = Rc::clone(&probe_b_healed);
            view! {
                <view>
                    <text>{safe}</text>
                    <text>{sel_one}</text>
                    <button aria:label="to-cycle" on:click={move || mode.set(0)}>"Cycle"</button>
                    <button aria:label="to-cycle-alt" on:click={move || mode.set(3)}>"CycleAlt"</button>
                    <button aria:label="to-heal" on:click={move || mode.set(2)}>"Heal"</button>
                    <button aria:label="select-1" on:click={move || sel_sig.set(Some(1))}>"Select1"</button>
                    <button aria:label="probe-panics" on:click={move || {
                        *pp.borrow_mut() = Some((m_a.last_panic().is_some(), m_b.last_panic().is_some()));
                    }}>"ProbePanics"</button>
                    <button aria:label="probe-b" on:click={move || {
                        *pbh.borrow_mut() = Some(m_b.try_get_once());
                    }}>"ProbeB"</button>
                </view>
            }
        }
    })
    .expect("mount");

    assert!(app.texts().iter().any(|t| t == "safe=42"));
    assert!(app.texts().iter().any(|t| t == "sel1=false"));

    app.click_label("to-cycle").expect("enter cycle");
    assert!(app.texts().iter().any(|t| t == "safe=cycle"));
    let runs_after_cycle = (a_runs.get(), b_runs.get());

    // 无关 turn 更新 KeySelector：零错误、sel1 立刻切为 true、环成员不再重复执行且保留 last_panic。
    let sel_rep = app.click_label("select-1").expect("select 1");
    assert!(
        sel_rep.errors().is_empty(),
        "unrelated KeySelector turn while cycle is poisoned must stay error-free: {:?}",
        sel_rep.errors()
    );
    assert!(
        app.texts().iter().any(|t| t == "sel1=true"),
        "KeySelector must reconcile even when a lower-ID cycle is poisoned: {:?}",
        app.texts()
    );
    assert_eq!(
        (a_runs.get(), b_runs.get()),
        runs_after_cycle,
        "poisoned cycle peers must not re-run on unrelated turns"
    );
    app.click_label("probe-panics").expect("probe panics");
    assert_eq!(*probe_panics.borrow(), Some((true, true)));

    // 切到另一条仍读取已毒化缓存 m_b 的成环分支（mode=3）：必须继续判为 GraphCycle，不得吞掉旧缓存 42。
    app.click_label("to-cycle-alt").expect("re-enter cycle alt");
    assert!(
        app.texts().iter().any(|t| t == "safe=cycle"),
        "re-entering cycle against a poisoned peer with cached value must stay GraphCycle: {:?}",
        app.texts()
    );

    // 恢复：safe 与 m_b 全部自动回到 42。
    app.click_label("to-heal").expect("heal");
    assert!(app.texts().iter().any(|t| t == "safe=42"));
    app.click_label("probe-b").expect("probe b healed");
    assert_eq!(*probe_b_healed.borrow(), Some(Ok(42)));

    // 2. panic-before-read 的已缓存 memo 在上游变脏时：
    //    try_get 严格报告 ComputedPanicked，get/with 保留最后已提交值，并保留 last_panic。
    type PostPanicSeen = (Result<String, ReadFault>, String, String, bool);
    let post_panic_seen: Rc<RefCell<Option<PostPanicSeen>>> = Rc::new(RefCell::new(None));
    let mut fallback_app = Runtime::with_clock(FakeClock::new());
    fallback_app
        .mount({
            let post_panic_seen = Rc::clone(&post_panic_seen);
            move || {
                let source = signal(0_u32);
                let armed = signal(false);
                let upstream = memo(move || source.get() + 10);
                let derived = memo(move || {
                    if armed.try_get_once().unwrap_or(false) {
                        panic!("panic before reading tracked dep");
                    }
                    format!("value={}", upstream.get())
                });
                assert_eq!(derived.try_get(), Ok(String::from("value=10")));
                let slot = Rc::clone(&post_panic_seen);
                view! {
                    <view>
                        <button
                            aria:label="probe-fallback"
                            on:click={move || {
                                armed.set(true);
                                source.set(1);
                                let first = derived.try_get();
                                let second = derived.get();
                                let third = derived.with(Clone::clone);
                                let has_panic = derived.last_panic().is_some();
                                *slot.borrow_mut() = Some((first, second, third, has_panic));
                            }}
                        >"ProbeFallback"</button>
                    </view>
                }
            }
        })
        .expect("mount fallback");
    let fb_rep = fallback_app
        .click_label("probe-fallback")
        .expect("probe fallback");
    assert!(fb_rep.errors().is_empty(), "{:?}", fb_rep.errors());
    assert_eq!(
        *post_panic_seen.borrow(),
        Some((
            Err(ReadFault::ComputedPanicked),
            String::from("value=10"),
            String::from("value=10"),
            true,
        )),
        "post-panic try_get must return ComputedPanicked while get/with retain last committed value and last_panic"
    );

    // 3. 穿透已缓存毒化中间节点的 clean 严格读下游（无 DOM 绑定 & 同 turn 直读）在上游恢复后立即可见。
    let lazy_reads: Rc<RefCell<Vec<Result<bool, ReadFault>>>> = Rc::new(RefCell::new(Vec::new()));
    let mut chain_app = Runtime::with_clock(FakeClock::new());
    chain_app
        .mount({
            let lazy_reads = Rc::clone(&lazy_reads);
            move || {
                let mode = signal(false);
                let x = memo(move || mode.get());
                let y = memo(move || {
                    if x.get() {
                        panic!("middle boom");
                    }
                    false
                });
                let safe = memo(move || y.try_get().unwrap_or(true));
                assert_eq!(safe.try_get_once(), Ok(false));
                let reads = Rc::clone(&lazy_reads);
                view! {
                    <view>
                        <button
                            aria:label="run-chain"
                            on:click={move || {
                                mode.set(true);
                                reads.borrow_mut().push(safe.try_get_once());
                                mode.set(false);
                                reads.borrow_mut().push(safe.try_get_once());
                            }}
                        >"RunChain"</button>
                    </view>
                }
            }
        })
        .expect("mount chain");
    let ch_rep = chain_app.click_label("run-chain").expect("run chain");
    assert!(ch_rep.errors().is_empty(), "{:?}", ch_rep.errors());
    assert_eq!(
        *lazy_reads.borrow(),
        vec![Ok(true), Ok(false)],
        "clean downstream memo behind a cached poisoned middle memo must observe upstream recovery"
    );

    // 4. 已缓存成环 memo 的连续两次非严格读取必须幂等（均返回 GraphCycle，不依赖求值顺序）。
    type ReadPair = (Result<i32, ReadFault>, Result<i32, ReadFault>);
    let idempotent_reads: Rc<RefCell<Option<ReadPair>>> = Rc::new(RefCell::new(None));
    let mut idem_app = Runtime::with_clock(FakeClock::new());
    idem_app
        .mount({
            let idempotent_reads = Rc::clone(&idempotent_reads);
            move || {
                let mode = signal(2_u8);
                let a_slot: Rc<RefCell<Option<Memo<i32>>>> = Rc::new(RefCell::new(None));
                let b_slot: Rc<RefCell<Option<Memo<i32>>>> = Rc::new(RefCell::new(None));
                let m_a = {
                    let b_slot = Rc::clone(&b_slot);
                    memo(move || match mode.get() {
                        0 => b_slot.borrow().expect("b").get(),
                        _ => 42,
                    })
                };
                let m_b = {
                    let a_slot = Rc::clone(&a_slot);
                    memo(move || a_slot.borrow().expect("a").get())
                };
                *a_slot.borrow_mut() = Some(m_a);
                *b_slot.borrow_mut() = Some(m_b);
                assert_eq!(m_b.try_get_once(), Ok(42));
                let out = Rc::clone(&idempotent_reads);
                view! {
                    <view>
                        <button
                            aria:label="double-read"
                            on:click={move || {
                                mode.set(0);
                                let first = m_a.try_get_once();
                                let second = m_a.try_get_once();
                                *out.borrow_mut() = Some((first, second));
                            }}
                        >"DoubleRead"</button>
                    </view>
                }
            }
        })
        .expect("mount idempotent");
    idem_app.click_label("double-read").expect("double read");
    assert_eq!(
        *idempotent_reads.borrow(),
        Some((Err(ReadFault::GraphCycle), Err(ReadFault::GraphCycle))),
        "repeated non-strict reads of a cached cyclic memo must be idempotent GraphCycle"
    );

    // 5. 普通毒化 memo（`cycle=false`, 带缓存值）经 `HitsComputing` 跃迁为 `cycle=true` 时，
    //    必须立即失效非环下游 memo 与绑定，不能滞留在旧缓存值。
    type TransitionPair = (Result<i32, ReadFault>, Result<i32, ReadFault>);
    let transition_probe: Rc<RefCell<Option<TransitionPair>>> = Rc::new(RefCell::new(None));
    let mut trans_app = Runtime::with_clock(FakeClock::new());
    trans_app
        .mount({
            let transition_probe = Rc::clone(&transition_probe);
            move || {
                let s_a = signal(0_u8);
                let s_b = signal(0_u8);
                let a_slot: Rc<RefCell<Option<Memo<i32>>>> = Rc::new(RefCell::new(None));
                let b_slot: Rc<RefCell<Option<Memo<i32>>>> = Rc::new(RefCell::new(None));
                let m_b = {
                    let a_slot = Rc::clone(&a_slot);
                    memo(move || {
                        if s_b.get() == 0 {
                            10
                        } else {
                            a_slot.borrow().expect("a").get()
                        }
                    })
                };
                let m_a = {
                    let b_slot = Rc::clone(&b_slot);
                    memo(move || {
                        let _ = b_slot.borrow().expect("b").get();
                        if s_a.get() == 0 {
                            42
                        } else {
                            panic!("ordinary poison before cycle")
                        }
                    })
                };
                *a_slot.borrow_mut() = Some(m_a);
                *b_slot.borrow_mut() = Some(m_b);
                let m_d = memo(move || match m_a.try_get() {
                    Ok(v) => v,
                    Err(ReadFault::ComputedPanicked) => -2,
                    Err(ReadFault::GraphCycle) => -1,
                    Err(_) => -9,
                });
                let m_g = memo(move || m_a.get());
                let txt = memo(move || format!("d={},g={:?}", m_d.get(), m_g.try_get()));
                let out = Rc::clone(&transition_probe);
                view! {
                    <view>
                        <text>{txt}</text>
                        <button aria:label="poison-a" on:click={move || s_a.set(1)}>"PoisonA"</button>
                        <button aria:label="close-cycle" on:click={move || s_b.set(1)}>"CloseCycle"</button>
                        <button aria:label="probe-trans" on:click={move || {
                            *out.borrow_mut() = Some((m_a.try_get_once(), m_d.try_get_once()));
                        }}>"Probe"</button>
                    </view>
                }
            }
        })
        .expect("mount transition");

    assert!(trans_app.texts().iter().any(|t| t == "d=42,g=Ok(42)"));
    trans_app.click_label("poison-a").expect("poison a");
    assert!(trans_app.texts().iter().any(|t| t == "d=-2,g=Ok(42)"));
    trans_app.click_label("close-cycle").expect("close cycle");
    trans_app.click_label("probe-trans").expect("probe trans");
    assert_eq!(
        *transition_probe.borrow(),
        Some((Err(ReadFault::GraphCycle), Ok(-1))),
        "Panicked -> Cycle transition must invalidate downstream memos"
    );
    assert!(
        trans_app
            .texts()
            .iter()
            .any(|t| t == "d=-1,g=Err(ComputedPanicked)"),
        "UI text bound to downstream memos must update after cycle closes: {:?}",
        trans_app.texts()
    );
}
