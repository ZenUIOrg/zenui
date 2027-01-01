#![allow(unused_braces)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use zenui::RuntimeDiagnostic;
use zenui::prelude::*;
use zenui_demo::{TodoApp, TodoState};

#[test]
fn catalog_declaration_validates_and_mounts_nothing() {
    let mut app = Runtime::with_clock(FakeClock::new());

    let error = app
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new("main"), |_| view! { <view /> })?;
            Ok(())
        })
        .expect_err("a catalog needs a primary window");
    assert_eq!(error, CatalogError::MissingPrimary);

    let error = app
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new("main").primary(), |_| view! { <view /> })?;
            catalog.window(WindowSpec::new("main"), |_| view! { <view /> })?;
            Ok(())
        })
        .expect_err("a duplicate key is rejected at declaration");
    assert_eq!(error, CatalogError::DuplicateKey("main"));

    let error = app
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new("a").primary(), |_| view! { <view /> })?;
            catalog.window(WindowSpec::new("b").primary(), |_| view! { <view /> })?;
            Ok(())
        })
        .expect_err("the catalog has one primary");
    assert_eq!(error, CatalogError::MultiplePrimaries);

    assert!(
        app.presentation().is_err(),
        "failed declarations mounted nothing"
    );

    let runs = Rc::new(Cell::new(0));
    let counter = runs.clone();
    app.declare_windows(move |catalog| {
        catalog.window(WindowSpec::new("main").primary(), move |_| {
            counter.set(counter.get() + 1);
            view! { <text>"main"</text> }
        })?;
        Ok(())
    })
    .expect("valid catalog");
    assert_eq!(app.primary_key(), Some("main"));
    assert_eq!(runs.get(), 0, "declaration does not run factories");
    assert!(
        app.presentation().is_err(),
        "declaration does not mount a tree"
    );

    let error = app
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new("other").primary(), |_| view! { <view /> })?;
            Ok(())
        })
        .expect_err("a catalog is declared once");
    assert_eq!(error, CatalogError::AlreadyDeclared);

    app.show("main").expect("show the primary window");
    assert_eq!(runs.get(), 1);
    let error = app.show("missing").expect_err("unknown window");
    assert_eq!(error, WindowError::UnknownWindow("missing"));

    let mut adhoc = Runtime::with_clock(FakeClock::new());
    adhoc
        .open_window("adhoc", |_| view! { <view /> })
        .expect("open an ad-hoc window");
    let error = adhoc
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new("main").primary(), |_| view! { <view /> })?;
            Ok(())
        })
        .expect_err("the catalog must precede window factories");
    assert_eq!(error, CatalogError::DeclaredAfterWindow);
}

#[test]
fn a_declared_catalog_rejects_the_ad_hoc_open_path() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| view! { <view /> })?;
        Ok(())
    })
    .expect("catalog");
    let error = app
        .open_window("adhoc", |_| view! { <view /> })
        .expect_err("a catalog owns the open path");
    assert!(matches!(error, WindowError::State(_)));
}

#[test]
fn show_retries_after_a_factory_failure() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let attempts = Rc::new(Cell::new(0));
    let counter = attempts.clone();
    app.declare_windows(move |catalog| {
        catalog.window(WindowSpec::new("main").primary(), move |_| {
            counter.set(counter.get() + 1);
            if counter.get() == 1 {
                Err(MountError::Component("first open failed"))
            } else {
                view! { <text>"recovered"</text> }
            }
        })?;
        Ok(())
    })
    .expect("catalog");

    let error = app.show("main").expect_err("the first factory fails");
    assert_eq!(
        error,
        WindowError::Mount(MountError::Component("first open failed"))
    );
    assert!(app.presentation().is_err(), "a failed show mounted nothing");

    let window = app.show("main").expect("retry the factory");
    assert_eq!(window.activation(), 2);
    assert_eq!(attempts.get(), 2);
    let snapshot = app.presentation_of(window).expect("snapshot");
    assert!(
        snapshot
            .elements()
            .any(|element| element.text() == "recovered")
    );
}

#[test]
fn a_queued_show_factory_failure_is_a_typed_diagnostic_and_does_not_block_later_requests() {
    let opened = Rc::new(Cell::new(0));
    let opened_details = opened.clone();
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(move |catalog| {
        catalog.window(WindowSpec::new("main").primary(), |window| {
            view! {
                <view>
                    <button
                        aria:label="open-broken"
                        on:click={move || {
                            window
                                .request_show("broken")
                                .expect("queue the failing window");
                        }}
                    >"Broken"</button>
                    <button
                        aria:label="open-details"
                        on:click={move || {
                            window
                                .request_show("details")
                                .expect("queue the details window");
                        }}
                    >"Details"</button>
                </view>
            }
        })?;
        catalog.window(WindowSpec::new("broken"), |_| {
            Err(MountError::Component("broken factory"))
        })?;
        catalog.window(WindowSpec::new("details"), move |_| {
            opened_details.set(opened_details.get() + 1);
            view! { <text>"details"</text> }
        })?;
        Ok(())
    })
    .expect("catalog");
    let main = app.show("main").expect("show main");
    assert!(app.take_diagnostics().is_empty(), "mounting is clean");

    app.click_label("open-broken")
        .expect("queue the failing show");
    app.click_label("open-details")
        .expect("queue the details show");
    let error = app
        .apply_window_requests()
        .expect_err("the failed factory remains an entry-level typed error");
    assert_eq!(
        error,
        WindowError::Mount(MountError::Component("broken factory"))
    );
    assert!(app.window_alive(main), "the source window is unaffected");
    assert_eq!(
        opened.get(),
        1,
        "settlement continues with the later queued request"
    );
    assert_eq!(app.windows().len(), 2);

    let diagnostics = app.take_diagnostics_with_windows();
    assert!(
        diagnostics.iter().any(|(window, diagnostic)| {
            *window == Some("broken")
                && matches!(
                    diagnostic,
                    RuntimeDiagnostic::WindowRequestFailed(WindowError::Mount(
                        MountError::Component(message)
                    )) if *message == "broken factory"
                )
        }),
        "the queued factory failure is a typed, window-attributed diagnostic: {diagnostics:?}"
    );
    assert!(app.presentation().is_ok(), "the runtime remains usable");
}

#[test]
fn show_rejects_a_mounted_headless_root() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| view! { <view /> })?;
        Ok(())
    })
    .expect("catalog");
    app.mount(|| view! { <text>"root"</text> })
        .expect("mount the headless root");
    let error = app.show("main").expect_err("root and windows do not mix");
    assert!(matches!(error, WindowError::State(_)));
}

#[test]
fn catalog_windows_get_runtime_global_activation_ids() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! {
                <view>
                    <button aria:label="mine">"Mine"</button>
                </view>
            }
        })?;
        catalog.window(WindowSpec::new("details"), |_| view! { <view /> })?;
        Ok(())
    })
    .expect("catalog");

    let main = app.show("main").expect("show main");
    let details = app.show("details").expect("show details");
    assert_eq!(main.activation(), 1);
    assert_eq!(
        details.activation(),
        1,
        "both windows are the first open of their catalog key"
    );
    assert_ne!(
        main.activation_id(),
        details.activation_id(),
        "activation ids are runtime-global, not catalog-local"
    );
    assert_eq!(main.runtime_id(), details.runtime_id());
    assert_eq!(
        ActivationId::from_bits(main.activation_id().to_bits()),
        main.activation_id(),
        "the provider can round-trip the packed identity"
    );
    assert_eq!(main.activation_id().generation(), 1);
    let node = app
        .presentation_of(main)
        .expect("snapshot")
        .find_label("mine")
        .expect("the button")
        .id();
    assert_eq!(
        node.runtime_id(),
        main.runtime_id(),
        "a NodeId exposes the runtime that minted it"
    );

    app.close_window(main).expect("close main");
    let reopened = app.show("main").expect("reopen main");
    assert_eq!(
        reopened.activation(),
        2,
        "the key's open generation advances"
    );
    assert_ne!(
        reopened.activation_id().slot(),
        main.activation_id().slot(),
        "a reopened window gets a fresh runtime slot"
    );
}

#[test]
fn presentation_of_rejects_a_window_from_another_runtime() {
    fn shown() -> (Runtime, WindowCtx) {
        let mut app = Runtime::with_clock(FakeClock::new());
        app.declare_windows(|catalog| {
            catalog.window(WindowSpec::new("main").primary(), |_| view! { <view /> })?;
            Ok(())
        })
        .expect("catalog");
        let window = app.show("main").expect("show");
        (app, window)
    }

    let (first, _) = shown();
    let (_second, foreign) = shown();
    assert_eq!(
        first.presentation_of(foreign),
        Err(WindowError::WrongRuntime)
    );
}

#[test]
fn show_focuses_a_visible_window_and_reopen_uses_a_new_activation() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let runs = Rc::new(RefCell::new(Vec::<&'static str>::new()));
    let main_runs = runs.clone();
    let details_runs = runs.clone();
    app.declare_windows(move |catalog| {
        catalog.window(WindowSpec::new("main").primary(), move |_| {
            main_runs.borrow_mut().push("main");
            view! { <text>"main"</text> }
        })?;
        catalog.window(WindowSpec::new("details"), move |_| {
            details_runs.borrow_mut().push("details");
            view! { <text>"details"</text> }
        })?;
        Ok(())
    })
    .expect("catalog");

    let main = app.show("main").expect("show main");
    assert_eq!(main.activation(), 1);
    assert_eq!(
        app.focused_window().map(|window| window.key()),
        Some("main")
    );
    let again = app.show("main").expect("focus the visible window");
    assert_eq!(again.activation(), main.activation());
    assert_eq!(runs.borrow().as_slice(), ["main"]);

    let details = app.show("details").expect("show details");
    assert_eq!(details.activation(), 1);
    assert_eq!(
        app.focused_window().map(|window| window.key()),
        Some("details")
    );
    let main_again = app.show("main").expect("focus main again");
    assert_eq!(main_again.activation(), 1);
    assert_eq!(runs.borrow().as_slice(), ["main", "details"]);
    assert_eq!(
        app.focused_window().map(|window| window.key()),
        Some("main")
    );

    app.close_window(details).expect("close details");
    assert!(!app.window_alive(details));
    assert_eq!(
        app.presentation_of(details),
        Err(WindowError::Stale),
        "a closed window has no snapshot"
    );
    let reopened = app.show("details").expect("reopen details");
    assert_eq!(reopened.activation(), 2);
    assert_eq!(runs.borrow().as_slice(), ["main", "details", "details"]);
    assert_eq!(
        app.focused_window().map(|window| window.key()),
        Some("details")
    );
}

#[test]
fn two_windows_share_state_but_keep_their_own_focus_and_snapshot() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let (shared, draft_a, draft_b) = app
        .setup(|| {
            (
                signal(String::from("initial")),
                signal(String::from("draft-a")),
                signal(String::from("draft-b")),
            )
        })
        .expect("application setup");
    app.declare_windows(move |catalog| {
        catalog.window(WindowSpec::new("a").primary(), move |_| {
            view! {
                <view>
                    <text aria:label="a-shared">{shared}</text>
                    <text-input aria:label="a-input" value={draft_a} />
                    <button
                        aria:label="a-update"
                        on:click={move || shared.set(String::from("from-a"))}
                    >"A"</button>
                </view>
            }
        })?;
        catalog.window(WindowSpec::new("b"), move |_| {
            view! {
                <view>
                    <text aria:label="b-shared">{shared}</text>
                    <text-input aria:label="b-input" value={draft_b} />
                </view>
            }
        })?;
        Ok(())
    })
    .expect("catalog");

    let a = app.show("a").expect("show a");
    let b = app.show("b").expect("show b");
    let a_snapshot = app.presentation_of(a).expect("a snapshot");
    let b_snapshot = app.presentation_of(b).expect("b snapshot");
    assert_eq!(
        a_snapshot.find_label("a-shared").expect("a text").text(),
        "initial"
    );
    assert_eq!(
        b_snapshot.find_label("b-shared").expect("b text").text(),
        "initial"
    );

    let a_input = a_snapshot.find_label("a-input").expect("a input").id();
    let b_input = b_snapshot.find_label("b-input").expect("b input").id();
    app.focus_node(a_input).expect("focus a");
    app.focus_node(b_input).expect("focus b");
    assert_eq!(
        app.presentation_of(a).expect("a snapshot").focus(),
        Some(a_input),
        "focus in b does not move focus in a"
    );
    assert_eq!(
        app.presentation_of(b).expect("b snapshot").focus(),
        Some(b_input)
    );

    app.set_caret("a-input", 2);
    assert_eq!(app.caret("a-input"), Some(2));
    let a_snapshot = app.presentation_of(a).expect("a snapshot");
    assert_eq!(
        a_snapshot
            .find_label("a-input")
            .expect("a input")
            .edit()
            .expect("a edit state")
            .caret(),
        2
    );
    let b_snapshot = app.presentation_of(b).expect("b snapshot");
    assert_eq!(
        b_snapshot
            .find_label("b-input")
            .expect("b input")
            .edit()
            .expect("b edit state")
            .caret(),
        0,
        "per-window caret state is independent"
    );

    app.click_label("a-update").expect("update from a");
    assert_eq!(
        app.presentation_of(a)
            .expect("a snapshot")
            .find_label("a-shared")
            .expect("a text")
            .text(),
        "from-a"
    );
    assert_eq!(
        app.presentation_of(b)
            .expect("b snapshot")
            .find_label("b-shared")
            .expect("b text")
            .text(),
        "from-a",
        "a shared model change reaches both windows"
    );
}

#[test]
fn two_todo_windows_share_the_application_state() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let state = app.setup(TodoState::new).expect("application setup");
    app.declare_windows(move |catalog| {
        let main_state = state.clone();
        catalog.window(WindowSpec::new("main").primary(), move |window| {
            let st = main_state.clone();
            view! { <TodoApp window={window} state={st} /> }
        })?;
        let details_state = state;
        catalog.window(WindowSpec::new("details"), move |window| {
            let st = details_state.clone();
            view! { <TodoApp window={window} state={st} /> }
        })?;
        Ok(())
    })
    .expect("catalog");

    let main = app.show("main").expect("show main");
    let details = app.show("details").expect("show details");
    app.input("What needs to be done?", "Alpha")
        .expect("type into the focused details window");
    app.submit("Add task").expect("submit from details");

    for window in [main, details] {
        let snapshot = app.presentation_of(window).expect("snapshot");
        assert!(
            snapshot.elements().any(|element| element.text() == "Alpha"),
            "both Todo windows show the shared row"
        );
        assert!(
            snapshot
                .elements()
                .any(|element| element.text() == "1 remaining"),
            "both Todo windows show the shared derived count"
        );
    }

    app.change("Complete Alpha", true)
        .expect("complete the task");
    app.click_text("Active").expect("switch the shared filter");
    for window in [main, details] {
        let snapshot = app.presentation_of(window).expect("snapshot");
        assert!(
            !snapshot.elements().any(|element| element.text() == "Alpha"),
            "the shared Active filter hides the completed row in both windows"
        );
        assert!(
            snapshot
                .elements()
                .any(|element| element.text() == "0 remaining")
        );
    }
}

#[test]
fn dispatch_and_tasks_belong_to_their_window() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let (a_result, b_result, app_result) = app
        .setup(|| {
            (
                signal(String::from("idle")),
                signal(String::from("idle")),
                signal(String::from("idle")),
            )
        })
        .expect("application setup");
    app.declare_windows(move |catalog| {
        catalog.window(WindowSpec::new("a").primary(), move |window| {
            let window_scope = window.task_scope();
            let app_scope = window.app_task_scope();
            view! {
                <view>
                    <text aria:label="a-result">{a_result}</text>
                    <text aria:label="app-result">{app_result}</text>
                    <button aria:label="a-task" on:click={move || {
                        if let Ok(task) = window_scope.spawn(|_| String::from("a-done")) {
                            let _ = task.on_done(move |value| {
                                a_result.set(value);
                                Ok(())
                            });
                        }
                    }}>"A task"</button>
                    <button aria:label="a-app-task" on:click={move || {
                        if let Ok(task) = app_scope.spawn(|_| String::from("app-done")) {
                            let _ = task.on_done(move |value| {
                                app_result.set(value);
                                Ok(())
                            });
                        }
                    }}>"App task"</button>
                </view>
            }
        })?;
        catalog.window(WindowSpec::new("b"), move |window| {
            let window_scope = window.task_scope();
            view! {
                <view>
                    <text aria:label="b-result">{b_result}</text>
                    <button aria:label="b-slow" on:click={move || {
                        if let Ok(task) = window_scope.spawn(|token| {
                            while !token.is_cancelled() {
                                std::thread::sleep(std::time::Duration::from_millis(1));
                            }
                            String::from("late-b")
                        }) {
                            let _ = task.on_done(move |value| {
                                b_result.set(value);
                                Ok(())
                            });
                        }
                    }}>"B slow"</button>
                </view>
            }
        })?;
        Ok(())
    })
    .expect("catalog");

    let a = app.show("a").expect("show a");
    let b = app.show("b").expect("show b");
    let a_snapshot = app.presentation_of(a).expect("a snapshot");
    let a_task = a_snapshot.find_label("a-task").expect("a task").id();
    let app_task = a_snapshot.find_label("a-app-task").expect("app task").id();
    let b_snapshot = app.presentation_of(b).expect("b snapshot");
    let b_slow = b_snapshot.find_label("b-slow").expect("b slow").id();

    app.click_node(a_task).expect("start a window task");
    app.settle_tasks().expect("deliver a window task");
    assert_eq!(
        app.presentation_of(a)
            .expect("a snapshot")
            .find_label("a-result")
            .expect("a result")
            .text(),
        "a-done"
    );

    app.click_node(app_task).expect("start an app task");
    app.click_node(b_slow).expect("start a slow b task");
    app.close_window(b)
        .expect("close b before its task finishes");
    assert_eq!(app.node_status(b_slow), NodeStatus::Stale);
    assert_eq!(
        app.click_node(b_slow),
        Err(DispatchError::StaleNode(b_slow))
    );
    app.close_window(a)
        .expect("close a while its app task runs");

    let report = app.settle_tasks().expect("settle remaining tasks");
    assert_eq!(report.delivered, 1, "the cancelled b result is discarded");
    let reopened = app.show("a").expect("reopen a");
    let snapshot = app.presentation_of(reopened).expect("a snapshot");
    assert_eq!(
        snapshot.find_label("a-result").expect("a result").text(),
        "a-done",
        "application state survives the window"
    );
    assert_eq!(
        snapshot
            .find_label("app-result")
            .expect("app result")
            .text(),
        "app-done",
        "the app-owned task survives the window that started it"
    );
}

#[test]
fn specs_carry_titles_and_sizes_and_live_windows_are_enumerable() {
    let defaults = WindowSpec::new("plain");
    assert_eq!(defaults.key(), "plain");
    assert_eq!(defaults.title(), "plain");
    assert_eq!(defaults.size(), (900, 700));
    assert!(!defaults.is_primary());

    let spec = WindowSpec::new("main")
        .primary()
        .titled("Main window")
        .sized(640, 480);
    assert_eq!(spec.title(), "Main window");
    assert_eq!(spec.size(), (640, 480));
    assert!(spec.is_primary());

    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(spec, |_| view! { <text>"main"</text> })?;
        catalog.window(
            WindowSpec::new("second").titled("Details").sized(320, 240),
            |_| view! { <text>"details"</text> },
        )?;
        Ok(())
    })
    .expect("catalog");

    assert!(app.windows().is_empty(), "declaration mounts nothing");
    let main = app.show("main").expect("show main");
    let second = app.show("second").expect("show second");
    let windows = app.windows();
    assert_eq!(windows.len(), 2, "both windows are live");
    assert_eq!(windows[0].window, main);
    assert_eq!(windows[0].spec.title(), "Main window");
    assert_eq!(windows[0].spec.size(), (640, 480));
    assert!(windows[0].visible);
    assert_eq!(windows[1].window, second);
    assert_eq!(windows[1].spec.title(), "Details");
    assert_eq!(windows[1].spec.size(), (320, 240));
    assert!(windows[1].visible);

    app.hide(second).expect("hide second");
    let windows = app.windows();
    assert_eq!(windows.len(), 2, "hide keeps the activation");
    assert!(windows[1].window == second);
    assert!(!windows[1].visible);

    app.close_window(main).expect("close main");
    let windows = app.windows();
    assert_eq!(windows.len(), 1);
    assert_eq!(windows[0].window, second);
    assert!(!windows[0].visible, "main was closed, second stays hidden");
}

#[test]
fn window_revision_tracks_open_hide_show_and_close() {
    let mut app = Runtime::with_clock(FakeClock::new());
    assert_eq!(app.window_revision(), 0);

    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <view /> }
        })?;
        Ok(())
    })
    .expect("catalog");
    assert_eq!(
        app.window_revision(),
        0,
        "declaration changes no native state"
    );

    let main = app.show("main").expect("show main");
    let after_open = app.window_revision();
    assert!(after_open > 0, "opening a window bumps the revision");

    let focused = app.show("main").expect("show focuses the same window");
    assert_eq!(focused, main);
    assert_eq!(
        app.window_revision(),
        after_open,
        "focusing an already visible window changes nothing"
    );

    app.hide(main).expect("hide");
    let after_hide = app.window_revision();
    assert!(after_hide > after_open, "hiding bumps the revision");
    app.hide(main).expect("hide is idempotent");
    assert_eq!(
        app.window_revision(),
        after_hide,
        "hiding twice changes nothing"
    );

    app.show("main").expect("restore");
    let after_show = app.window_revision();
    assert!(after_show > after_hide, "showing bumps the revision");
    app.close_window(main).expect("close");
    assert!(
        app.window_revision() > after_show,
        "closing bumps the revision"
    );
    assert!(app.windows().is_empty(), "a closed window is not live");
}

#[test]
fn focus_traversal_and_blur_are_scoped_to_the_window() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! {
                <view>
                    <text-input aria:label="main-a" />
                    <text-input aria:label="main-b" />
                </view>
            }
        })?;
        catalog.window(WindowSpec::new("second"), |_| {
            view! {
                <view>
                    <text-input aria:label="second-a" />
                    <text-input aria:label="second-b" />
                </view>
            }
        })?;
        catalog.window(
            WindowSpec::new("empty"),
            |_| view! { <text>"no controls"</text> },
        )?;
        Ok(())
    })
    .expect("catalog");

    let main = app.show("main").expect("show main");
    let second = app.show("second").expect("show second");
    let empty = app.show("empty").expect("show empty");
    let main_snapshot = app.presentation_of(main).expect("main snapshot");
    let main_a = main_snapshot.find_label("main-a").expect("main a").id();
    let main_b = main_snapshot.find_label("main-b").expect("main b").id();
    let second_snapshot = app.presentation_of(second).expect("second snapshot");
    let second_a = second_snapshot
        .find_label("second-a")
        .expect("second a")
        .id();
    let second_b = second_snapshot
        .find_label("second-b")
        .expect("second b")
        .id();

    app.focus_node(main_a).expect("focus main a");
    app.focus_node(second_a).expect("focus second a");
    assert_eq!(
        app.presentation_of(main).expect("snapshot").focus(),
        Some(main_a)
    );
    assert_eq!(
        app.presentation_of(second).expect("snapshot").focus(),
        Some(second_a)
    );

    app.focus_next_in(main).expect("tab inside main");
    assert_eq!(
        app.presentation_of(main).expect("snapshot").focus(),
        Some(main_b),
        "main advances its own focus order"
    );
    assert_eq!(
        app.presentation_of(second).expect("snapshot").focus(),
        Some(second_a),
        "the other window keeps its focus"
    );

    app.blur_in(main).expect("blur main");
    assert_eq!(app.presentation_of(main).expect("snapshot").focus(), None);
    assert_eq!(
        app.presentation_of(second).expect("snapshot").focus(),
        Some(second_a),
        "blurring main does not touch second"
    );

    app.focus_previous_in(second)
        .expect("shift-tab inside second");
    assert_eq!(
        app.presentation_of(second).expect("snapshot").focus(),
        Some(second_b),
        "second wraps within its own focus order"
    );

    app.focus_next_in(empty)
        .expect("a window without focusable controls ignores Tab");
    assert_eq!(
        app.presentation_of(empty).expect("empty snapshot").focus(),
        None
    );

    app.close_window(main).expect("close main");
    assert_eq!(app.focus_next_in(main), Err(WindowError::Stale));

    let mut other = Runtime::with_clock(FakeClock::new());
    let foreign = other
        .open_window("foreign", |_| view! { <view /> })
        .expect("open a foreign window");
    assert_eq!(app.focus_next_in(foreign), Err(WindowError::WrongRuntime));
}

#[test]
fn window_requests_open_focus_hide_and_close_from_handlers() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let runs = Rc::new(Cell::new(0));
    let details_ctx = Rc::new(Cell::new(None));
    let counter = runs.clone();
    let seen = details_ctx.clone();
    app.declare_windows(move |catalog| {
        catalog.window(WindowSpec::new("main").primary(), |window| {
            view! {
                <view>
                    <button
                        aria:label="open-details"
                        on:click={move || {
                            window.request_show("details").expect("queue show");
                        }}
                    >"Open"</button>
                    <button
                        aria:label="close-main"
                        on:click={move || {
                            window.request_close().expect("queue close");
                        }}
                    >"Close"</button>
                </view>
            }
        })?;
        catalog.window(WindowSpec::new("details"), move |window| {
            counter.set(counter.get() + 1);
            seen.set(Some(window));
            view! {
                <view>
                    <text aria:label="details-body">"details"</text>
                    <button
                        aria:label="hide-details"
                        on:click={move || {
                            window.request_hide().expect("queue hide");
                        }}
                    >"Hide"</button>
                    <button
                        aria:label="close-details"
                        on:click={move || {
                            window.request_close().expect("queue close");
                        }}
                    >"Close"</button>
                </view>
            }
        })?;
        Ok(())
    })
    .expect("catalog");

    let main = app.show("main").expect("show main");
    app.click_label("open-details").expect("queue details");
    assert_eq!(
        app.windows().len(),
        1,
        "a request waits for the settle step"
    );
    app.apply_window_requests().expect("apply the show request");
    let details = details_ctx.get().expect("the details factory ran");
    assert_eq!(app.windows().len(), 2);
    assert!(app.window_alive(details) && app.window_visible(details));
    assert_eq!(app.focused_window(), Some(details));

    app.focus("open-details").expect("focus the main window");
    assert_eq!(app.focused_window(), Some(main));
    app.click_label("open-details")
        .expect("focus the open details");
    app.apply_window_requests()
        .expect("apply the focus request");
    assert_eq!(runs.get(), 1, "a visible target is focused, not remounted");
    assert_eq!(details_ctx.get(), Some(details));
    assert_eq!(
        app.focused_window(),
        Some(details),
        "the request refocuses the visible target"
    );

    app.click_label("hide-details").expect("queue hide");
    app.apply_window_requests().expect("apply the hide request");
    assert!(app.window_alive(details));
    assert!(!app.window_visible(details));
    assert_eq!(app.focused_window(), Some(main));

    app.click_label("open-details")
        .expect("show the hidden details");
    app.apply_window_requests().expect("apply the show request");
    assert!(app.window_visible(details));
    assert_eq!(app.focused_window(), Some(details));
    assert_eq!(
        runs.get(),
        1,
        "showing a hidden window keeps its activation"
    );

    app.click_label("close-details")
        .expect("queue the details close");
    app.apply_window_requests()
        .expect("apply the close request");
    assert!(!app.window_alive(details));
    assert_eq!(app.windows().len(), 1);
    assert_eq!(app.focused_window(), Some(main));

    app.click_label("open-details").expect("reopen details");
    app.apply_window_requests().expect("apply the reopen");
    let reopened = details_ctx.get().expect("the factory ran again");
    assert_ne!(reopened, details);
    assert!(reopened.activation() > details.activation());
    assert_eq!(runs.get(), 2);

    app.click_label("close-details")
        .expect("queue closing the details");
    app.apply_window_requests().expect("apply the close");
    assert_eq!(app.windows().len(), 1);
    app.click_label("close-main")
        .expect("queue closing the main window");
    app.apply_window_requests().expect("apply the close");
    assert!(app.windows().is_empty());
}

#[test]
fn window_requests_check_phase_catalog_and_source_liveness() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let setup_probe = Rc::new(RefCell::new(None));
    let setup_outcome = setup_probe.clone();
    let handler_probe = Rc::new(RefCell::new(None));
    let handler_outcome = handler_probe.clone();
    let handler_click = handler_probe.clone();
    app.declare_windows(move |catalog| {
        catalog.window(WindowSpec::new("main").primary(), move |window| {
            *setup_outcome.borrow_mut() = Some(window.request_hide());
            let handler_click = handler_click.clone();
            view! {
                <view>
                    <button
                        aria:label="bad"
                        on:click={move || {
                            *handler_click.borrow_mut() = Some(window.request_show("missing"));
                        }}
                    >"Bad"</button>
                    <button
                        aria:label="queue"
                        on:click={move || {
                            window.request_show("details").expect("queue");
                        }}
                    >"Queue"</button>
                </view>
            }
        })?;
        catalog.window(
            WindowSpec::new("details"),
            |_| view! { <text>"details"</text> },
        )?;
        Ok(())
    })
    .expect("catalog");

    let main = app.show("main").expect("show main");
    assert!(
        matches!(
            setup_probe.borrow().as_ref(),
            Some(Err(WindowError::State(_)))
        ),
        "a factory runs in Setup and cannot queue window requests"
    );

    app.click_label("bad").expect("click the bad action");
    assert_eq!(
        handler_outcome.borrow().as_ref(),
        Some(&Err(WindowError::UnknownWindow("missing"))),
        "the catalog key is checked before the request is queued"
    );
    app.apply_window_requests()
        .expect("a rejected request queues nothing");

    app.click_label("queue").expect("queue showing details");
    app.close_window(main)
        .expect("close the source before settling");
    app.apply_window_requests()
        .expect("a request from a closed source is dropped");
    assert!(
        app.windows().is_empty(),
        "a stale source cannot open another window"
    );
}

/// 条件分支持有的 signal；分支卸载后句柄仍在，但槽位已经释放。
#[component]
fn SentinelSignal(slot: Rc<RefCell<Option<Signal<i32>>>>) -> MountResult<MountPlan> {
    *slot.borrow_mut() = Some(signal(0));
    view! { <text>"sentinel"</text> }
}

/// blur 处理器写入已释放的 sentinel（Context fault），并返回一个 handler Err。
#[component]
fn FaultingBlurWindow(slot: Rc<RefCell<Option<Signal<i32>>>>) -> MountResult<MountPlan> {
    let open = signal(true);
    let sentinel_child = Rc::clone(&slot);
    let sentinel_blur = Rc::clone(&slot);
    view! {
        <view>
            <button aria:label="drop" on:click={move || open.set(false)}>"Drop"</button>
            <Show when={open}>
                {{
                    let slot = Rc::clone(&sentinel_child);
                    ChildrenFactory::from(move || {
                        let slot = Rc::clone(&slot);
                        view! { <SentinelSignal slot={slot} /> }
                    })
                }}
            </Show>
            <button
                aria:label="target"
                on:blur={move |_event: &mut BlurEvent| -> Result<(), HandlerError> {
                    if let Some(sentinel) = *sentinel_blur.borrow() {
                        sentinel.set(1);
                    }
                    Err(HandlerError::new("blur refused"))
                }}
            >"Target"</button>
        </view>
    }
}

/// blur 的 typed flush 错误必须进入报告，而不是作为 `WindowError` 返回。
#[test]
fn a_blur_flush_fault_is_reported_and_the_window_stays_usable() {
    let slot: Rc<RefCell<Option<Signal<i32>>>> = Rc::new(RefCell::new(None));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows({
        let slot = Rc::clone(&slot);
        move |catalog| {
            let slot = Rc::clone(&slot);
            catalog.window(WindowSpec::new("main").primary(), move |_| {
                let slot = Rc::clone(&slot);
                view! { <FaultingBlurWindow slot={slot} /> }
            })?;
            Ok(())
        }
    })
    .expect("catalog");
    let window = app.show("main").expect("show the window");
    let target = app
        .presentation_of(window)
        .expect("snapshot")
        .find_label("target")
        .expect("the target button")
        .id();
    app.focus_node(target).expect("focus the target");
    assert!(
        slot.borrow().is_some(),
        "the mounted branch exposes the sentinel handle"
    );

    app.click_label("drop")
        .expect("unmount the sentinel branch");
    assert_eq!(
        app.presentation_of(window).expect("snapshot").focus(),
        Some(target),
        "a headless click does not move focus"
    );

    let report = app
        .blur_in(window)
        .expect("a flush fault is a report, not a WindowError");
    assert_eq!(
        app.presentation_of(window).expect("snapshot").focus(),
        None,
        "the blur still clears focus"
    );
    assert!(
        report.errors().iter().any(|error| matches!(
            error,
            TurnError::Reactive(ReactiveError::Context {
                operation: "Signal::set",
                ..
            })
        )),
        "the flush fault is in the report: {:?}",
        report.errors()
    );
    assert!(
        report.errors().iter().any(|error| matches!(
            error,
            TurnError::HandlerFailed(handler) if handler.message() == "blur refused"
        )),
        "the blur handler error shares the report: {:?}",
        report.errors()
    );
    assert_eq!(
        report.errors().len(),
        2,
        "the flush fault is reported exactly once: {:?}",
        report.errors()
    );

    app.focus_node(target)
        .expect("the runtime stays usable after the reported fault");
    assert_eq!(
        app.presentation_of(window).expect("snapshot").focus(),
        Some(target)
    );
}

/// 两个窗口各自持有自己的树：窗口 b 的输入保留了一次未发布的文本编辑，
/// 窗口 a 的受控复选框在自己的收尾里被绑定对齐回原值。刷新会结算所有
/// 脏树，同一个提交因此在 b 的树里发布保留帧；a 的 change 报告必须置位，
/// 即使被处理的元素与变化都不在 a 的树里。
#[test]
fn a_change_in_one_window_reports_a_kept_frame_published_in_another() {
    let armed = Rc::new(Cell::new(false));
    let mut app = Runtime::with_clock(FakeClock::new());
    {
        let armed = armed.clone();
        app.declare_windows(move |catalog| {
            catalog.window(WindowSpec::new("a").primary(), |_| {
                let checked = signal(false);
                view! {
                    <view>
                        <checkbox aria:label="cross-box" checked={checked} />
                    </view>
                }
            })?;
            let armed = armed.clone();
            catalog.window(WindowSpec::new("b"), move |_| {
                let armed = armed.clone();
                let sink = signal(0_i32);
                let lazy = memo(move || {
                    sink.set(1);
                    1_i32
                });
                view! {
                    <view>
                        <text-input
                            aria:label="cross-kept"
                            on:input={move |_next: String| {
                                if armed.get() {
                                    let _ = lazy.get();
                                }
                            }}
                        />
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("catalog");
    }
    let a = app.show("a").expect("show a");
    let b = app.show("b").expect("show b");
    let checkbox = app
        .presentation_of(a)
        .expect("a snapshot")
        .find_label("cross-box")
        .expect("checkbox")
        .id();
    let kept = app
        .presentation_of(b)
        .expect("b snapshot")
        .find_label("cross-kept")
        .expect("input")
        .id();
    app.focus_node(kept).expect("focus the kept input");
    app.type_text_node(kept, "ab").expect("type the base text");
    assert_eq!(app.caret("cross-kept"), Some(2));

    armed.set(true);
    let failed = app
        .type_text_node(kept, "X")
        .expect("the pre-refresh fault is contained");
    assert!(!failed.changed(), "the failed edit publishes no frame");
    assert_eq!(app.caret("cross-kept"), Some(3));

    armed.set(false);
    let report = app
        .change_node(checkbox, true)
        .expect("the controlled change in window a");
    assert!(
        report.is_ok(),
        "the change turn reports no error: {:?}",
        report.errors()
    );
    assert!(
        report.changed(),
        "the same flush publishes window b's kept text frame"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "window b's committed caret is not window a's reveal target"
    );
    assert_eq!(
        app.presentation_of(b)
            .expect("b snapshot")
            .find_label("cross-kept")
            .expect("input")
            .text_value(),
        Some("abX"),
        "the committed frame carries the kept edit"
    );
    assert_eq!(
        app.checked("cross-box"),
        Some(false),
        "the checked binding remains authoritative"
    );
}

/// 窗口 b 的未绑定输入反复留下未发布的编辑；窗口 a 里不移动焦点的
/// `focus_node` / `focus_next` / `blur()` 收尾 flush 每次都发布 b 的保留帧。
/// changed 必须报告这份跨窗口的已提交帧，reveal 仍只描述 a 的焦点树。
#[test]
fn focus_traversal_and_blur_report_kept_frames_published_in_another_window() {
    // 每一轮用独立的惰性 memo：第一次读取在 Memo 阶段写信号并留下故障，
    // 之后的轮次不能复用已缓存的 memo。
    let armed = Rc::new(Cell::new(0_u8));
    let mut app = Runtime::with_clock(FakeClock::new());
    {
        let armed = armed.clone();
        app.declare_windows(move |catalog| {
            catalog.window(WindowSpec::new("a").primary(), |_| {
                view! {
                    <view>
                        <button aria:label="cross-focus">"Focus"</button>
                    </view>
                }
            })?;
            let armed = armed.clone();
            catalog.window(WindowSpec::new("b"), move |_| {
                // factory 是可重入的 `Fn`：每次挂载都取一份新的故障开关。
                let armed = armed.clone();
                let sink_x = signal(0_i32);
                let lazy_x = memo(move || {
                    sink_x.set(1);
                    1_i32
                });
                let sink_y = signal(0_i32);
                let lazy_y = memo(move || {
                    sink_y.set(1);
                    1_i32
                });
                let sink_z = signal(0_i32);
                let lazy_z = memo(move || {
                    sink_z.set(1);
                    1_i32
                });
                view! {
                    <view>
                        <text-input
                            aria:label="cross-kept"
                            on:input={move |_next: String| match armed.get() {
                                1 => {
                                    let _ = lazy_x.get();
                                }
                                2 => {
                                    let _ = lazy_y.get();
                                }
                                3 => {
                                    let _ = lazy_z.get();
                                }
                                _ => {}
                            }}
                        />
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("catalog");
    }
    let a = app.show("a").expect("show a");
    let b = app.show("b").expect("show b");
    let focus = app
        .presentation_of(a)
        .expect("a snapshot")
        .find_label("cross-focus")
        .expect("button")
        .id();
    let kept = app
        .presentation_of(b)
        .expect("b snapshot")
        .find_label("cross-kept")
        .expect("input")
        .id();
    app.focus_node(focus).expect("focus the only control in a");
    app.type_text_node(kept, "ab").expect("type the base text");
    assert_eq!(app.caret("cross-kept"), Some(2));

    let commit_kept = |app: &mut Runtime, mode: u8, next: &str, caret: usize| {
        armed.set(mode);
        let failed = app
            .type_text_node(kept, next)
            .expect("the pre-refresh fault is contained");
        assert!(
            !failed.changed(),
            "the failed edit publishes no frame: errors={:?}",
            failed.errors()
        );
        assert_eq!(app.caret("cross-kept"), Some(caret));
        armed.set(0);
    };

    // 同一目标的 focus_node：a 的焦点不变，finalize 发布 b 的 abX/3。
    commit_kept(&mut app, 1, "X", 3);
    let report = app
        .focus_node(focus)
        .expect("re-focus the only control in a");
    assert!(
        report.changed(),
        "the focus finalize publishes window b's kept text frame"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "window b's committed caret is not window a's reveal target"
    );
    assert_eq!(
        app.presentation_of(b)
            .expect("b snapshot")
            .find_label("cross-kept")
            .expect("input")
            .text_value(),
        Some("abX")
    );

    // 单一控件的遍历：目标不变，finalize 发布 b 的 abXY/4。
    commit_kept(&mut app, 2, "Y", 4);
    let report = app.focus_next().expect("traverse the single control in a");
    assert!(
        report.changed(),
        "the traversal finalize publishes window b's kept text frame"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "the traversal keeps a's focus, so no reveal target moved"
    );
    assert_eq!(
        app.presentation_of(b)
            .expect("b snapshot")
            .find_label("cross-kept")
            .expect("input")
            .text_value(),
        Some("abXY")
    );

    // 先清空 a 的焦点（真实变化），再让无焦点的 blur() 发布 b 的 abXYZ/5。
    let cleared = app.blur().expect("clear a's focus");
    assert!(cleared.changed());
    assert!(cleared.reveal().focus_changed());
    commit_kept(&mut app, 3, "Z", 5);
    let report = app.blur().expect("blur without focus is contained");
    assert!(
        report.changed(),
        "the blur finalize publishes window b's kept text frame"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "no focus moved and b's caret is not window a's reveal target"
    );
    assert_eq!(app.focused(), None);
    assert_eq!(
        app.presentation_of(b)
            .expect("b snapshot")
            .find_label("cross-kept")
            .expect("input")
            .text_value(),
        Some("abXYZ")
    );
}

/// 窗口内没有焦点：`blur_in` 不移动焦点，但它的收尾 flush 发布同一窗口里
/// 未绑定输入保留的编辑。changed 必须报告这份已提交帧，reveal 为空。
#[test]
fn a_blur_in_without_focus_reports_the_kept_frame_its_finalize_publishes() {
    let armed = Rc::new(Cell::new(false));
    let mut app = Runtime::with_clock(FakeClock::new());
    {
        let armed = armed.clone();
        app.declare_windows(move |catalog| {
            catalog.window(WindowSpec::new("main").primary(), move |_| {
                // factory 是可重入的 `Fn`：每次挂载都取一份新的故障开关。
                let armed = armed.clone();
                let sink = signal(0_i32);
                let lazy = memo(move || {
                    sink.set(1);
                    1_i32
                });
                view! {
                    <text-input
                        aria:label="blur-kept"
                        on:input={move |_next: String| {
                            if armed.get() {
                                let _ = lazy.get();
                            }
                        }}
                    />
                }
            })?;
            Ok(())
        })
        .expect("catalog");
    }
    let window = app.show("main").expect("show the window");
    let kept = app
        .presentation_of(window)
        .expect("snapshot")
        .find_label("blur-kept")
        .expect("input")
        .id();
    app.type_text_node(kept, "ab").expect("type the base text");
    assert_eq!(app.caret("blur-kept"), Some(2));

    armed.set(true);
    let failed = app
        .type_text_node(kept, "X")
        .expect("the pre-refresh fault is contained");
    assert!(!failed.changed(), "the failed edit publishes no frame");
    assert_eq!(app.caret("blur-kept"), Some(3));
    armed.set(false);

    let revision = app
        .presentation_revision_of(window)
        .expect("window revision");
    let report = app.blur_in(window).expect("blur the window without focus");
    assert!(
        report.changed(),
        "the finalize publishes the kept text frame even though no focus moved"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "nothing is focused, so no committed focus/caret/preedit target moved"
    );
    assert_ne!(
        app.presentation_revision_of(window)
            .expect("window revision"),
        revision,
        "the finalize commits the dirty tree"
    );
    assert_eq!(
        app.presentation_of(window)
            .expect("snapshot")
            .find_label("blur-kept")
            .expect("input")
            .text_value(),
        Some("abX"),
        "the committed frame carries the kept edit"
    );
}

/// 窗口里唯一的可聚焦输入已经持有焦点：`focus_previous_in` 目标不变，但
/// 收尾 flush 发布同窗口保留的编辑；changed 与已提交 caret 显露必须报告它。
#[test]
fn a_single_control_focus_previous_in_reports_the_kept_frame_its_finalize_publishes() {
    let armed = Rc::new(Cell::new(false));
    let mut app = Runtime::with_clock(FakeClock::new());
    {
        let armed = armed.clone();
        app.declare_windows(move |catalog| {
            catalog.window(WindowSpec::new("main").primary(), move |_| {
                // factory 是可重入的 `Fn`：每次挂载都取一份新的故障开关。
                let armed = armed.clone();
                let sink = signal(0_i32);
                let lazy = memo(move || {
                    sink.set(1);
                    1_i32
                });
                view! {
                    <text-input
                        aria:label="prev-kept"
                        on:input={move |_next: String| {
                            if armed.get() {
                                let _ = lazy.get();
                            }
                        }}
                    />
                }
            })?;
            Ok(())
        })
        .expect("catalog");
    }
    let window = app.show("main").expect("show the window");
    let kept = app
        .presentation_of(window)
        .expect("snapshot")
        .find_label("prev-kept")
        .expect("input")
        .id();
    app.focus("prev-kept").expect("focus the only control");
    app.type_text_node(kept, "ab").expect("type the base text");
    assert_eq!(app.caret("prev-kept"), Some(2));

    armed.set(true);
    let failed = app
        .type_text_node(kept, "X")
        .expect("the pre-refresh fault is contained");
    assert!(!failed.changed(), "the failed edit publishes no frame");
    assert_eq!(app.caret("prev-kept"), Some(3));
    armed.set(false);

    let revision = app.presentation_revision_of(window).expect("revision");
    let report = app
        .focus_previous_in(window)
        .expect("traverse the single control backwards");
    assert!(
        report.changed(),
        "the traversal finalize publishes the kept text frame"
    );
    assert!(
        report.reveal().caret_changed(),
        "the committed caret moved from 2 to 3"
    );
    assert!(
        !report.reveal().focus_changed(),
        "the only control was already focused"
    );
    assert_ne!(
        app.presentation_revision_of(window).expect("revision"),
        revision,
        "the finalize commits the dirty tree"
    );
    let snapshot = app.presentation_of(window).expect("snapshot");
    let element = snapshot.find_label("prev-kept").expect("input");
    assert_eq!(
        element.text_value(),
        Some("abX"),
        "the committed frame carries the kept edit"
    );
    assert_eq!(
        element.edit().expect("edit state").caret(),
        3,
        "the committed frame carries the kept caret"
    );
}

/// 处理器排队的窗口请求是公开的“turn 后按 FIFO 结算”通道：请求在 turn
/// 内不运行 factory，`apply_window_requests` 按入队顺序依次显示。这条通道替代直接设置 `state.phase` 的 fake-FIFO 用例。
#[component]
fn WindowQueueHost(window: WindowCtx) -> MountResult<MountPlan> {
    view! {
        <view>
            <button
                aria:label="queue windows"
                on:click={move || {
                    window
                        .request_show("first")
                        .expect("queue the first show");
                    window
                        .request_show("second")
                        .expect("queue the second show");
                }}
            >"Queue"</button>
        </view>
    }
}

#[test]
fn handler_queued_window_requests_apply_in_fifo_order_after_the_turn() {
    let created = Rc::new(RefCell::new(Vec::new()));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows({
        let created = created.clone();
        move |catalog| {
            catalog.window(WindowSpec::new("main").primary(), move |window| {
                view! { <WindowQueueHost window={window} /> }
            })?;
            for key in ["first", "second"] {
                let created = created.clone();
                catalog.window(WindowSpec::new(key), move |_| {
                    created.borrow_mut().push(key);
                    view! { <view><text>{once(key)}</text></view> }
                })?;
            }
            Ok(())
        }
    })
    .expect("declare the queued windows");
    let _main = app.show("main").expect("show main");

    let report = app.click_label("queue windows").expect("the queueing turn");
    assert!(
        report.is_ok(),
        "queueing window requests reports no turn failure: {:?}",
        report.errors()
    );
    assert!(
        created.borrow().is_empty(),
        "a queued show does not run its factory inside the turn"
    );

    let applied = app.apply_window_requests().expect("settle the queue");
    assert_eq!(applied, 2, "both queued requests are applied");
    assert_eq!(
        *created.borrow(),
        ["first", "second"],
        "the public window-request queue applies in FIFO order"
    );
    let windows: Vec<&'static str> = app.windows().iter().map(|info| info.spec.key()).collect();
    assert_eq!(windows, ["first", "main", "second"]);
}
