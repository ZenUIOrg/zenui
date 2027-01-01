use std::cell::RefCell;
use std::rc::Rc;

use crate::runtime::State;
use crate::store::WriteError;

/// 运行时阶段定义位于 `zenui-view`；这里只保持 `crate::context::Phase` 路径。
pub use zenui_view::Phase;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct ContextFault {
    pub operation: &'static str,
    pub phase: Phase,
}

thread_local! {
    static CURRENT: RefCell<Vec<Rc<RefCell<State>>>> = const { RefCell::new(Vec::new()) };
}

/// 通用行 Store 的模型写入门：结构 staging、刷新期绑定、只读作用域、cleanup 与
/// `Phase::Memo`/`Phase::Idle` 均在提交前拒绝写入。
///
/// - 结构 staging（`Show`/`For` factory、分支预刷新及其中嵌套组件 setup）与刷新期
///   `Phase::Binding` 与 `Signal::set` 共用 [`State::note_rejected_write`]，由
///   `StructureWriteRejected` 表达；
/// - 只读作用域（`Signal::with`/`Memo::with`）、cleanup（`disposing > 0`）与
///   `Phase::Memo`/`Phase::Idle` 记录首条 typed [`WriteError::Context`] 到 turn/setup
///   边界，确保即使调用方忽略返回 `Result` 也不会静默跳过契约检查；
/// - 未安装 runtime、事件/交付阶段（`Phase::Event`/`Delivery`）以及顶层非 staging、
///   非只读、非 cleanup 的 `Phase::Setup`（例如挂载初始数据填充与 `DataGrid` 初始排序）
///   允许提交。
fn model_write_gate() -> zenui_core::model::WriteGate {
    Rc::new(|operation| {
        let state = CURRENT.with(|current| current.borrow().last().cloned());
        let Some(state) = state else {
            return false;
        };
        let Ok(mut state) = state.try_borrow_mut() else {
            return true;
        };
        if state.note_rejected_write(operation) {
            return true;
        }
        if state.read_only > 0
            || state.disposing > 0
            || !matches!(state.phase, Phase::Event | Phase::Delivery | Phase::Setup)
        {
            let phase = state.phase;
            state
                .write_error
                .get_or_insert(WriteError::Context { operation, phase });
            return true;
        }
        false
    })
}

struct InstallGuard {
    _sample: Option<crate::clock::ClockSample>,
    _gate: Option<zenui_core::model::WriteGateGuard>,
}

impl Drop for InstallGuard {
    #[inline(never)]
    fn drop(&mut self) {
        // 先弹出 CURRENT（与原内联 Guard 析构序严格一致），随后字段按声明序自动释放 `_sample` 再 `_gate`。
        CURRENT.with(|current| {
            current.borrow_mut().pop();
        });
    }
}

#[inline(never)]
fn enter_install(state: &Rc<RefCell<State>>) -> InstallGuard {
    let outermost = CURRENT.with(|current| current.borrow().is_empty());
    let gate = outermost.then(|| zenui_core::model::install_write_gate(model_write_gate()));
    CURRENT.with(|current| current.borrow_mut().push(Rc::clone(state)));
    // 最外层入口采样一次时钟，作为该 runtime 在整个 turn 内的固定读数；
    // 嵌套 install 继承已有读数，退出（包括 unwind）时清除。
    let sample = crate::clock::sample_installed(state);
    InstallGuard {
        _sample: sample,
        _gate: gate,
    }
}

pub(crate) fn install<R>(state: &Rc<RefCell<State>>, f: impl FnOnce() -> R) -> R {
    let guard = enter_install(state);
    let result = f();
    drop(guard);
    result
}

pub(crate) fn installed_runtime() -> Option<u32> {
    let state = CURRENT.with(|current| current.borrow().last().cloned());
    state.and_then(|state| state.try_borrow().ok().map(|state| state.id))
}

/// 当前安装的 runtime 状态；只用于在构造期安装不借用 State 的回调。
pub(crate) fn current_state() -> Option<Rc<RefCell<State>>> {
    CURRENT.with(|current| current.borrow().last().cloned())
}

/// 零 `Rc::clone` 借用当前已安装的 runtime 状态指针；仅限绝不重入 `install()` 的短路径使用。
#[inline]
pub(crate) fn with_current_state_rc<R>(f: impl FnOnce(&Rc<RefCell<State>>) -> R) -> R {
    CURRENT.with(|current| {
        let stack = current.borrow();
        let state = stack
            .last()
            .expect("state access requires an installed ZenUI runtime");
        f(state)
    })
}

#[inline(never)]
fn enter_state() -> Rc<RefCell<State>> {
    CURRENT
        .with(|current| current.borrow().last().cloned())
        .expect("state access requires an installed ZenUI runtime")
}

#[inline(never)]
fn check_state_runtime(state: &State, runtime: u32) {
    assert_eq!(
        state.id, runtime,
        "a handle from another ZenUI Runtime must not access this one"
    );
}

#[inline(never)]
fn finish_state_access(state: &Rc<RefCell<State>>, borrowed: std::cell::RefMut<'_, State>) {
    let needs_drain = borrowed.reactive.stack.is_empty()
        && (!borrowed.pending_disposals.is_empty() || !borrowed.pending_value_drops.is_empty());
    drop(borrowed);
    // owner 释放把用户 cleanup 推迟到这里：借用已释放，回调可以再进 runtime。
    if needs_drain {
        crate::runtime::drain_disposals(state);
    }
}

pub(crate) fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let state = enter_state();
    let mut borrowed = state.borrow_mut();
    let result = f(&mut borrowed);
    finish_state_access(&state, borrowed);
    result
}

pub(crate) fn with_state_of<R>(runtime: u32, f: impl FnOnce(&mut State) -> R) -> R {
    let state = enter_state();
    let mut borrowed = state.borrow_mut();
    check_state_runtime(&borrowed, runtime);
    let result = f(&mut borrowed);
    finish_state_access(&state, borrowed);
    result
}

pub(crate) fn release_read_only(runtime: u32) {
    let state = CURRENT.with(|current| current.borrow().last().cloned());
    if let Some(state) = state {
        let mut state = state.borrow_mut();
        if state.id == runtime {
            state.read_only = state.read_only.saturating_sub(1);
        }
    }
}
