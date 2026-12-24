use crate::FakeClock;
use crate::runtime::*;

fn pending_mounts(state: &State) -> Vec<MountError> {
    state
        .turn
        .pending_errors
        .iter()
        .map(|pending| match &pending.result {
            PendingResult::Mount(error) => error.clone(),
            PendingResult::HandlerFailed(error) => {
                panic!("unexpected handler failure: {error:?}")
            }
            PendingResult::HandlerPanicked(panic) => {
                panic!("unexpected handler panic: {panic:?}")
            }
        })
        .collect()
}

/// `take_flush_faults` 的入口错误按 **StructureWriteRejected → Context →
/// Write → Creation** 选择；其余三类都已取走，并按同一优先级暂存到
/// 本轮记录。
///
/// 公开 API 的受门写入发生在结构 staging 作用域内，由 factory 检查点
/// 消费或经 turn 收尾报告；值阶段能运行的用户代码（memo compute）处于
/// `Phase::Memo`，字段 accessor 又无法回调 runtime，因此 turn 级
/// `structure_write` 没有稳定的公开入口场景。这里直接种入 State，固定
/// flush 起点的阶梯行为与“取走后不阻塞下一轮”。
#[test]
fn structure_write_wins_and_the_rest_are_deferred_in_order() {
    let mut app = Runtime::with_clock(FakeClock::new());
    {
        let mut state = app.state.borrow_mut();
        state.structure_write = Some("Signal::set");
        state.fault = Some(crate::context::ContextFault {
            operation: "Signal::set",
            phase: Phase::Memo,
        });
        state.write_error = Some(WriteError::Context {
            operation: "Transaction::finish",
            phase: Phase::Memo,
        });
        state.creation_error = Some(CreationError::NoOwner { phase: Phase::Memo });
    }
    let error = app
        .take_flush_faults()
        .expect_err("the structure write is the entry error");
    assert_eq!(
        error,
        MountError::StructureWriteRejected {
            operation: "Signal::set"
        }
    );
    {
        let state = app.state.borrow();
        assert!(state.structure_write.is_none(), "the entry error is taken");
        assert!(state.fault.is_none(), "the context fault is consumed");
        assert!(state.write_error.is_none(), "the write error is consumed");
        assert!(
            state.creation_error.is_none(),
            "the creation rejection is consumed"
        );
        assert_eq!(
            pending_mounts(&state),
            [
                MountError::Context {
                    operation: "Signal::set",
                    phase: Phase::Memo,
                },
                MountError::Write(WriteError::Context {
                    operation: "Transaction::finish",
                    phase: Phase::Memo,
                }),
                MountError::Creation(CreationError::NoOwner { phase: Phase::Memo }),
            ],
            "the deferred errors keep the documented Context -> Write -> Creation order"
        );
        assert!(
            state
                .turn
                .pending_errors
                .iter()
                .all(|pending| pending.epoch == 0),
            "a flush outside a turn defers with epoch 0"
        );
    }
    // 取走的四类错误都不再阻塞下一次 flush。
    assert!(
        app.take_flush_faults().is_ok(),
        "the taken channels do not leak into the next flush"
    );
}

#[test]
fn selector_acyclic_diamond_converges_without_spurious_graph_cycle() {
    use crate::{bitset_selector, key_selector, memo, signal};
    use zenui_view::{MountPlan, child, element, on_click, semantic_label};

    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| {
        let s = signal(0u32);
        let m_src = memo(move || Some(s.get()));
        let sel = key_selector(m_src);
        let hit = sel.watch(1);
        // 合法无环菱形：同时依赖源信号 `s` 与经过选择器的 `hit` 信号，并级联第二个选择器。
        let derived = memo(move || format!("{}:{}", s.get(), hit.get()));
        let chained_src = memo(move || Some(derived.get()));
        let chained_sel = key_selector(chained_src);
        let chained_hit = chained_sel.watch(String::from("1:true"));
        let chained_label = memo(move || {
            if chained_hit.get() {
                "converged".to_owned()
            } else {
                "pending".to_owned()
            }
        });
        let bits_src = memo(move || vec![if s.get() == 1 { 1u64 } else { 0u64 }]);
        let bits = bitset_selector(bits_src, 1, |w| w.as_slice());
        let bit0 = bits.signal(0);
        let combined = memo(move || format!("{}|{}", derived.get(), bit0.get()));
        Ok(MountPlan::new(vec![element(
            "view",
            vec![],
            vec![
                element(
                    "button",
                    vec![semantic_label("bump"), on_click(move |_| s.set(1))],
                    vec![],
                ),
                element(
                    "text",
                    vec![semantic_label("derived")],
                    vec![child(combined)],
                ),
                element(
                    "text",
                    vec![semantic_label("chained")],
                    vec![child(chained_label)],
                ),
            ],
        )]))
    })
    .expect("mount");

    let report = app.click_label("bump").expect("bump click");
    assert!(
        report.errors().is_empty(),
        "acyclic diamond through selectors must not report GraphCycle: {:?}",
        report.errors()
    );
    let snap = app.presentation().expect("snapshot");
    let derived_text = snap
        .find_label("derived")
        .expect("derived")
        .children()
        .filter_map(|c| c.as_text())
        .collect::<String>();
    assert_eq!(derived_text, "1:true|true");
    let chained_text = snap
        .find_label("chained")
        .expect("chained")
        .children()
        .filter_map(|c| c.as_text())
        .collect::<String>();
    assert_eq!(chained_text, "converged");
}

#[test]
fn dirty_memos_does_not_accumulate_duplicates_on_repeated_panic_retry() {
    use crate::{memo, signal};
    use zenui_view::{MountPlan, child, element, on_click, semantic_label};

    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| {
        let count = signal(0u32);
        let panicking = memo(move || {
            let v = count.get();
            assert!(v == 0, "boom {v}");
            v.to_string()
        });
        Ok(MountPlan::new(vec![element(
            "view",
            vec![],
            vec![
                element(
                    "button",
                    vec![
                        semantic_label("step"),
                        on_click(move |_| count.set(count.get() + 1)),
                    ],
                    vec![],
                ),
                element(
                    "text",
                    vec![semantic_label("out")],
                    vec![child(panicking)],
                ),
            ],
        )]))
    })
    .expect("mount");

    for _ in 0..8 {
        let _ = app.click_label("step");
    }
    let state = app.state.borrow();
    let unique: std::collections::HashSet<u32> = state.dirty_memos.iter().copied().collect();
    assert_eq!(
        state.dirty_memos.len(),
        unique.len(),
        "dirty_memos must never contain duplicate memo IDs: {:?}",
        state.dirty_memos
    );
}

#[test]
fn key_selector_watch_rejects_cross_runtime_access() {
    use crate::{key_selector, memo, signal};
    use std::cell::RefCell;
    use std::rc::Rc;
    use zenui_view::{MountPlan, element};

    let mut app_a = Runtime::with_clock(FakeClock::new());
    let exported = Rc::new(RefCell::new(None));
    let exported_a = Rc::clone(&exported);
    app_a
        .mount(move || {
            let s = signal(Some(1u32));
            let m = memo(move || s.get());
            *exported_a.borrow_mut() = Some(key_selector(m));
            Ok(MountPlan::new(vec![element("view", vec![], vec![])]))
        })
        .expect("mount a");

    let mut app_b = Runtime::with_clock(FakeClock::new());
    let exported_b = Rc::clone(&exported);
    let err = app_b
        .mount(move || {
            let sel = exported_b.borrow().clone().expect("selector from rt a");
            let _ = sel.watch(1u32);
            Ok(MountPlan::new(vec![element("view", vec![], vec![])]))
        })
        .expect_err("watching a selector from another Runtime must fail");
    match err {
        MountError::Panic(info) => {
            assert!(
                info.message()
                    .contains("a handle from another ZenUI Runtime must not access this one"),
                "unexpected panic message: {}",
                info.message()
            );
        }
        other => panic!("expected MountError::Panic for cross-runtime watch, got {other:?}"),
    }
}
