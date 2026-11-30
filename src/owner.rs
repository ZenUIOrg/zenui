//! Owner 身份与显式创建路径。
//!
//! Signal/Memo 的隐式构造（[`mod@crate::signal`]、[`crate::memo`]）只在挂载期
//! 允许；事件处理器、memo 计算与 owner cleanup 里需要资源时必须显式给出
//! [`Owner`]，走 [`signal_in`]/[`memo_in`] 或 [`MountCx`]。失败返回
//! [`CreationError`]，而不是 assert panic。

use std::fmt;
use std::marker::PhantomData;

use crate::context::Phase;
use crate::signal::{Memo, ReactiveValue, Signal, memo_in, signal_in};

/// Signal/Memo 创建被拒绝的 typed 原因。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CreationError {
    /// 当前线程没有安装 ZenUI runtime；显式 owner 的创建入口返回它，
    /// 隐式入口在同样情形下仍是调用契约 panic。
    NoRuntime,
    /// 隐式创建需要当前 owner；事件处理器与 `menu_state` 回调没有当前
    /// owner。任务交付把任务 owner 设为当前 owner，因此走
    /// [`CreationError::ForbiddenPhase`] 而不是本变体。memo 计算按发生位置
    /// 区分：flush 期间的计算没有 owner，返回本变体；挂载作用域内（例如
    /// 结构 factory 读取 memo）的计算仍有 owner，返回 `ForbiddenPhase`。
    NoOwner { phase: Phase },
    /// 当前 owner 存在，但该阶段不允许隐式创建：memo 计算（挂载作用域内
    /// 仍有当前 owner，例如结构 factory 读取 memo）与任务交付（任务 owner
    /// 被设为当前 owner）。事件处理器没有当前 owner，走
    /// [`CreationError::NoOwner`] 而不是本变体。需要资源时用
    /// [`signal_in`]/[`memo_in`] 显式给出 owner。
    ForbiddenPhase { phase: Phase },
    /// owner cleanup 正在运行；创建被拒绝（写入另按 Context 错误上报）。
    Cleanup,
    /// 显式 `Owner` 属于另一个 runtime。
    WrongRuntime,
    /// 显式 `Owner` 已释放；旧 owner 身份不能把资源挂到新 owner 上。
    StaleOwner,
}

impl fmt::Display for CreationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoRuntime => {
                f.write_str("Signal/Memo creation requires an installed ZenUI runtime")
            }
            Self::NoOwner { phase } => {
                write!(
                    f,
                    "Signal/Memo creation requires an owner (phase {phase:?})"
                )
            }
            Self::ForbiddenPhase { phase } => write!(
                f,
                "Signal/Memo creation is not allowed during {phase:?}; use signal_in/memo_in with an explicit Owner"
            ),
            Self::Cleanup => {
                f.write_str("Signal/Memo creation is not allowed during owner cleanup")
            }
            Self::WrongRuntime => f.write_str("the owner belongs to another ZenUI Runtime"),
            Self::StaleOwner => f.write_str("the owner has already been released"),
        }
    }
}

impl std::error::Error for CreationError {}

/// owner arena 的公开身份：runtime + slot。
///
/// 身份**不携带 generation**：owner 槽位由运行时单调分配（`next_owner`
/// 只递增，已释放的槽位不复用），所以 slot 在 Runtime 生命周期内唯一。
/// 存活校验是 `owners[slot]` 存在且未 disposed：释放后同一 `Owner` 读到
/// [`CreationError::StaleOwner`]，不会命中之后创建的 owner。若以后启用
/// owner 槽位回收，必须同时给本类型加 generation（并保留存活校验），
/// 否则旧身份会命中新 owner。句柄不携带值或生命周期，可以存进处理器
/// 闭包，在之后的事件或交付里显式创建资源。
///
/// owner 0 是随 Runtime 存活的[应用 owner](crate::Runtime::app_owner)：窗口
/// 关闭不会释放它；[`crate::Runtime::quit`] 结束会话时释放它，并恰好运行
/// 一次登记在它上面的 cleanup。
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Owner {
    runtime: u32,
    slot: u32,
    _not_send: PhantomData<*const ()>,
}

impl Owner {
    pub(crate) const fn new(runtime: u32, slot: u32) -> Self {
        Self {
            runtime,
            slot,
            _not_send: PhantomData,
        }
    }

    /// 所属 runtime 的身份；与 [`crate::NodeId::runtime_id`] 同源。
    pub const fn runtime_id(self) -> u32 {
        self.runtime
    }

    pub(crate) const fn slot(self) -> u32 {
        self.slot
    }
}

impl fmt::Debug for Owner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Owner")
            .field("runtime", &self.runtime)
            .field("slot", &self.slot)
            .finish()
    }
}

/// 当前挂载的 owner 作用域；用来把显式创建能力交给嵌套 helper。
///
/// 由 [`mount_cx`] 或 [`crate::Runtime::mount_cx`] 在组件 setup、窗口 factory
/// 与结构 factory 期间（`Phase::Setup`/`Phase::Binding`）取得；其他阶段返回
/// [`CreationError::ForbiddenPhase`]，cleanup 期间返回
/// [`CreationError::Cleanup`]。它只携带 [`Owner`]；生命周期参数把
/// `Runtime::mount_cx()` 的上下文限制在该 Runtime 的借用内，自由函数
/// [`mount_cx`] 返回不借用运行时的句柄。
#[derive(Clone, Copy)]
pub struct MountCx<'a> {
    owner: Owner,
    _scope: PhantomData<&'a ()>,
}

impl<'a> MountCx<'a> {
    pub(crate) const fn new(owner: Owner) -> Self {
        Self {
            owner,
            _scope: PhantomData,
        }
    }

    /// 该挂载上下文的 owner；可以存进处理器，供之后的显式创建使用。
    pub const fn owner(self) -> Owner {
        self.owner
    }

    /// 以本上下文创建 Signal。
    ///
    /// 获取 [`MountCx`] 本身要求挂载期；已经取得的 `MountCx` 是显式 owner
    /// 能力，可以存进处理器，在之后的 Event/Delivery 中创建资源（等价于把
    /// [`MountCx::owner`] 交给 [`signal_in`]）。在每次重算的 memo 里经捕获的
    /// `MountCx` 创建资源会按重算次数累积，直到 owner 释放；这是显式路径的
    /// 生命周期责任，不是隐式创建。
    pub fn signal<T: ReactiveValue>(&self, value: T) -> Result<Signal<T>, CreationError> {
        signal_in(self.owner, value)
    }

    /// 以本上下文创建 Memo；memo 计算内需要派生 memo 时使用。
    ///
    /// 阶段与累积语义同 [`MountCx::signal`]。
    pub fn memo<T: ReactiveValue>(
        &self,
        compute: impl Fn() -> T + 'static,
    ) -> Result<Memo<T>, CreationError> {
        memo_in(self.owner, compute)
    }

    /// 在 owner 上登记 cleanup；显式 owner 路径不要求当前阶段。
    ///
    /// 应用 owner（slot 0）在窗口关闭时保持存活；[`crate::Runtime::quit`]
    /// 结束会话时释放它并运行这些 cleanup。需要随单个窗口收尾的资源应
    /// 登记在窗口/组件 owner 上。
    pub fn on_cleanup(&mut self, cleanup: impl FnOnce() + 'static) -> Result<(), CreationError> {
        crate::signal::push_cleanup_in(self.owner, Box::new(cleanup))
    }
}

impl fmt::Debug for MountCx<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MountCx")
            .field("owner", &self.owner)
            .finish()
    }
}

/// 当前挂载上下文；只在挂载期（`Phase::Setup`/`Phase::Binding`）且存在当前
/// owner 时可用。
///
/// 组件 setup、窗口 factory 与结构 factory 都可以取得它，把 `cx.owner()`
/// 交给之后的事件处理器或任务 continuation，再用 [`signal_in`]/[`memo_in`]
/// 创建资源。memo 计算（有 owner 时）与任务交付里调用返回
/// [`CreationError::ForbiddenPhase`]；没有当前 owner 的事件处理器返回
/// [`CreationError::NoOwner`]；cleanup 中返回 [`CreationError::Cleanup`]。
/// 这条阶段限制让 `mount_cx()` 不能绕过隐式创建守卫：显式路径必须从挂载期
/// 取得 owner 再把能力传出去。
pub fn mount_cx() -> Result<MountCx<'static>, CreationError> {
    let Some(state) = crate::context::current_state() else {
        return Err(CreationError::NoRuntime);
    };
    let borrowed = state.borrow();
    if borrowed.disposing > 0 {
        return Err(CreationError::Cleanup);
    }
    let Some(slot) = borrowed.current_owner else {
        return Err(CreationError::NoOwner {
            phase: borrowed.phase,
        });
    };
    if !matches!(borrowed.phase, Phase::Setup | Phase::Binding) {
        return Err(CreationError::ForbiddenPhase {
            phase: borrowed.phase,
        });
    }
    Ok(MountCx::new(Owner::new(borrowed.id, slot)))
}
