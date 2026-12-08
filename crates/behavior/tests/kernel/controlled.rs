//! 受控/非受控收敛与 dev 诊断测试。

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use zenui_behavior::kernel::{
    ChangeReason, ChangeSource, ControlledDiagnostic, ControlledDiagnosticKind, ControlledList,
    ControlledOutcome, ControlledSync, ControlledValue, DEFAULT_WRITEBACK_GRACE, FakeClock,
};
use zenui_macro::view;
use zenui_runtime::{Runtime, mount_cx};

#[test]
fn missing_writeback_produces_explicit_diagnostic_after_grace_window() {
    let clock = FakeClock::new();
    let seen_sink = Rc::new(RefCell::new(Vec::<ControlledDiagnostic>::new()));
    let open = ControlledValue::controlled("Dialog", "open", false);
    open.set_diagnostic_sink({
        let seen_sink = Rc::clone(&seen_sink);
        move |diag| seen_sink.borrow_mut().push(diag)
    });

    // 父级回调既不写回也不取消，受控值停在 false。
    let outcome = open.request(
        true,
        ChangeReason::TriggerPress,
        Some(ChangeSource::Mouse),
        None,
        clock.now(),
        |_next, _details| {},
    );
    assert_eq!(
        outcome,
        ControlledOutcome::Requested {
            source: ChangeSource::Mouse,
        }
    );
    assert!(open.has_pending_writeback());
    assert_eq!(
        open.next_writeback_deadline(),
        Some(DEFAULT_WRITEBACK_GRACE)
    );

    // 宽限未满前不告警。
    clock.advance(DEFAULT_WRITEBACK_GRACE - Duration::from_millis(1));
    assert!(open.poll_writeback(clock.now()).is_none());
    assert!(open.take_diagnostics().is_empty());

    // 到达宽限后产出显式诊断且只报告一次。
    clock.advance(Duration::from_millis(1));
    let expected = ControlledDiagnostic {
        component: "Dialog",
        key: "open",
        reason: ChangeReason::TriggerPress,
        source: ChangeSource::Mouse,
        kind: ControlledDiagnosticKind::MissingWriteback,
    };
    assert_eq!(open.poll_writeback(clock.now()), Some(expected.clone()));
    assert_eq!(open.take_diagnostics(), vec![expected.clone()]);
    assert_eq!(*seen_sink.borrow(), vec![expected]);
    assert!(!open.has_pending_writeback());
    assert!(open.poll_writeback(clock.now()).is_none());
}

#[test]
fn canceled_or_synced_controlled_request_produces_no_diagnostic_and_preserves_source() {
    let clock = FakeClock::new();
    let open = ControlledValue::controlled("Popover", "open", false);

    // 取消的请求合法拒绝变更，不期待父级回写。
    let canceled = open.request(
        true,
        ChangeReason::TriggerPress,
        Some(ChangeSource::Keyboard),
        None,
        clock.now(),
        |_next, details| details.cancel(),
    );
    assert_eq!(canceled, ControlledOutcome::Canceled);
    assert!(!open.has_pending_writeback());
    assert!(open.check_writeback_now().is_none());

    // 父级在宽限内回写目标值：解除告警并沿用请求的输入来源。
    let requested = open.request(
        true,
        ChangeReason::TriggerPress,
        Some(ChangeSource::Touch),
        None,
        clock.now(),
        |_next, _details| {},
    );
    assert_eq!(
        requested,
        ControlledOutcome::Requested {
            source: ChangeSource::Touch,
        }
    );
    clock.advance(Duration::from_millis(50));
    let synced = open.sync(true);
    assert_eq!(
        synced,
        ControlledSync {
            changed: true,
            source: Some(ChangeSource::Touch),
        }
    );
    assert!(!open.has_pending_writeback());
    clock.advance(DEFAULT_WRITEBACK_GRACE * 2);
    assert!(open.poll_writeback(clock.now()).is_none());
    assert!(open.take_diagnostics().is_empty());

    // 父级若打开后又立即关回旧值，只要期间离开过旧值就不误报。
    let _ = open.request(
        false,
        ChangeReason::EscapeKey,
        Some(ChangeSource::Keyboard),
        None,
        clock.now(),
        |_next, _details| {},
    );
    let _ = open.sync(false);
    let _ = open.sync(true);
    clock.advance(DEFAULT_WRITEBACK_GRACE * 2);
    assert!(open.poll_writeback(clock.now()).is_none());
}

#[test]
fn request_inside_callback_supersedes_outer_request() {
    let clock = FakeClock::new();

    // 非受控模式：外层请求 25，回调内 clamp 到 20，最终提交必须是 20。
    let value = ControlledValue::uncontrolled("Slider", "value", 10_i32);
    let seen = Rc::new(RefCell::new(Vec::<i32>::new()));
    let inner_outcome = Rc::new(Cell::new(None));
    let outer_outcome = value.request(
        25,
        ChangeReason::TrackPress,
        Some(ChangeSource::Mouse),
        None,
        clock.now(),
        {
            let value = value.clone();
            let seen = Rc::clone(&seen);
            let inner_outcome = Rc::clone(&inner_outcome);
            let now = clock.now();
            move |next, _details| {
                seen.borrow_mut().push(*next);
                if *next > 20 {
                    let res = value.request(
                        20,
                        ChangeReason::Imperative,
                        None,
                        None,
                        now,
                        |clamped, _d| {
                            seen.borrow_mut().push(*clamped);
                        },
                    );
                    inner_outcome.set(Some(res));
                }
            }
        },
    );
    assert_eq!(
        inner_outcome.get(),
        Some(ControlledOutcome::Committed {
            source: ChangeSource::Programmatic,
        })
    );
    assert_eq!(outer_outcome, ControlledOutcome::Superseded);
    assert_eq!(value.value(), 20);
    assert_eq!(*seen.borrow(), vec![25, 20]);

    // 受控模式：内层 clamp 请求占先，父级回写 20 时沿用内层来源而不报外层未回写。
    let controlled = ControlledValue::controlled("Slider", "value", 10_i32);
    let controlled_outer = controlled.request(
        25,
        ChangeReason::TrackPress,
        Some(ChangeSource::Mouse),
        None,
        clock.now(),
        {
            let controlled = controlled.clone();
            let now = clock.now();
            move |next, _details| {
                if *next > 20 {
                    let res = controlled.request(
                        20,
                        ChangeReason::Shortcut,
                        Some(ChangeSource::Keyboard),
                        None,
                        now,
                        |_clamped, _d| {},
                    );
                    assert_eq!(
                        res,
                        ControlledOutcome::Requested {
                            source: ChangeSource::Keyboard,
                        }
                    );
                }
            }
        },
    );
    assert_eq!(controlled_outer, ControlledOutcome::Superseded);
    assert_eq!(
        controlled.sync(20),
        ControlledSync {
            changed: true,
            source: Some(ChangeSource::Keyboard),
        }
    );
    assert!(controlled.check_writeback_now().is_none());
}

#[test]
fn same_value_reentrant_request_is_deduplicated_and_respects_outer_commit_or_cancel() {
    let clock = FakeClock::new();

    // 外层提交：回调内以相同目标值再次请求被去重，不重入回调，由外层提交。
    let value = ControlledValue::uncontrolled("Tabs", "value", "a".to_owned());
    let calls = Rc::new(Cell::new(0usize));
    let nested_outcome = Rc::new(Cell::new(None));
    let outer = value.request(
        "b".to_owned(),
        ChangeReason::ItemPress,
        Some(ChangeSource::Mouse),
        None,
        clock.now(),
        {
            let value = value.clone();
            let calls = Rc::clone(&calls);
            let nested_outcome = Rc::clone(&nested_outcome);
            let now = clock.now();
            move |next, _details| {
                calls.set(calls.get() + 1);
                let res = value.request(
                    next.clone(),
                    ChangeReason::Imperative,
                    None,
                    None,
                    now,
                    |_n, _d| {
                        calls.set(calls.get() + 1);
                    },
                );
                nested_outcome.set(Some(res));
            }
        },
    );
    assert_eq!(nested_outcome.get(), Some(ControlledOutcome::Deduplicated));
    assert_eq!(
        outer,
        ControlledOutcome::Committed {
            source: ChangeSource::Mouse,
        }
    );
    assert_eq!(calls.get(), 1);
    assert_eq!(value.value(), "b");

    // 外层取消：回调内以相同目标值重入同样被去重，最终随外层一起取消、保留旧值。
    let cancel_nested = Rc::new(Cell::new(None));
    let canceled = value.request(
        "c".to_owned(),
        ChangeReason::ItemPress,
        Some(ChangeSource::Keyboard),
        None,
        clock.now(),
        {
            let value = value.clone();
            let cancel_nested = Rc::clone(&cancel_nested);
            let now = clock.now();
            move |next, details| {
                let res = value.request(
                    next.clone(),
                    ChangeReason::Imperative,
                    None,
                    None,
                    now,
                    |_n, _d| unreachable!("deduplicated request must not invoke callback"),
                );
                cancel_nested.set(Some(res));
                details.cancel();
            }
        },
    );
    assert_eq!(cancel_nested.get(), Some(ControlledOutcome::Deduplicated));
    assert_eq!(canceled, ControlledOutcome::Canceled);
    assert_eq!(value.value(), "b");
}

#[test]
fn owner_cleanup_forgets_pending_controlled_writeback() {
    let clock = FakeClock::new();
    let controlled = ControlledValue::controlled("Select", "open", false);
    let mut runtime = Runtime::new();
    runtime
        .mount({
            let controlled = controlled.clone();
            let clock = clock.clone();
            move || {
                let mut cx = mount_cx()?;
                controlled.bind_owner(&mut cx)?;
                let _ = controlled.request(
                    true,
                    ChangeReason::TriggerPress,
                    Some(ChangeSource::Mouse),
                    None,
                    clock.now(),
                    |_next, _details| {},
                );
                view! {
                    root = ::zenui_runtime;
                    <text>"mounted"</text>
                }
            }
        })
        .expect("mount");
    assert!(controlled.has_pending_writeback());

    runtime.quit().expect("quit runs owner cleanup");
    clock.advance(DEFAULT_WRITEBACK_GRACE * 2);
    assert!(!controlled.has_pending_writeback());
    assert!(controlled.poll_writeback(clock.now()).is_none());
    assert!(controlled.take_diagnostics().is_empty());
}

#[test]
fn controlled_list_preserves_rc_identity_while_items_are_unchanged() {
    let mut list = ControlledList::new(vec!["alpha".to_owned(), "beta".to_owned()]);
    let initial = list.current();
    assert_eq!(list.revision(), 0);

    // 传入新分配的 Vec / 切片，内容一致时保持完全相同的 Rc 指针身份。
    let same_slice = list.sync(&["alpha".to_owned(), "beta".to_owned()]);
    assert!(Rc::ptr_eq(&initial, &same_slice));
    assert_eq!(list.revision(), 0);

    let same_owned = list.sync_owned(vec!["alpha".to_owned(), "beta".to_owned()]);
    assert!(Rc::ptr_eq(&initial, &same_owned));
    assert_eq!(list.revision(), 0);

    // 顺序或元素发生变化时发布新身份并推进修订号。
    let reordered = list.sync(&["beta".to_owned(), "alpha".to_owned()]);
    assert!(!Rc::ptr_eq(&initial, &reordered));
    assert_eq!(list.revision(), 1);
    assert_eq!(list.as_slice(), &["beta".to_owned(), "alpha".to_owned()]);

    // 之后再次传入新顺序的等价切片，继续复用新快照身份。
    let stable_again = list.sync_owned(vec!["beta".to_owned(), "alpha".to_owned()]);
    assert!(Rc::ptr_eq(&reordered, &stable_again));
    assert_eq!(list.revision(), 1);
}

#[test]
fn synchronous_sync_inside_on_change_preserves_source_and_callback_panic_restores_reentrancy_guard()
{
    let clock = FakeClock::new();
    let open = ControlledValue::controlled("Dialog", "open", false);

    // 受控父级在 on_change 回调里同步回写 sync(true)，应保留本次请求的输入来源。
    let observed_sync = Rc::new(Cell::new(None));
    let outcome = open.request(
        true,
        ChangeReason::TriggerPress,
        Some(ChangeSource::Mouse),
        None,
        clock.now(),
        {
            let open = open.clone();
            let observed_sync = Rc::clone(&observed_sync);
            move |next, _details| {
                observed_sync.set(Some(open.sync(*next)));
            }
        },
    );
    assert_eq!(
        outcome,
        ControlledOutcome::Requested {
            source: ChangeSource::Mouse,
        }
    );
    assert_eq!(
        observed_sync.get(),
        Some(ControlledSync {
            changed: true,
            source: Some(ChangeSource::Mouse),
        })
    );
    assert!(!open.has_pending_writeback());

    // 回调 panic 后 ChangingGuard 必须恢复 changing 标记，后续相同值的请求不得误判为重入去重。
    let value = ControlledValue::uncontrolled("Tabs", "value", "a".to_owned());
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = value.request(
            "b".to_owned(),
            ChangeReason::ItemPress,
            Some(ChangeSource::Keyboard),
            None,
            clock.now(),
            |_next, _details| panic!("boom in callback"),
        );
    }));
    assert!(panicked.is_err());
    assert_eq!(value.value(), "a");

    let calls = Rc::new(Cell::new(0usize));
    let after = value.request(
        "b".to_owned(),
        ChangeReason::ItemPress,
        Some(ChangeSource::Keyboard),
        None,
        clock.now(),
        {
            let calls = Rc::clone(&calls);
            move |_next, _details| calls.set(calls.get() + 1)
        },
    );
    assert_eq!(
        after,
        ControlledOutcome::Committed {
            source: ChangeSource::Keyboard,
        }
    );
    assert_eq!(calls.get(), 1);
    assert_eq!(value.value(), "b");
}

#[test]
fn controlled_redirect_to_committed_and_callback_panic_clear_pending_writeback() {
    let clock = FakeClock::new();

    // 1. 外层请求 `2`，回调内重定向回当前已提交值 `1`（内层返回 Unchanged，外层返回 Superseded）：
    //    外层已失效的 pending 必须清除，宽限到期后绝不能误报 MissingWriteback。
    let slider = ControlledValue::controlled("Slider", "value", 1_i32);
    let inner_outcome = Rc::new(Cell::new(None));
    let outer = slider.request(
        2,
        ChangeReason::TrackPress,
        Some(ChangeSource::Mouse),
        None,
        clock.now(),
        {
            let slider = slider.clone();
            let inner_outcome = Rc::clone(&inner_outcome);
            let now = clock.now();
            move |_next, _details| {
                let res = slider.request(1, ChangeReason::Imperative, None, None, now, |_, _| {
                    unreachable!("unchanged request must not invoke callback")
                });
                inner_outcome.set(Some(res));
            }
        },
    );
    assert_eq!(inner_outcome.get(), Some(ControlledOutcome::Unchanged));
    assert_eq!(outer, ControlledOutcome::Superseded);
    assert!(!slider.has_pending_writeback());
    clock.advance(DEFAULT_WRITEBACK_GRACE * 2);
    assert!(slider.poll_writeback(clock.now()).is_none());
    assert!(slider.take_diagnostics().is_empty());

    // 2. 受控模式 `on_change` 回调 panic：栈展开清理本次未结算的 pending，后续不会误报诊断。
    let dialog = ControlledValue::controlled("Dialog", "open", false);
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = dialog.request(
            true,
            ChangeReason::TriggerPress,
            Some(ChangeSource::Mouse),
            None,
            clock.now(),
            |_next, _details| panic!("boom in controlled callback"),
        );
    }));
    assert!(panicked.is_err());
    assert!(!dialog.has_pending_writeback());
    assert!(dialog.check_writeback_now().is_none());
    assert!(dialog.take_diagnostics().is_empty());
}

#[test]
fn controlled_value_drop_reentry_does_not_borrow_conflict() {
    #[derive(Clone)]
    struct DropReentrant {
        id: u32,
        owner: Rc<RefCell<Option<ControlledValue<DropReentrant>>>>,
        drop_reads: Rc<Cell<usize>>,
    }

    impl PartialEq for DropReentrant {
        fn eq(&self, other: &Self) -> bool {
            self.id == other.id
        }
    }

    impl Drop for DropReentrant {
        fn drop(&mut self) {
            if let Some(cv) = self.owner.borrow().as_ref() {
                let _ = cv.with_value(|v| v.id);
                self.drop_reads.set(self.drop_reads.get() + 1);
            }
        }
    }

    let clock = FakeClock::new();
    let owner: Rc<RefCell<Option<ControlledValue<DropReentrant>>>> = Rc::new(RefCell::new(None));
    let drop_reads = Rc::new(Cell::new(0usize));
    let mk = |id: u32| DropReentrant {
        id,
        owner: Rc::clone(&owner),
        drop_reads: Rc::clone(&drop_reads),
    };

    // 非受控替换 committed / changing，以及受控 pending 替换、sync、poll_writeback 与 dispose：
    // 任一路径析构旧值 `T` 时重入读取 `ControlledValue` 均不得发生 RefCell 借用冲突。
    let cv = ControlledValue::controlled("Select", "value", mk(1));
    *owner.borrow_mut() = Some(cv.clone());

    let _ = cv.request(
        mk(2),
        ChangeReason::ItemPress,
        Some(ChangeSource::Mouse),
        None,
        clock.now(),
        |_, _| {},
    );
    let _ = cv.request(
        mk(3),
        ChangeReason::ItemPress,
        Some(ChangeSource::Mouse),
        None,
        clock.now(),
        |_, _| {},
    );
    let _ = cv.sync(mk(3));
    let _ = cv.request(
        mk(4),
        ChangeReason::ItemPress,
        Some(ChangeSource::Mouse),
        None,
        clock.now(),
        |_, _| {},
    );
    clock.advance(DEFAULT_WRITEBACK_GRACE * 2);
    assert!(cv.poll_writeback(clock.now()).is_some());
    let _ = cv.request(
        mk(5),
        ChangeReason::ItemPress,
        Some(ChangeSource::Mouse),
        None,
        clock.now(),
        |_, _| {},
    );
    assert!(cv.check_writeback_now().is_some());
    let _ = cv.request(
        mk(6),
        ChangeReason::ItemPress,
        Some(ChangeSource::Mouse),
        None,
        clock.now(),
        |_, _| {},
    );
    cv.dispose();
    assert!(drop_reads.get() > 0);
    *owner.borrow_mut() = None;

    // 非受控模式替换 committed / changing 同样不得冲突。
    let unctrl = ControlledValue::uncontrolled("Tabs", "value", mk(10));
    *owner.borrow_mut() = Some(unctrl.clone());
    let before = drop_reads.get();
    let _ = unctrl.request(
        mk(11),
        ChangeReason::ItemPress,
        Some(ChangeSource::Keyboard),
        None,
        clock.now(),
        |_, _| {},
    );
    assert!(drop_reads.get() > before);
    *owner.borrow_mut() = None;
}

#[test]
fn controlled_value_clone_panic_and_replaced_pending_drop_stay_consistent() {
    #[derive(Debug)]
    struct FallibleVal {
        id: u32,
        panic_on_clone: Rc<Cell<bool>>,
        owner: Rc<RefCell<Option<ControlledValue<FallibleVal>>>>,
        reenter_dispose_on_drop: Rc<Cell<bool>>,
    }

    impl PartialEq for FallibleVal {
        fn eq(&self, other: &Self) -> bool {
            self.id == other.id
        }
    }

    impl Clone for FallibleVal {
        fn clone(&self) -> Self {
            if self.panic_on_clone.get() {
                panic!("boom in T::clone");
            }
            Self {
                id: self.id,
                panic_on_clone: Rc::clone(&self.panic_on_clone),
                owner: Rc::clone(&self.owner),
                reenter_dispose_on_drop: Rc::clone(&self.reenter_dispose_on_drop),
            }
        }
    }

    impl Drop for FallibleVal {
        fn drop(&mut self) {
            if self.reenter_dispose_on_drop.replace(false)
                && let Some(cv) = self.owner.borrow().as_ref()
            {
                cv.dispose();
            }
        }
    }

    let clock = FakeClock::new();
    let panic_on_clone = Rc::new(Cell::new(false));
    let owner: Rc<RefCell<Option<ControlledValue<FallibleVal>>>> = Rc::new(RefCell::new(None));
    let reenter_dispose = Rc::new(Cell::new(false));
    let mk = |id: u32| FallibleVal {
        id,
        panic_on_clone: Rc::clone(&panic_on_clone),
        owner: Rc::clone(&owner),
        reenter_dispose_on_drop: Rc::clone(&reenter_dispose),
    };

    // 1. `request` 使用 `Rc<T>` 不调用用户 `T::clone`；`value()` 在借用外调用 `T::clone`，
    //    即使发生 panic 也不会破坏 `ControlledValue` 状态。
    let cv = ControlledValue::controlled("Input", "value", mk(1));
    *owner.borrow_mut() = Some(cv.clone());
    panic_on_clone.set(true);
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = cv.value();
    }));
    assert!(panicked.is_err());
    panic_on_clone.set(false);
    assert!(!cv.has_pending_writeback());

    let callback_ran = Rc::new(Cell::new(false));
    let outcome = cv.request(
        mk(2),
        ChangeReason::InputChange,
        Some(ChangeSource::Keyboard),
        None,
        clock.now(),
        {
            let ran = Rc::clone(&callback_ran);
            move |_, _| ran.set(true)
        },
    );
    assert!(callback_ran.get());
    assert_eq!(
        outcome,
        ControlledOutcome::Requested {
            source: ChangeSource::Keyboard,
        }
    );

    // 2. 第二次请求替换旧 `pending` 时，旧 `pending` 延后到外层请求完成后才析构，
    //    不会在 `on_change` 之前重入 `dispose()` 干扰本轮回调。
    reenter_dispose.set(true);
    let second_ran = Rc::new(Cell::new(false));
    let _ = cv.request(
        mk(3),
        ChangeReason::InputChange,
        Some(ChangeSource::Keyboard),
        None,
        clock.now(),
        {
            let ran = Rc::clone(&second_ran);
            move |_, _| ran.set(true)
        },
    );
    assert!(second_ran.get());
    *owner.borrow_mut() = None;

    // 3. 用户 `PartialEq` 与 `Clone` 在 `request`/`sync`/`poll_writeback`/`value`/`with_value`
    //    期间重入读取或修改 `ControlledValue`（`mode`/`dispose`/`has_pending_writeback`）均不得触发借用冲突。
    #[derive(Debug)]
    struct ReentrantEqClone {
        id: u32,
        owner: Rc<RefCell<Option<ControlledValue<ReentrantEqClone>>>>,
        eq_calls: Rc<Cell<usize>>,
        clone_calls: Rc<Cell<usize>>,
    }
    impl PartialEq for ReentrantEqClone {
        fn eq(&self, other: &Self) -> bool {
            if let Some(cv) = self.owner.borrow().as_ref() {
                let _ = cv.mode();
                let _ = cv.has_pending_writeback();
                self.eq_calls.set(self.eq_calls.get() + 1);
            }
            self.id == other.id
        }
    }
    impl Clone for ReentrantEqClone {
        fn clone(&self) -> Self {
            if let Some(cv) = self.owner.borrow().as_ref() {
                let _ = cv.mode();
                self.clone_calls.set(self.clone_calls.get() + 1);
            }
            Self {
                id: self.id,
                owner: Rc::clone(&self.owner),
                eq_calls: Rc::clone(&self.eq_calls),
                clone_calls: Rc::clone(&self.clone_calls),
            }
        }
    }

    let r_owner: Rc<RefCell<Option<ControlledValue<ReentrantEqClone>>>> =
        Rc::new(RefCell::new(None));
    let eq_calls = Rc::new(Cell::new(0usize));
    let clone_calls = Rc::new(Cell::new(0usize));
    let mk_re = |id: u32| ReentrantEqClone {
        id,
        owner: Rc::clone(&r_owner),
        eq_calls: Rc::clone(&eq_calls),
        clone_calls: Rc::clone(&clone_calls),
    };
    let rcv = ControlledValue::controlled("Select", "value", mk_re(10));
    *r_owner.borrow_mut() = Some(rcv.clone());

    assert_eq!(rcv.value().id, 10);
    assert!(clone_calls.get() >= 1);
    assert_eq!(
        rcv.request(
            mk_re(20),
            ChangeReason::ItemPress,
            Some(ChangeSource::Mouse),
            None,
            clock.now(),
            |_, _| {}
        ),
        ControlledOutcome::Requested {
            source: ChangeSource::Mouse,
        }
    );
    clock.advance(DEFAULT_WRITEBACK_GRACE * 2);
    assert!(rcv.poll_writeback(clock.now()).is_some());
    assert!(rcv.sync(mk_re(20)).changed);
    assert_eq!(
        rcv.with_value(|v| {
            let _ = rcv.mode();
            v.id
        }),
        20
    );
    assert!(eq_calls.get() >= 4);
    *r_owner.borrow_mut() = None;

    // 4. `poll_writeback` / `check_writeback_now` 在借用外比较 `PartialEq` 时，
    //    若重入调用了 `sync(expected)` 或发起了新 `request()`，不得再写入过期的 `MissingWriteback` 诊断。
    #[derive(Debug)]
    struct ConvergeInEq {
        id: u32,
        owner: Rc<RefCell<Option<ControlledValue<ConvergeInEq>>>>,
        sync_to: Rc<Cell<Option<u32>>>,
        request_new: Rc<Cell<Option<u32>>>,
    }
    impl PartialEq for ConvergeInEq {
        fn eq(&self, other: &Self) -> bool {
            if let Some(cv) = self.owner.borrow().as_ref() {
                if let Some(target) = self.sync_to.take() {
                    let _ = cv.sync(ConvergeInEq {
                        id: target,
                        owner: Rc::clone(&self.owner),
                        sync_to: Rc::clone(&self.sync_to),
                        request_new: Rc::clone(&self.request_new),
                    });
                }
                if let Some(next_id) = self.request_new.take() {
                    let _ = cv.request(
                        ConvergeInEq {
                            id: next_id,
                            owner: Rc::clone(&self.owner),
                            sync_to: Rc::clone(&self.sync_to),
                            request_new: Rc::clone(&self.request_new),
                        },
                        ChangeReason::ItemPress,
                        Some(ChangeSource::Mouse),
                        None,
                        Duration::from_secs(10),
                        |_, _| {},
                    );
                }
            }
            self.id == other.id
        }
    }
    impl Clone for ConvergeInEq {
        fn clone(&self) -> Self {
            Self {
                id: self.id,
                owner: Rc::clone(&self.owner),
                sync_to: Rc::clone(&self.sync_to),
                request_new: Rc::clone(&self.request_new),
            }
        }
    }

    let c_owner: Rc<RefCell<Option<ControlledValue<ConvergeInEq>>>> = Rc::new(RefCell::new(None));
    let sync_to = Rc::new(Cell::new(None));
    let request_new = Rc::new(Cell::new(None));
    let mk_conv = |id: u32| ConvergeInEq {
        id,
        owner: Rc::clone(&c_owner),
        sync_to: Rc::clone(&sync_to),
        request_new: Rc::clone(&request_new),
    };
    let ccv = ControlledValue::controlled("Select", "value", mk_conv(1));
    *c_owner.borrow_mut() = Some(ccv.clone());

    let _ = ccv.request(
        mk_conv(2),
        ChangeReason::ItemPress,
        Some(ChangeSource::Mouse),
        None,
        clock.now(),
        |_, _| {},
    );
    clock.advance(DEFAULT_WRITEBACK_GRACE * 2);
    sync_to.set(Some(2));
    assert!(
        ccv.poll_writeback(clock.now()).is_none(),
        "re-entrant sync(expected) during poll_writeback PartialEq must suppress stale MissingWriteback"
    );
    assert!(ccv.take_diagnostics().is_empty());

    let _ = ccv.request(
        mk_conv(3),
        ChangeReason::ItemPress,
        Some(ChangeSource::Mouse),
        None,
        clock.now(),
        |_, _| {},
    );
    request_new.set(Some(4));
    assert!(
        ccv.check_writeback_now().is_none(),
        "re-entrant newer request during check_writeback_now PartialEq must suppress stale MissingWriteback"
    );
    assert!(ccv.take_diagnostics().is_empty());
    *c_owner.borrow_mut() = None;
}
