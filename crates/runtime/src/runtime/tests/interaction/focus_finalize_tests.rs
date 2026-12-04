#![allow(unused_braces)]

use crate::prelude::*;
use crate::runtime::*;

#[component]
fn PressFinalizeProbe() -> MountResult<MountPlan> {
    view! {
        <view>
            <button aria:label="first">"First"</button>
            <button aria:label="second">"Second"</button>
        </view>
    }
}

/// 成功的按压移动焦点时收尾恰好一次：`move_focus` 自己发布焦点移动，
/// `finish_focus_turn` 在 caret 决策之后再做一次收尾。多一次收尾会让
/// `refresh_round` 多推进一轮（重复的整树刷新）。
#[test]
fn a_successful_focus_press_finalizes_the_turn_once() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <PressFinalizeProbe /> })
        .expect("mount the press probe");
    app.focus("first").expect("focus the first button");
    let second = app
        .presentation()
        .expect("snapshot")
        .find_label("second")
        .expect("second")
        .id();
    let rounds = app.state.borrow().refresh_round;

    let report = app
        .dispatch_intent(Intent::press(second, None))
        .expect("press the second button");
    assert!(report.is_ok());
    assert!(report.changed(), "the focus move published a change");
    assert_eq!(
        app.state.borrow().refresh_round - rounds,
        2,
        "one flush publishes the focus move, one publishes the turn's single finalize"
    );
}

/// `Refreshed` 跳过了 `finish_command_without_ui`；刷新期间写进 `State`
/// 的 fault/write 与暂存的创建拒绝都必须并入本 turn，而不是留给下一次
/// 无关 turn。公开路径（结构阶段创建、值阶段第一次计算的 memo 加同树的
/// 失败 factory）由 `tests/focus.rs` 的
/// `a_refreshed_focus_turn_folds_a_lazy_memos_residual_channels` 固定，
/// 这里直接种入三个通道，固定折叠顺序与“不泄漏到下一轮”。
#[test]
fn a_refreshed_focus_turn_folds_every_residual_channel() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <PressFinalizeProbe /> })
        .expect("mount the press probe");
    let _turn = app.begin_direct_turn().expect("begin the turn");
    let state = app.state.clone();
    let mut report = TurnReport::default();
    let revision = app.tree_revision(TreeSlot::Root);
    crate::context::install(&state, || {
        let baseline = app.focus_baseline(TreeSlot::Root, None);
        {
            let mut state = app.state.borrow_mut();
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
        app.finish_focus_turn(
            &mut report,
            Err(FocusFlushError::Refreshed(MountError::FactoryFailed(
                Box::new(MountError::Component("boom")),
            ))),
            baseline,
        );
    });
    assert_eq!(
        app.tree_revision(TreeSlot::Root),
        revision,
        "a failed refresh without a commit publishes nothing"
    );
    assert_eq!(
        report.errors(),
        [
            TurnError::FactoryFailed(MountError::Component("boom")),
            TurnError::Reactive(ReactiveError::Context {
                operation: "Signal::set",
                phase: Phase::Memo,
            }),
            TurnError::Reactive(ReactiveError::Write(WriteError::Context {
                operation: "Transaction::finish",
                phase: Phase::Memo,
            })),
            TurnError::Creation(CreationError::NoOwner { phase: Phase::Memo }),
        ],
        "the residuals are folded after the flush's primary error in Context -> Write -> Creation order"
    );
    {
        let state = app.state.borrow();
        assert!(state.fault.is_none(), "the folded fault does not leak");
        assert!(
            state.write_error.is_none(),
            "the folded write does not leak"
        );
        assert!(
            state.creation_error.is_none(),
            "the folded creation does not leak"
        );
    }
}
