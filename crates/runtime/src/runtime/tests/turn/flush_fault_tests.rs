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
