#![allow(unused_braces)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use zenui_macro::view;
use zenui_runtime::prelude::*;

use crate::todo::{TodoFilter, TodoStore};

fn text_of(app: &Runtime, window: WindowCtx, label: &str) -> String {
    app.presentation_of(window)
        .expect("snapshot")
        .find_label(label)
        .unwrap_or_else(|| panic!("no element labelled {label}"))
        .text()
}

#[test]
fn a_tray_app_command_runs_with_zero_windows_and_commits_state() {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let handler_seen = seen.clone();
    let mut app = Runtime::with_clock(FakeClock::new());
    let (status, store, rows) = app
        .setup(|| {
            let store = TodoStore::new();
            let status = signal(String::from("idle"));
            let rows = {
                let store = store.clone();
                memo(move || store.rows(TodoFilter::All).len().to_string())
            };
            (status, store, rows)
        })
        .expect("application setup");
    app.on_app_command("app.seed", move |event| {
        handler_seen.borrow_mut().push(*event);
        status.set(String::from("tray"));
        store.insert("from-tray").expect("commit the tray row");
    })
    .expect("register the app command");

    assert!(app.windows().is_empty(), "the app starts with zero windows");
    app.dispatch_app_command("app.seed", CommandSource::Tray, None)
        .expect("run the tray command without a window");
    assert!(app.windows().is_empty(), "dispatch opens no window");

    app.declare_windows(move |catalog| {
        catalog.window(WindowSpec::new("main").primary(), move |_| {
            view! {
                <view>
                    <text aria:label="status">{status}</text>
                    <text aria:label="rows">{rows}</text>
                </view>
            }
        })?;
        Ok(())
    })
    .expect("declare the window");
    let main = app.show("main").expect("show the first window");
    assert_eq!(text_of(&app, main, "status"), "tray");
    assert_eq!(text_of(&app, main, "rows"), "1");

    let events = seen.borrow();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].source(), CommandSource::Tray);
    assert_eq!(events[0].window(), None);
    assert_eq!(events[0].target(), None);
}

#[test]
fn an_app_command_exposes_a_live_target_and_settles_requests() {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let reveal_seen = seen.clone();
    let mut app = Runtime::with_clock(FakeClock::new());
    app.on_app_command("app.reveal", move |event| {
        reveal_seen.borrow_mut().push(*event);
        event
            .window()
            .expect("a live target")
            .request_show("details")
            .expect("queue the show");
    })
    .expect("register reveal");
    app.on_app_command("app.close", |event| {
        event
            .window()
            .expect("a live target")
            .request_close()
            .expect("queue the close");
    })
    .expect("register close");
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| view! { <view /> })?;
        catalog.window(WindowSpec::new("details"), |_| view! { <view /> })?;
        Ok(())
    })
    .expect("declare the windows");
    let main = app.show("main").expect("show main");

    app.dispatch_app_command("app.reveal", CommandSource::Tray, Some(main))
        .expect("run the reveal");
    assert_eq!(
        app.windows().len(),
        1,
        "the show request waits for settlement"
    );
    assert_eq!(app.apply_window_requests().expect("settle"), 1);
    let details = app
        .windows()
        .into_iter()
        .find(|info| info.spec.key() == "details")
        .expect("details opened")
        .window;
    assert!(app.window_alive(details));

    let event = seen.borrow()[0];
    assert_eq!(event.window(), Some(main));
    assert_eq!(event.source(), CommandSource::Tray);

    app.dispatch_app_command("app.close", CommandSource::Tray, Some(main))
        .expect("run the close");
    assert!(
        app.window_alive(main),
        "the close request waits for settlement"
    );
    assert_eq!(app.apply_window_requests().expect("settle"), 1);
    assert!(!app.window_alive(main));
}

#[test]
fn window_dispatch_falls_back_to_the_app_and_tray_skips_window_handlers() {
    let window_runs = Rc::new(Cell::new(0));
    let window_only_runs = Rc::new(Cell::new(0));
    let app_runs = Rc::new(Cell::new(0));
    let app_windows = Rc::new(RefCell::new(Vec::new()));
    let app_targets = Rc::new(RefCell::new(Vec::new()));
    let handler_window_runs = window_runs.clone();
    let window_only_handler_runs = window_only_runs.clone();
    let local_app_runs = app_runs.clone();
    let shared_app_runs = app_runs.clone();
    let shared_app_windows = app_windows.clone();
    let shared_app_targets = app_targets.clone();
    let mut app = Runtime::with_clock(FakeClock::new());
    app.on_app_command("local.act", move |_| {
        local_app_runs.set(local_app_runs.get() + 1)
    })
    .expect("register the app fallback for a local id");
    app.on_app_command("shared.act", move |event| {
        shared_app_runs.set(shared_app_runs.get() + 1);
        shared_app_windows.borrow_mut().push(event.window());
        shared_app_targets.borrow_mut().push(event.target());
    })
    .expect("register the shared app command");
    app.declare_windows(move |catalog| {
        catalog.window(WindowSpec::new("main").primary(), move |window| {
            let handler_window_runs = handler_window_runs.clone();
            window
                .on_command("local.act", move |_| {
                    handler_window_runs.set(handler_window_runs.get() + 1);
                })
                .expect("register the window handler");
            let window_only_handler_runs = window_only_handler_runs.clone();
            window
                .on_command("window.only", move |_| {
                    window_only_handler_runs.set(window_only_handler_runs.get() + 1);
                })
                .expect("register the window-only handler");
            view! { <view><button aria:label="target">"Target"</button></view> }
        })?;
        catalog.menu(
            "main",
            MenuSpec::new()
                .command("local.act", "Local")
                .command("window.only", "Window only"),
        )?;
        Ok(())
    })
    .expect("declare the window");
    let main = app.show("main").expect("show main");
    let node = app
        .presentation_of(main)
        .expect("snapshot")
        .find_label("target")
        .expect("target button")
        .id();

    app.dispatch_command(main, "local.act", CommandSource::MenuBar)
        .expect("the window handler wins for a window source");
    assert_eq!(window_runs.get(), 1);
    assert_eq!(app_runs.get(), 0);

    app.dispatch_command(main, "local.act", CommandSource::Tray)
        .expect("tray selects the app handler");
    assert_eq!(window_runs.get(), 1, "tray never runs a window handler");
    assert_eq!(app_runs.get(), 1);

    assert_eq!(
        app.dispatch_command(main, "window.only", CommandSource::Tray),
        Err(CommandError::MissingHandler("window.only")),
        "tray does not fall back to a window handler"
    );
    assert_eq!(window_only_runs.get(), 0);
    app.dispatch_command(main, "window.only", CommandSource::MenuBar)
        .expect("the window-only handler still runs for window sources");
    assert_eq!(window_only_runs.get(), 1);

    app.dispatch_command(main, "shared.act", CommandSource::MenuBar)
        .expect("an undeclared window command falls back to the app");
    assert_eq!(app_runs.get(), 2);
    app.dispatch_command_on(main, "shared.act", CommandSource::ContextMenu, Some(node))
        .expect("the fallback preserves the node target");
    assert_eq!(app_runs.get(), 3);
    assert_eq!(
        app_targets.borrow().as_slice(),
        [None, Some(node)],
        "the fallback keeps its optional node target"
    );

    app.dispatch_app_command("shared.act", CommandSource::Tray, Some(main))
        .expect("app dispatch runs the app handler");
    assert_eq!(app_runs.get(), 4);
    assert_eq!(
        app_windows.borrow().as_slice(),
        [Some(main), Some(main), Some(main)],
        "the fallback and app dispatch expose the live target"
    );

    app.dispatch_app_command("shared.act", CommandSource::Tray, None)
        .expect("an app command runs without a target");
    assert_eq!(app_windows.borrow().last().copied(), Some(None));

    assert_eq!(
        app.dispatch_app_command("missing.act", CommandSource::Tray, None),
        Err(CommandError::MissingHandler("missing.act"))
    );
    assert_eq!(
        app.dispatch_command(main, "missing.act", CommandSource::MenuBar),
        Err(CommandError::UnknownCommand("missing.act"))
    );
}

#[test]
fn declared_window_menu_commands_may_be_served_by_app_handlers() {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let mut app = Runtime::with_clock(FakeClock::new());
    for (id, label) in [("shared.save", "save"), ("shared.copy", "copy")] {
        let seen = seen.clone();
        app.on_app_command(id, move |event| {
            seen.borrow_mut().push((label, *event));
        })
        .expect("register the shared app command");
    }
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| view! { <view /> })?;
        catalog.menu("main", MenuSpec::new().command("shared.save", "Save"))?;
        catalog.context_menu("main", MenuSpec::new().command("shared.copy", "Copy"))?;
        Ok(())
    })
    .expect("app handlers satisfy the declared menu and context commands");
    let main = app
        .show("main")
        .expect("the window opens without window handlers");

    app.dispatch_command(main, "shared.save", CommandSource::MenuBar)
        .expect("the menu bar dispatches the app handler");
    app.dispatch_command(main, "shared.copy", CommandSource::ContextMenu)
        .expect("the context menu dispatches the app handler");

    let seen = seen.borrow();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0].0, "save");
    assert_eq!(seen[0].1.source(), CommandSource::MenuBar);
    assert_eq!(seen[0].1.window(), Some(main));
    assert_eq!(seen[1].0, "copy");
    assert_eq!(seen[1].1.source(), CommandSource::ContextMenu);
    assert_eq!(seen[1].1.window(), Some(main));
}

#[test]
fn stale_targets_are_typed_errors_and_never_reach_a_reopened_activation() {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let handler_seen = seen.clone();
    let mut app = Runtime::with_clock(FakeClock::new());
    app.on_app_command("app.ping", move |event| {
        handler_seen.borrow_mut().push(*event);
    })
    .expect("register ping");
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| view! { <view /> })?;
        Ok(())
    })
    .expect("declare the window");
    let first = app.show("main").expect("show the first activation");
    app.close_window(first).expect("close the first activation");
    let second = app.show("main").expect("reopen the same key");
    assert_ne!(first.activation(), second.activation());

    assert_eq!(
        app.dispatch_app_command("app.ping", CommandSource::Tray, Some(first)),
        Err(CommandError::Stale)
    );
    assert!(seen.borrow().is_empty(), "a stale target runs nothing");

    app.dispatch_app_command("app.ping", CommandSource::Tray, Some(second))
        .expect("the current activation dispatches");
    assert_eq!(seen.borrow().len(), 1);
    assert_eq!(seen.borrow()[0].window(), Some(second));

    let mut other = Runtime::with_clock(FakeClock::new());
    let foreign = other
        .open_window("foreign", |_| view! { <view /> })
        .expect("open a foreign window");
    assert_eq!(
        app.dispatch_app_command("app.ping", CommandSource::Tray, Some(foreign)),
        Err(CommandError::WrongRuntime)
    );
    assert_eq!(seen.borrow().len(), 1);
}

#[test]
fn registration_errors_and_panics_leave_the_app_usable() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let (signal, store) = app
        .setup(|| (signal(String::from("idle")), TodoStore::new()))
        .expect("application setup");
    let ok_store = store.clone();
    app.on_app_command("app.ok", move |_| {
        signal.set(String::from("ran"));
        ok_store.insert("row").expect("commit");
    })
    .expect("register ok");
    assert_eq!(
        app.on_app_command("app.ok", |_| {}),
        Err(CommandError::AlreadyRegistered("app.ok"))
    );
    app.on_app_command("app.boom", |_| -> () { panic!("the app command failed") })
        .expect("register boom");

    let report = app
        .dispatch_app_command("app.boom", CommandSource::Tray, None)
        .expect("the panic is contained in the report");
    assert!(matches!(
        report.errors(),
        [TurnError::HandlerPanicked(panic)] if panic.message() == "the app command failed"
    ));
    app.dispatch_app_command("app.ok", CommandSource::Tray, None)
        .expect("the app is usable after a contained panic");

    app.declare_windows(move |catalog| {
        let store = store.clone();
        catalog.window(WindowSpec::new("main").primary(), move |_| {
            let store = store.clone();
            let rows = memo(move || store.rows(TodoFilter::All).len().to_string());
            view! { <view><text aria:label="rows">{rows}</text></view> }
        })?;
        Ok(())
    })
    .expect("declare the window");
    let main = app.show("main").expect("show main");
    assert_eq!(text_of(&app, main, "rows"), "1");
    assert_eq!(
        app.on_app_command("app.late", |_| {}),
        Err(CommandError::RegistrationClosed)
    );
}

#[test]
fn app_registration_may_follow_window_declaration_but_not_the_first_window() {
    let runs = Rc::new(Cell::new(0));
    let handler_runs = runs.clone();
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| view! { <view /> })?;
        Ok(())
    })
    .expect("declare the window");
    app.on_app_command("app.late", move |_| {
        handler_runs.set(handler_runs.get() + 1);
    })
    .expect("declaration does not start the runtime");
    let main = app.show("main").expect("show the first window");
    app.dispatch_app_command("app.late", CommandSource::Tray, Some(main))
        .expect("dispatch after registration");
    assert_eq!(runs.get(), 1);
}

#[test]
fn registration_is_closed_after_a_headless_root_mounts() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <view /> })
        .expect("mount the headless root");
    assert_eq!(
        app.on_app_command("app.late", |_| {}),
        Err(CommandError::RegistrationClosed)
    );
}

#[test]
fn app_handlers_survive_window_close_and_reopen() {
    let runs = Rc::new(Cell::new(0));
    let handler_runs = runs.clone();
    let mut app = Runtime::with_clock(FakeClock::new());
    app.on_app_command("app.count", move |_| {
        handler_runs.set(handler_runs.get() + 1);
    })
    .expect("register the app command");
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| view! { <view /> })?;
        Ok(())
    })
    .expect("declare the window");

    let first = app.show("main").expect("show");
    app.dispatch_app_command("app.count", CommandSource::Tray, Some(first))
        .expect("dispatch with a window");
    app.close_window(first).expect("close the only window");
    assert!(app.windows().is_empty());
    app.dispatch_app_command("app.count", CommandSource::Tray, None)
        .expect("dispatch with zero windows");
    let second = app.show("main").expect("reopen");
    app.dispatch_command(second, "app.count", CommandSource::Tray)
        .expect("tray dispatch through a window");
    assert_eq!(runs.get(), 3);

    let mut other = Runtime::with_clock(FakeClock::new());
    other
        .on_app_command("app.count", |_| {})
        .expect("another runtime registers the same id");
}

#[test]
fn hidden_and_suspended_targets_are_valid_for_app_commands() {
    let runs = Rc::new(Cell::new(0));
    let handler_runs = runs.clone();
    let mut app = Runtime::with_clock(FakeClock::new());
    app.on_app_command("app.ping", move |_| {
        handler_runs.set(handler_runs.get() + 1)
    })
    .expect("register ping");
    app.declare_windows(|catalog| {
        catalog.window(
            WindowSpec::new("main")
                .primary()
                .close_policy(ClosePolicy::Confirm),
            |window| {
                window
                    .on_close(move |_| {
                        window
                            .request_show("confirm")
                            .expect("show the confirmation");
                        CloseOutcome::Pending
                    })
                    .expect("register the close handler");
                view! { <view /> }
            },
        )?;
        catalog.window(
            WindowSpec::new("confirm").confirmation_for("main"),
            |window| {
                window
                    .close_request()
                    .expect("read the request")
                    .expect("a request exists");
                view! { <view /> }
            },
        )?;
        Ok(())
    })
    .expect("declare the windows");
    let main = app.show("main").expect("show main");
    app.hide(main).expect("hide the target");
    app.dispatch_app_command("app.ping", CommandSource::Tray, Some(main))
        .expect("a hidden target is still valid");
    app.show("main").expect("restore the target");

    app.request_close(main).expect("begin the close epoch");
    app.dispatch_app_command("app.ping", CommandSource::Tray, Some(main))
        .expect("a suspended target is still valid");
    assert_eq!(runs.get(), 2);
}

/// 没有已提交界面的 runtime 里，应用命令删除被观察的 Todo 行时必须先同步
/// 应用级 `Memo` 的失效通知，并在 turn 收尾立即释放删除行的 `write_epochs` /
/// `field_writes` / 待清理集合，不得留到 runtime 结束。
///
/// 删除后仅剩有界的信号/过滤依赖推进标记，不按行增长，也不残留字段级条目。
#[test]
fn a_windowless_todo_delete_releases_the_deferred_write_history() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let (store, tracked, count_memo, title_memo) = app
        .setup(|| {
            let store = TodoStore::new();
            let tracked = signal(None::<zenui_runtime::model::RowId>);
            let s_count = store.clone();
            let count_memo = memo(move || s_count.rows(TodoFilter::All).len());
            let s_title = store.clone();
            let title_memo = memo(move || tracked.get().map(|row| s_title.title(row).get()));
            (store, tracked, count_memo, title_memo)
        })
        .expect("application setup");
    let seed_store = store.clone();
    app.on_app_command("todos.seed", move |_| {
        let (_, id) = seed_store.insert("row").expect("seed the row");
        tracked.set(Some(id));
        // 触发真实观察，使过滤依赖与该行字段依赖进入依赖图并安装提交观察者。
        assert_eq!(count_memo.get(), 1);
        assert_eq!(title_memo.get(), Some(Ok(String::from("row"))));
        seed_store
            .set_title(id, "edited")
            .expect("bump observed field");
    })
    .expect("register the seed command");
    let clear_store = store.clone();
    app.on_app_command("todos.clear", move |_| {
        clear_store.remove_all().expect("delete the rows");
    })
    .expect("register the clear command");
    let observed = Rc::new(Cell::new((usize::MAX, false)));
    let seen = Rc::clone(&observed);
    app.on_app_command("todos.probe", move |_| {
        seen.set((
            count_memo.get(),
            matches!(title_memo.get(), Some(Err(FieldError::MissingRow(_)))),
        ));
    })
    .expect("register the probe command");

    // 先求值过滤 Memo，使 `All` 过滤依赖与提交观察者在首次插入前就已驻留。
    app.dispatch_app_command("todos.probe", CommandSource::Tray, None)
        .expect("warm up filter dep");
    assert_eq!(observed.get(), (0, false));

    app.dispatch_app_command("todos.seed", CommandSource::Tray, None)
        .expect("seed without a window");
    let after_seed = app.storage_report();
    app.dispatch_app_command("todos.clear", CommandSource::Tray, None)
        .expect("delete without a window");

    let report = app.storage_report();
    assert_eq!(
        report.field_write_entries, 0,
        "a deletion with no mounted interface must not retain field attempts"
    );
    assert_eq!(
        report.pending_row_purges, 0,
        "a deletion with no mounted interface must settle the deferred purge immediately"
    );
    assert_eq!(
        after_seed.write_epoch_entries,
        report.write_epoch_entries + 1,
        "windowless clear must purge the observed row's bumped field epoch"
    );
    let baseline_epochs = report.write_epoch_entries;
    assert_eq!(
        baseline_epochs, 2,
        "only the tracked signal and observed All filter epoch remain: {baseline_epochs}"
    );
    app.dispatch_app_command("todos.probe", CommandSource::Tray, None)
        .expect("probe after first clear");
    assert_eq!(observed.get(), (0, true));

    // 第二个 seed/update/delete 周期不得让任一计数增长：行历史按删除结算。
    app.dispatch_app_command("todos.seed", CommandSource::Tray, None)
        .expect("seed again without a window");
    assert_eq!(
        app.storage_report().write_epoch_entries,
        baseline_epochs + 1
    );
    app.dispatch_app_command("todos.clear", CommandSource::Tray, None)
        .expect("delete again without a window");
    let report = app.storage_report();
    assert_eq!(report.field_write_entries, 0);
    assert_eq!(report.pending_row_purges, 0);
    assert_eq!(report.write_epoch_entries, baseline_epochs);
    app.dispatch_app_command("todos.probe", CommandSource::Tray, None)
        .expect("probe after second clear");
    assert_eq!(observed.get(), (0, true));
}

/// 有挂载界面时，应用命令的 changed 来自已提交影子；等值重复命令保持沉默。
#[test]
fn a_windowed_app_command_reports_the_committed_change_and_no_reveal() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let status = app
        .setup(|| signal(String::from("idle")))
        .expect("create the status signal");
    app.on_app_command("app.write", move |_| status.set(String::from("live")))
        .expect("register the write command");
    app.declare_windows(move |catalog| {
        catalog.window(WindowSpec::new("main").primary(), move |_| {
            view! { <view><text aria:label="app-status">{status}</text></view> }
        })?;
        Ok(())
    })
    .expect("declare the window");
    let main = app.show("main").expect("show main");

    let report = app
        .dispatch_app_command("app.write", CommandSource::Tray, Some(main))
        .expect("the command runs");
    assert!(
        report.changed(),
        "the command's rendered write is a committed change"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "a plain text publish moves no focus, caret or composition"
    );
    assert_eq!(text_of(&app, main, "app-status"), "live");

    let equal = app
        .dispatch_app_command("app.write", CommandSource::Tray, Some(main))
        .expect("the equal command runs");
    assert!(
        !equal.changed(),
        "an equal committed frame is not a presentation change"
    );
}

/// 没有挂载界面时命令写入不产生帧：报告保持未改变，但状态已提交，随后
/// 打开窗口即可看到。
#[test]
fn a_windowless_app_command_reports_no_change_although_it_commits_state() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let status = app
        .setup(|| signal(String::from("idle")))
        .expect("create the status signal");
    app.on_app_command("app.write", move |_| status.set(String::from("live")))
        .expect("register the write command");

    let report = app
        .dispatch_app_command("app.write", CommandSource::Tray, None)
        .expect("the windowless command runs");
    assert!(
        !report.changed(),
        "a write without a mounted tree publishes no frame"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "a windowless command reveals nothing"
    );

    app.declare_windows(move |catalog| {
        catalog.window(WindowSpec::new("main").primary(), move |_| {
            view! { <view><text aria:label="app-status">{status}</text></view> }
        })?;
        Ok(())
    })
    .expect("declare the window");
    let main = app.show("main").expect("show main");
    assert_eq!(
        text_of(&app, main, "app-status"),
        "live",
        "the windowless command committed the state"
    );

    let windowed = app
        .dispatch_app_command("app.write", CommandSource::Tray, Some(main))
        .expect("the windowed repeat runs");
    assert!(
        !windowed.changed(),
        "the equal follow-up write stays silent"
    );
}

/// 应用命令的收尾把焦点从被禁用的输入移走：changed 与 focus reveal 都
/// 来自已提交影子。
#[test]
fn a_windowed_app_command_that_moves_focus_reports_the_committed_focus_reveal() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let (disabled, is_disabled) = app
        .setup(|| {
            let disabled = signal(false);
            let is_disabled = memo(move || disabled.get());
            (disabled, is_disabled)
        })
        .expect("create the disabled signal");
    app.on_app_command("app.disable", move |_| disabled.set(true))
        .expect("register the disable command");
    app.declare_windows(move |catalog| {
        catalog.window(WindowSpec::new("main").primary(), move |_| {
            view! {
                <view>
                    <text-input aria:label="app-editor" disabled={is_disabled} />
                    <button aria:label="app-other">"Other"</button>
                </view>
            }
        })?;
        Ok(())
    })
    .expect("declare the window");
    let main = app.show("main").expect("show main");
    let editor = app
        .presentation()
        .expect("snapshot")
        .find_label("app-editor")
        .expect("editor")
        .id();
    app.focus_node(editor).expect("focus the editor");

    let report = app
        .dispatch_app_command("app.disable", CommandSource::Tray, Some(main))
        .expect("the command runs");
    assert!(
        report.changed(),
        "disabling the focused input commits a new frame"
    );
    let reveal = report.reveal();
    assert!(
        reveal.focus_changed(),
        "the committed focus settlement is a focus reveal"
    );
    assert!(
        !reveal.caret_changed(),
        "focus moved to another element; caret values are not comparable"
    );
    assert!(
        !reveal.composition_changed(),
        "the command composes nothing"
    );
    assert_ne!(
        app.presentation().expect("snapshot").focus(),
        Some(editor),
        "the committed focus left the disabled editor"
    );
}
