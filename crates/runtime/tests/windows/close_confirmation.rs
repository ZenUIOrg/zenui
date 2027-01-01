#![allow(unused_braces)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use zenui_macro::{component, view};
use zenui_runtime::RuntimeDiagnostic;
use zenui_runtime::model::{FieldDef, FieldId, Row, SchemaBuilder};
use zenui_runtime::prelude::*;

type ReplyResult = Result<(), WindowError>;
type StaleReply = Rc<RefCell<Option<ReplyResult>>>;
type DoubleReply = Rc<RefCell<Option<(ReplyResult, ReplyResult)>>>;

#[derive(Clone, Copy)]
enum HandlerMode {
    ShowConfirmation,
    AllowImmediately,
    DenyImmediately,
    DoNothing,
    Panic,
    Missing,
    OutcomeAllow,
    OutcomeDeny,
}

struct ConfirmHarness {
    app: Runtime,
    main: WindowCtx,
    close_runs: Rc<Cell<u32>>,
    last_request: Rc<RefCell<Option<CloseRequest>>>,
    last_source: Rc<RefCell<Option<CloseSource>>>,
    stale_request: Rc<RefCell<Option<CloseRequest>>>,
    stale_result: StaleReply,
    double_result: DoubleReply,
}

fn open(mode: HandlerMode) -> ConfirmHarness {
    let mut app = Runtime::with_clock(FakeClock::new());
    let draft = app.setup(|| signal(String::new())).expect("app setup");
    let close_runs = Rc::new(Cell::new(0));
    let last_request: Rc<RefCell<Option<CloseRequest>>> = Rc::new(RefCell::new(None));
    let last_source: Rc<RefCell<Option<CloseSource>>> = Rc::new(RefCell::new(None));
    let stale_request: Rc<RefCell<Option<CloseRequest>>> = Rc::new(RefCell::new(None));
    let stale_result: StaleReply = Rc::new(RefCell::new(None));
    let double_result: DoubleReply = Rc::new(RefCell::new(None));

    let main_runs = close_runs.clone();
    let main_last = last_request.clone();
    let main_source = last_source.clone();
    let confirm_stale = stale_request.clone();
    let confirm_stale_result = stale_result.clone();
    let confirm_double_result = double_result.clone();
    app.declare_windows(move |catalog| {
        catalog.window(
            WindowSpec::new("main")
                .primary()
                .close_policy(ClosePolicy::Confirm),
            move |window| {
                if !matches!(mode, HandlerMode::Missing) {
                    let runs = main_runs.clone();
                    let last = main_last.clone();
                    let source = main_source.clone();
                    window
                        .on_close(move |event| {
                            runs.set(runs.get() + 1);
                            *last.borrow_mut() = Some(event.request());
                            *source.borrow_mut() = Some(event.source());
                            match mode {
                                HandlerMode::ShowConfirmation => {
                                    window
                                        .request_show("confirm")
                                        .expect("show the confirmation window");
                                }
                                HandlerMode::AllowImmediately => {
                                    event.request().allow().expect("allow immediately");
                                }
                                HandlerMode::DenyImmediately => {
                                    event.request().deny().expect("deny immediately");
                                }
                                HandlerMode::Panic => panic!("the close handler failed"),
                                HandlerMode::OutcomeAllow => return CloseOutcome::Allow,
                                HandlerMode::OutcomeDeny => return CloseOutcome::Deny,
                                HandlerMode::DoNothing | HandlerMode::Missing => {}
                            }
                            CloseOutcome::Pending
                        })
                        .expect("register the close handler");
                }
                view! {
                    <view>
                        <text-input
                            class="focus-visible:border-accent"
                            aria:label="main-draft"
                            value={draft}
                            on:input={move |value: String| draft.set(value)}
                        />
                        <button
                            aria:label="main-action"
                            on:click={move || draft.set(String::from("acted"))}
                        >"Act"</button>
                    </view>
                }
            },
        )?;
        catalog.window(
            WindowSpec::new("confirm").confirmation_for("main"),
            move |window| {
                let request = window
                    .close_request()
                    .expect("read the pending close request")
                    .expect("the confirmation opens during a pending close");
                let note = signal(String::new());
                let stale = confirm_stale.clone();
                let stale_result = confirm_stale_result.clone();
                let double_result = confirm_double_result.clone();
                view! {
                    <view>
                        <text-input
                            aria:label="confirm-note"
                            value={note}
                            on:input={move |value: String| note.set(value)}
                        />
                        <button
                            aria:label="Allow"
                            on:click={move || {
                                request.allow().expect("allow the close");
                            }}
                        >"Allow"</button>
                        <button
                            aria:label="Deny"
                            on:click={move || {
                                request.deny().expect("deny the close");
                            }}
                        >"Deny"</button>
                        <button
                            aria:label="Escape"
                            on:click={move || {
                                window
                                    .request_close()
                                    .expect("the confirmation close request denies");
                            }}
                        >"Escape"</button>
                        <button
                            aria:label="Double allow"
                            on:click={move || {
                                let first = request.allow();
                                *double_result.borrow_mut() = Some((first, request.allow()));
                            }}
                        >"Double"</button>
                        <button
                            aria:label="Stale allow"
                            on:click={move || {
                                if let Some(stale) = *stale.borrow() {
                                    *stale_result.borrow_mut() = Some(stale.allow());
                                }
                            }}
                        >"Stale"</button>
                    </view>
                }
            },
        )?;
        Ok(())
    })
    .expect("declare the confirmation catalog");
    let main = app.show("main").expect("show main");
    ConfirmHarness {
        app,
        main,
        close_runs,
        last_request,
        last_source,
        stale_request,
        stale_result,
        double_result,
    }
}

impl ConfirmHarness {
    fn confirmation(&self) -> Option<WindowCtx> {
        self.app
            .windows()
            .into_iter()
            .find(|info| info.spec.key() == "confirm")
            .map(|info| info.window)
    }

    fn open_confirmation(&mut self) -> WindowCtx {
        self.app
            .request_close(self.main)
            .expect("request the close");
        self.confirmation().expect("the confirmation is open")
    }

    fn request(&self) -> CloseRequest {
        self.last_request
            .borrow()
            .expect("the handler received a request")
    }
}

#[test]
fn catalog_rejects_invalid_confirmation_bindings() {
    fn declare(
        declare: impl FnOnce(&mut WindowCatalog) -> Result<(), CatalogError>,
    ) -> Result<(), CatalogError> {
        Runtime::with_clock(FakeClock::new()).declare_windows(declare)
    }

    let error = declare(|catalog| {
        catalog.window(
            WindowSpec::new("main")
                .primary()
                .close_policy(ClosePolicy::Confirm),
            |_| view! { <view /> },
        )?;
        catalog.window(
            WindowSpec::new("confirm").confirmation_for("missing"),
            |_| {
                view! { <view /> }
            },
        )
    })
    .expect_err("the parent must exist");
    assert_eq!(error, CatalogError::UnknownConfirmationParent("confirm"));

    let error = declare(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <view /> }
        })?;
        catalog.window(WindowSpec::new("confirm").confirmation_for("main"), |_| {
            view! { <view /> }
        })
    })
    .expect_err("the parent must opt into confirmation");
    assert_eq!(error, CatalogError::ConfirmationParentNotConfirm("main"));

    let error = declare(|catalog| {
        catalog.window(
            WindowSpec::new("main")
                .primary()
                .close_policy(ClosePolicy::Confirm)
                .confirmation_for("main"),
            |_| view! { <view /> },
        )
    })
    .expect_err("a window cannot confirm itself");
    assert_eq!(error, CatalogError::ConfirmationParentIsSelf("main"));

    let error = declare(|catalog| {
        catalog.window(
            WindowSpec::new("main")
                .primary()
                .close_policy(ClosePolicy::Confirm),
            |_| view! { <view /> },
        )?;
        catalog.window(WindowSpec::new("a").confirmation_for("main"), |_| {
            view! { <view /> }
        })?;
        catalog.window(WindowSpec::new("b").confirmation_for("main"), |_| {
            view! { <view /> }
        })
    })
    .expect_err("a parent has one confirmation window");
    assert_eq!(error, CatalogError::DuplicateConfirmation("main"));

    let error = declare(|catalog| {
        catalog.window(
            WindowSpec::new("main")
                .primary()
                .close_policy(ClosePolicy::Confirm),
            |_| view! { <view /> },
        )?;
        catalog.window(
            WindowSpec::new("confirm")
                .confirmation_for("main")
                .close_policy(ClosePolicy::Confirm),
            |_| view! { <view /> },
        )
    })
    .expect_err("a confirmation window cannot nest another confirmation");
    assert_eq!(error, CatalogError::ConfirmationMustBeImmediate("confirm"));
}

#[test]
fn allow_closes_the_parent_and_confirmation_as_a_group() {
    let mut harness = open(HandlerMode::ShowConfirmation);
    let confirmation = harness.open_confirmation();
    assert_eq!(harness.close_runs.get(), 1);
    assert!(harness.app.window_alive(harness.main));
    assert!(harness.app.window_visible(confirmation));
    assert!(!harness.app.window_accepts_input(harness.main));
    assert!(harness.app.window_accepts_input(confirmation));
    assert_eq!(harness.app.focused_window(), Some(confirmation));
    harness.app.click_label("Allow").expect("click Allow");
    harness
        .app
        .apply_window_requests()
        .expect("settle the reply");
    assert!(harness.app.windows().is_empty());
    assert_eq!(
        harness.app.live_signals(),
        1,
        "only the app-owned draft signal survives the group release"
    );
    assert_eq!(harness.close_runs.get(), 1);
}

/// Allow 组释放时父窗口与确认窗口的 cleanup 抛出同一条消息。
#[component]
fn GroupCleanupBoom() -> MountResult<MountPlan> {
    on_cleanup(|| panic!("confirmation group cleanup boom"));
    view! { <text>"group payload"</text> }
}

/// 确认窗口：Allow 按钮，并与父窗口共用同一条 cleanup panic 消息。
#[component]
fn ConfirmationGroupCleanup(request: CloseRequest) -> MountResult<MountPlan> {
    on_cleanup(|| panic!("confirmation group cleanup boom"));
    view! {
        <button
            aria:label="Allow"
            on:click={move || request.allow().expect("allow the close")}
        >"Allow"</button>
    }
}

#[test]
fn allow_keeps_identical_cleanup_panics_for_both_group_windows() {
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
                            .expect("show the confirmation window");
                        CloseOutcome::Pending
                    })
                    .expect("register the close handler");
                view! { <GroupCleanupBoom /> }
            },
        )?;
        catalog.window(
            WindowSpec::new("confirm").confirmation_for("main"),
            |window| {
                let request = window
                    .close_request()
                    .expect("read the pending close request")
                    .expect("the confirmation opens during a pending close");
                view! { <ConfirmationGroupCleanup request={request} /> }
            },
        )?;
        Ok(())
    })
    .expect("declare the confirmation catalog");
    let main = app.show("main").expect("show main");
    assert!(app.take_diagnostics().is_empty(), "mounting is clean");

    app.request_close(main).expect("request the close");
    assert!(
        app.window_alive(main),
        "the parent stays open while pending"
    );
    app.click_label("Allow").expect("click Allow");
    app.apply_window_requests().expect("settle the reply");
    assert!(app.windows().is_empty(), "the group is released");

    // 父子窗口的 cleanup 消息相同；归到各自窗口的诊断都要保留。
    let diagnostics = app.take_diagnostics_with_windows();
    assert_eq!(
        diagnostics.len(),
        2,
        "one cleanup panic per group window: {diagnostics:?}"
    );
    assert!(
        matches!(
            &diagnostics[0],
            (Some("confirm"), RuntimeDiagnostic::CleanupPanicked(panic))
                if panic.message() == "confirmation group cleanup boom"
        ),
        "the confirmation keeps its own key: {diagnostics:?}"
    );
    assert!(
        matches!(
            &diagnostics[1],
            (Some("main"), RuntimeDiagnostic::CleanupPanicked(panic))
                if panic.message() == "confirmation group cleanup boom"
        ),
        "the parent keeps its own key: {diagnostics:?}"
    );
    assert!(
        app.take_diagnostics_with_windows().is_empty(),
        "a second drain returns no cloned entries"
    );
}

/// 关闭组 cleanup 故障探针：故障窗口同时拒绝一次隐式创建并抛出一条
/// cleanup panic；健康窗口的 cleanup 保持干净。
#[component]
fn CloseGroupCleanupFault(fault: bool) -> MountResult<MountPlan> {
    on_cleanup(move || {
        if fault {
            let _rejected = signal(1_u32);
        }
    });
    on_cleanup(move || {
        if fault {
            panic!("confirmation group cleanup fault");
        }
    });
    view! { <view /> }
}

/// 带 cleanup 故障的关闭组目录；`fault` 是故障窗口的目录键（`"main"` 或
/// `"confirm"`）。确认窗口提供 Allow、Deny 与 Escape 三个入口。
fn open_group_cleanup_fault(fault: &'static str) -> (Runtime, WindowCtx) {
    assert!(matches!(fault, "main" | "confirm"), "unknown fault window");
    let mut app = Runtime::with_clock(FakeClock::new());
    let main_fault = fault == "main";
    let confirmation_fault = fault == "confirm";
    app.declare_windows(move |catalog| {
        catalog.window(
            WindowSpec::new("main")
                .primary()
                .close_policy(ClosePolicy::Confirm),
            move |window| {
                window
                    .on_close(move |_| {
                        window
                            .request_show("confirm")
                            .expect("show the confirmation window");
                        CloseOutcome::Pending
                    })
                    .expect("register the close handler");
                view! {
                    <view>
                        <CloseGroupCleanupFault fault={main_fault} />
                    </view>
                }
            },
        )?;
        catalog.window(
            WindowSpec::new("confirm").confirmation_for("main"),
            move |window| {
                let request = window
                    .close_request()
                    .expect("read the pending close request")
                    .expect("the confirmation opens during a pending close");
                view! {
                    <view>
                        <CloseGroupCleanupFault fault={confirmation_fault} />
                        <button
                            aria:label="Allow"
                            on:click={move || request.allow().expect("allow the close")}
                        >"Allow"</button>
                        <button
                            aria:label="Deny"
                            on:click={move || request.deny().expect("deny the close")}
                        >"Deny"</button>
                        <button
                            aria:label="Escape"
                            on:click={move || {
                                window
                                    .request_close()
                                    .expect("the confirmation close request denies");
                            }}
                        >"Escape"</button>
                    </view>
                }
            },
        )?;
        Ok(())
    })
    .expect("declare the confirmation catalog");
    let main = app.show("main").expect("show main");
    assert!(app.take_diagnostics().is_empty(), "mounting is clean");
    (app, main)
}

/// Allow 回复结算关闭组时，确认窗口 cleanup 的 typed 拒绝归到确认窗口
/// （故障位置），而不是发起回复的父窗口；cleanup panic 与 typed 拒绝各
/// 恰好记录一次。
#[test]
fn a_queued_allow_reply_attributes_a_confirmation_cleanup_fault_to_the_confirmation() {
    let (mut app, main) = open_group_cleanup_fault("confirm");
    app.request_close(main).expect("request the close");
    app.click_label("Allow").expect("queue the allow reply");
    let error = app
        .apply_window_requests()
        .expect_err("the confirmation cleanup rejection is reported");
    assert_eq!(error, WindowError::Creation(CreationError::Cleanup));
    assert!(app.windows().is_empty(), "the group is released");

    let diagnostics = app.take_diagnostics_with_windows();
    assert_eq!(
        diagnostics,
        [
            (
                Some("confirm"),
                RuntimeDiagnostic::CleanupPanicked(PanicInfo::new(
                    "confirmation group cleanup fault"
                ))
            ),
            (
                Some("confirm"),
                RuntimeDiagnostic::WindowRequestFailed(WindowError::Creation(
                    CreationError::Cleanup
                ))
            ),
        ],
        "both faults stay keyed to the confirmation exactly once: {diagnostics:?}"
    );
    assert!(
        app.take_diagnostics_with_windows().is_empty(),
        "each diagnostic is delivered exactly once"
    );
}

/// 排队 Deny 回复与 Allow 回复走同一映射：确认窗口 cleanup 的故障仍归到
/// 确认窗口，而不是回复归属的父窗口。
#[test]
fn a_queued_deny_reply_attributes_a_confirmation_cleanup_fault_to_the_confirmation() {
    let (mut app, main) = open_group_cleanup_fault("confirm");
    app.request_close(main).expect("request the close");
    app.click_label("Deny").expect("queue the deny reply");
    let error = app
        .apply_window_requests()
        .expect_err("the confirmation cleanup rejection is reported");
    assert_eq!(error, WindowError::Creation(CreationError::Cleanup));
    assert!(app.window_alive(main), "deny keeps the parent open");
    assert!(
        app.window_accepts_input(main),
        "deny restores the parent input"
    );

    let diagnostics = app.take_diagnostics_with_windows();
    assert_eq!(
        diagnostics,
        [
            (
                Some("confirm"),
                RuntimeDiagnostic::CleanupPanicked(PanicInfo::new(
                    "confirmation group cleanup fault"
                ))
            ),
            (
                Some("confirm"),
                RuntimeDiagnostic::WindowRequestFailed(WindowError::Creation(
                    CreationError::Cleanup
                ))
            ),
        ],
        "both faults stay keyed to the confirmation exactly once: {diagnostics:?}"
    );
    assert!(
        app.take_diagnostics_with_windows().is_empty(),
        "each diagnostic is delivered exactly once"
    );
}

/// Escape 在确认窗口上走 `request_close_from` 的 Deny 入口；确认窗口
/// cleanup 的故障归到确认窗口（与 Allow/Deny 回复一致）。
#[test]
fn escape_deny_attributes_a_confirmation_cleanup_fault_to_the_confirmation() {
    let (mut app, main) = open_group_cleanup_fault("confirm");
    app.request_close(main).expect("request the close");
    app.click_label("Escape")
        .expect("the confirmation close request denies");
    let error = app
        .apply_window_requests()
        .expect_err("the confirmation cleanup rejection is reported");
    assert_eq!(error, WindowError::Creation(CreationError::Cleanup));
    assert!(app.window_alive(main), "deny keeps the parent open");
    assert!(
        app.window_accepts_input(main),
        "deny restores the parent input"
    );

    let diagnostics = app.take_diagnostics_with_windows();
    assert_eq!(
        diagnostics,
        [
            (
                Some("confirm"),
                RuntimeDiagnostic::CleanupPanicked(PanicInfo::new(
                    "confirmation group cleanup fault"
                ))
            ),
            (
                Some("confirm"),
                RuntimeDiagnostic::WindowRequestFailed(WindowError::Creation(
                    CreationError::Cleanup
                ))
            ),
        ],
        "both faults stay keyed to the confirmation exactly once: {diagnostics:?}"
    );
    assert!(
        app.take_diagnostics_with_windows().is_empty(),
        "each diagnostic is delivered exactly once"
    );
}

/// Deny 焦点恢复故障探针：挂起期间 `disabled` 迫使父窗口焦点结算到相邻
/// 控件；`armed` 后 `on:focus` 读取一个在 `Phase::Memo` 写入 Signal 的
/// memo，让恢复焦点的收尾 flush 以 Context fault 失败。初始焦点在 `armed`
/// 之前，保持干净。
#[component]
fn DenyFocusRestoreProbe(
    armed: Signal<bool>,
    disabled: Signal<bool>,
    draft: Signal<String>,
    focuses: Rc<Cell<u32>>,
) -> MountResult<MountPlan> {
    let sink = signal(0_i32);
    let lazy = memo(move || {
        sink.set(1);
        1_i32
    });
    let is_disabled = memo(move || disabled.get());
    view! {
        <view>
            <text-input
                aria:label="main-draft"
                value={draft}
                disabled={is_disabled}
                on:focus={move |_event: FocusEvent| {
                    focuses.set(focuses.get() + 1);
                    if armed.get() {
                        let _ = lazy.get();
                    }
                }}
                on:input={move |value: String| draft.set(value)}
            />
            <button aria:label="main-action">"Act"</button>
            <button aria:label="Disarm" on:click={move || armed.set(false)}>"Disarm"</button>
        </view>
    }
}

/// Deny 焦点恢复故障场景；确认窗口的按钮在挂起期间驱动父窗口的焦点
/// 结算并武装故障。`confirmation_fault` 让确认窗口 cleanup 同时拒绝一次
/// 隐式创建并 panic。
struct DenyFocusRestoreHarness {
    app: Runtime,
    main: WindowCtx,
    /// 最近一次关闭处理器收到的 epoch。
    epochs: Rc<Cell<u64>>,
    /// 父窗口 `on:focus` 处理器的运行次数。
    focuses: Rc<Cell<u32>>,
}

fn open_deny_focus_restore_fault(confirmation_fault: bool) -> DenyFocusRestoreHarness {
    let mut app = Runtime::with_clock(FakeClock::new());
    let (armed, disabled, draft) = app
        .setup(|| (signal(false), signal(false), signal(String::new())))
        .expect("app setup");
    let epochs = Rc::new(Cell::new(0));
    let focuses = Rc::new(Cell::new(0));
    let observed_epochs = epochs.clone();
    let probe_focuses = focuses.clone();
    app.declare_windows(move |catalog| {
        catalog.window(
            WindowSpec::new("main")
                .primary()
                .close_policy(ClosePolicy::Confirm),
            move |window| {
                let observed = observed_epochs.clone();
                let probe_focuses = probe_focuses.clone();
                window
                    .on_close(move |event| {
                        observed.set(event.request().epoch());
                        window
                            .request_show("confirm")
                            .expect("show the confirmation window");
                        CloseOutcome::Pending
                    })
                    .expect("register the close handler");
                view! {
                    <DenyFocusRestoreProbe
                        armed={armed}
                        disabled={disabled}
                        draft={draft}
                        focuses={probe_focuses}
                    />
                }
            },
        )?;
        catalog.window(
            WindowSpec::new("confirm").confirmation_for("main"),
            move |window| {
                view! {
                    <view>
                        <CloseGroupCleanupFault fault={confirmation_fault} />
                        <button
                            aria:label="Suspend edit"
                            on:click={move || disabled.set(true)}
                        >"Suspend"</button>
                        <button
                            aria:label="Resume edit"
                            on:click={move || {
                                disabled.set(false);
                                armed.set(true);
                            }}
                        >"Resume"</button>
                        <button
                            aria:label="Escape"
                            on:click={move || {
                                window
                                    .request_close()
                                    .expect("the confirmation close request denies");
                            }}
                        >"Escape"</button>
                    </view>
                }
            },
        )?;
        Ok(())
    })
    .expect("declare the confirmation catalog");
    let main = app.show("main").expect("show main");
    assert!(app.take_diagnostics().is_empty(), "mounting is clean");
    DenyFocusRestoreHarness {
        app,
        main,
        epochs,
        focuses,
    }
}

impl DenyFocusRestoreHarness {
    fn open_confirmation(&mut self) -> WindowCtx {
        self.app
            .request_close(self.main)
            .expect("request the close");
        self.app
            .windows()
            .into_iter()
            .find(|info| info.spec.key() == "confirm")
            .map(|info| info.window)
            .expect("the confirmation is open")
    }

    /// 打开确认窗口，挂起期间禁用再恢复 draft，并武装焦点恢复故障。
    fn arm_faulty_restore(&mut self) -> WindowCtx {
        let confirmation = self.open_confirmation();
        self.app
            .click_label("Suspend edit")
            .expect("the suspended refresh settles the parent focus on the neighbour");
        self.app
            .click_label("Resume edit")
            .expect("the draft is re-enabled and the fault armed");
        confirmation
    }

    fn deny(&mut self) -> Result<usize, WindowError> {
        self.app
            .click_label("Escape")
            .expect("the confirmation close request denies");
        self.app.apply_window_requests()
    }

    fn label_id(&self, label: &str) -> NodeId {
        self.app
            .presentation_of(self.main)
            .expect("snapshot")
            .find_label(label)
            .expect("element")
            .id()
    }
}

/// Deny 的焦点恢复在挂起期间被打乱后失败：失败以父窗口归属恰好记录一次，
/// 不重复也不记到确认窗口；父窗口保持打开、可见且可交互，确认窗口被释放，
/// 未发布的焦点移动由 [`Runtime::restore_unpublished_focus`] 回滚到移动前的
/// 控件。
#[test]
fn deny_focus_restore_flush_failure_is_a_parent_keyed_diagnostic() {
    let mut harness = open_deny_focus_restore_fault(false);
    harness.app.focus("main-draft").expect("focus the draft");
    let draft = harness.label_id("main-draft");
    let action = harness.label_id("main-action");
    let confirmation = harness.arm_faulty_restore();
    let epoch = harness.epochs.get();
    assert_eq!(harness.focuses.get(), 1, "the initial focus is clean");
    let snapshot = harness.app.presentation_of(harness.main).expect("snapshot");
    assert_eq!(
        snapshot.focus(),
        Some(action),
        "the suspended refresh settled the focus on the neighbour"
    );

    let error = harness
        .deny()
        .expect_err("the failed focus restore is reported");
    assert_eq!(
        error,
        WindowError::Mount(MountError::Context {
            operation: "Signal::set",
            phase: Phase::Memo,
        }),
        "the denial reports the focus-restore flush failure"
    );
    assert_eq!(
        harness.focuses.get(),
        2,
        "the deny attempted the focus restore before it failed"
    );

    assert!(
        !harness.app.window_alive(confirmation),
        "the confirmation is released"
    );
    assert!(
        harness.app.window_alive(harness.main),
        "deny keeps the parent open"
    );
    assert!(
        harness.app.window_visible(harness.main),
        "the parent stays visible"
    );
    assert!(
        harness.app.window_accepts_input(harness.main),
        "deny restores parent input"
    );

    let diagnostics = harness.app.take_diagnostics_with_windows();
    assert_eq!(
        diagnostics,
        [(
            Some("main"),
            RuntimeDiagnostic::WindowRequestFailed(WindowError::Mount(MountError::Context {
                operation: "Signal::set",
                phase: Phase::Memo,
            })),
        )],
        "the typed failure is a parent-keyed diagnostic exactly once: {diagnostics:?}"
    );
    assert!(
        harness.app.take_diagnostics_with_windows().is_empty(),
        "the failure is neither duplicated nor keyed to the confirmation"
    );
    assert_eq!(
        harness.epochs.get(),
        epoch,
        "the failed deny settled this epoch"
    );

    // 失败的 flush 没有发布焦点：restore_unpublished_focus 把本地焦点放回
    // 移动前的控件，本地状态与已提交帧一致。
    assert_eq!(
        harness.app.focused().and_then(|focus| focus.label),
        Some(String::from("main-action")),
        "the local focus returns to the pre-move control"
    );
    let snapshot = harness
        .app
        .presentation_of(harness.main)
        .expect("snapshot after deny");
    assert_eq!(
        snapshot.focus(),
        Some(action),
        "the unpublished restore is rolled back"
    );
    assert_ne!(
        snapshot.focus(),
        Some(draft),
        "the failed restore leaves no local focus behind"
    );
}

/// 确认窗口 cleanup 与父窗口焦点恢复同时失败：确认窗口的错误保持返回
/// 优先级并留在确认窗口下，焦点恢复失败仍恰好记录一次、归到父窗口。
/// 诊断按发生顺序交付：cleanup panic → 焦点恢复失败 → 入口返回的确认错误。
#[test]
fn deny_focus_restore_failure_and_confirmation_cleanup_fault_keep_their_windows() {
    let mut harness = open_deny_focus_restore_fault(true);
    harness.app.focus("main-draft").expect("focus the draft");
    let confirmation = harness.arm_faulty_restore();

    let error = harness
        .deny()
        .expect_err("the confirmation cleanup rejection is reported");
    assert_eq!(
        error,
        WindowError::Creation(CreationError::Cleanup),
        "the confirmation error keeps return precedence"
    );
    assert_eq!(
        harness.focuses.get(),
        2,
        "the deny still attempted the focus restore"
    );
    assert!(!harness.app.window_alive(confirmation));
    assert!(harness.app.window_alive(harness.main));
    assert!(harness.app.window_accepts_input(harness.main));

    let diagnostics = harness.app.take_diagnostics_with_windows();
    assert_eq!(
        diagnostics,
        [
            (
                Some("confirm"),
                RuntimeDiagnostic::CleanupPanicked(PanicInfo::new(
                    "confirmation group cleanup fault"
                ))
            ),
            (
                Some("main"),
                RuntimeDiagnostic::WindowRequestFailed(WindowError::Mount(MountError::Context {
                    operation: "Signal::set",
                    phase: Phase::Memo,
                }))
            ),
            (
                Some("confirm"),
                RuntimeDiagnostic::WindowRequestFailed(WindowError::Creation(
                    CreationError::Cleanup
                ))
            ),
        ],
        "each fault keeps its own window and is recorded once: {diagnostics:?}"
    );
    assert!(
        harness.app.take_diagnostics_with_windows().is_empty(),
        "no diagnostic is delivered twice"
    );
}

/// 失败的 Deny 之后父窗口仍可继续使用：下一次 request_close 建立新 epoch，
/// 干净的 Deny 正常结算，之后的输入原语在同一父窗口上照常运行。
#[test]
fn a_denied_focus_restore_fault_leaves_the_parent_reusable_for_a_new_epoch() {
    let mut harness = open_deny_focus_restore_fault(false);
    harness.app.focus("main-draft").expect("focus the draft");
    harness.arm_faulty_restore();
    let first_epoch = harness.epochs.get();
    let _ = harness.deny();
    let _ = harness.app.take_diagnostics_with_windows();

    harness
        .app
        .click_label("Disarm")
        .expect("the parent still runs turns");
    let confirmation = harness.open_confirmation();
    assert_ne!(
        harness.epochs.get(),
        first_epoch,
        "a later close request starts a new epoch"
    );
    assert!(
        harness.app.window_visible(confirmation),
        "the new confirmation is visible"
    );
    harness.deny().expect("the clean deny settles");
    assert!(!harness.app.window_alive(confirmation));
    assert!(harness.app.window_alive(harness.main));
    assert!(harness.app.window_accepts_input(harness.main));
    assert!(
        harness.app.take_diagnostics_with_windows().is_empty(),
        "the clean deny records nothing"
    );

    harness
        .app
        .input("main-draft", "resumed")
        .expect("the following primitive runs");
    let snapshot = harness
        .app
        .presentation_of(harness.main)
        .expect("snapshot after input");
    assert_eq!(
        snapshot
            .find_label("main-draft")
            .expect("draft")
            .text_value(),
        Some("resumed")
    );
}

/// 父窗口自己的 cleanup 故障仍归到父窗口：确认窗口干净时，Allow 组合
/// 释放返回父窗口的错误，并只在父窗口下记录一次。
#[test]
fn a_queued_allow_reply_keeps_a_parent_cleanup_fault_on_the_parent() {
    let (mut app, main) = open_group_cleanup_fault("main");
    app.request_close(main).expect("request the close");
    app.click_label("Allow").expect("queue the allow reply");
    let error = app
        .apply_window_requests()
        .expect_err("the parent cleanup rejection is reported");
    assert_eq!(error, WindowError::Creation(CreationError::Cleanup));
    assert!(
        app.windows().is_empty(),
        "the group is released despite the parent fault"
    );

    let diagnostics = app.take_diagnostics_with_windows();
    assert_eq!(
        diagnostics,
        [
            (
                Some("main"),
                RuntimeDiagnostic::CleanupPanicked(PanicInfo::new(
                    "confirmation group cleanup fault"
                ))
            ),
            (
                Some("main"),
                RuntimeDiagnostic::WindowRequestFailed(WindowError::Creation(
                    CreationError::Cleanup
                ))
            ),
        ],
        "the parent fault stays keyed to the parent exactly once: {diagnostics:?}"
    );
    assert!(
        app.take_diagnostics_with_windows().is_empty(),
        "each diagnostic is delivered exactly once"
    );
}

#[test]
fn deny_restores_parent_input_focus_and_caret() {
    let mut harness = open(HandlerMode::ShowConfirmation);
    harness.app.focus("main-draft").expect("focus the draft");
    assert!(harness.app.set_caret("main-draft", 2));
    let input = harness
        .app
        .presentation_of(harness.main)
        .expect("main snapshot")
        .find_label("main-draft")
        .expect("draft input")
        .id();

    let confirmation = harness.open_confirmation();
    assert_eq!(
        harness.app.input("main-draft", "blocked"),
        Err(MountError::Component("target window input is suspended"))
    );
    assert_eq!(
        harness.app.click_label("main-action"),
        Err(MountError::Component("target window input is suspended"))
    );

    harness.app.click_label("Deny").expect("click Deny");
    harness
        .app
        .apply_window_requests()
        .expect("settle the deny");
    assert!(!harness.app.window_alive(confirmation));
    assert!(harness.app.window_alive(harness.main));
    assert!(harness.app.window_accepts_input(harness.main));
    assert_eq!(harness.app.focused_window(), Some(harness.main));
    let snapshot = harness.app.presentation_of(harness.main).expect("snapshot");
    assert_eq!(snapshot.focus(), Some(input), "the prior focus is restored");
    assert_eq!(
        snapshot
            .find_label("main-draft")
            .expect("draft")
            .text_value(),
        Some("")
    );
    assert_eq!(harness.app.caret("main-draft"), Some(2));
    harness
        .app
        .input("main-draft", "resumed")
        .expect("input is enabled again");
    assert_eq!(
        harness
            .app
            .presentation_of(harness.main)
            .expect("snapshot")
            .find_label("main-draft")
            .expect("draft")
            .text_value(),
        Some("resumed")
    );
    assert_eq!(harness.close_runs.get(), 1);
}

/// X routes through the same runtime close request as the native WM_CLOSE path.
#[test]
fn x_on_the_confirmation_denies_the_pending_epoch() {
    let mut harness = open(HandlerMode::ShowConfirmation);
    let confirmation = harness.open_confirmation();
    harness
        .app
        .request_close(confirmation)
        .expect("X on the confirmation denies");
    assert!(!harness.app.window_alive(confirmation));
    assert!(harness.app.window_alive(harness.main));
    assert!(harness.app.window_accepts_input(harness.main));
    assert_eq!(harness.app.focused_window(), Some(harness.main));
    assert_eq!(harness.close_runs.get(), 1);
}

#[test]
fn escape_on_the_confirmation_denies_the_pending_epoch() {
    let mut harness = open(HandlerMode::ShowConfirmation);
    let confirmation = harness.open_confirmation();
    harness
        .app
        .click_label("Escape")
        .expect("the confirmation close request denies");
    harness
        .app
        .apply_window_requests()
        .expect("settle the close request");
    assert!(!harness.app.window_alive(confirmation));
    assert!(harness.app.window_alive(harness.main));
    assert!(harness.app.window_accepts_input(harness.main));
}

#[test]
fn repeated_close_focuses_the_confirmation_without_a_new_epoch() {
    let mut harness = open(HandlerMode::ShowConfirmation);
    let confirmation = harness.open_confirmation();
    let first_epoch = harness.request().epoch();
    harness.app.show("main").expect("focus the main window");
    assert_eq!(harness.app.focused_window(), Some(harness.main));

    harness
        .app
        .request_close(harness.main)
        .expect("request the close again");
    assert_eq!(
        harness.close_runs.get(),
        1,
        "the handler runs once per epoch"
    );
    assert_eq!(harness.request().epoch(), first_epoch);
    assert_eq!(harness.app.focused_window(), Some(confirmation));
    assert_eq!(harness.app.windows().len(), 2);
}

#[test]
fn stale_replies_are_rejected_after_a_new_epoch() {
    let mut harness = open(HandlerMode::ShowConfirmation);
    let first = harness.open_confirmation();
    let first_request = harness.request();
    harness
        .app
        .click_label("Deny")
        .expect("deny the first epoch");
    harness
        .app
        .apply_window_requests()
        .expect("settle the deny");
    assert!(!harness.app.window_alive(first));
    assert!(harness.app.window_alive(harness.main));

    *harness.stale_request.borrow_mut() = Some(first_request);
    let second = harness.open_confirmation();
    assert_ne!(harness.request().epoch(), first_request.epoch());
    harness
        .app
        .click_label("Stale allow")
        .expect("click the stale handle");
    harness
        .app
        .apply_window_requests()
        .expect("the stale reply applies nothing");
    assert_eq!(
        *harness.stale_result.borrow(),
        Some(Err(WindowError::Stale))
    );
    assert!(harness.app.window_alive(harness.main));
    assert!(harness.app.window_alive(second));

    harness
        .app
        .click_label("Deny")
        .expect("deny the second epoch");
    harness
        .app
        .apply_window_requests()
        .expect("settle the deny");
    assert!(harness.app.window_alive(harness.main));
}

#[test]
fn only_the_first_reply_for_an_epoch_wins() {
    let mut harness = open(HandlerMode::ShowConfirmation);
    harness.open_confirmation();
    harness
        .app
        .click_label("Double allow")
        .expect("click Allow twice");
    let double = harness.double_result.borrow();
    let results = double.as_ref().expect("the double reply ran");
    assert_eq!(results.0, Ok(()));
    assert_eq!(results.1, Err(WindowError::Stale));
    harness
        .app
        .apply_window_requests()
        .expect("settle the first reply");
    assert!(harness.app.windows().is_empty());
}

#[test]
fn a_missing_or_silent_handler_never_allows_the_close() {
    let mut missing = open(HandlerMode::Missing);
    assert_eq!(
        missing.app.request_close(missing.main),
        Err(WindowError::Close(CloseError::MissingHandler))
    );
    assert!(missing.app.window_alive(missing.main));
    assert!(missing.app.window_accepts_input(missing.main));
    assert!(missing.confirmation().is_none());

    let mut silent = open(HandlerMode::DoNothing);
    assert_eq!(
        silent.app.request_close(silent.main),
        Err(WindowError::Close(CloseError::ConfirmationNotShown))
    );
    assert_eq!(silent.close_runs.get(), 1);
    assert!(silent.app.window_alive(silent.main));
    assert!(silent.app.window_accepts_input(silent.main));
    assert!(silent.confirmation().is_none());
    silent
        .app
        .input("main-draft", "still usable")
        .expect("the parent stays usable");
}

#[test]
fn a_pending_close_without_a_visible_confirmation_reports_a_typed_diagnostic() {
    let mut harness = open(HandlerMode::DoNothing);
    assert!(
        harness.app.take_diagnostics().is_empty(),
        "mounting is clean"
    );

    assert_eq!(
        harness.app.request_close(harness.main),
        Err(WindowError::Close(CloseError::ConfirmationNotShown))
    );
    assert!(harness.app.window_alive(harness.main));
    assert!(harness.app.window_accepts_input(harness.main));
    assert!(harness.confirmation().is_none());

    let diagnostics = harness.app.take_diagnostics_with_windows();
    assert!(
        matches!(
            diagnostics.as_slice(),
            [(
                Some("main"),
                RuntimeDiagnostic::CloseConfirmationNotShown { window, key }
            )] if *window == harness.main.activation_id() && key == "main"
        ),
        "the fail-closed close is reported once with its parent: {diagnostics:?}"
    );
    assert!(
        harness.app.take_diagnostics_with_windows().is_empty(),
        "the diagnostic is delivered exactly once"
    );
}

#[test]
fn a_queued_close_without_a_confirmation_reports_the_typed_failure() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(
            WindowSpec::new("main")
                .primary()
                .close_policy(ClosePolicy::Confirm),
            |window| {
                window
                    .on_close(|_| CloseOutcome::Pending)
                    .expect("register the close handler");
                view! {
                    <view>
                        <button
                            aria:label="close"
                            on:click={move || {
                                window.request_close().expect("queue the close");
                            }}
                        >"Close"</button>
                    </view>
                }
            },
        )?;
        catalog.window(
            WindowSpec::new("confirm").confirmation_for("main"),
            |_| view! { <view /> },
        )?;
        Ok(())
    })
    .expect("catalog");
    let main = app.show("main").expect("show main");
    assert!(app.take_diagnostics().is_empty(), "mounting is clean");

    app.click_label("close").expect("queue the close request");
    let error = app
        .apply_window_requests()
        .expect_err("Pending without a confirmation is a typed close failure");
    assert_eq!(error, WindowError::Close(CloseError::ConfirmationNotShown));
    assert!(app.window_alive(main), "the parent stays open");
    assert!(
        app.window_accepts_input(main),
        "the fail-closed epoch is released"
    );

    let diagnostics = app.take_diagnostics_with_windows();
    assert!(
        matches!(
            diagnostics.as_slice(),
            [(
                Some("main"),
                RuntimeDiagnostic::CloseConfirmationNotShown { window, key }
            )] if *window == main.activation_id() && key == "main"
        ),
        "the queued close reports the same typed failure: {diagnostics:?}"
    );
}

#[test]
fn hiding_a_pending_parent_denies_and_keeps_its_local_state() {
    let mut harness = open(HandlerMode::ShowConfirmation);
    harness.app.focus("main-draft").expect("focus the draft");
    assert!(harness.app.set_caret("main-draft", 3));
    harness.app.input("main-draft", "draft").expect("draft");
    let confirmation = harness.open_confirmation();

    harness.app.hide(harness.main).expect("hide the parent");
    assert!(!harness.app.window_alive(confirmation));
    assert!(harness.app.window_alive(harness.main));
    assert!(!harness.app.window_visible(harness.main));
    harness.app.show("main").expect("show the parent again");
    assert!(harness.app.window_accepts_input(harness.main));
    let snapshot = harness.app.presentation_of(harness.main).expect("snapshot");
    assert_eq!(
        snapshot
            .find_label("main-draft")
            .expect("draft")
            .text_value(),
        Some("draft")
    );
    assert_eq!(harness.app.caret("main-draft"), Some(5));
}

#[test]
fn hiding_the_confirmation_denies_and_restores_the_parent() {
    let mut harness = open(HandlerMode::ShowConfirmation);
    let confirmation = harness.open_confirmation();
    harness.app.hide(confirmation).expect("hide the prompt");
    assert!(!harness.app.window_alive(confirmation));
    assert!(harness.app.window_alive(harness.main));
    assert!(harness.app.window_accepts_input(harness.main));
    assert_eq!(harness.app.focused_window(), Some(harness.main));
}

#[test]
fn closing_the_parent_by_another_path_resolves_the_epoch() {
    let mut harness = open(HandlerMode::ShowConfirmation);
    harness.open_confirmation();
    harness
        .app
        .close_window(harness.main)
        .expect("close the parent unconditionally");
    assert!(harness.app.windows().is_empty());
}

#[test]
fn immediate_policy_closes_without_invoking_the_handler() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let runs = Rc::new(Cell::new(0));
    let counter = runs.clone();
    app.declare_windows(move |catalog| {
        catalog.window(WindowSpec::new("main").primary(), move |window| {
            let counter = counter.clone();
            window
                .on_close(move |_| {
                    counter.set(counter.get() + 1);
                    CloseOutcome::Allow
                })
                .expect("register the close handler");
            view! { <view /> }
        })?;
        Ok(())
    })
    .expect("catalog");
    let main = app.show("main").expect("show main");
    app.request_close(main).expect("close immediately");
    assert!(app.windows().is_empty());
    assert_eq!(runs.get(), 0, "Immediate ignores the close handler");
}

#[test]
fn a_confirm_window_without_a_declared_confirmation_reports_it() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(
            WindowSpec::new("main")
                .primary()
                .close_policy(ClosePolicy::Confirm),
            |window| {
                window
                    .on_close(|_| CloseOutcome::Allow)
                    .expect("register the close handler");
                view! { <view /> }
            },
        )?;
        Ok(())
    })
    .expect("catalog");
    let main = app.show("main").expect("show main");
    assert_eq!(
        app.request_close(main),
        Err(WindowError::Close(CloseError::ConfirmationNotDeclared))
    );
    assert!(app.window_alive(main));
    assert!(app.window_accepts_input(main));
}

#[test]
fn a_handler_can_allow_or_deny_without_showing_a_confirmation() {
    let mut allow = open(HandlerMode::AllowImmediately);
    allow
        .app
        .request_close(allow.main)
        .expect("allow the close");
    assert!(allow.app.windows().is_empty());
    assert_eq!(allow.close_runs.get(), 1);
    assert!(allow.confirmation().is_none());

    let mut deny = open(HandlerMode::DenyImmediately);
    deny.app.request_close(deny.main).expect("deny the close");
    assert!(deny.app.window_alive(deny.main));
    assert!(deny.app.window_accepts_input(deny.main));
    assert!(deny.confirmation().is_none());
    assert_eq!(deny.close_runs.get(), 1);
}

#[test]
fn a_panicking_handler_leaves_the_parent_open() {
    let mut harness = open(HandlerMode::Panic);
    let error = harness
        .app
        .request_close(harness.main)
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
    assert_eq!(panic.message(), "the close handler failed");
    assert!(
        matches!(
            report.errors(),
            [TurnError::HandlerPanicked(report_panic)]
                if report_panic.message() == "the close handler failed"
        ),
        "the close turn report carries the same panic: {:?}",
        report.errors()
    );
    assert!(
        !report.changed(),
        "a panic with no writes and no committed frame change stays silent"
    );
    assert_eq!(harness.close_runs.get(), 1);
    assert!(harness.app.window_alive(harness.main));
    assert!(harness.app.window_accepts_input(harness.main));
    assert!(harness.confirmation().is_none());
}

#[test]
fn a_window_registers_one_close_handler_per_activation() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let second: Rc<RefCell<Option<Result<(), WindowError>>>> = Rc::new(RefCell::new(None));
    let probe = second.clone();
    app.declare_windows(move |catalog| {
        catalog.window(WindowSpec::new("main").primary(), move |window| {
            window
                .on_close(|_| CloseOutcome::Allow)
                .expect("first registration");
            *probe.borrow_mut() = Some(window.on_close(|_| CloseOutcome::Allow));
            view! { <view /> }
        })?;
        Ok(())
    })
    .expect("catalog");
    app.show("main").expect("show main");
    assert!(matches!(
        second.borrow().as_ref(),
        Some(Err(WindowError::State(_)))
    ));
}

#[test]
fn a_hidden_confirm_window_is_restored_before_prompting() {
    let mut harness = open(HandlerMode::ShowConfirmation);
    harness.app.hide(harness.main).expect("hide main");
    harness
        .app
        .request_close(harness.main)
        .expect("request the close");
    assert!(
        harness.app.window_visible(harness.main),
        "a hidden Confirm window becomes visible for the close protocol"
    );
    let confirmation = harness.confirmation().expect("the prompt is visible");
    assert!(!harness.app.window_accepts_input(harness.main));
    harness.app.click_label("Deny").expect("deny the close");
    harness
        .app
        .apply_window_requests()
        .expect("settle the deny");
    assert!(harness.app.window_alive(harness.main));
    assert!(harness.app.window_visible(harness.main));
    assert!(harness.app.window_accepts_input(harness.main));
    assert!(!harness.app.window_alive(confirmation));
}

#[test]
fn a_reply_after_another_path_closed_the_parent_is_stale() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let pending: Rc<RefCell<Option<CloseRequest>>> = Rc::new(RefCell::new(None));
    let stale: Rc<RefCell<Option<CloseRequest>>> = Rc::new(RefCell::new(None));
    let stale_result: Rc<RefCell<Option<Result<(), WindowError>>>> = Rc::new(RefCell::new(None));

    let main_pending = pending.clone();
    let helper_stale = stale.clone();
    let helper_result = stale_result.clone();
    app.declare_windows(move |catalog| {
        catalog.window(
            WindowSpec::new("main")
                .primary()
                .close_policy(ClosePolicy::Confirm),
            move |window| {
                let pending = main_pending.clone();
                window
                    .on_close(move |event| {
                        *pending.borrow_mut() = Some(event.request());
                        window
                            .request_show("confirm")
                            .expect("show the confirmation window");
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
                    .expect("read the close request")
                    .expect("a pending epoch");
                view! { <view /> }
            },
        )?;
        catalog.window(WindowSpec::new("helper"), move |_| {
            let stale = helper_stale.clone();
            let result = helper_result.clone();
            view! {
                <view>
                    <button
                        aria:label="Stale allow"
                        on:click={move || {
                            if let Some(request) = *stale.borrow() {
                                *result.borrow_mut() = Some(request.allow());
                            }
                        }}
                    >"Stale"</button>
                </view>
            }
        })?;
        Ok(())
    })
    .expect("catalog");

    let main = app.show("main").expect("show main");
    app.show("helper").expect("show the helper");
    app.request_close(main).expect("request the close");
    let request = pending.borrow().expect("the handler saw the request");
    app.close_window(main)
        .expect("close the parent by another path");
    assert_eq!(app.windows().len(), 1, "only the helper remains");
    *stale.borrow_mut() = Some(request);

    app.click_label("Stale allow")
        .expect("click the stale reply");
    app.apply_window_requests()
        .expect("the stale reply applies nothing");
    assert_eq!(
        *stale_result.borrow(),
        Some(Err(WindowError::Stale)),
        "a reply after the parent closed by another path is rejected"
    );
    assert_eq!(app.windows().len(), 1);
}

#[test]
fn close_outcomes_settle_allow_and_deny_without_explicit_replies() {
    let mut allow = open(HandlerMode::OutcomeAllow);
    allow.app.request_close(allow.main).expect("allow outcome");
    assert!(!allow.app.window_alive(allow.main));
    assert_eq!(allow.close_runs.get(), 1);

    let mut deny = open(HandlerMode::OutcomeDeny);
    deny.app.request_close(deny.main).expect("deny outcome");
    assert!(deny.app.window_alive(deny.main));
    assert!(deny.app.window_accepts_input(deny.main));
    assert!(deny.confirmation().is_none());
    assert_eq!(deny.close_runs.get(), 1);
}

#[test]
fn close_source_reflects_the_entry_point() {
    for source in [
        CloseSource::SystemMenu,
        CloseSource::AltF4,
        CloseSource::Command,
        CloseSource::Programmatic,
        CloseSource::ConfirmationWindow,
    ] {
        let mut harness = open(HandlerMode::ShowConfirmation);
        harness
            .app
            .request_close_from(harness.main, source)
            .expect("request the close");
        assert_eq!(*harness.last_source.borrow(), Some(source));
        assert!(harness.confirmation().is_some());
        harness.app.click_label("Deny").expect("deny the close");
        harness
            .app
            .apply_window_requests()
            .expect("settle the deny");
        assert!(harness.app.window_alive(harness.main));
    }
}

#[test]
fn a_queued_close_with_a_failing_confirmation_factory_reports_once() {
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
                            .expect("queue the confirmation window");
                        CloseOutcome::Pending
                    })
                    .expect("register the close handler");
                view! {
                    <view>
                        <button
                            aria:label="close"
                            on:click={move || {
                                window.request_close().expect("queue the close");
                            }}
                        >"Close"</button>
                    </view>
                }
            },
        )?;
        catalog.window(WindowSpec::new("confirm").confirmation_for("main"), |_| {
            Err(MountError::Component("confirmation factory failed"))
        })?;
        Ok(())
    })
    .expect("catalog");
    let main = app.show("main").expect("show main");
    assert!(app.take_diagnostics().is_empty(), "mounting is clean");

    app.click_label("close").expect("queue the close");
    let error = app
        .apply_window_requests()
        .expect_err("the failed confirmation stays a typed close failure");
    assert_eq!(
        error,
        WindowError::Mount(MountError::Component("confirmation factory failed"))
    );
    assert!(app.window_alive(main), "the parent stays open");
    assert!(
        app.window_accepts_input(main),
        "the fail-closed epoch is released"
    );

    let diagnostics = app.take_diagnostics_with_windows();
    assert!(
        matches!(
            diagnostics.as_slice(),
            [(
                Some("main"),
                RuntimeDiagnostic::WindowRequestFailed(WindowError::Mount(
                    MountError::Component(message)
                ))
            )] if *message == "confirmation factory failed"
        ),
        "the queued close failure is recorded exactly once on the parent: {diagnostics:?}"
    );
    assert!(
        app.take_diagnostics_with_windows().is_empty(),
        "the diagnostic is delivered exactly once"
    );
}

#[test]
fn a_nested_close_failure_is_attributed_only_to_the_nested_window() {
    let nested: Rc<RefCell<Option<WindowCtx>>> = Rc::new(RefCell::new(None));
    let main_nested = nested.clone();
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(move |catalog| {
        catalog.window(
            WindowSpec::new("main")
                .primary()
                .close_policy(ClosePolicy::Confirm),
            move |window| {
                let nested = main_nested.clone();
                window
                    .on_close(move |_| {
                        window
                            .request_show("confirm-main")
                            .expect("show the parent confirmation");
                        if let Some(target) = *nested.borrow() {
                            target.request_close().expect("queue the nested close");
                        }
                        CloseOutcome::Pending
                    })
                    .expect("register the main close handler");
                view! { <view /> }
            },
        )?;
        catalog.window(
            WindowSpec::new("confirm-main").confirmation_for("main"),
            |window| {
                window
                    .close_request()
                    .expect("read the pending close request")
                    .expect("the parent confirmation opens during its close");
                view! { <view /> }
            },
        )?;
        catalog.window(
            WindowSpec::new("nested").close_policy(ClosePolicy::Confirm),
            |window| {
                window
                    .on_close(|_| CloseOutcome::Pending)
                    .expect("register the silent nested close handler");
                view! { <view /> }
            },
        )?;
        catalog.window(
            WindowSpec::new("confirm-nested").confirmation_for("nested"),
            |_| view! { <view /> },
        )?;
        Ok(())
    })
    .expect("catalog");
    let main = app.show("main").expect("show main");
    let nested_window = app.show("nested").expect("show the nested window");
    *nested.borrow_mut() = Some(nested_window);
    assert!(app.take_diagnostics().is_empty(), "mounting is clean");

    app.request_close(main)
        .expect("the parent close keeps its visible confirmation");
    assert!(app.window_alive(main));
    assert!(
        !app.window_accepts_input(main),
        "the parent is suspended by its pending close"
    );
    let confirmation = app
        .windows()
        .into_iter()
        .find(|info| info.spec.key() == "confirm-main")
        .map(|info| info.window)
        .expect("the parent confirmation is open");
    assert!(
        app.window_visible(confirmation),
        "the parent's own confirmation was shown"
    );
    assert!(app.window_alive(nested_window));
    assert!(
        app.window_accepts_input(nested_window),
        "the failed nested close releases its epoch"
    );

    let diagnostics = app.take_diagnostics_with_windows();
    assert!(
        matches!(
            diagnostics.as_slice(),
            [(
                Some("nested"),
                RuntimeDiagnostic::CloseConfirmationNotShown { window, key }
            )] if *window == nested_window.activation_id() && key == "nested"
        ),
        "only the nested close failure is recorded: {diagnostics:?}"
    );
    assert!(
        app.take_diagnostics_with_windows().is_empty(),
        "the diagnostic is delivered exactly once"
    );
}

#[test]
fn a_nested_close_failure_does_not_suppress_the_parent_fail_closed_report() {
    let nested: Rc<RefCell<Option<WindowCtx>>> = Rc::new(RefCell::new(None));
    let main_nested = nested.clone();
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(move |catalog| {
        catalog.window(
            WindowSpec::new("main")
                .primary()
                .close_policy(ClosePolicy::Confirm),
            move |window| {
                let nested = main_nested.clone();
                window
                    .on_close(move |_| {
                        if let Some(target) = *nested.borrow() {
                            target.request_close().expect("queue the nested close");
                        }
                        CloseOutcome::Pending
                    })
                    .expect("register the main close handler");
                view! { <view /> }
            },
        )?;
        catalog.window(
            WindowSpec::new("confirm-main").confirmation_for("main"),
            |_| view! { <view /> },
        )?;
        catalog.window(
            WindowSpec::new("nested").close_policy(ClosePolicy::Confirm),
            |window| {
                window
                    .on_close(|_| CloseOutcome::Pending)
                    .expect("register the silent nested close handler");
                view! { <view /> }
            },
        )?;
        catalog.window(
            WindowSpec::new("confirm-nested").confirmation_for("nested"),
            |_| view! { <view /> },
        )?;
        Ok(())
    })
    .expect("catalog");
    let main = app.show("main").expect("show main");
    let nested_window = app.show("nested").expect("show the nested window");
    *nested.borrow_mut() = Some(nested_window);
    assert!(app.take_diagnostics().is_empty(), "mounting is clean");

    assert_eq!(
        app.request_close(main),
        Err(WindowError::Close(CloseError::ConfirmationNotShown)),
        "the parent's own confirmation never appeared"
    );
    assert!(app.window_alive(main));
    assert!(
        app.window_accepts_input(main),
        "the fail-closed epoch is released"
    );

    let diagnostics = app.take_diagnostics_with_windows();
    assert!(
        matches!(
            diagnostics.as_slice(),
            [
                (
                    Some("nested"),
                    RuntimeDiagnostic::CloseConfirmationNotShown {
                        window: nested_activation,
                        key: nested_key
                    }
                ),
                (
                    Some("main"),
                    RuntimeDiagnostic::CloseConfirmationNotShown {
                        window: main_activation,
                        key: main_key
                    }
                )
            ] if *nested_activation == nested_window.activation_id()
                && nested_key == "nested"
                && *main_activation == main.activation_id()
                && main_key == "main"
        ),
        "each close failure is recorded by its own path: {diagnostics:?}"
    );
    assert!(app.take_diagnostics_with_windows().is_empty());
}

#[test]
fn a_queue_with_a_failing_show_and_close_reports_one_diagnostic_each() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(
            WindowSpec::new("main")
                .primary()
                .close_policy(ClosePolicy::Confirm),
            |window| {
                window
                    .on_close(|_| CloseOutcome::Pending)
                    .expect("register the silent close handler");
                view! {
                    <view>
                        <button
                            aria:label="show-then-close"
                            on:click={move || {
                                window
                                    .request_show("broken")
                                    .expect("queue the failing show");
                                window.request_close().expect("queue the close");
                            }}
                        >"Go"</button>
                    </view>
                }
            },
        )?;
        catalog.window(WindowSpec::new("confirm").confirmation_for("main"), |_| {
            view! { <view /> }
        })?;
        catalog.window(WindowSpec::new("broken"), |_| {
            Err(MountError::Component("broken factory"))
        })?;
        Ok(())
    })
    .expect("catalog");
    let main = app.show("main").expect("show main");
    assert!(app.take_diagnostics().is_empty(), "mounting is clean");

    app.click_label("show-then-close")
        .expect("queue both requests");
    let error = app
        .apply_window_requests()
        .expect_err("the first queued failure remains a typed entry error");
    assert_eq!(
        error,
        WindowError::Mount(MountError::Component("broken factory"))
    );

    let diagnostics = app.take_diagnostics_with_windows();
    assert!(
        matches!(
            diagnostics.as_slice(),
            [
                (
                    Some("broken"),
                    RuntimeDiagnostic::WindowRequestFailed(WindowError::Mount(
                        MountError::Component(broken)
                    ))
                ),
                (
                    Some("main"),
                    RuntimeDiagnostic::CloseConfirmationNotShown { window, key }
                )
            ] if *broken == "broken factory"
                && *window == main.activation_id()
                && key == "main"
        ),
        "each failed request is recorded once on its own window: {diagnostics:?}"
    );
    assert!(
        app.take_diagnostics_with_windows().is_empty(),
        "both diagnostics are delivered exactly once"
    );
}

#[test]
fn a_close_queued_from_a_command_handler_reports_the_command_source() {
    let source: Rc<RefCell<Option<CloseSource>>> = Rc::new(RefCell::new(None));
    let handler_source = source.clone();
    let mut app = Runtime::with_clock(FakeClock::new());
    app.on_app_command("app.close", move |event| {
        let window = event.window().expect("the app command has a target");
        window.request_close().expect("queue the close");
    })
    .expect("register the app close command");
    app.declare_windows(|catalog| {
        catalog.window(
            WindowSpec::new("main")
                .primary()
                .close_policy(ClosePolicy::Confirm),
            move |window| {
                let source = handler_source.clone();
                window
                    .on_close(move |event| {
                        *source.borrow_mut() = Some(event.source());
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
                    .expect("read the pending request")
                    .expect("a request exists");
                view! { <view /> }
            },
        )?;
        Ok(())
    })
    .expect("declare the windows");
    let main = app.show("main").expect("show main");

    app.dispatch_app_command("app.close", CommandSource::MenuBar, Some(main))
        .expect("dispatch the close command");
    app.apply_window_requests()
        .expect("settle the close request");
    assert_eq!(*source.borrow(), Some(CloseSource::Command));
    assert!(app.window_alive(main));
    assert!(!app.window_accepts_input(main));

    let confirmation = app
        .windows()
        .into_iter()
        .find(|info| info.spec.key() == "confirm")
        .map(|info| info.window)
        .expect("the confirmation is open");
    app.close_window(confirmation).expect("deny the close");
    assert!(app.window_accepts_input(main));
}

#[derive(Clone, Debug, PartialEq)]
struct CloseTailRow {
    key: u32,
    text: String,
}

impl Row for CloseTailRow {
    type Key = u32;

    fn key(&self) -> u32 {
        self.key
    }
}

const CLOSE_TEXT: FieldId = FieldId::new(0);

fn close_tail_store() -> RowStore<CloseTailRow> {
    RowStore::new(
        SchemaBuilder::new()
            .field(FieldDef::comparing(CLOSE_TEXT, |row: &CloseTailRow| {
                &row.text
            }))
            .build()
            .expect("close tail schema"),
    )
}

#[component]
fn CloseTailProbe(text: Field<String>, status: Signal<String>) -> MountResult<MountPlan> {
    let shown = memo(move || status.get());
    view! {
        <view>
            <text aria:label="close-status">{shown}</text>
            <text>{text}</text>
        </view>
    }
}

/// 关闭处理器 panic 前的写入必须随关闭 turn flush；同一 flush 里两棵树的
/// 绑定 fault 都必须进入携带的报告，不能只留第一棵或静默丢弃。
#[test]
fn a_panicking_close_handler_reports_writes_and_every_failing_tree() {
    let store = close_tail_store();
    let first = store
        .insert(CloseTailRow {
            key: 1,
            text: String::from("first"),
        })
        .expect("insert the first row")
        .0;
    let second = store
        .insert(CloseTailRow {
            key: 2,
            text: String::from("second"),
        })
        .expect("insert the second row")
        .0;

    let mut app = Runtime::with_clock(FakeClock::new());
    let status = app
        .setup(|| signal(String::from("idle")))
        .expect("application setup");
    let main_store = store.clone();
    let other_store = store.clone();
    app.declare_windows(move |catalog| {
        catalog.window(
            WindowSpec::new("main")
                .primary()
                .close_policy(ClosePolicy::Confirm),
            move |window| {
                let first_field = main_store.field::<String>(first, CLOSE_TEXT);
                let close_store = main_store.clone();
                window
                    .on_close(move |_| {
                        status.set(String::from("written before panic"));
                        close_store.remove(first).expect("remove the first row");
                        close_store.remove(second).expect("remove the second row");
                        panic!("close tail boom")
                    })
                    .expect("register the close handler");
                view! { <CloseTailProbe text={first_field} status={status} /> }
            },
        )?;
        catalog.window(WindowSpec::new("other"), move |_| {
            let second_field = other_store.field::<String>(second, CLOSE_TEXT);
            view! { <CloseTailProbe text={second_field} status={status} /> }
        })?;
        catalog.window(
            WindowSpec::new("confirm").confirmation_for("main"),
            |_| view! { <view /> },
        )?;
        Ok(())
    })
    .expect("declare the windows");
    let main = app.show("main").expect("show the primary window");
    app.show("other").expect("show the other window");

    let error = app
        .request_close(main)
        .expect_err("the close handler panics");
    let WindowError::Close(CloseError::HandlerPanicked { report, .. }) = &error else {
        panic!("unexpected close error: {error:?}");
    };
    assert_eq!(
        report.errors(),
        [
            TurnError::HandlerPanicked(PanicInfo::new("close tail boom")),
            TurnError::FieldFault(ReadFault::FieldMissing(FieldError::MissingRow(first))),
            TurnError::FieldFault(ReadFault::FieldMissing(FieldError::MissingRow(second))),
        ],
        "the panic leads, then both failing trees' field faults in tree order"
    );
    assert!(
        report.changed(),
        "the signal written before the panic is committed presentation"
    );
    assert!(
        app.window_alive(main),
        "the aborted epoch keeps the window open"
    );
    assert!(
        app.texts()
            .iter()
            .any(|text| text == "written before panic"),
        "the pre-panic write is published: {:?}",
        app.texts()
    );
}

/// 关闭处理器在 panic 前触发窗口请求预算溢出：溢出标记必须随关闭 turn
/// 的报告交付，不能被 `begin_turn` 清零后静默丢弃。
#[test]
fn a_panicking_close_handler_reports_a_request_budget_overflow() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(
            WindowSpec::new("main")
                .primary()
                .close_policy(ClosePolicy::Confirm),
            |window| {
                window
                    .on_close(move |_| {
                        for _ in 0..80 {
                            let _ = window.request_show("confirm");
                        }
                        panic!("close budget boom")
                    })
                    .expect("register the close handler");
                view! { <view /> }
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

    let error = app
        .request_close(main)
        .expect_err("the close handler panics");
    let WindowError::Close(CloseError::HandlerPanicked { report, .. }) = &error else {
        panic!("unexpected close error: {error:?}");
    };
    assert_eq!(
        report.errors(),
        [
            TurnError::HandlerPanicked(PanicInfo::new("close budget boom")),
            TurnError::BudgetExceeded(TurnBudget::DEFAULT),
        ],
        "the request-budget overflow belongs to the close report"
    );

    // abort_close_epoch 把队列截断到调用前的长度；panic 前 64 条已接受的
    // show 请求不能留在队列里，在关闭错误返回后被宿主结算出一扇幽灵确认窗。
    app.apply_window_requests()
        .expect("the aborted close leaves no queued requests");
    assert!(
        app.windows()
            .iter()
            .all(|info| info.spec.key() != "confirm"),
        "the aborted epoch truncates the handler's queued show requests"
    );
}

// ---- close-panic report tail channels (fix round v2) ----

/// 嵌套关闭处理器 panic：错误与报告归属嵌套窗口，父窗口的关闭仍按自己的
/// 确认流程结算，不会把嵌套 panic 认成自己的失败。
#[test]
fn a_nested_close_panic_is_attributed_to_the_nested_window() {
    let nested: Rc<RefCell<Option<WindowCtx>>> = Rc::new(RefCell::new(None));
    let main_nested = nested.clone();
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(move |catalog| {
        catalog.window(
            WindowSpec::new("main")
                .primary()
                .close_policy(ClosePolicy::Confirm),
            move |window| {
                let nested = main_nested.clone();
                window
                    .on_close(move |_| {
                        window
                            .request_show("confirm-main")
                            .expect("show the parent confirmation");
                        if let Some(target) = *nested.borrow() {
                            target.request_close().expect("queue the nested close");
                        }
                        CloseOutcome::Pending
                    })
                    .expect("register the main close handler");
                view! { <view /> }
            },
        )?;
        catalog.window(
            WindowSpec::new("confirm-main").confirmation_for("main"),
            |_| view! { <view /> },
        )?;
        catalog.window(
            WindowSpec::new("nested").close_policy(ClosePolicy::Confirm),
            |window| {
                window
                    .on_close(|_| -> CloseOutcome { panic!("nested close boom") })
                    .expect("register the panicking nested close handler");
                view! { <view /> }
            },
        )?;
        catalog.window(
            WindowSpec::new("confirm-nested").confirmation_for("nested"),
            |_| view! { <view /> },
        )?;
        Ok(())
    })
    .expect("catalog");
    let main = app.show("main").expect("show main");
    let nested_window = app.show("nested").expect("show the nested window");
    *nested.borrow_mut() = Some(nested_window);

    app.request_close(main)
        .expect("the parent close keeps its own pending confirmation");
    assert!(app.window_alive(main), "the parent stays open");
    assert!(
        app.window_alive(nested_window),
        "the nested window stays open"
    );
    assert!(
        app.window_accepts_input(nested_window),
        "the nested abort restores its input"
    );

    let diagnostics = app.take_diagnostics_with_windows();
    assert_eq!(diagnostics.len(), 1, "one nested failure is recorded");
    let (window, diagnostic) = &diagnostics[0];
    assert_eq!(
        *window,
        Some("nested"),
        "attribution follows the nested window"
    );
    let RuntimeDiagnostic::WindowRequestFailed(WindowError::Close(CloseError::HandlerPanicked {
        window: nested_key,
        panic,
        report,
    })) = diagnostic
    else {
        panic!("unexpected nested diagnostic: {diagnostic:?}");
    };
    assert_eq!(*nested_key, "nested");
    assert_eq!(panic.message(), "nested close boom");
    assert_eq!(
        report.errors(),
        [TurnError::HandlerPanicked(PanicInfo::new(
            "nested close boom"
        ))],
        "the nested report belongs to the nested close turn"
    );
}

#[component]
fn CloseFlushBoom() -> MountResult<MountPlan> {
    Err(MountError::Component("close factory boom"))
}

#[component]
fn CloseFlushResidualProbe(broken: Signal<bool>) -> MountResult<MountPlan> {
    let show_broken = memo(move || broken.get());
    view! {
        <view>
            <Show when={show_broken}><CloseFlushBoom /></Show>
        </view>
    }
}

/// 首个 flush 失败（失败的 Show 工厂）必须进入关闭报告。这里固定入口错误
/// 本身不能被静默丢弃；收尾把次要 fault/write 写回 State 的残留折叠由
/// `src/runtime.rs` 的 `close_report_tests` 固定。
#[test]
fn a_panicking_close_handler_reports_the_first_flush_failure() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let broken = app.setup(|| signal(false)).expect("setup the branch");
    app.declare_windows(move |catalog| {
        catalog.window(
            WindowSpec::new("main")
                .primary()
                .close_policy(ClosePolicy::Confirm),
            move |window| {
                window
                    .on_close(move |_| {
                        broken.set(true);
                        panic!("close flush boom")
                    })
                    .expect("register the close handler");
                view! { <CloseFlushResidualProbe broken={broken} /> }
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

    let error = app
        .request_close(main)
        .expect_err("the close handler panics");
    let WindowError::Close(CloseError::HandlerPanicked { report, .. }) = &error else {
        panic!("unexpected close error: {error:?}");
    };
    assert_eq!(
        report.errors(),
        [
            TurnError::HandlerPanicked(PanicInfo::new("close flush boom")),
            TurnError::FactoryFailed(MountError::Component("close factory boom")),
        ],
        "the first flush error follows the panic in the close report"
    );
    assert!(
        app.window_alive(main),
        "the aborted epoch keeps the window open"
    );
}

/// 公开关闭处理器可以通过 `Signal::with` 的只读作用域写入 Context/Write
/// 旁路：panic 分支在 `begin_turn` 之前取走 Creation/Context/Write 与预算，
/// 按固定顺序进入报告。
#[test]
fn a_panicking_close_handler_reports_handler_channels_and_budget() {
    use crate::todo::TodoStore;
    let mut app = Runtime::with_clock(FakeClock::new());
    let (draft, other, store) = app
        .setup(|| (signal(0_u32), signal(0_u32), TodoStore::new()))
        .expect("setup the channel signals and store");
    app.declare_windows(move |catalog| {
        catalog.window(
            WindowSpec::new("main")
                .primary()
                .close_policy(ClosePolicy::Confirm),
            move |window| {
                let close_store = store.clone();
                window
                    .on_close(move |_| {
                        let _rejected = signal(1_u32);
                        draft.with(|_value| {
                            other.set(2_u32);
                            let _ = close_store.insert("row");
                        });
                        for _ in 0..80 {
                            let _ = window.request_show("confirm");
                        }
                        panic!("close handler channels")
                    })
                    .expect("register the close handler");
                view! { <view /> }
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

    let error = app
        .request_close(main)
        .expect_err("the close handler panics");
    let WindowError::Close(CloseError::HandlerPanicked { report, .. }) = &error else {
        panic!("unexpected close error: {error:?}");
    };
    assert_eq!(
        report.errors(),
        [
            TurnError::HandlerPanicked(PanicInfo::new("close handler channels")),
            TurnError::Creation(CreationError::NoOwner {
                phase: Phase::Event
            }),
            TurnError::Reactive(ReactiveError::Context {
                operation: "Signal::set",
                phase: Phase::Event,
            }),
            TurnError::Reactive(ReactiveError::Write(WriteError::Context {
                operation: "RowStore::insert",
                phase: Phase::Event,
            })),
            TurnError::BudgetExceeded(TurnBudget::DEFAULT),
        ],
        "handler-time Creation → Context → Write → Budget order"
    );
    assert!(
        !report.changed(),
        "rejected writes and a request overflow are not presentation evidence"
    );
    assert!(
        app.window_alive(main),
        "the aborted epoch keeps the window open"
    );
}

#[component]
fn CloseBlurProbe(disabled: Signal<bool>) -> MountResult<MountPlan> {
    let is_disabled = memo(move || disabled.get());
    view! {
        <view>
            <button
                aria:label="close-blur-victim"
                disabled={is_disabled}
                on:blur={move |_event: BlurEvent| -> Result<(), HandlerError> {
                    Err(HandlerError::new("close blur refused"))
                }}
            >"Victim"</button>
            <button aria:label="close-blur-survivor">"Survivor"</button>
        </view>
    }
}

/// panic 前的禁用写入让收尾结算焦点：blur 处理器的 Err 随关闭报告的
/// pending 组交付，不能遗失在只能当作下一次普通 turn 的队列里。
#[test]
fn a_panicking_close_handler_reports_a_settlement_handler_result() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let disabled = app.setup(|| signal(false)).expect("setup the flag");
    app.declare_windows(move |catalog| {
        catalog.window(
            WindowSpec::new("main")
                .primary()
                .close_policy(ClosePolicy::Confirm),
            move |window| {
                window
                    .on_close(move |_| {
                        disabled.set(true);
                        panic!("close blur boom")
                    })
                    .expect("register the close handler");
                view! { <CloseBlurProbe disabled={disabled} /> }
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
    app.focus("close-blur-victim").expect("focus the victim");

    let error = app
        .request_close(main)
        .expect_err("the close handler panics");
    let WindowError::Close(CloseError::HandlerPanicked { report, .. }) = &error else {
        panic!("unexpected close error: {error:?}");
    };
    assert_eq!(
        report.errors(),
        [
            TurnError::HandlerPanicked(PanicInfo::new("close blur boom")),
            TurnError::HandlerFailed(HandlerError::new("close blur refused")),
        ],
        "the settlement handler result follows the panic in the pending group"
    );
}

#[component]
fn CloseCleanupBomb() -> MountResult<MountPlan> {
    on_cleanup(|| panic!("close cleanup boom"));
    view! { <text>"cleanup"</text> }
}

#[component]
fn CloseCleanupProbe(gone: Signal<bool>) -> MountResult<MountPlan> {
    let shown = memo(move || gone.get());
    view! {
        <view>
            <Show when={shown}><CloseCleanupBomb /></Show>
        </view>
    }
}

/// panic 前的分支卸载让收尾运行 cleanup：panic 属于关闭 turn 的
/// `CleanupPanicked` 组。
#[test]
fn a_panicking_close_handler_reports_a_cleanup_panic() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let gone = app.setup(|| signal(true)).expect("setup the branch");
    app.declare_windows(move |catalog| {
        catalog.window(
            WindowSpec::new("main")
                .primary()
                .close_policy(ClosePolicy::Confirm),
            move |window| {
                window
                    .on_close(move |_| {
                        gone.set(false);
                        panic!("close cleanup handler boom")
                    })
                    .expect("register the close handler");
                view! { <CloseCleanupProbe gone={gone} /> }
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

    let error = app
        .request_close(main)
        .expect_err("the close handler panics");
    let WindowError::Close(CloseError::HandlerPanicked { report, .. }) = &error else {
        panic!("unexpected close error: {error:?}");
    };
    assert_eq!(
        report.errors(),
        [
            TurnError::HandlerPanicked(PanicInfo::new("close cleanup handler boom")),
            TurnError::CleanupPanicked(PanicInfo::new("close cleanup boom")),
        ],
        "the cleanup panic follows the panic in the close report"
    );
}

#[component]
fn CloseMainBoom() -> MountResult<MountPlan> {
    Err(MountError::Component("main close boom"))
}

#[component]
fn CloseOtherBoom() -> MountResult<MountPlan> {
    Err(MountError::Component("other close boom"))
}

/// 多树 flush：主窗口的首个失败经入口错误交付，其余失败树经
/// `extra_flush_errors` 并入同一个关闭报告，顺序按树槽位。
#[test]
fn a_panicking_close_handler_reports_multi_tree_flush_extras() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let (main_boom, other_boom) = app
        .setup(|| (signal(false), signal(false)))
        .expect("setup both boom signals");
    app.declare_windows(move |catalog| {
        catalog.window(
            WindowSpec::new("main")
                .primary()
                .close_policy(ClosePolicy::Confirm),
            move |window| {
                let main_when = memo(move || main_boom.get());
                window
                    .on_close(move |_| {
                        main_boom.set(true);
                        other_boom.set(true);
                        panic!("close extras boom")
                    })
                    .expect("register the close handler");
                view! {
                    <view>
                        <Show when={main_when}><CloseMainBoom /></Show>
                    </view>
                }
            },
        )?;
        catalog.window(WindowSpec::new("other"), move |_| {
            let other_when = memo(move || other_boom.get());
            view! {
                <view>
                    <Show when={other_when}><CloseOtherBoom /></Show>
                </view>
            }
        })?;
        catalog.window(
            WindowSpec::new("confirm").confirmation_for("main"),
            |_| view! { <view /> },
        )?;
        Ok(())
    })
    .expect("declare the windows");
    let main = app.show("main").expect("show the primary window");
    app.show("other").expect("show the other window");

    let error = app
        .request_close(main)
        .expect_err("the close handler panics");
    let WindowError::Close(CloseError::HandlerPanicked { report, .. }) = &error else {
        panic!("unexpected close error: {error:?}");
    };
    assert_eq!(
        report.errors(),
        [
            TurnError::HandlerPanicked(PanicInfo::new("close extras boom")),
            TurnError::FactoryFailed(MountError::Component("main close boom")),
            TurnError::FactoryFailed(MountError::Component("other close boom")),
        ],
        "the first failing tree is the entry error; the rest are close-report extras"
    );
}
