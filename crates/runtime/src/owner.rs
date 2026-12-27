//! Owner 身份与显式创建路径。
//!
//! Signal/Memo 的隐式构造（[`mod@crate::signal`]、[`crate::memo`]）只在挂载期
//! 允许；事件处理器、memo 计算与 owner cleanup 里需要资源时必须显式给出
//! [`Owner`]，走 [`signal_in`]/[`memo_in`] 或 [`MountCx`]。失败返回
//! [`CreationError`]，而不是 assert panic。

use std::cell::RefCell;
use std::fmt;
use std::marker::PhantomData;
use std::rc::Rc;

use crate::context::Phase;
use crate::runtime::facts::OpenObservation;
use crate::signal::{Memo, ReactiveValue, Signal, memo_in, signal_in};
use zenui_view::Read;

/// 创建拒绝词汇定义位于 `zenui-view`；这里保持 `crate::owner::CreationError` 路径。
pub use zenui_view::CreationError;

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

    /// 当前是否正处于 `<Show>` 分支切换或 `<For>` 行替换的事务暂存期，且该 owner
    /// 属于即将被原子替换并释放的旧子树。
    ///
    /// 无活动 runtime、跨 runtime、重入借用或不在替换窗口内时均返回 `false`。
    pub fn is_being_replaced(self) -> bool {
        let Some(state) = crate::context::current_state() else {
            return false;
        };
        let Ok(borrowed) = state.try_borrow() else {
            return false;
        };
        if borrowed.id != self.runtime || borrowed.outgoing_staging_owners.is_empty() {
            return false;
        }
        borrowed
            .outgoing_staging_owners
            .iter()
            .any(|&root| borrowed.owner_is_within(self.slot, root))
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

    /// 以本上下文创建元素引用；规则与 [`MountCx::signal`] 相同。
    pub fn element_ref(&self) -> Result<crate::element_ref::ElementRef, CreationError> {
        crate::element_ref::element_ref_in(self.owner)
    }

    /// 在 owner 上登记 cleanup；显式 owner 路径不要求当前阶段。
    ///
    /// 应用 owner（slot 0）在窗口关闭时保持存活；[`crate::Runtime::quit`]
    /// 结束会话时释放它并运行这些 cleanup。需要随单个窗口收尾的资源应
    /// 登记在窗口/组件 owner 上。
    pub fn on_cleanup(&mut self, cleanup: impl FnOnce() + 'static) -> Result<(), CreationError> {
        crate::signal::push_cleanup_in(self.owner, Box::new(cleanup))
    }

    /// 本 runtime 的只读时钟句柄；行为适配器用它代替私有 `HostClock`。
    ///
    /// 返回的句柄在 turn 内读取外层 turn 的固定读数，turn 外读取来源当前
    /// 值。没有安装 runtime 或 owner 属于另一个 runtime 时返回 typed 错误。
    pub fn clock(&self) -> Result<crate::RuntimeClock, CreationError> {
        let state = crate::context::current_state().ok_or(CreationError::NoRuntime)?;
        let state = state.borrow();
        if state.id != self.owner.runtime_id() {
            return Err(CreationError::WrongRuntime);
        }
        Ok(state.clock.clone())
    }

    /// 登记一个受控打开来源的提交观察。
    ///
    /// 组件只把外部 `Read<bool>` 与一个适配器回调交给 runtime；观察在挂载
    /// 树提交后由 runtime 的只读阶段求值，并在独立 Event turn 调用回调。
    /// 首个成功值（包括 `false`）与之后的有效变化各交付一次；读取失败保持
    /// 上一个成功值并报告 fault。回调不能在设置阶段直接读取或改写状态机。
    ///
    /// 登记属于当前挂载树与 owner：结构 staging 失败、owner 释放、窗口
    /// 关闭或根树卸载都会移除它。返回的句柄可以在之后请求一次重新观察，
    /// 但不会延长登记寿命。
    ///
    /// # Errors
    ///
    /// 没有安装 runtime、owner 属于另一个 runtime、没有正在挂载的树或
    /// owner 已释放时返回 [`CreationError`]。
    pub fn observe_open(
        &self,
        read: Read<bool>,
        callback: impl FnMut(bool) + 'static,
    ) -> Result<OpenObservation, CreationError> {
        let state = crate::context::current_state().ok_or(CreationError::NoRuntime)?;
        if state.borrow().id != self.owner.runtime_id() {
            return Err(CreationError::WrongRuntime);
        }
        let callback: Rc<RefCell<dyn FnMut(bool)>> = Rc::new(RefCell::new(callback));
        let (tree, id) =
            state
                .borrow_mut()
                .register_open_observation(self.owner.slot(), read, callback)?;
        Ok(OpenObservation::new(
            self.owner.runtime_id(),
            tree,
            id,
            Rc::clone(&state),
        ))
    }

    /// 在 owner 上登记一个截止来源。
    ///
    /// 登记属于当前 owner：挂载失败、结构分支未提交、owner 释放、窗口最终
    /// 关闭或 quit 都会注销它；外部控制器持有的登记句柄不延长寿命。结构
    /// staging 中的登记与拟议结构一起回滚，只有发布后才会参与宿主调度。
    /// 来源按创建时的挂载树决定窗口隐藏/待决关闭期间是否参与聚合。
    pub fn register_deadline_source(
        &self,
        source: impl crate::runtime::DeadlineSource + 'static,
    ) -> Result<crate::runtime::DeadlineRegistration, CreationError> {
        let state = crate::context::current_state().ok_or(CreationError::NoRuntime)?;
        if state.borrow().id != self.owner.runtime_id() {
            return Err(CreationError::WrongRuntime);
        }
        let id = {
            let mut borrowed = state.borrow_mut();
            borrowed.register_deadline(self.owner, Box::new(source))?
        };
        crate::runtime::drain_disposals(&state);
        Ok(crate::runtime::DeadlineRegistration::new(
            id.runtime,
            id.slot,
            id.generation,
            std::rc::Rc::downgrade(&state),
        ))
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
