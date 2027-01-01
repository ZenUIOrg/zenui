//! 宿主与窗口生命周期：打开/运行/显示/关闭、会话与关闭协议，以及宿主诊断。

use super::support::*;
use super::*;

#[test]
fn host_messages_are_distinct_and_reserved_in_the_app_range() {
    use windows::Win32::UI::WindowsAndMessaging::WM_APP;

    let mut sorted = host_message::ALL;
    sorted.sort_unstable();
    assert!(
        sorted.windows(2).all(|pair| pair[0] < pair[1]),
        "every registered message has its own value"
    );
    assert!(
        host_message::ALL
            .iter()
            .all(|message| (WM_APP..WM_APP + 16).contains(message)),
        "the host registry stays inside the private message range"
    );
    assert_eq!(host_message::WAKE, WM_APP + 1);
    assert_ne!(host_message::TRAY_CALLBACK, host_message::WAKE);
}

#[test]
fn sc_close_reports_the_system_menu_source() {
    let source: Rc<RefCell<Option<CloseSource>>> = Rc::new(RefCell::new(None));
    let recorded = source.clone();
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(move |catalog| {
            catalog.window(
                WindowSpec::new(MAIN)
                    .primary()
                    .close_policy(ClosePolicy::Confirm),
                move |window| {
                    let recorded = recorded.clone();
                    window
                        .on_close(move |event| {
                            *recorded.borrow_mut() = Some(event.source());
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
                WindowSpec::new("confirm").confirmation_for(MAIN),
                |window| {
                    window
                        .close_request()
                        .expect("read the pending request")
                        .expect("a request exists");
                    view! { <view /> }
                },
            )?;
            Ok(())
        })
        .expect("declare the windows");
    runtime.show(MAIN).expect("show the window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open host");
    host.render().expect("render the parent");

    send_msg(
        &mut host,
        MSG {
            message: WM_SYSCOMMAND,
            wParam: WPARAM(SC_CLOSE as usize),
            ..Default::default()
        },
    );
    assert_eq!(*source.borrow(), Some(CloseSource::SystemMenu));
    assert!(!host.windows[MAIN].enabled, "the parent is close-suspended");
}

#[test]
fn a_closed_host_ignores_later_paint_and_input() {
    let mut host = open_host();
    host.render().expect("initial render");
    let hwnd = host.hwnd(MAIN).expect("a live window");
    host.close_from_window(hwnd, CloseSource::Programmatic);
    assert!(host.windows[MAIN].close_requested);

    // 关闭后 runtime 已释放 activation；再绘制或输入若没被跳过会记录错误。
    host.handle_message(hwnd, WM_CHAR, WPARAM('X' as usize), LPARAM(0));
    host.paint(hwnd);
    assert!(
        host.deferred_error.is_none(),
        "a closed host does not touch the runtime"
    );
}

fn wake_state() -> WakeState {
    WakeState {
        pending: AtomicBool::new(false),
        closed: AtomicBool::new(false),
        target: AtomicIsize::new(0),
    }
}

#[test]
fn wake_notifications_coalesce_until_the_host_observes_them() {
    let wake = wake_state();
    assert!(wake.claim(), "the first wake posts one message");
    assert!(
        !wake.claim(),
        "further wakes coalesce into the queued message"
    );
    wake.observed();
    assert!(wake.claim(), "a wake after handling posts again");
}

#[test]
fn concurrent_wakes_claim_exactly_one_message() {
    let wake = Arc::new(wake_state());
    let barrier = Arc::new(std::sync::Barrier::new(3));
    let workers: Vec<_> = (0..2)
        .map(|_| {
            let wake = Arc::clone(&wake);
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                barrier.wait();
                wake.claim()
            })
        })
        .collect();
    barrier.wait();
    let claimed = workers
        .into_iter()
        .map(|worker| worker.join().expect("worker"))
        .filter(|claimed| *claimed)
        .count();
    assert_eq!(claimed, 1, "exactly one concurrent wake posts a message");
}

#[component]
fn WindowTaskProbe(window: WindowCtx) -> MountResult<MountPlan> {
    let start = move || {
        let _ = window.task_scope().spawn(|_| String::from("done"));
    };
    view! {
        <view role="main">
            <button on:click={move || start()}>"Start task"</button>
        </view>
    }
}

fn open_task_host() -> Host {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(
                WindowSpec::new(MAIN).primary().sized(320, 240),
                |window| view! { <WindowTaskProbe window={window} /> },
            )?;
            Ok(())
        })
        .expect("declare the task probe window");
    runtime.show(MAIN).expect("show the task probe window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the task probe host");
    host.render().expect("render the task probe window");
    host
}

#[component]
fn PanickingContinuationHost(window: WindowCtx) -> MountResult<MountPlan> {
    let start = move || {
        let _ = window.task_scope().spawn(|_| ()).and_then(|task| {
            task.on_done(|_| -> Result<(), MountError> { panic!("task continuation boom") })
        });
    };
    view! {
        <view role="main">
            <button on:click={move || start()}>"Start task"</button>
        </view>
    }
}

#[test]
fn a_panicking_continuation_surfaces_a_diagnostic_and_keeps_the_host_running() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(
                WindowSpec::new(MAIN).primary().sized(320, 240),
                |window| view! { <PanickingContinuationHost window={window} /> },
            )
        })
        .expect("declare the panicking task window");
    runtime.show(MAIN).expect("show the panicking task window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the panicking task host");
    host.render().expect("render the panicking task window");
    host.runtime
        .click_text("Start task")
        .expect("spawn the task");
    host.runtime.wait_for_tasks();
    host.pump()
        .expect("the host survives the continuation panic");
    assert!(
        host.take_diagnostics()
            .iter()
            .filter_map(HostDiagnostic::note)
            .any(|message| message.contains("task continuation boom")),
        "the batch error becomes a recoverable diagnostic"
    );
    host.render().expect("the session keeps rendering");
}

#[test]
fn closing_the_window_cancels_window_owned_tasks() {
    let mut host = open_task_host();
    // 事件 handler 在已安装的运行时上下文里启动窗口所有权任务；
    // 不 pump 唤醒消息，确保关闭发生在交付之前。
    host.runtime
        .click_text("Start task")
        .expect("spawn a window-owned task");

    host.close(MAIN).expect("close the window");
    host.runtime.wait_for_tasks();

    let report = host.runtime.drive_tasks().expect("drive after close");
    assert_eq!(report.delivered, 0, "a closed window receives no delivery");
    assert_eq!(report.discarded, 1, "the finished result is discarded");
}

#[test]
fn native_visibility_follows_runtime_state_and_hidden_mode() {
    let mut host = open_two_window_host();
    assert!(
        host.desired_visibility().iter().all(|(_, show)| !*show),
        "hidden mode never shows a native window"
    );

    host.show_windows = true;
    assert!(
        host.desired_visibility().iter().all(|(_, show)| *show),
        "visible mode follows the runtime visibility"
    );

    host.hide("second").expect("hide second");
    let targets = host.desired_visibility();
    assert_eq!(
        targets
            .iter()
            .find(|(key, _)| *key == "second")
            .map(|(_, show)| *show),
        Some(false),
        "a hidden runtime window is hidden natively"
    );
    assert_eq!(
        targets
            .iter()
            .find(|(key, _)| *key == "main")
            .map(|(_, show)| *show),
        Some(true),
        "the other window keeps its native visibility"
    );
    host.show_windows = false;
}

#[test]
fn run_returns_when_no_window_is_live() {
    let mut host = open_host();
    host.close(MAIN).expect("close the only window");
    host.run().expect("run does not block without windows");
}

#[test]
fn a_pending_wake_is_forwarded_when_its_target_is_removed() {
    let mut host = open_two_window_host();
    host.wake.pending.store(true, Ordering::SeqCst);
    host.remove_window("main");
    host.pump().expect("deliver the forwarded wake");
    assert!(
        !host.wake.is_pending(),
        "the forwarded wake is observed by the surviving window"
    );
}

#[test]
fn wake_target_changes_are_reported_once() {
    let host = open_two_window_host();
    let first = host.hwnd("main").expect("the primary HWND");
    let second = host.hwnd("second").expect("the secondary HWND");
    let wake = wake_state();
    assert!(wake.set_target(Some(first)));
    assert!(!wake.set_target(Some(first)));
    assert!(wake.set_target(Some(second)));
    assert!(wake.set_target(None));
    assert!(!wake.is_pending());
}

#[test]
fn opening_a_host_requires_a_declared_catalog() {
    let error = match Host::open(Runtime::new(), HostConfig::hidden()) {
        Ok(_) => panic!("a host needs a declared catalog"),
        Err(error) => error,
    };
    assert!(
        matches!(&error, HostError::Window(message) if message.contains("catalog")),
        "the host reports the missing catalog: {error}"
    );
}

#[test]
fn a_task_continuation_can_open_a_window_through_the_host() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new("main").primary(), |window| {
                view! {
                    <button
                        aria:label="later"
                        on:click={move || {
                            let task = window
                                .task_scope()
                                .spawn(|_| String::from("ready"))
                                .expect("spawn the task");
                            task.on_done(move |_| {
                                window.request_show("details").expect("queue the show");
                                Ok(())
                            })
                            .expect("register the continuation");
                        }}
                    >"Later"</button>
                }
            })?;
            catalog.window(
                WindowSpec::new("details"),
                |_| view! { <text>"details"</text> },
            )?;
            Ok(())
        })
        .expect("catalog");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("render the primary window");

    host.runtime.click_label("later").expect("start the task");
    host.runtime.wait_for_tasks();
    // 只有宿主级唤醒消息会进入 deliver_tasks；任务交付后的窗口请求在那里结算。
    send_msg(
        &mut host,
        MSG {
            message: host_message::WAKE,
            ..Default::default()
        },
    );
    assert!(host.hwnd(MAIN).is_some());
    assert!(
        host.hwnd("details").is_some(),
        "a delivery-time request creates the native window"
    );
    assert!(host.scene("details").is_some(), "the new window paints");
}

#[test]
fn a_queued_open_with_a_creation_rejection_is_a_diagnostic() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary(), |window| {
                view! {
                    <button
                        aria:label="later"
                        on:click={move || {
                            window.request_show("details").expect("queue the show");
                        }}
                    >"Later"</button>
                }
            })?;
            catalog.window(WindowSpec::new("details"), |_| {
                // factory 处于 Setup + owner：memo 创建合法；首次读取在
                // Memo 阶段计算，其中的隐式创建被拒绝。
                let probe = memo(|| {
                    let _rejected = signal(1_u32);
                    1_i32
                });
                let _ = probe.get();
                view! { <text>"details"</text> }
            })?;
            Ok(())
        })
        .expect("catalog");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.runtime
        .click_label("later")
        .expect("queue the window request");
    host.settle_requests()
        .expect("the queued open's creation rejection is downgraded to a diagnostic");
    assert!(
        host.hwnd("details").is_none(),
        "the rejected window stays closed"
    );
    let diagnostics = host.take_diagnostics();
    assert!(
        diagnostics.iter().any(|diagnostic| {
            diagnostic.window() == Some("details")
                && matches!(
                    diagnostic.runtime(),
                    Some(RuntimeDiagnostic::WindowRequestFailed(WindowError::Mount(
                        MountError::Creation(_)
                    )))
                )
        }),
        "the creation rejection is surfaced as a typed diagnostic: {diagnostics:?}"
    );
    assert!(host.runtime.presentation().is_ok(), "the session survives");
}

#[test]
fn a_queued_open_with_a_failing_factory_is_a_contained_typed_diagnostic() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary(), |window| {
                view! {
                    <view>
                        <button
                            aria:label="open"
                            on:click={move || {
                                window
                                    .request_show("broken")
                                    .expect("queue the failing window");
                            }}
                        >"Open"</button>
                    </view>
                }
            })?;
            catalog.window(WindowSpec::new("broken"), |_| {
                Err(MountError::Component("broken factory"))
            })?;
            Ok(())
        })
        .expect("declare the failing catalog");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("render the primary window");
    assert!(host.take_diagnostics().is_empty(), "mounting is clean");

    assert!(
        click_label_in_result(&mut host, MAIN, "open").is_none(),
        "a failing queued factory does not end the message loop"
    );
    assert!(host.hwnd("broken").is_none(), "the target stays closed");
    assert!(host.hwnd(MAIN).is_some(), "the source stays open");
    let diagnostics = host.take_diagnostics();
    assert!(
        diagnostics.iter().any(|diagnostic| {
            diagnostic.window() == Some("broken")
                && matches!(
                    diagnostic.runtime(),
                    Some(RuntimeDiagnostic::WindowRequestFailed(WindowError::Mount(
                        MountError::Component("broken factory")
                    )))
                )
        }),
        "the queued factory failure is a typed diagnostic: {diagnostics:?}"
    );
    host.pump().expect("the message loop continues");
}

#[test]
fn a_session_show_with_a_failing_factory_is_a_contained_typed_diagnostic() {
    let mut runtime = Runtime::new();
    let session = runtime.session();
    runtime
        .declare_windows(move |catalog| {
            catalog.window(WindowSpec::new(MAIN).primary(), move |_| {
                view! {
                    <view>
                        <button
                            aria:label="show"
                            on:click={move || {
                                session
                                    .request_show("broken")
                                    .expect("queue the failing session show");
                            }}
                        >"Show"</button>
                    </view>
                }
            })?;
            catalog.window(WindowSpec::new("broken"), |_| {
                Err(MountError::Component("broken factory"))
            })?;
            Ok(())
        })
        .expect("declare the failing catalog");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("render the primary window");
    assert!(host.take_diagnostics().is_empty(), "mounting is clean");

    assert!(
        click_label_in_result(&mut host, MAIN, "show").is_none(),
        "a failing session show does not end the message loop"
    );
    assert!(host.hwnd("broken").is_none(), "the target stays closed");
    assert!(
        host.runtime.session_alive(),
        "the failing session request does not end the session"
    );
    let diagnostics = host.take_diagnostics();
    assert!(
        diagnostics.iter().any(|diagnostic| {
            diagnostic.window() == Some("broken")
                && matches!(
                    diagnostic.runtime(),
                    Some(RuntimeDiagnostic::WindowRequestFailed(WindowError::Mount(
                        MountError::Component("broken factory")
                    )))
                )
        }),
        "the session show failure is a typed diagnostic: {diagnostics:?}"
    );
    host.pump().expect("the message loop continues");
}

#[test]
fn a_creating_cleanup_on_explicit_close_is_a_diagnostic_and_syncs_native_state() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary(), |_| {
                on_cleanup(|| {
                    let _rejected = signal(1_u32);
                });
                view! { <text>"closing"</text> }
            })?;
            Ok(())
        })
        .expect("declare the creating cleanup host");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("render the primary window");
    assert!(host.hwnd(MAIN).is_some(), "the window has a native handle");

    host.close(MAIN)
        .expect("the cleanup creation rejection is downgraded to a diagnostic");
    assert!(
        host.hwnd(MAIN).is_none(),
        "the native window is destroyed after the downgraded close error"
    );
    assert!(
        host.runtime.windows().is_empty(),
        "the activation is released"
    );
    let diagnostics = host.take_diagnostics();
    assert!(
        diagnostics
            .iter()
            .filter_map(HostDiagnostic::note)
            .any(|message| message.contains("reactive creation rejected")),
        "the cleanup rejection is surfaced: {diagnostics:?}"
    );
}

#[test]
fn a_deny_reply_with_a_creating_cleanup_is_a_diagnostic_and_keeps_the_parent() {
    const CONFIRM: &str = "confirm";
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(
                WindowSpec::new(MAIN)
                    .primary()
                    .close_policy(ClosePolicy::Confirm),
                |window| {
                    window
                        .on_close(move |_| {
                            window.request_show(CONFIRM).expect("show the confirmation");
                            CloseOutcome::Pending
                        })
                        .expect("register the close handler");
                    view! { <text>"parent"</text> }
                },
            )?;
            catalog.window(WindowSpec::new(CONFIRM).confirmation_for(MAIN), |window| {
                let request = window
                    .close_request()
                    .expect("read the close request")
                    .expect("a pending epoch");
                on_cleanup(|| {
                    let _rejected = signal(1_u32);
                });
                view! {
                    <view>
                        <button
                            aria:label="Deny"
                            on:click=move || request.deny().expect("deny")
                        >"Deny"</button>
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("declare the confirmation catalog");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("render the primary window");
    send_msg(
        &mut host,
        MSG {
            message: WM_CLOSE,
            ..Default::default()
        },
    );
    assert!(host.hwnd(CONFIRM).is_some(), "the confirmation is open");

    click_label_in(&mut host, CONFIRM, "Deny");
    assert!(
        host.hwnd(CONFIRM).is_none(),
        "the confirmation native window is destroyed after the downgraded deny"
    );
    assert!(host.hwnd(MAIN).is_some(), "the parent stays open");
    assert!(host.windows[MAIN].enabled, "deny restores parent input");
    let diagnostics = host.take_diagnostics();
    assert!(
        diagnostics.iter().any(|diagnostic| {
            // 故障发生在确认窗口的 cleanup 里，诊断按故障位置归到
            // 确认窗口；父窗口保持打开与启用。
            diagnostic.window() == Some(CONFIRM)
                && matches!(
                    diagnostic.runtime(),
                    Some(RuntimeDiagnostic::WindowRequestFailed(
                        WindowError::Creation(_)
                    ))
                )
        }),
        "the cleanup rejection is surfaced as a typed diagnostic: {diagnostics:?}"
    );
}

#[test]
fn a_quit_with_a_creating_cleanup_is_a_diagnostic_and_closes_native_windows() {
    let mut runtime = Runtime::new();
    let session = runtime.session();
    runtime
        .declare_windows(move |catalog| {
            catalog.window(WindowSpec::new(MAIN).primary(), move |_| {
                on_cleanup(|| {
                    let _rejected = signal(1_u32);
                });
                view! {
                    <view>
                        <button
                            aria:label="quit"
                            on:click={move || session.request_quit().expect("queue the quit")}
                        >"Quit"</button>
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("declare the quit host");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("render the primary window");
    assert!(host.hwnd(MAIN).is_some(), "the window has a native handle");

    click_label_in(&mut host, MAIN, "quit");
    assert!(
        host.hwnd(MAIN).is_none(),
        "quit destroys the native window after the downgraded cleanup error"
    );
    assert!(!host.runtime.session_alive(), "the session ended");
    assert!(
        host.runtime.windows().is_empty(),
        "no activation survives quit"
    );
    let diagnostics = host.take_diagnostics();
    assert!(
        diagnostics.iter().any(|diagnostic| {
            diagnostic.window().is_none()
                && matches!(
                    diagnostic.runtime(),
                    Some(RuntimeDiagnostic::WindowRequestFailed(
                        WindowError::Creation(_)
                    ))
                )
        }),
        "the quit cleanup rejection is surfaced as a typed diagnostic: {diagnostics:?}"
    );
}

#[test]
fn an_owner_cleanup_write_on_explicit_close_is_a_diagnostic_and_syncs_native_state() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary(), |_| {
                // setup 阶段登记的合法资源；cleanup 里的写入被拒绝，
                // 关闭入口以 Mount(Context) 报告它。
                let sink = signal(0_i32);
                on_cleanup(move || sink.set(1));
                view! { <text>"closing"</text> }
            })?;
            Ok(())
        })
        .expect("declare the writing cleanup host");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("render the primary window");
    assert!(host.hwnd(MAIN).is_some(), "the window has a native handle");

    host.close(MAIN)
        .expect("the cleanup write fault is downgraded to a diagnostic");
    assert!(
        host.hwnd(MAIN).is_none(),
        "the native window is destroyed after the downgraded close error"
    );
    assert!(
        host.runtime.windows().is_empty(),
        "the activation is released"
    );
    let diagnostics = host.take_diagnostics();
    assert!(
        diagnostics
            .iter()
            .filter_map(HostDiagnostic::note)
            .any(|message| message.contains("owner cleanup failed after close")),
        "the cleanup write fault is surfaced: {diagnostics:?}"
    );
}

#[test]
fn an_owner_cleanup_signal_set_fault_during_quit_is_a_diagnostic_and_closes_native_windows() {
    let mut runtime = Runtime::new();
    let session = runtime.session();
    runtime
        .declare_windows(move |catalog| {
            catalog.window(WindowSpec::new(MAIN).primary(), move |_| {
                let sink = signal(0_i32);
                on_cleanup(move || sink.set(1));
                view! {
                    <view>
                        <button
                            aria:label="quit"
                            on:click={move || session.request_quit().expect("queue the quit")}
                        >"Quit"</button>
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("declare the writing cleanup host");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("render the primary window");
    assert!(host.hwnd(MAIN).is_some(), "the window has a native handle");

    click_label_in(&mut host, MAIN, "quit");
    assert!(
        host.hwnd(MAIN).is_none(),
        "quit destroys the native window after the downgraded cleanup error"
    );
    assert!(!host.runtime.session_alive(), "the session ended");
    assert!(
        host.runtime.windows().is_empty(),
        "no activation survives quit"
    );
    let diagnostics = host.take_diagnostics();
    assert!(
        diagnostics.iter().any(|diagnostic| {
            diagnostic.window().is_none()
                && matches!(
                    diagnostic.runtime(),
                    Some(RuntimeDiagnostic::WindowRequestFailed(WindowError::Mount(
                        MountError::Context {
                            operation: "Signal::set",
                            ..
                        }
                    )))
                )
        }),
        "the quit cleanup fault is surfaced as a typed diagnostic: {diagnostics:?}"
    );
}

#[test]
fn a_close_handler_signal_set_fault_is_a_diagnostic_and_keeps_native_state_synced() {
    const CONFIRM: &str = "confirm";
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(
                WindowSpec::new(MAIN)
                    .primary()
                    .close_policy(ClosePolicy::Confirm),
                |window| {
                    // 处理器首次读取 memo 时在 Memo 阶段写入；被拒绝的
                    // fault 撤销 epoch，宿主把 Mount(Context) 降级。
                    let sink = signal(0_i32);
                    let lazy = memo(move || {
                        sink.set(1_i32);
                        1_i32
                    });
                    window
                        .on_close(move |_| {
                            let _ = lazy.get();
                            CloseOutcome::Pending
                        })
                        .expect("register the close handler");
                    view! { <view><text>"parent"</text></view> }
                },
            )?;
            catalog.window(WindowSpec::new(CONFIRM).confirmation_for(MAIN), |_| {
                view! { <view><text>"confirm"</text></view> }
            })?;
            Ok(())
        })
        .expect("declare the closing catalog");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("render the primary window");

    send_msg(
        &mut host,
        MSG {
            message: WM_CLOSE,
            ..Default::default()
        },
    );
    assert!(host.hwnd(MAIN).is_some(), "the parent stays open");
    assert!(host.hwnd(CONFIRM).is_none(), "no confirmation was shown");
    assert!(host.windows[MAIN].enabled, "the parent stays enabled");
    assert!(
        host.runtime.window_accepts_input(host.windows[MAIN].ctx),
        "the close epoch is aborted"
    );
    let diagnostics = host.take_diagnostics();
    assert!(
        diagnostics.iter().any(|diagnostic| {
            diagnostic.window() == Some(MAIN)
                && matches!(
                    diagnostic.runtime(),
                    Some(RuntimeDiagnostic::WindowRequestFailed(WindowError::Mount(
                        MountError::Context { .. }
                    )))
                )
        }),
        "the close-handler cleanup fault is surfaced as a typed diagnostic: {diagnostics:?}"
    );
}

#[test]
fn an_escape_deny_with_a_signal_set_confirmation_cleanup_is_a_close_handler_diagnostic() {
    const CONFIRM: &str = "confirm";
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(
                WindowSpec::new(MAIN)
                    .primary()
                    .close_policy(ClosePolicy::Confirm),
                |window| {
                    window
                        .on_close(move |_| {
                            window.request_show(CONFIRM).expect("show the confirmation");
                            CloseOutcome::Pending
                        })
                        .expect("register the close handler");
                    view! { <view><text>"parent"</text></view> }
                },
            )?;
            catalog.window(WindowSpec::new(CONFIRM).confirmation_for(MAIN), |_| {
                let sink = signal(0_i32);
                on_cleanup(move || sink.set(1));
                view! { <view><text>"confirm"</text></view> }
            })?;
            Ok(())
        })
        .expect("declare the closing catalog");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("render the primary window");
    send_msg(
        &mut host,
        MSG {
            message: WM_CLOSE,
            ..Default::default()
        },
    );
    assert!(host.hwnd(CONFIRM).is_some(), "the confirmation is open");
    assert!(!host.windows[MAIN].enabled, "the parent is disabled");

    send_msg_in(
        &mut host,
        CONFIRM,
        MSG {
            message: WM_KEYDOWN,
            wParam: WPARAM(VK_ESCAPE.0 as usize),
            ..Default::default()
        },
    );
    assert!(
        host.hwnd(CONFIRM).is_none(),
        "the confirmation native window is destroyed after the downgraded deny"
    );
    assert!(host.hwnd(MAIN).is_some(), "the parent stays open");
    assert!(host.windows[MAIN].enabled, "deny restores parent input");
    assert!(
        host.runtime.window_accepts_input(host.windows[MAIN].ctx),
        "deny releases the pending epoch"
    );
    let diagnostics = host.take_diagnostics();
    assert!(
        diagnostics.iter().any(|diagnostic| {
            diagnostic.window() == Some(CONFIRM)
                && matches!(
                    diagnostic.runtime(),
                    Some(RuntimeDiagnostic::WindowRequestFailed(WindowError::Mount(
                        MountError::Context {
                            operation: "Signal::set",
                            ..
                        }
                    )))
                )
        }),
        "the confirmation cleanup fault is surfaced as a typed diagnostic: {diagnostics:?}"
    );
}

#[test]
fn a_pending_close_without_a_confirmation_keeps_the_parent_open_and_enabled() {
    const CONFIRM: &str = "confirm";
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(
                WindowSpec::new(MAIN)
                    .primary()
                    .close_policy(ClosePolicy::Confirm),
                |window| {
                    window
                        .on_close(|_| CloseOutcome::Pending)
                        .expect("register the silent close handler");
                    view! { <view><text>"parent"</text></view> }
                },
            )?;
            catalog.window(WindowSpec::new(CONFIRM).confirmation_for(MAIN), |_| {
                view! { <view><text>"confirm"</text></view> }
            })?;
            Ok(())
        })
        .expect("declare the confirmation catalog");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("render the primary window");
    let parent = host.windows[MAIN].ctx;
    assert!(host.take_diagnostics().is_empty(), "mounting is clean");

    assert!(
        dispatch_msg_in(
            &mut host,
            MAIN,
            MSG {
                message: WM_CLOSE,
                ..Default::default()
            },
        )
        .is_none(),
        "a Pending close without a confirmation does not end the message loop"
    );
    assert!(host.hwnd(MAIN).is_some(), "the parent stays open");
    assert!(host.hwnd(CONFIRM).is_none(), "no confirmation was shown");
    assert!(host.windows[MAIN].enabled, "the parent is re-enabled");
    assert!(
        host.runtime.window_accepts_input(parent),
        "the fail-closed close releases the epoch"
    );
    let diagnostics = host.take_diagnostics();
    assert!(
        diagnostics.iter().any(|diagnostic| {
            matches!(
                diagnostic.runtime(),
                Some(RuntimeDiagnostic::CloseConfirmationNotShown { window, key })
                    if *window == parent.activation_id() && key == MAIN
            )
        }),
        "the fail-closed close reports CloseConfirmationNotShown: {diagnostics:?}"
    );
    host.pump().expect("the message loop continues");
}

#[test]
fn a_confirmation_factory_failure_keeps_the_parent_open_and_enabled() {
    const CONFIRM: &str = "confirm";
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(
                WindowSpec::new(MAIN)
                    .primary()
                    .close_policy(ClosePolicy::Confirm),
                |window| {
                    window
                        .on_close(move |_| {
                            window.request_show(CONFIRM).expect("show the confirmation");
                            CloseOutcome::Pending
                        })
                        .expect("register the close handler");
                    view! { <view><text>"parent"</text></view> }
                },
            )?;
            catalog.window(WindowSpec::new(CONFIRM).confirmation_for(MAIN), |_| {
                Err(MountError::Component("confirm factory"))
            })?;
            Ok(())
        })
        .expect("declare the confirmation catalog");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("render the primary window");
    let parent = host.windows[MAIN].ctx;
    assert!(host.take_diagnostics().is_empty(), "mounting is clean");

    assert!(
        dispatch_msg_in(
            &mut host,
            MAIN,
            MSG {
                message: WM_CLOSE,
                ..Default::default()
            },
        )
        .is_none(),
        "a failing confirmation factory does not end the message loop"
    );
    assert!(host.hwnd(MAIN).is_some(), "the parent stays open");
    assert!(
        host.hwnd(CONFIRM).is_none(),
        "the confirmation stays closed"
    );
    assert!(host.windows[MAIN].enabled, "the parent is re-enabled");
    assert!(
        host.runtime.window_accepts_input(parent),
        "the aborted epoch accepts input again"
    );
    let diagnostics = host.take_diagnostics();
    assert!(
        diagnostics.iter().any(|diagnostic| {
            diagnostic.window() == Some(MAIN)
                && matches!(
                    diagnostic.runtime(),
                    Some(RuntimeDiagnostic::WindowRequestFailed(WindowError::Mount(
                        MountError::Component("confirm factory")
                    )))
                )
        }),
        "the confirmation factory failure is a typed diagnostic: {diagnostics:?}"
    );
    host.pump().expect("the message loop continues");
}

#[test]
fn wm_close_on_a_confirm_window_opens_a_disabled_prompt() {
    let mut host = open_confirm_host();
    send_msg(
        &mut host,
        MSG {
            message: WM_CLOSE,
            ..Default::default()
        },
    );
    assert!(host.hwnd(MAIN).is_some());
    let confirmation = host.hwnd("confirm").expect("a confirmation HWND");
    assert!(!host.windows[MAIN].enabled, "the parent is disabled");
    assert!(
        // 安全：只查询由宿主持有的 HWND 的启用状态。
        !unsafe { IsWindowEnabled(host.hwnd(MAIN).expect("main HWND")) }.as_bool(),
        "the native parent HWND is disabled"
    );
    assert!(host.windows["confirm"].enabled);
    assert!(host.scene("confirm").is_some());
    let parent = host
        .accessibility_tree(MAIN)
        .expect("the disabled parent keeps its tree");
    let draft = parent.find_name("draft").expect("the draft input");
    assert!(!draft.enabled(), "the close prompt disables the parent");
    assert!(!draft.focusable());
    assert!(host.accessibility_tree("confirm").is_some());

    send_msg(
        &mut host,
        MSG {
            message: WM_CLOSE,
            ..Default::default()
        },
    );
    assert_eq!(host.hwnd("confirm"), Some(confirmation));
    assert_eq!(host.runtime.windows().len(), 2, "no second epoch or prompt");

    click_label_in(&mut host, "confirm", "Deny");
    assert!(host.hwnd("confirm").is_none());
    assert!(host.windows[MAIN].enabled);
    assert!(
        // 安全：只查询由宿主持有的 HWND 的启用状态。
        unsafe { IsWindowEnabled(host.hwnd(MAIN).expect("main HWND")) }.as_bool(),
        "the native parent HWND is re-enabled"
    );
    assert!(host.runtime.window_accepts_input(host.windows[MAIN].ctx));
}

/// Confirm 主窗口加应用级 Signal：窗口所有权任务的 continuation 写入它并
/// 计数，用于验证 Deny 后不需要新的 worker 唤醒就能交付。
fn open_confirm_task_host() -> (Host, Signal<u32>, &'static AtomicUsize) {
    const CONFIRM: &str = "confirm";
    let runs = leak(AtomicUsize::new(0));
    let mut runtime = Runtime::new();
    let written = runtime.setup(|| signal(0u32)).expect("application setup");
    runtime
        .declare_windows(move |catalog| {
            catalog.window(
                WindowSpec::new(MAIN)
                    .primary()
                    .close_policy(ClosePolicy::Confirm),
                move |window| {
                    window
                        .on_close(move |_| {
                            window.request_show(CONFIRM).expect("show the confirmation");
                            CloseOutcome::Pending
                        })
                        .expect("register the close handler");
                    let shown = memo(move || format!("delivered {}", written.get()));
                    view! {
                        <view>
                            <text aria:label="delivered">{shown}</text>
                        </view>
                    }
                },
            )?;
            catalog.window(WindowSpec::new(CONFIRM).confirmation_for(MAIN), |window| {
                let request = window
                    .close_request()
                    .expect("read the close request")
                    .expect("a pending epoch");
                view! {
                    <view>
                        <button
                            aria:label="Allow"
                            on:click=move || request.allow().expect("allow")
                        >"Allow"</button>
                        <button
                            aria:label="Deny"
                            on:click=move || request.deny().expect("deny")
                        >"Deny"</button>
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("declare the confirmation task catalog");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("render the primary window");
    (host, written, runs)
}

fn delivered_text(host: &Host) -> String {
    host.presentation(MAIN)
        .expect("main snapshot")
        .find_label("delivered")
        .expect("delivered text")
        .text()
}

#[test]
fn deny_redrives_a_suspended_delivery_without_another_worker_wake() {
    let (mut host, written, runs) = open_confirm_task_host();
    let task = host
        .runtime
        .spawn_task(host.windows[MAIN].ctx.task_scope(), |_| 7u32)
        .expect("spawn a window-owned task");
    host.runtime
        .task_done(task, move |value| {
            runs.fetch_add(1, Ordering::SeqCst);
            written.set(value);
            Ok(())
        })
        .expect("register the continuation");
    host.runtime.wait_for_tasks();
    assert_eq!(host.runtime.task_status(task), Some(TaskStatus::Completed));

    send_msg(
        &mut host,
        MSG {
            message: WM_CLOSE,
            ..Default::default()
        },
    );
    assert!(
        host.hwnd("confirm").is_some(),
        "the close prompt is visible"
    );
    assert!(!host.windows[MAIN].enabled, "the parent is suspended");

    // worker 的唤醒在 epoch 待决期间到达：它释放合并标志，但窗口所有权
    // 交付必须留在队列里。
    send_msg(
        &mut host,
        MSG {
            message: host_message::WAKE,
            ..Default::default()
        },
    );
    assert_eq!(
        runs.load(Ordering::SeqCst),
        0,
        "the epoch delays the continuation"
    );
    assert_eq!(delivered_text(&host), "delivered 0");
    assert_eq!(host.runtime.task_status(task), Some(TaskStatus::Completed));
    assert!(
        !host.runtime.has_ready_delivery(),
        "the epoch suspends the only delayed step"
    );

    // 清空 worker 投递的唤醒消息，确保后面的断言不能借助它交付。
    host.pump().expect("drain the worker wake");
    assert_eq!(runs.load(Ordering::SeqCst), 0);

    // 点击 Deny 只有输入路径，没有 worker 活动；宿主必须在同一 UI 回合内
    // 重驱动被延迟的交付。
    click_label_in(&mut host, "confirm", "Deny");
    assert_eq!(
        runs.load(Ordering::SeqCst),
        1,
        "Deny resumes the delayed delivery"
    );
    assert_eq!(
        delivered_text(&host),
        "delivered 7",
        "the model write lands"
    );
    assert_eq!(host.runtime.task_status(task), Some(TaskStatus::Delivered));
    assert!(!host.runtime.has_ready_delivery());
    assert!(
        !host.wake.is_pending(),
        "the input-path redrive neither posts nor consumes a wake"
    );

    // 再泵一次仍无 worker 活动：交付不会重复运行。
    host.pump().expect("pump after deny");
    assert_eq!(runs.load(Ordering::SeqCst), 1);
    assert_eq!(delivered_text(&host), "delivered 7");
    assert_eq!(host.runtime.task_status(task), Some(TaskStatus::Delivered));
}

/// 关闭处理器可以在关闭确认建立时取走的任务槽。
type LateContinuationSlot = Rc<Cell<Option<Task<u32>>>>;

/// 与 [`open_confirm_task_host`] 相同，但关闭处理器从任务槽里取任务并
/// 登记 continuation；模拟上一交付批次结束后才登记的窗口所有权交付。
fn open_late_continuation_host() -> (
    Host,
    Signal<u32>,
    &'static AtomicUsize,
    LateContinuationSlot,
) {
    const CONFIRM: &str = "confirm";
    let runs = leak(AtomicUsize::new(0));
    let slot: LateContinuationSlot = Rc::new(Cell::new(None));
    let close_slot = Rc::clone(&slot);
    let mut runtime = Runtime::new();
    let written = runtime.setup(|| signal(0u32)).expect("application setup");
    runtime
        .declare_windows(move |catalog| {
            catalog.window(
                WindowSpec::new(MAIN)
                    .primary()
                    .close_policy(ClosePolicy::Confirm),
                move |window| {
                    let slot = Rc::clone(&close_slot);
                    window
                        .on_close(move |_| {
                            // 关闭确认建立后才登记 continuation：上一交付
                            // 批次已经结束，宿主的批次报告看不到它。
                            if let Some(task) = slot.take() {
                                task.on_done(move |value| {
                                    runs.fetch_add(1, Ordering::SeqCst);
                                    written.set(value);
                                    Ok(())
                                })
                                .expect("register the continuation during the close");
                            }
                            window.request_show(CONFIRM).expect("show the confirmation");
                            CloseOutcome::Pending
                        })
                        .expect("register the close handler");
                    let shown = memo(move || format!("delivered {}", written.get()));
                    view! {
                        <view>
                            <text aria:label="delivered">{shown}</text>
                        </view>
                    }
                },
            )?;
            catalog.window(WindowSpec::new(CONFIRM).confirmation_for(MAIN), |window| {
                let request = window
                    .close_request()
                    .expect("read the close request")
                    .expect("a pending epoch");
                view! {
                    <view>
                        <button
                            aria:label="Allow"
                            on:click=move || request.allow().expect("allow")
                        >"Allow"</button>
                        <button
                            aria:label="Deny"
                            on:click=move || request.deny().expect("deny")
                        >"Deny"</button>
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("declare the confirmation task catalog");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("render the primary window");
    (host, written, runs, slot)
}

#[test]
fn deny_redrives_a_continuation_registered_after_the_last_batch() {
    let (mut host, _written, runs, slot) = open_late_continuation_host();
    let task = host
        .runtime
        .spawn_task(host.windows[MAIN].ctx.task_scope(), |_| 7u32)
        .expect("spawn a window-owned task");
    slot.set(Some(task));
    host.runtime.wait_for_tasks();
    // 任务完成时还没有 continuation：这条唤醒交付空批次并释放合并标志。
    host.pump().expect("drain the completion wake");
    assert!(
        !host.wake.is_pending(),
        "no worker wake is pending before the close"
    );
    assert_eq!(host.runtime.task_status(task), Some(TaskStatus::Completed));

    send_msg(
        &mut host,
        MSG {
            message: WM_CLOSE,
            ..Default::default()
        },
    );
    assert!(
        host.hwnd("confirm").is_some(),
        "the close prompt is visible"
    );
    // on_close 已登记 continuation；epoch 挂起它，当前没有就绪交付。
    assert_eq!(host.runtime.task_status(task), Some(TaskStatus::Completed));
    assert!(
        !host.runtime.has_ready_delivery(),
        "the pending epoch suspends the late continuation"
    );
    assert!(!host.wake.is_pending());

    click_label_in(&mut host, "confirm", "Deny");
    assert_eq!(
        runs.load(Ordering::SeqCst),
        1,
        "Deny redrives the continuation registered after the last batch"
    );
    assert_eq!(delivered_text(&host), "delivered 7");
    assert_eq!(host.runtime.task_status(task), Some(TaskStatus::Delivered));
    assert!(!host.runtime.has_ready_delivery());
    assert!(
        !host.wake.is_pending(),
        "the redrive does not post or consume a worker wake"
    );

    // 队列里没有迟到的消息能再运行它一次。
    host.pump().expect("pump after deny");
    assert_eq!(runs.load(Ordering::SeqCst), 1);
    assert_eq!(host.runtime.task_status(task), Some(TaskStatus::Delivered));
}

/// Confirm 父窗口加一个挂载失败的 `boom` 窗口：Deny 处理器在同一次结算
/// 里先回复 Deny，再从父窗口排队一个必然失败的 show 请求。
fn open_redrive_error_host() -> (Host, Signal<u32>, &'static AtomicUsize) {
    const CONFIRM: &str = "confirm";
    const BOOM: &str = "boom";
    let runs = leak(AtomicUsize::new(0));
    let parent: Rc<Cell<Option<WindowCtx>>> = Rc::new(Cell::new(None));
    let main_parent = Rc::clone(&parent);
    let confirm_parent = Rc::clone(&parent);
    let mut runtime = Runtime::new();
    let written = runtime.setup(|| signal(0u32)).expect("application setup");
    runtime
        .declare_windows(move |catalog| {
            catalog.window(
                WindowSpec::new(MAIN)
                    .primary()
                    .close_policy(ClosePolicy::Confirm),
                move |window| {
                    main_parent.set(Some(window));
                    window
                        .on_close(move |_| {
                            window.request_show(CONFIRM).expect("show the confirmation");
                            CloseOutcome::Pending
                        })
                        .expect("register the close handler");
                    let shown = memo(move || format!("delivered {}", written.get()));
                    view! {
                        <view>
                            <text aria:label="delivered">{shown}</text>
                        </view>
                    }
                },
            )?;
            catalog.window(
                WindowSpec::new(CONFIRM).confirmation_for(MAIN),
                move |window| {
                    let request = window
                        .close_request()
                        .expect("read the close request")
                        .expect("a pending epoch");
                    let parent = Rc::clone(&confirm_parent);
                    view! {
                        <view>
                            <button
                                aria:label="Allow"
                                on:click=move || request.allow().expect("allow")
                            >"Allow"</button>
                            <button
                                aria:label="Deny"
                                on:click=move || {
                                    // 先回复 Deny 解除 epoch，再排队一个必然
                                    // 失败的 show；结算先应用 reply，再应用
                                    // 请求并报错。
                                    request.deny().expect("deny");
                                    parent
                                        .get()
                                        .expect("the parent window mounted")
                                        .request_show(BOOM)
                                        .expect("queue the failing show");
                                }
                            >"Deny"</button>
                        </view>
                    }
                },
            )?;
            catalog.window(WindowSpec::new(BOOM), |_| {
                Err(MountError::Component("boom"))
            })?;
            Ok(())
        })
        .expect("declare the redrive-error task catalog");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("render the primary window");
    (host, written, runs)
}

#[test]
fn a_contained_settle_failure_after_deny_still_redrives_the_delayed_delivery() {
    let (mut host, written, runs) = open_redrive_error_host();
    let task = host
        .runtime
        .spawn_task(host.windows[MAIN].ctx.task_scope(), |_| 7u32)
        .expect("spawn a window-owned task");
    host.runtime
        .task_done(task, move |value| {
            runs.fetch_add(1, Ordering::SeqCst);
            written.set(value);
            Ok(())
        })
        .expect("register the continuation");
    host.runtime.wait_for_tasks();
    send_msg(
        &mut host,
        MSG {
            message: WM_CLOSE,
            ..Default::default()
        },
    );
    assert!(
        host.hwnd("confirm").is_some(),
        "the close prompt is visible"
    );
    // 消费 worker 唤醒，确保后面的交付只能来自 Deny 结算的重驱动。
    host.pump().expect("drain the completion wake");
    assert!(!host.wake.is_pending());
    assert!(
        !host.runtime.has_ready_delivery(),
        "the epoch suspends the delayed delivery"
    );

    // Deny 与失败的 show 在同一个结算里：回复先应用并解除 epoch，后面的
    // show 失败成为诊断；失败不能吞掉已经就绪的交付，也不能结束循环。
    assert!(
        click_label_in_result(&mut host, "confirm", "Deny").is_none(),
        "the failing show is downgraded to a diagnostic"
    );
    let diagnostics = host.take_diagnostics();
    assert!(
        diagnostics.iter().any(|diagnostic| {
            diagnostic.window() == Some("boom")
                && matches!(
                    diagnostic.runtime(),
                    Some(RuntimeDiagnostic::WindowRequestFailed(WindowError::Mount(
                        MountError::Component("boom")
                    )))
                )
        }),
        "the failed show is a typed diagnostic: {diagnostics:?}"
    );
    assert_eq!(
        runs.load(Ordering::SeqCst),
        1,
        "the resolved epoch still delivers despite the later failure"
    );
    assert_eq!(delivered_text(&host), "delivered 7");
    assert_eq!(host.runtime.task_status(task), Some(TaskStatus::Delivered));
    assert!(!host.runtime.has_ready_delivery());
}

/// Confirm 主窗口 + 一个已完成、continuation 已登记的窗口所有权任务。
///
/// 建立待决关闭并清空 worker 唤醒后，任务交付被 epoch 挂起；后续测试用
/// 不同的输入路径解除 epoch，验证交付只发生一次或按矩阵丢弃。
fn suspended_delivery_host() -> (
    Host,
    Signal<u32>,
    &'static AtomicU32,
    &'static AtomicUsize,
    Task<u32>,
) {
    let (mut host, written, runs) = open_confirm_task_host();
    let landed = leak(AtomicU32::new(0));
    let task = host
        .runtime
        .spawn_task(host.windows[MAIN].ctx.task_scope(), |_| 7u32)
        .expect("spawn a window-owned task");
    host.runtime
        .task_done(task, move |value| {
            runs.fetch_add(1, Ordering::SeqCst);
            written.set(value);
            // continuation 正常返回不代表写入成功（Signal::set 只记录
            // fault）；在交付回合读回已提交值，供隐藏父窗口的测试断言。
            landed.store(written.get(), Ordering::SeqCst);
            Ok(())
        })
        .expect("register the continuation");
    host.runtime.wait_for_tasks();
    send_msg(
        &mut host,
        MSG {
            message: WM_CLOSE,
            ..Default::default()
        },
    );
    assert!(
        host.hwnd("confirm").is_some(),
        "the close prompt is visible"
    );
    // 交付完成值投递的唤醒必须在这里消费，后续断言才能证明交付只来自
    // 输入路径的重驱动。
    host.pump().expect("drain the completion wake");
    assert!(!host.wake.is_pending());
    assert_eq!(host.runtime.task_status(task), Some(TaskStatus::Completed));
    assert!(
        !host.runtime.has_ready_delivery(),
        "the pending epoch suspends the delivery"
    );
    (host, written, landed, runs, task)
}

#[test]
fn hiding_the_pending_parent_redrives_the_suspended_delivery() {
    let (mut host, _written, landed, runs, task) = suspended_delivery_host();
    host.hide(MAIN).expect("hide the pending parent");
    assert_eq!(
        runs.load(Ordering::SeqCst),
        1,
        "hide settles the epoch as Deny and redrives the delivery"
    );
    assert_eq!(
        landed.load(Ordering::SeqCst),
        7,
        "the continuation read the committed model write back"
    );
    assert_eq!(host.runtime.task_status(task), Some(TaskStatus::Delivered));
    assert!(!host.runtime.has_ready_delivery());
    assert!(
        !host.wake.is_pending(),
        "the hide redrive neither posts nor consumes a worker wake"
    );
    assert!(
        host.hwnd("confirm").is_none(),
        "the denial closes the confirmation window"
    );
    let info = host
        .runtime
        .windows()
        .into_iter()
        .find(|info| info.spec.key() == MAIN)
        .expect("the hidden window keeps its activation");
    assert!(!info.visible, "the parent itself is hidden afterwards");

    // 没有迟到的消息能再次运行 continuation。
    host.pump().expect("pump after hide");
    assert_eq!(runs.load(Ordering::SeqCst), 1);
    assert_eq!(host.runtime.task_status(task), Some(TaskStatus::Delivered));
}

#[test]
fn closing_the_pending_parent_discards_the_suspended_delivery() {
    let (mut host, _written, landed, runs, task) = suspended_delivery_host();
    host.close(MAIN).expect("close the pending group");
    assert_eq!(
        runs.load(Ordering::SeqCst),
        0,
        "a direct close releases the window before the delivery runs"
    );
    assert_eq!(
        landed.load(Ordering::SeqCst),
        0,
        "discarding never writes the model"
    );
    assert_eq!(
        host.runtime.task_status(task),
        Some(TaskStatus::Stale),
        "the cancelled window's suspended delivery is discarded"
    );
    assert!(!host.runtime.has_ready_delivery());
    assert!(
        !host.wake.is_pending(),
        "discarding does not wake the worker"
    );
    assert!(host.hwnd(MAIN).is_none(), "the parent HWND is gone");
    assert!(host.hwnd("confirm").is_none());
}

#[test]
fn the_confirmation_x_redrives_the_suspended_delivery() {
    let (mut host, _written, landed, runs, task) = suspended_delivery_host();
    send_msg_in(
        &mut host,
        "confirm",
        MSG {
            message: WM_CLOSE,
            ..Default::default()
        },
    );
    assert!(host.hwnd("confirm").is_none(), "the X closes the prompt");
    assert!(host.windows[MAIN].enabled, "the parent is re-enabled");
    assert_eq!(
        runs.load(Ordering::SeqCst),
        1,
        "the confirmation X resolves the epoch and redrives"
    );
    assert_eq!(delivered_text(&host), "delivered 7");
    assert_eq!(landed.load(Ordering::SeqCst), 7);
    assert_eq!(host.runtime.task_status(task), Some(TaskStatus::Delivered));
    assert!(!host.runtime.has_ready_delivery());
    assert!(!host.wake.is_pending());
}

#[test]
fn the_confirmation_system_close_redrives_the_suspended_delivery() {
    let (mut host, _written, landed, runs, task) = suspended_delivery_host();
    send_msg_in(
        &mut host,
        "confirm",
        MSG {
            message: WM_SYSCOMMAND,
            wParam: WPARAM(SC_CLOSE as usize),
            ..Default::default()
        },
    );
    assert!(host.hwnd("confirm").is_none(), "SC_CLOSE closes the prompt");
    assert!(host.windows[MAIN].enabled, "the parent is re-enabled");
    assert_eq!(
        runs.load(Ordering::SeqCst),
        1,
        "SC_CLOSE resolves the epoch and redrives"
    );
    assert_eq!(delivered_text(&host), "delivered 7");
    assert_eq!(landed.load(Ordering::SeqCst), 7);
    assert_eq!(host.runtime.task_status(task), Some(TaskStatus::Delivered));
    assert!(!host.runtime.has_ready_delivery());
    assert!(!host.wake.is_pending());
}

#[test]
fn the_confirmation_escape_redrives_the_suspended_delivery() {
    let (mut host, _written, landed, runs, task) = suspended_delivery_host();
    send_msg_in(
        &mut host,
        "confirm",
        MSG {
            message: WM_KEYDOWN,
            wParam: WPARAM(VK_ESCAPE.0 as usize),
            ..Default::default()
        },
    );
    assert!(
        host.hwnd("confirm").is_none(),
        "Escape denies and closes the prompt"
    );
    assert!(host.windows[MAIN].enabled, "the parent is re-enabled");
    assert_eq!(
        runs.load(Ordering::SeqCst),
        1,
        "the synchronously settled Deny redrives the suspended delivery"
    );
    assert_eq!(delivered_text(&host), "delivered 7");
    assert_eq!(landed.load(Ordering::SeqCst), 7);
    assert_eq!(host.runtime.task_status(task), Some(TaskStatus::Delivered));
    assert!(!host.runtime.has_ready_delivery());
    assert!(
        !host.wake.is_pending(),
        "the Escape redrive does not consume a worker wake"
    );

    host.pump().expect("pump after escape");
    assert_eq!(runs.load(Ordering::SeqCst), 1);
}

/// Confirm 主窗口加一个把文件对话框结果当作 Deny 的确认窗口。
///
/// 确认窗口的 `Pick` 请求宿主文件对话框；结果 continuation 回复 Deny，
/// 因此 `finish_file_dialog -> drive_and_settle` 必须在同一次收尾里交付
/// 被 epoch 挂起的父窗口任务。
fn open_file_dialog_deny_host() -> (
    Host,
    Signal<u32>,
    &'static AtomicUsize,
    Rc<RefCell<Vec<FileDialogOutcome>>>,
) {
    const CONFIRM: &str = "confirm";
    let runs = leak(AtomicUsize::new(0));
    let outcomes: Rc<RefCell<Vec<FileDialogOutcome>>> = Rc::new(RefCell::new(Vec::new()));
    let slot: Rc<Cell<Option<CloseRequest>>> = Rc::new(Cell::new(None));
    let factory_slot = Rc::clone(&slot);
    let factory_outcomes = Rc::clone(&outcomes);
    let mut runtime = Runtime::new();
    let written = runtime.setup(|| signal(0u32)).expect("application setup");
    runtime
        .declare_windows(move |catalog| {
            catalog.window(
                WindowSpec::new(MAIN)
                    .primary()
                    .close_policy(ClosePolicy::Confirm),
                move |window| {
                    window
                        .on_close(move |_| {
                            window.request_show(CONFIRM).expect("show the confirmation");
                            CloseOutcome::Pending
                        })
                        .expect("register the close handler");
                    let shown = memo(move || format!("delivered {}", written.get()));
                    view! {
                        <view>
                            <text aria:label="delivered">{shown}</text>
                        </view>
                    }
                },
            )?;
            catalog.window(
                WindowSpec::new(CONFIRM).confirmation_for(MAIN),
                move |window| {
                    let request = window
                        .close_request()
                        .expect("read the close request")
                        .expect("a pending epoch");
                    factory_slot.set(Some(request));
                    let button_slot = Rc::clone(&factory_slot);
                    let button_outcomes = Rc::clone(&factory_outcomes);
                    view! {
                        <view>
                            <button
                                aria:label="Pick"
                                on:click=move || {
                                    let request = button_slot
                                        .take()
                                        .expect("the pending close request");
                                    let outcomes = Rc::clone(&button_outcomes);
                                    let task = window
                                        .request_file_dialog(
                                            FileDialogOptions::open_files(),
                                            window.task_scope(),
                                        )
                                        .expect("queue the file dialog");
                                    task.on_done(move |outcome| {
                                        outcomes.borrow_mut().push(outcome);
                                        // 对话框结果的 continuation 在
                                        // Delivery turn 里回复 Deny。
                                        request.deny().expect("deny the close");
                                        Ok(())
                                    })
                                    .expect("register the dialog continuation");
                                }
                            >"Pick"</button>
                        </view>
                    }
                },
            )?;
            Ok(())
        })
        .expect("declare the file dialog catalog");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("render the primary window");
    (host, written, runs, outcomes)
}

#[test]
fn a_file_dialog_completion_redrives_a_suspended_delivery() {
    let (mut host, written, runs, outcomes) = open_file_dialog_deny_host();
    let task = host
        .runtime
        .spawn_task(host.windows[MAIN].ctx.task_scope(), |_| 7u32)
        .expect("spawn a window-owned task");
    host.runtime
        .task_done(task, move |value| {
            runs.fetch_add(1, Ordering::SeqCst);
            written.set(value);
            Ok(())
        })
        .expect("register the continuation");
    host.runtime.wait_for_tasks();
    send_msg(
        &mut host,
        MSG {
            message: WM_CLOSE,
            ..Default::default()
        },
    );
    assert!(
        host.hwnd("confirm").is_some(),
        "the close prompt is visible"
    );
    host.pump().expect("drain the completion wake");
    assert!(!host.wake.is_pending());
    assert!(!host.runtime.has_ready_delivery());

    host.set_file_dialog_presenter(|_: HostWindowId, _: &FileDialogOptions| {
        FileDialogOutcome::Picked(vec![std::path::PathBuf::from("picked.txt")])
    })
    .expect("install the presenter");
    click_label_in(&mut host, "confirm", "Pick");
    assert!(
        outcomes.borrow().is_empty(),
        "the presenter runs in the loop, not in the click"
    );
    assert_eq!(runs.load(Ordering::SeqCst), 0, "the epoch still suspends");
    assert!(!host.runtime.has_ready_delivery());

    // 文件对话框收尾：结果 continuation 先回复 Deny，再在同一回合交付
    // 被挂起的父窗口任务。
    host.pump().expect("present the dialog and settle");
    assert_eq!(
        outcomes.borrow().len(),
        1,
        "the picker result is delivered exactly once"
    );
    assert_eq!(
        runs.load(Ordering::SeqCst),
        1,
        "the file-dialog redrive resumes the suspended delivery"
    );
    assert_eq!(delivered_text(&host), "delivered 7");
    assert_eq!(host.runtime.task_status(task), Some(TaskStatus::Delivered));
    assert!(
        host.hwnd("confirm").is_none(),
        "the denial closes the prompt"
    );
    assert!(host.windows[MAIN].enabled);
    assert!(!host.runtime.has_ready_delivery());
    assert!(!host.wake.is_pending());

    host.pump().expect("pump after the dialog");
    assert_eq!(runs.load(Ordering::SeqCst), 1);
    assert_eq!(outcomes.borrow().len(), 1);
}

#[test]
fn a_pending_worker_wake_survives_deny_and_redrive_dispatch() {
    let (mut host, written, runs) = open_confirm_task_host();
    let suspended = host
        .runtime
        .spawn_task(host.windows[MAIN].ctx.task_scope(), |_| 7u32)
        .expect("spawn the suspended task");
    host.runtime
        .task_done(suspended, move |value| {
            runs.fetch_add(1, Ordering::SeqCst);
            written.set(value);
            Ok(())
        })
        .expect("register the suspended continuation");
    // 应用所有权结果：完成后还没有 continuation，属于尚未交付的未来结果。
    let future = host
        .runtime
        .spawn_task(host.runtime.task_scope(), |_| 9u32)
        .expect("spawn the future result");
    host.runtime.wait_for_tasks();
    assert!(
        host.wake.is_pending(),
        "both completions coalesce into one pending wake"
    );
    assert_eq!(
        host.runtime.task_status(future),
        Some(TaskStatus::Completed),
        "the future result waits in the queue without a continuation"
    );

    send_msg(
        &mut host,
        MSG {
            message: WM_CLOSE,
            ..Default::default()
        },
    );
    assert!(host.hwnd("confirm").is_some());

    // Deny 的输入路径重驱动被挂起的交付；它不能消费未来的 worker 唤醒。
    click_label_in(&mut host, "confirm", "Deny");
    assert_eq!(runs.load(Ordering::SeqCst), 1);
    assert_eq!(delivered_text(&host), "delivered 7");
    assert_eq!(
        host.runtime.task_status(suspended),
        Some(TaskStatus::Delivered)
    );
    assert_eq!(
        host.runtime.task_status(future),
        Some(TaskStatus::Completed),
        "the future result is not delivered by the re-drive"
    );
    assert!(
        host.wake.is_pending(),
        "the input-path re-drive must not observe the coalesced wake"
    );

    // REDRIVE 消息同样只重驱动，不能清除合并唤醒。
    send_msg(
        &mut host,
        MSG {
            message: host_message::REDRIVE,
            ..Default::default()
        },
    );
    assert_eq!(
        host.runtime.task_status(future),
        Some(TaskStatus::Completed)
    );
    assert!(
        host.wake.is_pending(),
        "the redrive dispatch must not observe the coalesced wake"
    );

    // 迟到的 continuation 让未来结果就绪；真正的 WAKE 才交付它。
    let future_runs = leak(AtomicUsize::new(0));
    host.runtime
        .task_done(future, move |value| {
            assert_eq!(value, 9);
            future_runs.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
        .expect("register the late continuation");
    assert!(host.runtime.has_ready_delivery());
    send_msg(
        &mut host,
        MSG {
            message: host_message::WAKE,
            ..Default::default()
        },
    );
    assert_eq!(future_runs.load(Ordering::SeqCst), 1);
    assert_eq!(
        host.runtime.task_status(future),
        Some(TaskStatus::Delivered)
    );
    assert!(!host.wake.is_pending(), "the real wake is observed");
    assert!(!host.runtime.has_ready_delivery());
    // 被挂起的交付没有因为真正的唤醒再运行一次。
    assert_eq!(runs.load(Ordering::SeqCst), 1);
}

/// 一轮超过 `MAX_DELIVERY_ROUNDS` 的交付链：每次交付回复 Deny 解除下一个
/// epoch，恰好耗尽一个宿主回合的轮数上限。
///
/// 只有主窗口同步给宿主；链上的窗口与确认窗口保持在运行时层，避免为上限
/// 测试创建大量原生 surface。
#[test]
fn the_delivery_round_cap_posts_a_redrive_that_delivers_the_rest() {
    const COUNT: usize = MAX_DELIVERY_ROUNDS;
    let parents: Vec<&'static str> = (0..COUNT)
        .map(|index| &*Box::leak(format!("chain-{index}").into_boxed_str()))
        .collect();
    let confirms: Vec<&'static str> = (0..COUNT)
        .map(|index| &*Box::leak(format!("confirm-chain-{index}").into_boxed_str()))
        .collect();
    let catalog_parents = parents.clone();
    let catalog_confirms = confirms.clone();
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(move |catalog| {
            catalog.window(WindowSpec::new(MAIN).primary(), |_| {
                view! { <view><text>"host"</text></view> }
            })?;
            for (&parent, &confirm) in catalog_parents.iter().zip(catalog_confirms.iter()) {
                catalog.window(
                    WindowSpec::new(parent).close_policy(ClosePolicy::Confirm),
                    move |window| {
                        window
                            .on_close(move |_| {
                                window.request_show(confirm).expect("show the confirmation");
                                CloseOutcome::Pending
                            })
                            .expect("register the close handler");
                        view! { <view><text>"chain"</text></view> }
                    },
                )?;
                catalog.window(WindowSpec::new(confirm).confirmation_for(parent), |_| {
                    view! { <view><text>"confirm"</text></view> }
                })?;
            }
            Ok(())
        })
        .expect("declare the chain catalog");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("render the primary window");

    // 每个父窗口一个待决 epoch，确认窗口记录父窗口的关闭请求。
    let mut parent_ctxs = Vec::with_capacity(COUNT);
    for &key in &parents {
        parent_ctxs.push(host.runtime.show(key).expect("show the chain parent"));
    }
    let mut requests = Vec::with_capacity(COUNT);
    for (index, &ctx) in parent_ctxs.iter().enumerate() {
        host.runtime
            .request_close(ctx)
            .expect("begin the chain epoch");
        let confirm_ctx = host
            .runtime
            .windows()
            .into_iter()
            .find(|info| info.spec.key() == confirms[index])
            .expect("the confirmation window is live")
            .window;
        requests.push(
            host.runtime
                .confirmation_request(confirm_ctx)
                .expect("read the pending request")
                .expect("a pending epoch"),
        );
    }

    // 每个父窗口一个已完成的窗口所有权任务；continuation k 回复 Deny
    // 解除 epoch k+1。应用所有权触发器从 epoch 0 开始整条链。
    let runs: Rc<RefCell<Vec<u32>>> = Rc::new(RefCell::new(Vec::new()));
    let mut tasks = Vec::with_capacity(COUNT);
    for (index, &ctx) in parent_ctxs.iter().enumerate() {
        let task = host
            .runtime
            .spawn_task(ctx.task_scope(), move |_| index as u32)
            .expect("spawn a chain task");
        let recorded = Rc::clone(&runs);
        if index + 1 < COUNT {
            let next = requests[index + 1];
            host.runtime
                .task_done(task, move |value| {
                    recorded.borrow_mut().push(value);
                    next.deny().expect("release the next epoch");
                    Ok(())
                })
                .expect("register the chain continuation");
        } else {
            host.runtime
                .task_done(task, move |value| {
                    recorded.borrow_mut().push(value);
                    Ok(())
                })
                .expect("register the last continuation");
        }
        tasks.push(task);
    }
    let trigger_runs = Rc::new(Cell::new(0usize));
    let trigger = host
        .runtime
        .spawn_task(host.runtime.task_scope(), |_| ())
        .expect("spawn the trigger");
    {
        let counter = Rc::clone(&trigger_runs);
        let first = requests[0];
        host.runtime
            .task_done(trigger, move |_| {
                counter.set(counter.get() + 1);
                first.deny().expect("release the first epoch");
                Ok(())
            })
            .expect("register the trigger continuation");
    }
    host.runtime.wait_for_tasks();
    assert!(host.wake.is_pending(), "the completions wake the host");
    assert!(
        runs.borrow().is_empty(),
        "the epochs suspend every chain task"
    );
    for &ctx in &parent_ctxs {
        assert!(!host.runtime.window_accepts_input(ctx));
    }

    host.deliver_tasks().expect("deliver the capped rounds");
    assert_eq!(trigger_runs.get(), 1, "the trigger runs exactly once");
    assert_eq!(
        *runs.borrow(),
        (0..(COUNT - 1) as u32).collect::<Vec<_>>(),
        "the cap stops the chain after MAX_DELIVERY_ROUNDS rounds"
    );
    assert!(
        host.runtime.has_ready_delivery(),
        "the rest of the chain stays queued"
    );
    assert_eq!(
        host.runtime.task_status(tasks[COUNT - 1]),
        Some(TaskStatus::Completed),
        "the last chain step has not run yet"
    );

    // 上限投递了私有 REDRIVE；消息本身携带剩余交付。
    let hwnd = host.hwnd(MAIN).expect("the primary HWND");
    let mut message = MSG::default();
    let found = unsafe {
        PeekMessageW(
            &mut message,
            Some(hwnd),
            host_message::REDRIVE,
            host_message::REDRIVE,
            PM_REMOVE,
        )
    };
    assert!(found.as_bool(), "the cap posts a private redrive message");
    assert_eq!(message.message, host_message::REDRIVE);
    {
        let _pointer = HostPointer::install(&mut host as *mut Host);
        // 安全：消息来自本线程队列，窗口由宿主持有；派发期间不访问 host。
        unsafe { DispatchMessageW(&message) };
    }

    assert_eq!(
        *runs.borrow(),
        (0..COUNT as u32).collect::<Vec<_>>(),
        "the redrive message delivers the rest in order"
    );
    assert_eq!(trigger_runs.get(), 1, "the trigger is not re-run");
    for (index, &ctx) in parent_ctxs.iter().enumerate() {
        assert_eq!(
            host.runtime.task_status(tasks[index]),
            Some(TaskStatus::Delivered)
        );
        assert!(
            host.runtime.window_accepts_input(ctx),
            "every epoch resolved"
        );
    }
    assert!(
        !host.runtime.has_ready_delivery(),
        "no ready step is stranded or idle"
    );
    let mut message = MSG::default();
    assert!(
        !unsafe {
            PeekMessageW(
                &mut message,
                Some(hwnd),
                host_message::REDRIVE,
                host_message::REDRIVE,
                PM_REMOVE,
            )
        }
        .as_bool(),
        "an empty queue posts no second redrive"
    );
}

#[test]
fn a_panicking_close_handler_is_a_diagnostic_and_the_parent_stays_open() {
    const CONFIRM: &str = "confirm";
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(
                WindowSpec::new(MAIN)
                    .primary()
                    .close_policy(ClosePolicy::Confirm),
                |window| {
                    window
                        .on_close(|_| -> CloseOutcome { panic!("close boom") })
                        .expect("register the close handler");
                    view! { <view><text>"Ready"</text></view> }
                },
            )?;
            catalog.window(WindowSpec::new(CONFIRM).confirmation_for(MAIN), |_| {
                view! { <view><text>"Confirm"</text></view> }
            })?;
            Ok(())
        })
        .expect("declare the closing catalog");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("render the primary window");

    send_msg(
        &mut host,
        MSG {
            message: WM_CLOSE,
            ..Default::default()
        },
    );
    assert!(
        host.deferred_error.take().is_none(),
        "a close handler panic cannot end the message loop"
    );
    let diagnostics = host.take_diagnostics();
    assert!(
        diagnostics.iter().any(|diagnostic| {
            diagnostic.window() == Some(MAIN)
                && matches!(
                    diagnostic.runtime(),
                    Some(RuntimeDiagnostic::WindowRequestFailed(WindowError::Close(
                        CloseError::HandlerPanicked { panic, .. }
                    ))) if panic.message().contains("close boom")
                )
        }),
        "the panic is surfaced: {diagnostics:?}"
    );
    assert!(host.hwnd(MAIN).is_some(), "the parent stays open");
    assert!(host.windows[MAIN].enabled, "the parent is re-enabled");
    assert!(
        host.runtime.window_accepts_input(host.windows[MAIN].ctx),
        "the close epoch is aborted"
    );
}

#[test]
fn closing_the_confirmation_window_denies_the_parent() {
    let mut host = open_confirm_host();
    send_msg(
        &mut host,
        MSG {
            message: WM_CLOSE,
            ..Default::default()
        },
    );
    assert!(!host.windows[MAIN].enabled);
    send_msg_in(
        &mut host,
        "confirm",
        MSG {
            message: WM_CLOSE,
            ..Default::default()
        },
    );
    assert!(host.hwnd("confirm").is_none());
    assert!(host.hwnd(MAIN).is_some());
    assert!(host.windows[MAIN].enabled);
}

#[test]
fn escape_on_the_confirmation_denies_and_reenables_the_parent() {
    let mut host = open_confirm_host();
    send_msg(
        &mut host,
        MSG {
            message: WM_CLOSE,
            ..Default::default()
        },
    );
    assert!(!host.windows[MAIN].enabled);

    send_msg_in(
        &mut host,
        "confirm",
        MSG {
            message: WM_KEYDOWN,
            wParam: WPARAM(VK_ESCAPE.0 as usize),
            ..Default::default()
        },
    );
    assert!(host.hwnd("confirm").is_none());
    assert!(host.windows[MAIN].enabled);
    assert!(host.runtime.window_accepts_input(host.windows[MAIN].ctx));
}

#[test]
fn allow_from_the_confirmation_closes_the_group() {
    let mut host = open_confirm_host();
    send_msg(
        &mut host,
        MSG {
            message: WM_CLOSE,
            ..Default::default()
        },
    );
    click_label_in(&mut host, "confirm", "Allow");
    assert!(host.runtime.windows().is_empty());
    assert!(host.hwnd(MAIN).is_none());
    assert!(host.hwnd("confirm").is_none());
}

#[test]
fn expected_dispatch_rejections_are_no_ops() {
    let mut app = Runtime::new();
    app.open_window("main", |_| {
        view! { <text-input value="x" aria:label="Input" /> }
    })
    .expect("open window");
    let id = app
        .presentation()
        .expect("snapshot")
        .find_label("Input")
        .expect("input")
        .id();
    assert!(
        app.blur_node(id).is_err(),
        "an unfocused input rejects blur"
    );
    assert!(
        ignore_expected_dispatch(app.blur_node(id)).is_ok(),
        "the host ignores the rejection"
    );
}

/// 关闭时 panic 的窗口内容。
#[component]
fn PublicClosePanicWindow() -> MountResult<MountPlan> {
    on_cleanup(|| panic!("close cleanup boom"));
    view! { <text>"closing"</text> }
}

#[test]
fn wm_close_surfaces_a_close_time_cleanup_panic_under_the_closing_window() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(480, 240), |_| {
                view! { <PublicClosePanicWindow /> }
            })?;
            catalog.window(WindowSpec::new("aux").sized(480, 240), |_| {
                view! { <text>"aux"</text> }
            })?;
            Ok(())
        })
        .expect("declare the windows");
    runtime.show(MAIN).expect("show the main window");
    runtime.show("aux").expect("show the auxiliary window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("the first frame");
    assert!(host.take_diagnostics().is_empty(), "mounting is clean");

    send_msg(
        &mut host,
        MSG {
            message: WM_CLOSE,
            ..Default::default()
        },
    );
    let diagnostics = host.take_diagnostics();
    assert!(
        diagnostics.iter().any(|diagnostic| {
            diagnostic.window() == Some(MAIN)
                && matches!(
                    diagnostic.runtime(),
                    Some(RuntimeDiagnostic::CleanupPanicked(panic))
                        if panic.message() == "close cleanup boom"
                )
        }),
        "the close-time cleanup panic is keyed to the closing window: {diagnostics:?}"
    );
    assert!(host.hwnd(MAIN).is_none(), "the closed window is destroyed");
    assert!(
        !host.pump().expect("the message loop survives the close"),
        "the auxiliary window keeps the session alive"
    );
}

/// 单窗口 `WM_CLOSE`：没有存活窗口可供窗口 turn 的重绘排空，关闭 turn
/// 必须自己把 close-time cleanup panic 放进公开队列。
#[test]
fn a_last_window_close_drains_the_cleanup_panic_before_any_repaint() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(480, 240), |_| {
                view! { <PublicClosePanicWindow /> }
            })
        })
        .expect("declare the single window");
    runtime.show(MAIN).expect("show the window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("the first frame");
    assert!(host.take_diagnostics().is_empty(), "mounting is clean");

    // `send_msg` 同步派发后立即同步并重绘；此时已经没有存活窗口，
    // `with_window` 的 turn 排空无从发生。只有 `close_from_window` 的
    // 显式排空能在任何后续重绘之前把诊断交给公开 sink。
    send_msg(
        &mut host,
        MSG {
            message: WM_CLOSE,
            ..Default::default()
        },
    );
    let diagnostics = host.take_diagnostics();
    assert!(
        diagnostics.iter().any(|diagnostic| {
            diagnostic.window() == Some(MAIN)
                && matches!(
                    diagnostic.runtime(),
                    Some(RuntimeDiagnostic::CleanupPanicked(panic))
                        if panic.message() == "close cleanup boom"
                )
        }),
        "the last-window close turn drains its cleanup panic: {diagnostics:?}"
    );
    assert!(host.hwnd(MAIN).is_none(), "the closed window is destroyed");
    assert!(
        host.pump().expect("the session ends without an error"),
        "the last window closing ends the session"
    );
}

#[test]
fn allowing_a_confirm_close_surfaces_cleanup_panics_under_the_parent_window() {
    const CONFIRM: &str = "confirm";
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(
                WindowSpec::new(MAIN)
                    .primary()
                    .close_policy(ClosePolicy::Confirm),
                |window| {
                    on_cleanup(|| panic!("confirm close cleanup boom"));
                    window
                        .on_close(move |_| {
                            window.request_show(CONFIRM).expect("show the confirmation");
                            CloseOutcome::Pending
                        })
                        .expect("register the close handler");
                    view! { <text>"confirm parent"</text> }
                },
            )?;
            catalog.window(WindowSpec::new(CONFIRM).confirmation_for(MAIN), |window| {
                let request = window
                    .close_request()
                    .expect("read the close request")
                    .expect("a pending epoch");
                view! {
                    <view>
                        <button
                            aria:label="Allow"
                            on:click=move || request.allow().expect("allow")
                        >"Allow"</button>
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("declare the confirmation catalog");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("the first frame");

    send_msg(
        &mut host,
        MSG {
            message: WM_CLOSE,
            ..Default::default()
        },
    );
    assert!(host.hwnd(CONFIRM).is_some(), "the confirmation opens");
    assert!(
        host.take_diagnostics().is_empty(),
        "a pending close is not a diagnostic"
    );

    click_label_in(&mut host, CONFIRM, "Allow");
    let diagnostics = host.take_diagnostics();
    assert!(
        diagnostics.iter().any(|diagnostic| {
            diagnostic.window() == Some(MAIN)
                && matches!(
                    diagnostic.runtime(),
                    Some(RuntimeDiagnostic::CleanupPanicked(panic))
                        if panic.message() == "confirm close cleanup boom"
                )
        }),
        "the allowed close keys the parent cleanup panic: {diagnostics:?}"
    );
    assert!(host.hwnd(MAIN).is_none(), "the parent window closed");
    assert!(host.hwnd(CONFIRM).is_none(), "the confirmation closed");
}

/// 点击后向目录窗口排队 `request_show`，并把共享 Store 填到告警阈值之上。
#[component]
fn PublicShowRequestButton(window: WindowCtx, rows: TodoStore) -> MountResult<MountPlan> {
    view! {
        <button
            aria:label="Open details"
            on:click={move || -> Result<(), HandlerError> {
                rows.insert_batch((0..1_001).map(|index| format!("r{index}")))?;
                window
                    .request_show("details")
                    .map_err(|error| HandlerError::new(error.to_string()))?;
                Ok(())
            }}
        >"Open details"</button>
    }
}

/// 共享 Store 上的非窗口化 `For`；在 details 窗口挂载时触发告警。
#[component]
fn PublicShowingRows(rows: TodoStore) -> MountResult<MountPlan> {
    let set = {
        let rows = rows.clone();
        memo(move || rows.rows(TodoFilter::All))
    };
    view! {
        <For each={set} store={rows} key={|row: &TodoRow| row.id}>
            {move |row: RowView<TodoRow>| view! {
                <text>{once(format!("Row {}", row.key().raw()))}</text>
            }}
        </For>
    }
}

#[test]
fn a_show_request_surfaces_mount_diagnostics_under_the_shown_window() {
    let mut runtime = Runtime::new();
    let rows = runtime.setup(TodoStore::new).expect("application setup");
    runtime
        .declare_windows(move |catalog| {
            let main_rows = rows.clone();
            let detail_rows = rows.clone();
            catalog.window(
                WindowSpec::new(MAIN).primary().sized(480, 240),
                move |window| {
                    let rows = main_rows.clone();
                    view! { <PublicShowRequestButton window={window} rows={rows} /> }
                },
            )?;
            catalog.window(WindowSpec::new("details").sized(480, 240), move |_| {
                let rows = detail_rows.clone();
                view! { <PublicShowingRows rows={rows} /> }
            })?;
            Ok(())
        })
        .expect("declare the windows");
    runtime.show(MAIN).expect("show the main window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("the first frame");
    assert!(host.hwnd("details").is_none(), "details is still closed");
    assert!(host.take_diagnostics().is_empty(), "mounting is clean");

    public_click(&mut host, MAIN, "Open details");
    let diagnostics = host.take_diagnostics();
    assert!(
        diagnostics.iter().any(|diagnostic| {
            diagnostic.window() == Some("details")
                && matches!(
                    diagnostic.runtime(),
                    Some(RuntimeDiagnostic::NonWindowedFor { total_rows: 1_001 })
                )
        }),
        "the show request mounts the For under the shown window: {diagnostics:?}"
    );
    assert!(
        host.hwnd("details").is_some(),
        "the request created the native window"
    );
}

/// 点击后请求关闭自身窗口；owner cleanup 在关闭时 panic。
#[component]
fn PublicCloseRequestButton(window: WindowCtx) -> MountResult<MountPlan> {
    on_cleanup(|| panic!("requested close cleanup boom"));
    view! {
        <button
            aria:label="Request close"
            on:click={move || {
                window.request_close().expect("queue the close");
            }}
        >"Request close"</button>
    }
}

#[test]
fn a_close_request_surfaces_cleanup_panics_under_the_closed_window() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(480, 240), |window| {
                view! { <PublicCloseRequestButton window={window} /> }
            })
        })
        .expect("declare the window");
    runtime.show(MAIN).expect("show the window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("the first frame");
    assert!(host.take_diagnostics().is_empty(), "mounting is clean");

    public_click(&mut host, MAIN, "Request close");
    let diagnostics = host.take_diagnostics();
    assert!(
        diagnostics.iter().any(|diagnostic| {
            diagnostic.window() == Some(MAIN)
                && matches!(
                    diagnostic.runtime(),
                    Some(RuntimeDiagnostic::CleanupPanicked(panic))
                        if panic.message() == "requested close cleanup boom"
                )
        }),
        "the requested close keeps its window key: {diagnostics:?}"
    );
    assert!(
        host.hwnd(MAIN).is_none(),
        "the settlement closed the native window"
    );
}

#[test]
fn a_queued_close_request_keys_the_handler_panic_diagnostic() {
    const CONFIRM: &str = "confirm";
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(
                WindowSpec::new(MAIN)
                    .primary()
                    .close_policy(ClosePolicy::Confirm),
                |window| {
                    window
                        .on_close(|_| -> CloseOutcome { panic!("queued close boom") })
                        .expect("register the close handler");
                    view! {
                        <button
                            aria:label="Request close"
                            on:click={move || {
                                window.request_close().expect("queue the close");
                            }}
                        >"Request close"</button>
                    }
                },
            )?;
            catalog.window(WindowSpec::new(CONFIRM).confirmation_for(MAIN), |_| {
                view! { <text>"confirm"</text> }
            })?;
            Ok(())
        })
        .expect("declare the confirmation catalog");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("the first frame");
    assert!(host.take_diagnostics().is_empty(), "mounting is clean");

    public_click(&mut host, MAIN, "Request close");
    let diagnostics = host.take_diagnostics();
    assert!(
        diagnostics.iter().any(|diagnostic| {
            diagnostic.window() == Some(MAIN)
                && matches!(
                    diagnostic.runtime(),
                    Some(RuntimeDiagnostic::WindowRequestFailed(WindowError::Close(
                        CloseError::HandlerPanicked { panic, .. }
                    ))) if panic.message().contains("queued close boom")
                )
        }),
        "the settlement keeps the handler's window key: {diagnostics:?}"
    );
    assert!(host.hwnd(MAIN).is_some(), "the parent stays open");
}

/// 共享 Store 的 Seed 按钮；用于在宿主接管前填充行集。
#[component]
fn PublicSeedButton(rows: TodoStore) -> MountResult<MountPlan> {
    view! {
        <button aria:label="Seed shared rows" on:click={move || -> Result<(), WriteError> {
            rows.insert_batch((0..1_001).map(|index| format!("r{index}")))?;
            Ok(())
        }}>"Seed"</button>
    }
}

#[test]
fn a_pre_open_diagnostic_is_reported_without_a_window() {
    const DETAILS: &str = "details";
    let mut runtime = Runtime::new();
    let rows = runtime.setup(TodoStore::new).expect("application setup");
    runtime
        .declare_windows(move |catalog| {
            let main_rows = rows.clone();
            let detail_rows = rows.clone();
            catalog.window(WindowSpec::new(MAIN).primary().sized(480, 240), move |_| {
                let rows = main_rows.clone();
                view! { <PublicSeedButton rows={rows} /> }
            })?;
            catalog.window(WindowSpec::new(DETAILS).sized(480, 240), move |_| {
                let rows = detail_rows.clone();
                view! { <PublicShowingRows rows={rows} /> }
            })?;
            Ok(())
        })
        .expect("declare the windows");
    runtime.show(MAIN).expect("show the primary window");
    runtime
        .click_label("Seed shared rows")
        .expect("seed the shared rows");
    // details 的挂载发生在宿主接管前；运行时记录了窗口键，但接管时的
    // 整体排空不能把旧的键带进宿主的窗口 turn。
    runtime
        .show(DETAILS)
        .expect("mount details before the host opens");

    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    let diagnostics = host.take_diagnostics();
    assert!(
        diagnostics.iter().any(|diagnostic| {
            diagnostic.window().is_none()
                && matches!(
                    diagnostic.runtime(),
                    Some(RuntimeDiagnostic::NonWindowedFor { total_rows: 1_001 })
                )
        }),
        "a pre-open mount diagnostic has no window key: {diagnostics:?}"
    );
    assert!(
        diagnostics
            .iter()
            .all(|diagnostic| diagnostic.window() != Some(DETAILS)),
        "the pre-open window key is not carried into the host sink: {diagnostics:?}"
    );
}

#[test]
fn the_primary_first_mount_diagnostic_keeps_the_primary_key() {
    const AUX: &str = "aux";
    let mut runtime = Runtime::new();
    let rows = runtime.setup(TodoStore::new).expect("application setup");
    runtime
        .declare_windows(move |catalog| {
            let main_rows = rows.clone();
            let aux_rows = rows.clone();
            catalog.window(WindowSpec::new(MAIN).primary().sized(480, 240), move |_| {
                let rows = main_rows.clone();
                view! { <PublicShowingRows rows={rows} /> }
            })?;
            catalog.window(WindowSpec::new(AUX).sized(480, 240), move |_| {
                let rows = aux_rows.clone();
                view! { <PublicSeedButton rows={rows} /> }
            })?;
            Ok(())
        })
        .expect("declare the windows");
    // primary 的首次挂载留给 `Host::open`：先在辅助窗口里把共享行集填到
    // 告警阈值之上，让 primary 挂载本身产生诊断。
    runtime.show(AUX).expect("show the seeding window");
    runtime
        .click_label("Seed shared rows")
        .expect("seed the shared rows");

    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    let diagnostics = host.take_diagnostics();
    let mounts: Vec<_> = diagnostics
        .iter()
        .filter(|diagnostic| {
            matches!(
                diagnostic.runtime(),
                Some(RuntimeDiagnostic::NonWindowedFor { total_rows: 1_001 })
            )
        })
        .collect();
    assert_eq!(
        mounts.len(),
        1,
        "one primary mount warning: {diagnostics:?}"
    );
    assert_eq!(
        mounts[0].window(),
        Some(MAIN),
        "the primary first mount keeps the primary key"
    );
}

/// 任务 continuation 在交付批次里填充共享行集。
#[component]
fn PublicDeliveryRows(window: WindowCtx, rows: TodoStore) -> MountResult<MountPlan> {
    let set = {
        let rows = rows.clone();
        memo(move || rows.rows(TodoFilter::All))
    };
    let scope = window.task_scope();
    let delivery_rows = rows.clone();
    view! {
        <view>
            <button aria:label="Start delivery" on:click={move || {
                let rows = delivery_rows.clone();
                let _ = scope.spawn(|_| ()).and_then(|task| {
                    task.on_done(move |_| {
                        rows.insert_batch((0..1_001).map(|index| format!("r{index}")))
                            .map_err(|err| MountError::from(WriteError::from(err)))?;
                        Ok(())
                    })
                });
            }}>"Start delivery"</button>
            <For each={set} store={rows} key={|row: &TodoRow| row.id}>
                {move |row: RowView<TodoRow>| view! {
                    <text>{once(format!("Row {}", row.key().raw()))}</text>
                }}
            </For>
        </view>
    }
}

#[test]
fn a_delivery_batch_diagnostic_reaches_the_public_sink_without_a_window() {
    let mut runtime = Runtime::new();
    let rows = runtime.setup(TodoStore::new).expect("application setup");
    runtime
        .declare_windows(move |catalog| {
            catalog.window(
                WindowSpec::new(MAIN).primary().sized(480, 240),
                move |window| {
                    let rows = rows.clone();
                    view! { <PublicDeliveryRows window={window} rows={rows} /> }
                },
            )
        })
        .expect("declare the window");
    runtime.show(MAIN).expect("show the window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("the first frame");
    assert!(host.take_diagnostics().is_empty(), "mounting is clean");

    // in-crate 例外：宿主没有公开的“在窗口里启动任务”入口，任务只能经
    // 宿主私有的 runtime 驱动；本用例仍只通过公开的
    // `Host::take_diagnostics` 观察结果。
    host.runtime
        .click_text("Start delivery")
        .expect("spawn the delivery task");
    host.runtime.wait_for_tasks();
    assert!(
        !host.pump().expect("the delivery keeps the loop alive"),
        "the window stays open"
    );
    let diagnostics = host.take_diagnostics();
    assert!(
        diagnostics.iter().any(|diagnostic| {
            diagnostic.window().is_none()
                && matches!(
                    diagnostic.runtime(),
                    Some(RuntimeDiagnostic::NonWindowedFor { total_rows: 1_001 })
                )
        }),
        "the delivery-batch diagnostic is application-level: {diagnostics:?}"
    );
    assert!(
        diagnostics.iter().all(|diagnostic| {
            !matches!(
                diagnostic.runtime(),
                Some(RuntimeDiagnostic::NonWindowedFor { .. })
            ) || diagnostic.window().is_none()
        }),
        "no window claims the delivery diagnostic: {diagnostics:?}"
    );
}

#[test]
fn a_failed_show_drains_its_cleanup_panic() {
    const BOOM: &str = "boom";
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(480, 240), |_| {
                view! { <text>"main"</text> }
            })?;
            catalog.window(WindowSpec::new(BOOM).sized(480, 240), |_| {
                on_cleanup(|| panic!("failed show cleanup boom"));
                Err(MountError::Component("show refused"))
            })?;
            Ok(())
        })
        .expect("declare the windows");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("the first frame");
    assert!(host.take_diagnostics().is_empty(), "opening is clean");

    let error = host.show(BOOM).expect_err("the failing mount is reported");
    assert!(
        matches!(
            error,
            HostError::Open(WindowError::Mount(MountError::Component("show refused")))
        ),
        "unexpected show error: {error:?}"
    );
    let diagnostics = host.take_diagnostics();
    assert!(
        diagnostics.iter().any(|diagnostic| {
            diagnostic.window() == Some(BOOM)
                && matches!(
                    diagnostic.runtime(),
                    Some(RuntimeDiagnostic::CleanupPanicked(panic))
                        if panic.message() == "failed show cleanup boom"
                )
        }),
        "a failed show still drains the cleanup panic it produced: {diagnostics:?}"
    );
    assert!(host.hwnd(BOOM).is_none(), "the failed window stays closed");
}

/// 显式 `Host::show` 是调用方的直接请求：窗口没有打开时错误原样返回，
/// 包括 factory/首帧刷新记录的创建拒绝；不降级为诊断。
#[test]
fn an_explicit_show_returns_a_creation_rejection_to_the_caller() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary(), |_| view! { <view /> })?;
            catalog.window(WindowSpec::new("bad"), |_| {
                // factory 处于 Setup + owner：memo 创建合法；首次读取在
                // Memo 阶段计算，其中的隐式创建被拒绝。
                let probe = memo(|| {
                    let _rejected = signal(1_u32);
                    1_i32
                });
                let _ = probe.get();
                view! { <text>"bad"</text> }
            })?;
            Ok(())
        })
        .expect("declare the catalog");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    let error = host
        .show("bad")
        .expect_err("the explicit show reports the failed open");
    assert!(
        matches!(
            error,
            HostError::Open(WindowError::Mount(MountError::Creation(_)))
        ),
        "the typed creation rejection reaches the caller: {error:?}"
    );
    assert!(
        host.take_diagnostics().is_empty(),
        "the explicit path does not downgrade the error to a diagnostic"
    );
    assert!(
        host.hwnd("bad").is_none(),
        "the rejected window stays closed"
    );
}

/// 会话动作里的 Show 没有调用方可以接收错误：cleanup 通道的创建拒绝
/// 只记诊断。消息不再点名 quit，因为同一通道也承载非 quit 的 Show。
#[test]
fn a_session_show_creation_rejection_uses_a_neutral_diagnostic() {
    let mut runtime = Runtime::new();
    let session = runtime.session();
    runtime
        .declare_windows(move |catalog| {
            catalog.window(WindowSpec::new(MAIN).primary(), move |_| {
                view! {
                    <view>
                        <button
                            aria:label="show-bad"
                            on:click={move || {
                                session.request_show("bad").expect("queue the session show");
                            }}
                        >"Show"</button>
                    </view>
                }
            })?;
            catalog.window(WindowSpec::new("bad"), |_| {
                let probe = memo(|| {
                    let _rejected = signal(1_u32);
                    1_i32
                });
                let _ = probe.get();
                view! { <text>"bad"</text> }
            })?;
            Ok(())
        })
        .expect("declare the catalog");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("render the primary window");
    click_label_in(&mut host, MAIN, "show-bad");
    assert!(
        host.hwnd("bad").is_none(),
        "the rejected window stays closed"
    );
    let diagnostics = host.take_diagnostics();
    assert!(
        diagnostics.iter().any(|diagnostic| {
            diagnostic.window() == Some("bad")
                && matches!(
                    diagnostic.runtime(),
                    Some(RuntimeDiagnostic::WindowRequestFailed(WindowError::Mount(
                        MountError::Creation(_)
                    )))
                )
        }),
        "the session rejection is surfaced as a typed diagnostic: {diagnostics:?}"
    );
    assert!(
        diagnostics
            .iter()
            .filter_map(HostDiagnostic::note)
            .all(|message| !message.contains("during quit")),
        "a non-quit Show is not described as quit: {diagnostics:?}"
    );
    assert!(host.runtime.presentation().is_ok(), "the session survives");
}
