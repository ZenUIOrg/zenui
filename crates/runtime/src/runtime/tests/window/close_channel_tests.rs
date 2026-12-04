#![allow(unused_braces)]

use crate::prelude::*;
use crate::runtime::*;

/// 模拟其它操作留给全局通道的陈旧错误；关闭入口必须在调用处理器或
/// cleanup 之前丢弃它们，否则一次干净的关闭会被误判为失败。
fn seed_stale_channels(app: &Runtime) {
    let mut state = app.state.borrow_mut();
    state.fault = Some(crate::context::ContextFault {
        operation: "Signal::set",
        phase: Phase::Memo,
    });
    state.write_error = Some(WriteError::Context {
        operation: "Transaction::finish",
        phase: Phase::Memo,
    });
    state.creation_error = Some(CreationError::NoOwner {
        phase: Phase::Event,
    });
}

fn assert_channels_empty(app: &Runtime) {
    let state = app.state.borrow();
    assert!(state.fault.is_none(), "the context fault is consumed");
    assert!(state.write_error.is_none(), "the write error is consumed");
    assert!(
        state.creation_error.is_none(),
        "the creation rejection is consumed"
    );
}

#[test]
fn begin_confirm_close_discards_stale_entry_errors() {
    let mut app = Runtime::with_clock(FakeClock::new());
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
                            .expect("queue the confirmation");
                        CloseOutcome::Pending
                    })
                    .expect("register the close handler");
                view! { <view><text>"parent"</text></view> }
            },
        )?;
        catalog.window(
            WindowSpec::new("confirm").confirmation_for("main"),
            |_| view! { <view /> },
        )?;
        Ok(())
    })
    .expect("declare the windows");
    let main = app.show("main").expect("show the primary window");
    seed_stale_channels(&app);

    app.request_close(main)
        .expect("stale errors from other operations must not reject the close");
    assert!(app.window_alive(main), "the parent stays open");
    assert!(
        app.windows()
            .iter()
            .any(|info| info.spec.key() == "confirm" && info.visible),
        "the confirmation opens despite the stale channel entries"
    );
    assert_channels_empty(&app);
}

#[test]
fn close_window_now_discards_stale_entry_errors() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| view! { <view /> })?;
        catalog.window(WindowSpec::new("other"), |_| view! { <view /> })?;
        Ok(())
    })
    .expect("declare the windows");
    let main = app.show("main").expect("show the main window");
    app.show("other").expect("show the other window");
    seed_stale_channels(&app);

    app.close_window(main)
        .expect("stale errors must not reject an unconditional close");
    assert!(!app.window_alive(main), "the window is closed");
    app.refresh().expect("the surviving window stays clean");
    assert_channels_empty(&app);
}

#[test]
fn quit_reports_the_first_activation_error_and_consumes_every_channel() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        // 字典序 "alpha" 在前：它的 cleanup fault 是 quit 报告的错误。
        catalog.window(WindowSpec::new("alpha").primary(), |_| {
            let sink = signal(0_i32);
            on_cleanup(move || sink.set(1));
            view! { <view /> }
        })?;
        catalog.window(WindowSpec::new("beta"), |_| {
            on_cleanup(|| {
                let _rejected = signal(1_u32);
            });
            view! { <view /> }
        })?;
        Ok(())
    })
    .expect("declare the windows");
    app.show("alpha").expect("show alpha");
    app.show("beta").expect("show beta");

    let error = app.quit().expect_err("alpha's cleanup fault is reported");
    assert_eq!(
        error,
        SessionError::Window(WindowError::Mount(MountError::Context {
            operation: "Signal::set",
            phase: Phase::Idle,
        })),
        "quit keeps the first activation's error and drops beta's rejection"
    );
    assert!(app.windows().is_empty(), "both activations are released");
    assert!(!app.session_alive(), "quit ends the session");
    assert_channels_empty(&app);
}

#[test]
fn confirmation_settlement_consumes_every_cleanup_channel() {
    let mut app = Runtime::with_clock(FakeClock::new());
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
                            .expect("queue the confirmation");
                        CloseOutcome::Pending
                    })
                    .expect("register the close handler");
                view! { <view><text>"parent"</text></view> }
            },
        )?;
        catalog.window(
            WindowSpec::new("confirm").confirmation_for("main"),
            |window| {
                let request = window
                    .close_request()
                    .expect("read the pending request")
                    .expect("a pending epoch");
                let sink = signal(0_i32);
                on_cleanup(move || {
                    let _rejected = signal(1_u32);
                    sink.set(1);
                });
                view! {
                    <view>
                        <button
                            aria:label="allow"
                            on:click={move || request.allow().expect("allow")}
                        >"Allow"</button>
                    </view>
                }
            },
        )?;
        Ok(())
    })
    .expect("declare the windows");
    let main = app.show("main").expect("show the primary window");
    app.request_close(main).expect("open the confirmation");
    app.click_label("allow").expect("queue the allow reply");

    let error = app
        .apply_window_requests()
        .expect_err("the cleanup creation rejection is reported");
    assert_eq!(error, WindowError::Creation(CreationError::Cleanup));
    assert!(app.windows().is_empty(), "the close group is released");
    assert_channels_empty(&app);
}
