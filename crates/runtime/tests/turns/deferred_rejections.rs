//! 可失败 API 拒绝路径上的用户值不在 State 借用内析构。
//!
//! 创建、写入、窗口处理器注册与 cleanup 登记被拒绝时，传入的用户值只登记
//! 到延迟析构队列，由公开入口在借用之外析构：`Drop` 里的重入读取不会命中
//! `RefCell` borrow panic，单条 `Drop` panic 收敛为 `CleanupPanicked`
//! 诊断（turn 活动时同一 panic 也进入 `TurnReport::errors`）。被接受的
//! 写入与第一次成功注册保持原语义，拒绝不留下存活槽位或半注册的处理器。

#![allow(unused_braces)]

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use zenui_macro::view;
use zenui_runtime::RuntimeDiagnostic;
use zenui_runtime::prelude::*;

/// 析构时读取一个仍存活的 Signal；State 借用未释放时会触发 borrow panic。
#[derive(Clone)]
struct ReadOnDrop {
    tag: u32,
    source: Signal<i32>,
    reads: Rc<Cell<u32>>,
    armed: bool,
}

impl PartialEq for ReadOnDrop {
    fn eq(&self, other: &Self) -> bool {
        self.tag == other.tag
    }
}

impl Drop for ReadOnDrop {
    fn drop(&mut self) {
        if self.armed {
            let value = self.source.get();
            assert_eq!(value, 41, "the drop reads the live app-owned signal");
            self.reads.set(self.reads.get() + 1);
        }
    }
}

/// 析构时 panic 的值；`armed` 属于具体值，克隆出来暂存的旧值保持安静。
#[derive(Clone)]
struct PanicOnDrop {
    tag: u32,
    armed: bool,
    message: &'static str,
}

impl PartialEq for PanicOnDrop {
    fn eq(&self, other: &Self) -> bool {
        self.tag == other.tag
    }
}

impl Drop for PanicOnDrop {
    fn drop(&mut self) {
        if self.armed {
            panic!("{}", self.message);
        }
    }
}

fn record(results: &Rc<RefCell<Vec<Result<(), WindowError>>>>, result: Result<(), WindowError>) {
    results.borrow_mut().push(result);
}

// ---------------------------------------------------------------------------
// 创建：隐式 signal/memo 与显式 signal_in/memo_in 的拒绝。
// ---------------------------------------------------------------------------

#[test]
fn implicit_creation_rejection_drops_values_outside_the_borrow() {
    let reads = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    let live = app
        .signal_in(app.app_owner(), 41_i32)
        .expect("app-owned live signal");
    let before = app.storage_report();
    app.open_window("main", {
        let reads = Rc::clone(&reads);
        move |_| {
            let signal_reads = Rc::clone(&reads);
            let memo_reads = Rc::clone(&reads);
            view! {
                <view>
                    <button
                        aria:label="reject"
                        on:click={move || {
                            let _rejected = signal(ReadOnDrop {
                                tag: 0,
                                source: live,
                                reads: Rc::clone(&signal_reads),
                                armed: true,
                            });
                            let memo_probe = ReadOnDrop {
                                tag: 0,
                                source: live,
                                reads: Rc::clone(&memo_reads),
                                armed: true,
                            };
                            let _rejected_memo = memo(move || {
                                let _keep = &memo_probe;
                                0_i32
                            });
                        }}
                    >"Reject"</button>
                </view>
            }
        }
    })
    .expect("open the window");

    let report = app
        .click_label("reject")
        .expect("the rejected creation is contained in the turn");
    assert_eq!(
        report.errors(),
        [TurnError::Creation(CreationError::NoOwner {
            phase: Phase::Event
        })],
        "the typed creation rejection is the only turn error"
    );
    assert_eq!(
        reads.get(),
        2,
        "the rejected signal value and memo compute closure drop outside the borrow"
    );
    assert_eq!(
        app.live_signals(),
        1,
        "no rejected creation becomes a live resource"
    );
    let after = app.storage_report();
    assert_eq!(
        after.signal_slots, before.signal_slots,
        "a rejected signal allocates no slot"
    );
    assert_eq!(
        after.memo_slots, before.memo_slots,
        "a rejected memo allocates no slot"
    );
    assert!(
        app.take_diagnostics().is_empty(),
        "a reentrant read needs no containment diagnostic"
    );
}

#[test]
fn implicit_creation_rejection_drop_panics_are_contained() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.open_window("main", move |_| {
        view! {
            <view>
                <button
                    aria:label="reject"
                    on:click={move || {
                        let _rejected = signal(PanicOnDrop {
                            tag: 0,
                            armed: true,
                            message: "rejected signal value boom",
                        });
                        let memo_bomb = PanicOnDrop {
                            tag: 0,
                            armed: true,
                            message: "rejected memo compute boom",
                        };
                        let _rejected_memo = memo(move || {
                            let _keep = &memo_bomb;
                            0_i32
                        });
                    }}
                >"Reject"</button>
            </view>
        }
    })
    .expect("open the window");

    let report = app
        .click_label("reject")
        .expect("a panicking rejected value cannot unwind through the handler");
    assert_eq!(
        report.errors(),
        [
            TurnError::Creation(CreationError::NoOwner {
                phase: Phase::Event
            }),
            TurnError::CleanupPanicked(PanicInfo::new("rejected signal value boom")),
            TurnError::CleanupPanicked(PanicInfo::new("rejected memo compute boom")),
        ],
        "the creation rejection stays typed and both drop panics are contained"
    );
    assert_eq!(
        app.take_diagnostics(),
        [
            RuntimeDiagnostic::CleanupPanicked(PanicInfo::new("rejected signal value boom")),
            RuntimeDiagnostic::CleanupPanicked(PanicInfo::new("rejected memo compute boom")),
        ],
        "both contained panics are delivered as development diagnostics"
    );
    assert_eq!(app.live_signals(), 0, "no rejected creation leaks a signal");
    assert_eq!(app.live_memos(), 0, "no rejected memo leaks a resource");
}

#[test]
fn explicit_creation_rejection_drops_arguments_outside_the_borrow() {
    let reads = Rc::new(Cell::new(0));
    let owner_slot: Rc<RefCell<Option<Owner>>> = Rc::new(RefCell::new(None));
    let mut app = Runtime::with_clock(FakeClock::new());
    let live = app
        .signal_in(app.app_owner(), 41_i32)
        .expect("app-owned live signal");
    let window = app
        .open_window("main", {
            let owner_slot = Rc::clone(&owner_slot);
            move |_| {
                let cx = mount_cx().expect("the factory runs in a mount phase");
                owner_slot.borrow_mut().replace(cx.owner());
                view! { <view /> }
            }
        })
        .expect("open the window");
    app.close_window(window).expect("close the window");
    let owner = owner_slot.borrow().expect("the factory captured its owner");
    let before = app.storage_report();

    let signal_reads = Rc::clone(&reads);
    assert_eq!(
        app.signal_in(
            owner,
            ReadOnDrop {
                tag: 0,
                source: live,
                reads: signal_reads,
                armed: true,
            },
        )
        .err(),
        Some(CreationError::StaleOwner),
        "explicit creation still returns the typed rejection"
    );
    let memo_reads = Rc::clone(&reads);
    let memo_probe = ReadOnDrop {
        tag: 0,
        source: live,
        reads: memo_reads,
        armed: true,
    };
    assert_eq!(
        app.memo_in(owner, move || {
            let _keep = &memo_probe;
            0_i32
        })
        .err(),
        Some(CreationError::StaleOwner),
        "memo_in applies the same typed rejection"
    );

    assert_eq!(
        reads.get(),
        2,
        "both rejected explicit arguments drop outside the borrow"
    );
    assert_eq!(app.live_signals(), 1, "the rejected signal is not live");
    let after = app.storage_report();
    assert_eq!(
        after.signal_slots, before.signal_slots,
        "a rejected signal_in registers no slot"
    );
    assert_eq!(
        after.memo_slots, before.memo_slots,
        "a rejected memo_in registers no slot"
    );
    assert!(
        app.take_diagnostics().is_empty(),
        "a reentrant read needs no containment diagnostic"
    );
    assert!(
        app.signal_in(app.app_owner(), 1_i32).is_ok(),
        "creation still works after the rejections"
    );
}

#[test]
fn explicit_creation_rejection_drop_panics_are_contained() {
    let owner_slot: Rc<RefCell<Option<Owner>>> = Rc::new(RefCell::new(None));
    let mut app = Runtime::with_clock(FakeClock::new());
    let window = app
        .open_window("main", {
            let owner_slot = Rc::clone(&owner_slot);
            move |_| {
                let cx = mount_cx().expect("the factory runs in a mount phase");
                owner_slot.borrow_mut().replace(cx.owner());
                view! { <view /> }
            }
        })
        .expect("open the window");
    app.close_window(window).expect("close the window");
    let owner = owner_slot.borrow().expect("the factory captured its owner");

    assert_eq!(
        app.signal_in(
            owner,
            PanicOnDrop {
                tag: 0,
                armed: true,
                message: "rejected signal_in boom",
            },
        )
        .err(),
        Some(CreationError::StaleOwner)
    );
    let memo_bomb = PanicOnDrop {
        tag: 0,
        armed: true,
        message: "rejected memo_in boom",
    };
    assert_eq!(
        app.memo_in(owner, move || {
            let _keep = &memo_bomb;
            0_i32
        })
        .err(),
        Some(CreationError::StaleOwner)
    );

    assert_eq!(
        app.take_diagnostics(),
        [
            RuntimeDiagnostic::CleanupPanicked(PanicInfo::new("rejected signal_in boom")),
            RuntimeDiagnostic::CleanupPanicked(PanicInfo::new("rejected memo_in boom")),
        ],
        "both panicking rejected arguments are contained"
    );
    assert!(
        app.signal_in(app.app_owner(), 1_i32).is_ok(),
        "creation still works after the contained panics"
    );
}

// ---------------------------------------------------------------------------
// 写入：等值分支与被拒绝的 Signal::set。
// ---------------------------------------------------------------------------

#[test]
fn equal_signal_set_drops_the_incoming_value_outside_the_borrow() {
    let reads = Rc::new(Cell::new(0));
    let observed = Rc::new(Cell::new(0_u32));
    let mut app = Runtime::with_clock(FakeClock::new());
    let live = app
        .signal_in(app.app_owner(), 41_i32)
        .expect("app-owned live signal");
    app.open_window("main", {
        let reads = Rc::clone(&reads);
        let observed = Rc::clone(&observed);
        move |_| {
            let probe = signal(ReadOnDrop {
                tag: 1,
                source: live,
                reads: Rc::clone(&reads),
                armed: false,
            });
            let equal_reads = Rc::clone(&reads);
            let replace_reads = Rc::clone(&reads);
            let replace_observed = Rc::clone(&observed);
            view! {
                <view>
                    <button
                        aria:label="equal"
                        on:click={move || {
                            probe.set(ReadOnDrop {
                                tag: 1,
                                source: live,
                                reads: Rc::clone(&equal_reads),
                                armed: true,
                            });
                        }}
                    >"Equal"</button>
                    <button
                        aria:label="replace"
                        on:click={move || {
                            probe.set(ReadOnDrop {
                                tag: 2,
                                source: live,
                                reads: Rc::clone(&replace_reads),
                                armed: false,
                            });
                            replace_observed.set(probe.get().tag);
                        }}
                    >"Replace"</button>
                </view>
            }
        }
    })
    .expect("open the window");

    let report = app
        .click_label("equal")
        .expect("an equal write is accepted without a turn error");
    assert!(
        report.errors().is_empty(),
        "the equal write is not an error: {:?}",
        report.errors()
    );
    assert_eq!(
        reads.get(),
        1,
        "the incoming equal value drops outside the borrow and reads the live signal"
    );

    app.click_label("replace")
        .expect("a later differing write is accepted");
    assert_eq!(
        observed.get(),
        2,
        "the equal write left the value unchanged; the later write commits"
    );
    assert!(
        app.take_diagnostics().is_empty(),
        "a reentrant read needs no containment diagnostic"
    );
}

#[test]
fn equal_signal_set_drop_panic_is_contained() {
    let observed = Rc::new(Cell::new(0_u32));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.open_window("main", {
        let observed = Rc::clone(&observed);
        move |_| {
            let probe = signal(PanicOnDrop {
                tag: 1,
                armed: false,
                message: "the stored value stays quiet",
            });
            let replace_observed = Rc::clone(&observed);
            view! {
                <view>
                    <button
                        aria:label="equal"
                        on:click={move || {
                            probe.set(PanicOnDrop {
                                tag: 1,
                                armed: true,
                                message: "equal set boom",
                            });
                        }}
                    >"Equal"</button>
                    <button
                        aria:label="replace"
                        on:click={move || {
                            probe.set(PanicOnDrop {
                                tag: 2,
                                armed: false,
                                message: "the stored value stays quiet",
                            });
                            replace_observed.set(probe.get().tag);
                        }}
                    >"Replace"</button>
                </view>
            }
        }
    })
    .expect("open the window");

    let report = app
        .click_label("equal")
        .expect("the contained drop panic cannot unwind through the equal write");
    assert_eq!(
        report.errors(),
        [TurnError::CleanupPanicked(PanicInfo::new("equal set boom"))],
        "the equal write itself is accepted; only the contained drop panic is reported"
    );
    assert_eq!(
        app.take_diagnostics(),
        [RuntimeDiagnostic::CleanupPanicked(PanicInfo::new(
            "equal set boom"
        ))],
        "the equal-branch drop panic is a development diagnostic"
    );

    app.click_label("replace")
        .expect("a later differing write is accepted");
    assert_eq!(
        observed.get(),
        2,
        "the contained panic did not disturb the signal"
    );
}

#[test]
fn rejected_signal_set_drops_the_value_outside_the_borrow() {
    let reads = Rc::new(Cell::new(0));
    let probe_slot: Rc<Cell<Option<Signal<ReadOnDrop>>>> = Rc::new(Cell::new(None));
    let mut app = Runtime::with_clock(FakeClock::new());
    let live = app
        .signal_in(app.app_owner(), 41_i32)
        .expect("app-owned live signal");
    app.declare_windows({
        let reads = Rc::clone(&reads);
        let probe_slot = Rc::clone(&probe_slot);
        move |catalog| {
            catalog.window(WindowSpec::new("source").primary(), {
                let reads = Rc::clone(&reads);
                let probe_slot = Rc::clone(&probe_slot);
                move |_| {
                    let probe = signal(ReadOnDrop {
                        tag: 1,
                        source: live,
                        reads: Rc::clone(&reads),
                        armed: false,
                    });
                    probe_slot.set(Some(probe));
                    view! { <view /> }
                }
            })?;
            catalog.window(WindowSpec::new("target"), {
                let reads = Rc::clone(&reads);
                let probe_slot = Rc::clone(&probe_slot);
                move |_| {
                    let probe = probe_slot.get().expect("the source window ran first");
                    let read_only_reads = Rc::clone(&reads);
                    let disposed_reads = Rc::clone(&reads);
                    view! {
                        <view>
                            <button
                                aria:label="read-only"
                                on:click={move || {
                                    live.with(|_| {
                                        probe.set(ReadOnDrop {
                                            tag: 9,
                                            source: live,
                                            reads: Rc::clone(&read_only_reads),
                                            armed: true,
                                        });
                                    });
                                }}
                            >"ReadOnly"</button>
                            <button
                                aria:label="disposed"
                                on:click={move || {
                                    probe.set(ReadOnDrop {
                                        tag: 9,
                                        source: live,
                                        reads: Rc::clone(&disposed_reads),
                                        armed: true,
                                    });
                                }}
                            >"Disposed"</button>
                        </view>
                    }
                }
            })?;
            Ok(())
        }
    })
    .expect("declare the windows");
    let source = app.show("source").expect("show the source window");
    app.close_window(source).expect("close the source window");
    let target = app.show("target").expect("show the target window");
    assert_eq!(
        app.live_signals(),
        1,
        "only the app-owned signal remains after the source closes"
    );
    let before = app.storage_report();

    let report = app
        .click_label("read-only")
        .expect("the read-only rejection is a contained turn error");
    assert_eq!(
        report.errors(),
        [TurnError::Reactive(ReactiveError::Context {
            operation: "Signal::set",
            phase: Phase::Event,
        })],
        "the read-only scope rejects the write with the documented fault"
    );
    assert_eq!(
        reads.get(),
        1,
        "the read-only rejection drops the incoming value outside the borrow"
    );

    let report = app
        .click_label("disposed")
        .expect("the disposed-cell rejection is a contained turn error");
    assert_eq!(
        report.errors(),
        [TurnError::Reactive(ReactiveError::Context {
            operation: "Signal::set",
            phase: Phase::Event,
        })],
        "a stale handle rejects the write with the same fault"
    );
    assert_eq!(
        reads.get(),
        2,
        "the disposed-cell rejection drops the incoming value outside the borrow"
    );

    assert_eq!(
        app.live_signals(),
        1,
        "no rejected write revives the disposed signal"
    );
    let after = app.storage_report();
    assert_eq!(
        after.signal_slots, before.signal_slots,
        "the rejected writes allocate no slot"
    );
    assert!(
        app.take_diagnostics().is_empty(),
        "a reentrant read needs no containment diagnostic"
    );
    assert!(
        app.window_alive(target),
        "the rejected writes leave the window usable"
    );
}

#[test]
fn rejected_signal_set_drop_panics_are_contained() {
    let probe_slot: Rc<Cell<Option<Signal<PanicOnDrop>>>> = Rc::new(Cell::new(None));
    let mut app = Runtime::with_clock(FakeClock::new());
    let live = app
        .signal_in(app.app_owner(), 41_i32)
        .expect("app-owned live signal");
    app.declare_windows({
        let probe_slot = Rc::clone(&probe_slot);
        move |catalog| {
            catalog.window(WindowSpec::new("source").primary(), {
                let probe_slot = Rc::clone(&probe_slot);
                move |_| {
                    let probe = signal(PanicOnDrop {
                        tag: 1,
                        armed: false,
                        message: "the stored value stays quiet",
                    });
                    probe_slot.set(Some(probe));
                    view! { <view /> }
                }
            })?;
            catalog.window(WindowSpec::new("target"), {
                let probe_slot = Rc::clone(&probe_slot);
                move |_| {
                    let probe = probe_slot.get().expect("the source window ran first");
                    view! {
                        <view>
                            <button
                                aria:label="reject"
                                on:click={move || {
                                    live.with(|_| {
                                        probe.set(PanicOnDrop {
                                            tag: 9,
                                            armed: true,
                                            message: "read-only set boom",
                                        });
                                    });
                                    probe.set(PanicOnDrop {
                                        tag: 9,
                                        armed: true,
                                        message: "disposed set boom",
                                    });
                                }}
                            >"Reject"</button>
                        </view>
                    }
                }
            })?;
            Ok(())
        }
    })
    .expect("declare the windows");
    let source = app.show("source").expect("show the source window");
    app.close_window(source).expect("close the source window");
    let _target = app.show("target").expect("show the target window");

    let report = app
        .click_label("reject")
        .expect("both contained drop panics cannot unwind through the handler");
    assert_eq!(
        report.errors(),
        [
            TurnError::Reactive(ReactiveError::Context {
                operation: "Signal::set",
                phase: Phase::Event,
            }),
            TurnError::CleanupPanicked(PanicInfo::new("read-only set boom")),
            TurnError::CleanupPanicked(PanicInfo::new("disposed set boom")),
        ],
        "the first rejection keeps the typed fault and both drop panics are contained"
    );
    assert_eq!(
        app.take_diagnostics(),
        [
            RuntimeDiagnostic::CleanupPanicked(PanicInfo::new("read-only set boom")),
            RuntimeDiagnostic::CleanupPanicked(PanicInfo::new("disposed set boom")),
        ],
        "both rejected set panics are development diagnostics"
    );
    assert!(
        app.signal_in(app.app_owner(), 1_i32).is_ok(),
        "creation still works after the contained panics"
    );
}

// ---------------------------------------------------------------------------
// 窗口处理器注册：重复、未声明命令与工厂外登记。
// ---------------------------------------------------------------------------

#[test]
fn failed_handler_registrations_drop_handlers_outside_the_borrow() {
    let reads = Rc::new(Cell::new(0));
    let results: Rc<RefCell<Vec<Result<(), WindowError>>>> = Rc::new(RefCell::new(Vec::new()));
    let dropped = Rc::new(RefCell::new(Vec::new()));
    let mut app = Runtime::with_clock(FakeClock::new());
    let live = app
        .signal_in(app.app_owner(), 41_i32)
        .expect("app-owned live signal");
    app.declare_windows({
        let reads = Rc::clone(&reads);
        let results = Rc::clone(&results);
        let dropped = Rc::clone(&dropped);
        move |catalog| {
            catalog.menu("main", MenuSpec::new().command("probe", "Probe"))?;
            catalog.window(WindowSpec::new("main").primary(), {
                let reads = Rc::clone(&reads);
                let results = Rc::clone(&results);
                let dropped = Rc::clone(&dropped);
                move |window| {
                    window
                        .on_close(|_| CloseOutcome::Allow)
                        .expect("first close handler");
                    window
                        .on_drop({
                            let dropped = Rc::clone(&dropped);
                            move |_| dropped.borrow_mut().push(1)
                        })
                        .expect("first drop handler");
                    window
                        .on_keydown({
                            let dropped = Rc::clone(&dropped);
                            move |_| {
                                dropped.borrow_mut().push(2);
                                HandlerOutcome::Ok
                            }
                        })
                        .expect("first keydown handler");
                    window
                        .on_command("probe", |_| {})
                        .expect("first command handler");
                    window
                        .on_menu_state(|command| command.default_state())
                        .expect("first menu state handler");

                    let close_probe = ReadOnDrop {
                        tag: 1,
                        source: live,
                        reads: Rc::clone(&reads),
                        armed: true,
                    };
                    record(
                        &results,
                        window.on_close(move |_| {
                            let _keep = &close_probe;
                            CloseOutcome::Allow
                        }),
                    );
                    let drop_probe = ReadOnDrop {
                        tag: 2,
                        source: live,
                        reads: Rc::clone(&reads),
                        armed: true,
                    };
                    record(
                        &results,
                        window.on_drop(move |_| {
                            let _keep = &drop_probe;
                        }),
                    );
                    let keydown_probe = ReadOnDrop {
                        tag: 3,
                        source: live,
                        reads: Rc::clone(&reads),
                        armed: true,
                    };
                    record(
                        &results,
                        window.on_keydown(move |_| {
                            let _keep = &keydown_probe;
                            HandlerOutcome::Ok
                        }),
                    );
                    let unknown_probe = ReadOnDrop {
                        tag: 4,
                        source: live,
                        reads: Rc::clone(&reads),
                        armed: true,
                    };
                    record(
                        &results,
                        window.on_command("missing", move |_| {
                            let _keep = &unknown_probe;
                        }),
                    );
                    let duplicate_probe = ReadOnDrop {
                        tag: 5,
                        source: live,
                        reads: Rc::clone(&reads),
                        armed: true,
                    };
                    record(
                        &results,
                        window.on_command("probe", move |_| {
                            let _keep = &duplicate_probe;
                        }),
                    );
                    let menu_probe = ReadOnDrop {
                        tag: 6,
                        source: live,
                        reads: Rc::clone(&reads),
                        armed: true,
                    };
                    record(
                        &results,
                        window.on_menu_state(move |command| {
                            let _keep = &menu_probe;
                            command.default_state()
                        }),
                    );

                    let late_reads = Rc::clone(&reads);
                    let late_results = Rc::clone(&results);
                    view! {
                        <view>
                            <button
                                aria:label="late"
                                on:click={move || {
                                    let close_probe = ReadOnDrop {
                                        tag: 7,
                                        source: live,
                                        reads: Rc::clone(&late_reads),
                                        armed: true,
                                    };
                                    record(
                                        &late_results,
                                        window.on_close(move |_| {
                                            let _keep = &close_probe;
                                            CloseOutcome::Allow
                                        }),
                                    );
                                    let drop_probe = ReadOnDrop {
                                        tag: 8,
                                        source: live,
                                        reads: Rc::clone(&late_reads),
                                        armed: true,
                                    };
                                    record(
                                        &late_results,
                                        window.on_drop(move |_| {
                                            let _keep = &drop_probe;
                                        }),
                                    );
                                    let keydown_probe = ReadOnDrop {
                                        tag: 9,
                                        source: live,
                                        reads: Rc::clone(&late_reads),
                                        armed: true,
                                    };
                                    record(
                                        &late_results,
                                        window.on_keydown(move |_| {
                                            let _keep = &keydown_probe;
                                            HandlerOutcome::Ok
                                        }),
                                    );
                                    let command_probe = ReadOnDrop {
                                        tag: 10,
                                        source: live,
                                        reads: Rc::clone(&late_reads),
                                        armed: true,
                                    };
                                    record(
                                        &late_results,
                                        window.on_command("probe", move |_| {
                                            let _keep = &command_probe;
                                        }),
                                    );
                                    let menu_probe = ReadOnDrop {
                                        tag: 11,
                                        source: live,
                                        reads: Rc::clone(&late_reads),
                                        armed: true,
                                    };
                                    record(
                                        &late_results,
                                        window.on_menu_state(move |command| {
                                            let _keep = &menu_probe;
                                            command.default_state()
                                        }),
                                    );
                                }}
                            >"Late"</button>
                        </view>
                    }
                }
            })?;
            Ok(())
        }
    })
    .expect("declare the windows");

    let window = app.show("main").expect("show the window");
    let mut expected: Vec<Result<(), WindowError>> = vec![
        Err(WindowError::State(
            "a close handler is already registered for this activation",
        )),
        Err(WindowError::State(
            "a drop handler is already registered for this activation",
        )),
        Err(WindowError::State(
            "a keydown handler is already registered for this activation",
        )),
        Err(WindowError::Command(CommandError::UnknownCommand(
            "missing",
        ))),
        Err(WindowError::Command(CommandError::AlreadyRegistered(
            "probe",
        ))),
        Err(WindowError::State(
            "a menu state handler is already registered for this activation",
        )),
    ];
    assert_eq!(
        *results.borrow(),
        expected,
        "duplicate and unknown registrations keep their typed errors"
    );
    assert_eq!(
        reads.get(),
        6,
        "every rejected setup handler drops outside the borrow"
    );

    let report = app.click_label("late").expect("the late registrations run");
    assert!(
        report.errors().is_empty(),
        "registration rejections are returned, not turn errors: {:?}",
        report.errors()
    );
    expected.extend([
        Err(WindowError::State(
            "close handlers must be registered during the window factory",
        )),
        Err(WindowError::State(
            "drop handlers must be registered during the window factory",
        )),
        Err(WindowError::State(
            "keydown handlers must be registered during the window factory",
        )),
        Err(WindowError::State(
            "command handlers must be registered during the window factory",
        )),
        Err(WindowError::State(
            "menu state handlers must be registered during the window factory",
        )),
    ]);
    assert_eq!(
        *results.borrow(),
        expected,
        "out-of-factory registrations report the phase contract"
    );
    assert_eq!(
        reads.get(),
        11,
        "every rejected event-phase handler drops outside the borrow"
    );

    let report = app
        .drop_files(window, vec![PathBuf::from("probe.txt")])
        .expect("the first drop handler still dispatches");
    assert!(report.errors().is_empty());
    assert_eq!(
        *dropped.borrow(),
        [1],
        "the rejected duplicates never replaced the first drop handler"
    );
    let report = app
        .dispatch_intent(Intent::keydown_window(
            window,
            Key::Enter,
            Modifiers::default(),
        ))
        .expect("the first keydown handler still dispatches");
    assert!(report.errors().is_empty());
    assert_eq!(
        *dropped.borrow(),
        [1, 2],
        "the rejected duplicate never replaced the keydown fallback"
    );
    let command = MenuCommand::new("probe", "Probe");
    assert_eq!(
        app.menu_state(window, &command)
            .expect("the first menu state handler still dispatches"),
        Some(command.default_state()),
        "the rejected duplicate never replaced the menu state handler"
    );
    assert!(
        app.dispatch_command(window, "probe", CommandSource::MenuBar)
            .is_ok(),
        "the first command handler still dispatches"
    );
    assert!(app.window_alive(window));
    assert!(
        app.take_diagnostics().is_empty(),
        "reentrant reads need no containment diagnostic"
    );
}

#[test]
fn failed_handler_registration_drop_panics_are_contained() {
    let results: Rc<RefCell<Vec<Result<(), WindowError>>>> = Rc::new(RefCell::new(Vec::new()));
    let dropped = Rc::new(RefCell::new(Vec::new()));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows({
        let results = Rc::clone(&results);
        let dropped = Rc::clone(&dropped);
        move |catalog| {
            catalog.menu("main", MenuSpec::new().command("probe", "Probe"))?;
            catalog.window(WindowSpec::new("main").primary(), {
                let results = Rc::clone(&results);
                let dropped = Rc::clone(&dropped);
                move |window| {
                    window
                        .on_close(|_| CloseOutcome::Allow)
                        .expect("first close handler");
                    window
                        .on_drop({
                            let dropped = Rc::clone(&dropped);
                            move |_| dropped.borrow_mut().push(1)
                        })
                        .expect("first drop handler");
                    window
                        .on_keydown({
                            let dropped = Rc::clone(&dropped);
                            move |_| {
                                dropped.borrow_mut().push(2);
                                HandlerOutcome::Ok
                            }
                        })
                        .expect("first keydown handler");
                    window
                        .on_command("probe", |_| {})
                        .expect("first command handler");
                    window
                        .on_menu_state(|command| command.default_state())
                        .expect("first menu state handler");

                    record(
                        &results,
                        window.on_close({
                            let bomb = PanicOnDrop {
                                tag: 1,
                                armed: true,
                                message: "duplicate close boom",
                            };
                            move |_| {
                                let _keep = &bomb;
                                CloseOutcome::Allow
                            }
                        }),
                    );
                    record(
                        &results,
                        window.on_drop({
                            let bomb = PanicOnDrop {
                                tag: 2,
                                armed: true,
                                message: "duplicate drop boom",
                            };
                            move |_| {
                                let _keep = &bomb;
                            }
                        }),
                    );
                    record(
                        &results,
                        window.on_keydown({
                            let bomb = PanicOnDrop {
                                tag: 3,
                                armed: true,
                                message: "duplicate keydown boom",
                            };
                            move |_| {
                                let _keep = &bomb;
                                HandlerOutcome::Ok
                            }
                        }),
                    );
                    record(
                        &results,
                        window.on_command("missing", {
                            let bomb = PanicOnDrop {
                                tag: 4,
                                armed: true,
                                message: "unknown command boom",
                            };
                            move |_| {
                                let _keep = &bomb;
                            }
                        }),
                    );
                    record(
                        &results,
                        window.on_command("probe", {
                            let bomb = PanicOnDrop {
                                tag: 5,
                                armed: true,
                                message: "duplicate command boom",
                            };
                            move |_| {
                                let _keep = &bomb;
                            }
                        }),
                    );
                    record(
                        &results,
                        window.on_menu_state({
                            let bomb = PanicOnDrop {
                                tag: 6,
                                armed: true,
                                message: "duplicate menu state boom",
                            };
                            move |command| {
                                let _keep = &bomb;
                                command.default_state()
                            }
                        }),
                    );

                    let late_results = Rc::clone(&results);
                    view! {
                        <view>
                            <button
                                aria:label="late"
                                on:click={move || {
                                    record(
                                        &late_results,
                                        window.on_close({
                                            let bomb = PanicOnDrop {
                                                tag: 7,
                                                armed: true,
                                                message: "late close boom",
                                            };
                                            move |_| {
                                                let _keep = &bomb;
                                                CloseOutcome::Allow
                                            }
                                        }),
                                    );
                                    record(
                                        &late_results,
                                        window.on_drop({
                                            let bomb = PanicOnDrop {
                                                tag: 8,
                                                armed: true,
                                                message: "late drop boom",
                                            };
                                            move |_| {
                                                let _keep = &bomb;
                                            }
                                        }),
                                    );
                                    record(
                                        &late_results,
                                        window.on_keydown({
                                            let bomb = PanicOnDrop {
                                                tag: 9,
                                                armed: true,
                                                message: "late keydown boom",
                                            };
                                            move |_| {
                                                let _keep = &bomb;
                                                HandlerOutcome::Ok
                                            }
                                        }),
                                    );
                                    record(
                                        &late_results,
                                        window.on_command("probe", {
                                            let bomb = PanicOnDrop {
                                                tag: 10,
                                                armed: true,
                                                message: "late command boom",
                                            };
                                            move |_| {
                                                let _keep = &bomb;
                                            }
                                        }),
                                    );
                                    record(
                                        &late_results,
                                        window.on_menu_state({
                                            let bomb = PanicOnDrop {
                                                tag: 11,
                                                armed: true,
                                                message: "late menu state boom",
                                            };
                                            move |command| {
                                                let _keep = &bomb;
                                                command.default_state()
                                            }
                                        }),
                                    );
                                }}
                            >"Late"</button>
                        </view>
                    }
                }
            })?;
            Ok(())
        }
    })
    .expect("declare the windows");

    let window = app.show("main").expect("show the window");
    assert_eq!(
        app.take_diagnostics(),
        [
            RuntimeDiagnostic::CleanupPanicked(PanicInfo::new("duplicate close boom")),
            RuntimeDiagnostic::CleanupPanicked(PanicInfo::new("duplicate drop boom")),
            RuntimeDiagnostic::CleanupPanicked(PanicInfo::new("duplicate keydown boom")),
            RuntimeDiagnostic::CleanupPanicked(PanicInfo::new("unknown command boom")),
            RuntimeDiagnostic::CleanupPanicked(PanicInfo::new("duplicate command boom")),
            RuntimeDiagnostic::CleanupPanicked(PanicInfo::new("duplicate menu state boom")),
        ],
        "every rejected setup handler drop panic is contained in factory order"
    );

    let report = app.click_label("late").expect("the late registrations run");
    assert_eq!(
        report.errors(),
        [
            TurnError::CleanupPanicked(PanicInfo::new("late close boom")),
            TurnError::CleanupPanicked(PanicInfo::new("late drop boom")),
            TurnError::CleanupPanicked(PanicInfo::new("late keydown boom")),
            TurnError::CleanupPanicked(PanicInfo::new("late command boom")),
            TurnError::CleanupPanicked(PanicInfo::new("late menu state boom")),
        ],
        "the registration rejections stay typed and the drop panics join the turn report"
    );
    assert_eq!(
        app.take_diagnostics(),
        [
            RuntimeDiagnostic::CleanupPanicked(PanicInfo::new("late close boom")),
            RuntimeDiagnostic::CleanupPanicked(PanicInfo::new("late drop boom")),
            RuntimeDiagnostic::CleanupPanicked(PanicInfo::new("late keydown boom")),
            RuntimeDiagnostic::CleanupPanicked(PanicInfo::new("late command boom")),
            RuntimeDiagnostic::CleanupPanicked(PanicInfo::new("late menu state boom")),
        ],
        "the same panics are development diagnostics"
    );

    let report = app
        .drop_files(window, vec![PathBuf::from("probe.txt")])
        .expect("the first drop handler still dispatches");
    assert!(report.errors().is_empty());
    assert_eq!(
        *dropped.borrow(),
        [1],
        "the rejected duplicates never replaced the first drop handler"
    );
    let report = app
        .dispatch_intent(Intent::keydown_window(
            window,
            Key::Enter,
            Modifiers::default(),
        ))
        .expect("the first keydown handler still dispatches");
    assert!(report.errors().is_empty());
    assert_eq!(
        *dropped.borrow(),
        [1, 2],
        "the rejected duplicate never replaced the keydown fallback"
    );
    let command = MenuCommand::new("probe", "Probe");
    assert_eq!(
        app.menu_state(window, &command)
            .expect("the first menu state handler still dispatches"),
        Some(command.default_state())
    );
    assert!(app.window_alive(window));
}

// ---------------------------------------------------------------------------
// cleanup 登记：在 owner 清理期间登记被拒绝。
// ---------------------------------------------------------------------------

#[test]
fn rejected_cleanup_registration_drops_the_cleanup_outside_the_borrow() {
    let reads = Rc::new(Cell::new(0));
    let result: Rc<RefCell<Option<Result<(), CreationError>>>> = Rc::new(RefCell::new(None));
    let mut app = Runtime::with_clock(FakeClock::new());
    let live = app
        .signal_in(app.app_owner(), 41_i32)
        .expect("app-owned live signal");
    let before = app.storage_report();
    let window = app
        .open_window("main", {
            let reads = Rc::clone(&reads);
            let result = Rc::clone(&result);
            move |_| {
                let mut cx = mount_cx().expect("the factory runs in a mount phase");
                let mut nested_cx = cx;
                let cleanup_reads = Rc::clone(&reads);
                let cleanup_result = Rc::clone(&result);
                cx.on_cleanup(move || {
                    let rejected = ReadOnDrop {
                        tag: 0,
                        source: live,
                        reads: Rc::clone(&cleanup_reads),
                        armed: true,
                    };
                    *cleanup_result.borrow_mut() = Some(nested_cx.on_cleanup(move || {
                        let _keep = &rejected;
                    }));
                })
                .expect("the outer cleanup registers during setup");
                view! { <view /> }
            }
        })
        .expect("open the window");

    app.close_window(window)
        .expect("the rejected nested cleanup cannot unwind through close");
    assert_eq!(
        *result.borrow(),
        Some(Err(CreationError::Cleanup)),
        "the nested cleanup registration keeps the typed rejection"
    );
    assert_eq!(
        reads.get(),
        1,
        "the rejected cleanup drops outside the borrow and reads the live signal"
    );
    assert_eq!(
        app.live_signals(),
        1,
        "the rejected cleanup registers no resource"
    );
    let after = app.storage_report();
    assert_eq!(
        after.signal_slots, before.signal_slots,
        "the rejected cleanup leaves the slots unchanged"
    );
    assert!(
        app.take_diagnostics().is_empty(),
        "a reentrant read needs no containment diagnostic"
    );
    assert!(
        app.open_window("after", |_| view! { <view /> }).is_ok(),
        "a later window still opens"
    );
}

#[test]
fn rejected_cleanup_registration_drop_panic_is_contained() {
    let result: Rc<RefCell<Option<Result<(), CreationError>>>> = Rc::new(RefCell::new(None));
    let mut app = Runtime::with_clock(FakeClock::new());
    let window = app
        .open_window("main", {
            let result = Rc::clone(&result);
            move |_| {
                let mut cx = mount_cx().expect("the factory runs in a mount phase");
                let mut nested_cx = cx;
                let cleanup_result = Rc::clone(&result);
                cx.on_cleanup(move || {
                    let bomb = PanicOnDrop {
                        tag: 0,
                        armed: true,
                        message: "rejected cleanup boom",
                    };
                    *cleanup_result.borrow_mut() = Some(nested_cx.on_cleanup(move || {
                        let _keep = &bomb;
                    }));
                })
                .expect("the outer cleanup registers during setup");
                view! { <view /> }
            }
        })
        .expect("open the window");

    app.close_window(window)
        .expect("the contained drop panic cannot unwind through close");
    assert_eq!(
        *result.borrow(),
        Some(Err(CreationError::Cleanup)),
        "the nested cleanup registration keeps the typed rejection"
    );
    assert_eq!(
        app.take_diagnostics(),
        [RuntimeDiagnostic::CleanupPanicked(PanicInfo::new(
            "rejected cleanup boom"
        ))],
        "the rejected cleanup drop panic is a development diagnostic"
    );
    assert!(
        app.open_window("after", |_| view! { <view /> }).is_ok(),
        "a later window still opens"
    );
}
