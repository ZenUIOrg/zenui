#![allow(unused_braces)]

use crate::prelude::*;
use crate::runtime::*;

/// 关闭 panic 报告的处理器 typed 旁路。公开处理器可以通过 `Signal::with`
/// 写这两类通道（`tests/close_confirmation.rs` 的
/// `a_panicking_close_handler_reports_handler_channels_and_budget` 固定
/// 该路径）；这里的内部探针直接种入三个通道，用来固定 `owned=true`
/// 的预取顺序与 `owned=false`（关闭入口在既有 turn 内）的折叠路径。
fn declare_channel_windows(app: &mut Runtime, state: Rc<RefCell<State>>) {
    app.declare_windows(move |catalog| {
        catalog.window(
            WindowSpec::new("main")
                .primary()
                .close_policy(ClosePolicy::Confirm),
            move |window| {
                let state = state.clone();
                window
                    .on_close(move |_| {
                        {
                            let mut state = state.borrow_mut();
                            state.creation_error = Some(CreationError::NoOwner {
                                phase: Phase::Event,
                            });
                            state.fault = Some(ContextFault {
                                operation: "Signal::set",
                                phase: Phase::Event,
                            });
                            state.write_error = Some(WriteError::Context {
                                operation: "Transaction::finish",
                                phase: Phase::Event,
                            });
                        }
                        panic!("close channel boom");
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
}

/// 关闭入口拥有独立 turn 时，panic 分支在 `begin_turn` 之前取走处理器
/// 的 Creation/Context/Write，并按同一优先级进入报告。
#[test]
fn a_panicking_close_handler_reports_pre_taken_channels_in_order() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let state = app.state.clone();
    declare_channel_windows(&mut app, state);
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
            TurnError::HandlerPanicked(PanicInfo::new("close channel boom")),
            TurnError::Creation(CreationError::NoOwner {
                phase: Phase::Event
            }),
            TurnError::Reactive(ReactiveError::Context {
                operation: "Signal::set",
                phase: Phase::Event,
            }),
            TurnError::Reactive(ReactiveError::Write(WriteError::Context {
                operation: "Transaction::finish",
                phase: Phase::Event,
            })),
        ],
        "handler-time typed channels keep the creation → Context → Write order"
    );
    assert!(
        !report.changed(),
        "typed channels alone are not presentation evidence"
    );
    assert!(
        app.window_alive(main),
        "the aborted epoch keeps the window open"
    );
}

thread_local! {
    /// 种入残留通道的工厂状态；测试串行运行。
    static RESIDUAL_SEED: RefCell<Option<Rc<RefCell<State>>>> = const { RefCell::new(None) };
}

/// 失败分支工厂直接种入 fault/write 旁路：`refresh_tree_once` 的失败
/// 路径把它们写回 `State`，形成关闭收尾的残留通道。工厂体（而非组件
/// setup）不会被结构挂载提前取走 fault，因此两个通道都会留到失败树
/// 刷新之后。公开 factory 不能直接写 `State`，这是内部探针。
#[component]
fn CloseResidualSeedHost(seed: Signal<bool>) -> MountResult<MountPlan> {
    let then = zenui_view::ChildrenFactory::from(|| {
        let state = RESIDUAL_SEED
            .with(|slot| slot.borrow().clone())
            .expect("the residual seeder is installed");
        {
            let mut state = state.borrow_mut();
            state.fault = Some(ContextFault {
                operation: "Signal::set",
                phase: Phase::Memo,
            });
            state.write_error = Some(WriteError::Context {
                operation: "Transaction::finish",
                phase: Phase::Memo,
            });
        }
        Err(MountError::Component("seed boom"))
    });
    Ok(zenui_view::MountPlan::new(vec![zenui_view::show(
        seed, then, None,
    )]))
}

#[component]
fn CloseMainBoom() -> MountResult<MountPlan> {
    Err(MountError::Component("main boom"))
}

/// 残留在同一关闭报告里的位置固定：首个 flush 失败之后、drain 组
/// （多树其余失败）之前。失败树的次级 typed 失败由 `refresh_tree_once`
/// 按树序暂存为 pending 记录，而 `drain_turn_state_for_epoch`
/// 先于 `extra_flush_errors` 报告 pending；种入残留的失败树因此可以是
/// 任意一棵，不再依赖“最后一棵树”的旧写回顺序。把折叠移到
/// `drain_turn_state_for_epoch` 之后，精确向量就会变成
/// [panic, first, extra, Context, Write]。
#[test]
fn close_panic_residual_channels_precede_the_drain_group() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let state = app.state.clone();
    let (main_broken, seed) = app
        .setup(|| (signal(false), signal(false)))
        .expect("setup the failing branches");
    app.declare_windows(move |catalog| {
        catalog.window(
            WindowSpec::new("main")
                .primary()
                .close_policy(ClosePolicy::Confirm),
            move |window| {
                window
                    .on_close(move |_| {
                        main_broken.set(true);
                        seed.set(true);
                        panic!("close residual order boom");
                    })
                    .expect("register the close handler");
                let when = memo(move || main_broken.get());
                view! {
                    <view>
                        <Show when={when}><CloseMainBoom /></Show>
                    </view>
                }
            },
        )?;
        catalog.window(WindowSpec::new("other"), move |_| {
            view! {
                <view>
                    <CloseResidualSeedHost seed={seed} />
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
    RESIDUAL_SEED.with(|slot| *slot.borrow_mut() = Some(state));

    let error = app
        .request_close(main)
        .expect_err("the close handler panics");
    let WindowError::Close(CloseError::HandlerPanicked { report, .. }) = &error else {
        panic!("unexpected close error: {error:?}");
    };
    assert_eq!(
        report.errors(),
        [
            TurnError::HandlerPanicked(PanicInfo::new("close residual order boom")),
            TurnError::FactoryFailed(MountError::Component("main boom")),
            TurnError::Reactive(ReactiveError::Context {
                operation: "Signal::set",
                phase: Phase::Memo,
            }),
            TurnError::Reactive(ReactiveError::Write(WriteError::Context {
                operation: "Transaction::finish",
                phase: Phase::Memo,
            })),
            TurnError::FactoryFailed(MountError::Component("seed boom")),
        ],
        "residual Context/Write sit between the first flush error and the drain group"
    );
}

/// 关闭入口运行在既有 turn 内时 panic 分支不预取；收尾的入口错误只
/// 取走 Context，残留 Write 必须由 `report_residual_flush_errors` 折叠
/// 进关闭报告，而不是留给下一次无关刷新或外层 turn。
///
/// 该模式下处理器创建拒绝由 `finish_command_without_ui` 暂存给外层
/// turn，处理器预算也不进入关闭报告；文档只对公开入口（`owned=true`）
/// 承诺完整的预取顺序。
#[test]
fn a_close_panic_inside_an_outer_turn_folds_the_residual_write() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let state = app.state.clone();
    declare_channel_windows(&mut app, state);
    let main = app.show("main").expect("show the primary window");
    // 模拟处理器内发起关闭：外层 turn 仍活动，关闭入口没有独立报告。
    app.state.borrow_mut().begin_turn();

    let error = app
        .request_close(main)
        .expect_err("the close handler panics");
    let WindowError::Close(CloseError::HandlerPanicked { report, .. }) = &error else {
        panic!("unexpected close error: {error:?}");
    };
    assert_eq!(
        report.errors(),
        [
            TurnError::HandlerPanicked(PanicInfo::new("close channel boom")),
            TurnError::Reactive(ReactiveError::Context {
                operation: "Signal::set",
                phase: Phase::Event,
            }),
            TurnError::Reactive(ReactiveError::Write(WriteError::Context {
                operation: "Transaction::finish",
                phase: Phase::Event,
            })),
        ],
        "the first flush error is followed by the residual write channel"
    );
}
