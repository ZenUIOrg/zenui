//! 响应式句柄：`Signal`、`Memo`、`Once` 与隐式/显式创建入口。
//!
//! 资源由 owner 持有并随 owner 释放；句柄是槽位加代际的 `Copy` 描述，
//! 槽位复用后旧代际读取被拒绝。`signal`/`memo` 挂到当前 owner，只在挂载期
//! 与 `Runtime::setup` 允许；事件、交付与 memo 计算里用 `signal_in`/`memo_in`
//! 显式给出 owner。读取建立依赖，`Signal::set` 在相等写入时也推进写入尝试
//! 代数，文本编辑器据此判断处理器是否处理过一次编辑。

use std::any::Any;
use std::fmt;
use std::marker::PhantomData;
use std::rc::Rc;

use zenui_core::PanicInfo;

use crate::context::{Phase, current_state, release_read_only, with_state, with_state_of};
use crate::owner::{CreationError, Owner};
use crate::reactive::compact_dep::{CompactDep, CompactFieldKey};
use crate::reactive::engine::read_memo_slot;
use crate::reactive::graph::MemoOutcome;
use crate::reactive::value_slot::{MemoComputeSlot, PendingDrop, TypedMemoComputeSlot, ValueSlot};

/// 隐式创建被拒绝时返回的哨兵槽位；它不命中任何 Signal/Memo cell。
pub(crate) const REJECTED_SOURCE: u32 = u32::MAX;

/// 可参与响应式图的值：可克隆，并有值语义相等。
///
/// `Signal`、`Memo` 与 `Read` 都用这个 bound。相等判断发生在类型擦除之后
/// 的重算边界：值相等的 memo 不推进 `value_rev`/`outcome_rev`，也不标脏下游。
pub trait ReactiveValue: Clone + 'static {
    /// 值语义相等；用于 memo 的下游抑制。
    fn equivalent(&self, other: &Self) -> bool;
}

impl<T: Clone + PartialEq + 'static> ReactiveValue for T {
    fn equivalent(&self, other: &Self) -> bool {
        self == other
    }
}

/// 一次 memo 重算的完整契约：类型化调用与类型擦除相等。
///
/// 由内部 `MemoComputeSlot` 继承，供 `zenui-test-support` 的差分 oracle 经
/// trait upcasting 重算任意 memo；内部缓存使用 `ValueSlot` 消除高频装箱。
pub trait MemoCompute {
    /// 执行一次计算，返回值以类型擦除形式交给调用方。
    fn call(&self) -> Box<dyn Any>;

    /// 比较同一 memo 的新旧值；任一值类型不符都是内部契约错误。
    fn eq(&self, old: &dyn Any, new: &dyn Any) -> bool;
}

/// 响应式值句柄：读取注册依赖，写入推进值代数。
///
/// 句柄是 `Copy` 的槽位描述（runtime + 槽位 + 代际），不拥有值；值由创建
/// 它的 owner 持有并随 owner 释放。槽位复用后旧代际的读取被拒绝，因此句柄
/// 不能跨 owner 释放使用。只能经 [`signal`] 或 [`signal_in`] 创建。
pub struct Signal<T> {
    runtime: u32,
    id: u32,
    generation: u32,
    _marker: PhantomData<fn() -> T>,
    _not_send: PhantomData<*const ()>,
}

impl<T> Copy for Signal<T> {}
impl<T> Clone for Signal<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Signal<T> {
    /// 绑定槽保存的是来源引用；求值时按引用还原同一句柄。
    pub(crate) fn from_source(source: crate::node::SourceRef) -> Self {
        Self {
            runtime: source.runtime,
            id: source.id,
            generation: source.generation,
            _marker: PhantomData,
            _not_send: PhantomData,
        }
    }

    /// 绑定槽的来源描述；携带 runtime 身份、槽位与代际。
    pub(crate) fn source(self) -> crate::node::SourceRef {
        crate::node::SourceRef {
            runtime: self.runtime,
            id: self.id,
            generation: self.generation,
        }
    }
}

struct ReadOnlyGuard {
    runtime: u32,
}

impl Drop for ReadOnlyGuard {
    fn drop(&mut self) {
        release_read_only(self.runtime);
    }
}

impl<T: ReactiveValue> Signal<T> {
    /// 读取当前值并注册依赖。
    ///
    /// # Panics
    ///
    /// 所属 owner 已释放时 panic；在 `Memo` 计算中读取已释放的源也 panic。
    /// 可失败读取请使用 `Read`/`Field` 的 fault 路径。
    pub fn get(self) -> T {
        match self.try_get() {
            Ok(value) => value,
            Err(zenui_view::ReadFault::Disposed) => {
                panic!("signal belongs to a disposed owner")
            }
            Err(fault) => panic!("signal read failed: {fault}"),
        }
    }

    /// 可失败追踪读取：注册依赖，所属 owner 已释放时返回 `ReadFault::Disposed` 而不 panic。
    #[inline]
    pub fn try_get(self) -> Result<T, zenui_view::ReadFault> {
        let slot = crate::context::with_current_state_rc(|state_rc| {
            let mut state = state_rc.borrow_mut();
            assert_eq!(
                state.id, self.runtime,
                "a handle from another ZenUI Runtime must not access this one"
            );
            state.try_read_signal_slot(self.id, self.generation, true)
        })?;
        // 借用已释放：用户 `T::clone()`（若有）在 `State` 借用外安全执行。
        Ok(slot
            .into_value::<T>()
            .unwrap_or_else(|| panic!("signal {} has a different value type", self.id)))
    }

    /// setup 阶段的一次性读取：不注册依赖，读取失败返回 typed fault。
    #[inline]
    pub fn try_get_once(self) -> Result<T, zenui_view::ReadFault> {
        let slot = crate::context::with_current_state_rc(|state_rc| {
            let mut state = state_rc.borrow_mut();
            assert_eq!(
                state.id, self.runtime,
                "a handle from another ZenUI Runtime must not access this one"
            );
            state.try_read_signal_slot(self.id, self.generation, false)
        })?;
        Ok(slot
            .into_value::<T>()
            .unwrap_or_else(|| panic!("signal {} has a different value type", self.id)))
    }

    /// 写入新值并使其消费者失效。
    ///
    /// 只有 `Event`/`Delivery` 处理器（以及通过 API 进入的等价阶段）允许写入；
    /// 挂载、memo 计算、只读作用域与 cleanup 中的写入被拒绝，不会改变值，
    /// 而是作为 [`crate::TurnError::Reactive`] 或绑定 fault 进入本次
    /// turn/flush 的错误通道。相等写入同样算一次应用写入：值不变，但写入
    /// 尝试代数推进，文本编辑器据此判断处理器已处理该次编辑。已释放 owner
    /// 或旧代际句柄的写入同样被拒绝并进入错误通道，不会 panic。
    ///
    /// # Panics
    ///
    /// 当前线程安装的是另一个 ZenUI runtime 时 panic；跨 runtime 使用句柄
    /// 是调用契约错误。同一 runtime 内的旧代际与已释放 owner 仍走错误通道。
    pub fn set(self, value: T) {
        if ValueSlot::is_pure_builtin::<T>() {
            with_state_of(self.runtime, |state| {
                state.write_pure_signal(self.id, self.generation, value, "Signal::set");
            });
            return;
        }
        // 非纯内建类型：在释放 `RefCell<State>` 借用且持有 `read_only` 守卫期间运行用户 `PartialEq::eq`。
        let prepared = with_state_of(self.runtime, |state| {
            state.prepare_boxed_signal_write(self.id, self.generation, value)
        });
        let Some((old_rc, value)) = prepared else {
            return;
        };
        let equal = {
            let _guard = ReadOnlyGuard {
                runtime: self.runtime,
            };
            let current = old_rc
                .downcast_ref::<T>()
                .unwrap_or_else(|| panic!("signal {} has a different value type", self.id));
            current.equivalent(&value)
        };
        with_state_of(self.runtime, |state| {
            state.commit_boxed_signal_write(
                self.id,
                self.generation,
                old_rc,
                value,
                equal,
                "Signal::set",
            );
        });
    }

    /// 在可变副本上就地修改并按值语义相等提交更新。
    ///
    /// 阶段与所有权门禁与 [`Signal::set`] 完全一致：非法阶段、只读作用域、
    /// cleanup 或已释放/旧代际句柄在调用 `f` 之前即被拒绝并记录 typed fault；
    /// `f` 在释放 `State` 借用且处于只读守卫内运行，若 `f` 中途 panic 则保留
    /// 原值不损坏状态；若修改结果与原值相等，则仅推进写入尝试代数而不触发
    /// 非编辑器消费者重算。
    ///
    /// # Panics
    ///
    /// 当前线程安装的是另一个 ZenUI runtime 时 panic；`f` 或 `PartialEq` 自身
    /// panic 时向上传播并保持原值完好。
    pub fn update(self, f: impl FnOnce(&mut T)) {
        let prepared = with_state_of(self.runtime, |state| {
            state.prepare_signal_update(self.id, self.generation)
        });
        let Some(old_slot) = prepared else {
            return;
        };
        if ValueSlot::is_pure_builtin::<T>() {
            let next = {
                let _guard = ReadOnlyGuard {
                    runtime: self.runtime,
                };
                let mut next = old_slot
                    .into_value::<T>()
                    .unwrap_or_else(|| panic!("signal {} has a different value type", self.id));
                f(&mut next);
                next
            };
            // `ReadOnlyGuard` 已析构释放 `read_only`，可立即走纯内建单借用提交。
            with_state_of(self.runtime, |state| {
                state.write_pure_signal(self.id, self.generation, next, "Signal::update");
            });
            return;
        }
        let (old_rc, next, equal) = {
            let _guard = ReadOnlyGuard {
                runtime: self.runtime,
            };
            // 消费 `old_slot` 交出 `old_rc`，避免保留多余强引用导致 `commit_boxed_signal_write`
            // 误判 `strong_count > 1` 而把旧值析构漏出延迟隔离队列。
            let old_rc = old_slot
                .into_boxed()
                .unwrap_or_else(|| panic!("signal {} has a different value type", self.id));
            let current = old_rc
                .downcast_ref::<T>()
                .unwrap_or_else(|| panic!("signal {} has a different value type", self.id));
            let mut next = current.clone();
            f(&mut next);
            let equal = current.equivalent(&next);
            (old_rc, next, equal)
        };
        with_state_of(self.runtime, |state| {
            state.commit_boxed_signal_write(
                self.id,
                self.generation,
                old_rc,
                next,
                equal,
                "Signal::update",
            );
        });
    }

    /// 可失败零拷贝追踪只读作用域：注册依赖并在只读守卫内按引用借用当前值，
    /// 所属 owner 已释放时返回 `ReadFault::Disposed` 而不 panic。
    pub fn try_with<R>(self, f: impl FnOnce(&T) -> R) -> Result<R, zenui_view::ReadFault> {
        let slot = with_state_of(self.runtime, |state| {
            let slot = state.try_read_signal_slot(self.id, self.generation, true)?;
            state.read_only += 1;
            Ok::<_, zenui_view::ReadFault>(slot)
        })?;
        let _guard = ReadOnlyGuard {
            runtime: self.runtime,
        };
        Ok(slot
            .with_ref::<T, R>(f)
            .unwrap_or_else(|| panic!("signal {} has a different value type", self.id)))
    }

    /// 零拷贝只读作用域：内部的 setter 与模型事务在改动前被拒绝。
    ///
    /// 对堆装用户类型（如大集合/字符串）直接按引用借用，零 `T::clone()` 开销。
    ///
    /// # Panics
    ///
    /// 与 [`Signal::get`] 相同：所属 owner 已释放时 panic；被拒绝的隐式
    /// 创建返回的哨兵句柄也走这条读取路径，panic 消息同为 disposed owner。
    pub fn with<R>(self, f: impl FnOnce(&T) -> R) -> R {
        match self.try_with(f) {
            Ok(out) => out,
            Err(zenui_view::ReadFault::Disposed) => {
                panic!("signal belongs to a disposed owner")
            }
            Err(fault) => panic!("signal read failed: {fault}"),
        }
    }
}

impl<T> fmt::Debug for Signal<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Signal")
            .field("runtime", &self.runtime)
            .field("id", &self.id)
            .finish()
    }
}

/// 派生值句柄：按需重算，并在值语义相等时抑制下游。
///
/// 句柄是 `Copy` 的槽位描述，不持有计算闭包；闭包归 owner 所有。读取注册
/// 依赖，重算只在依赖推进后进行。计算闭包 panic 会进入 `Panicked` 态并保留最后
/// 已提交值；[`Memo::get`] 按最后值规则报告，[`Memo::last_panic`] 给出 typed 诊断。
/// 只能经 [`memo`] 或 [`memo_in`] 创建。
pub struct Memo<T> {
    runtime: u32,
    id: u32,
    generation: u32,
    _marker: PhantomData<fn() -> T>,
    _not_send: PhantomData<*const ()>,
}

impl<T> Copy for Memo<T> {}
impl<T> Clone for Memo<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Memo<T> {
    /// 绑定槽保存的是来源引用；求值时按引用还原同一句柄。
    pub(crate) fn from_source(source: crate::node::SourceRef) -> Self {
        Self {
            runtime: source.runtime,
            id: source.id,
            generation: source.generation,
            _marker: PhantomData,
            _not_send: PhantomData,
        }
    }

    /// 绑定槽的来源描述；携带 runtime 身份、槽位与代际。
    pub(crate) fn source(self) -> crate::node::SourceRef {
        crate::node::SourceRef {
            runtime: self.runtime,
            id: self.id,
            generation: self.generation,
        }
    }
}

impl<T: ReactiveValue> Memo<T> {
    #[cold]
    #[inline(never)]
    fn panic_on_read_fault(self, fault: zenui_view::ReadFault) -> ! {
        match fault {
            zenui_view::ReadFault::Disposed => {
                panic!("memo belongs to a disposed owner")
            }
            zenui_view::ReadFault::GraphCycle => {
                panic!("memo {} was read while computing (cycle)", self.id)
            }
            zenui_view::ReadFault::ComputedPanicked => {
                if let Some(panic) = self.last_panic() {
                    panic!("memo {} is poisoned: {panic}", self.id)
                }
                panic!("memo {} is poisoned and has no committed value", self.id)
            }
            zenui_view::ReadFault::FieldMissing(error) => {
                unreachable!("a memo read cannot produce a field fault: {error}")
            }
        }
    }

    /// 读取 memo 的当前值（必要时重算）并注册依赖。
    ///
    /// # Panics
    ///
    /// 所属 owner 已释放、计算闭包 panic 且没有最后值、或读到计算中的自身
    /// （memo 环）时 panic。绑定求值不走这条路径：它把同一情况转成
    /// [`zenui_view::ReadFault`] 并保留最后已提交值。
    #[inline]
    pub fn get(self) -> T {
        match self.read_result(true, false) {
            Ok(value) => value,
            Err(fault) => self.panic_on_read_fault(fault),
        }
    }

    /// 可失败追踪读取（Outcome-as-a-Value）：向上游 memo 注册依赖；
    /// 所属 owner 释放、计算 panic（即使存在旧缓存）或成环一律返回 typed `ReadFault` 而不 panic。
    pub fn try_get(self) -> Result<T, zenui_view::ReadFault> {
        self.read_result(true, true)
    }

    /// setup 与事件处理器的一次性读取（Outcome-as-a-Value）：不注册依赖；
    /// 所属 owner 释放、计算 panic（即使存在旧缓存）或成环一律返回 typed `ReadFault`。
    pub fn try_get_once(self) -> Result<T, zenui_view::ReadFault> {
        self.read_result(false, true)
    }

    /// 可失败零拷贝追踪只读作用域（Outcome-as-a-Value）：注册依赖并在只读守卫内按引用借用缓存值；
    /// 对堆装用户类型零 `T::clone()` 开销，释放、毒化或成环时返回 typed `ReadFault`。
    pub fn try_with<R>(self, f: impl FnOnce(&T) -> R) -> Result<R, zenui_view::ReadFault> {
        self.with_result(true, true, f)
    }

    /// 零拷贝追踪只读作用域：与 [`Memo::get`] 遵循相同最后值回退与 panic 契约，
    /// 对堆装用户类型（如大集合/字符串）直接按引用借用，零 `T::clone()` 开销。
    ///
    /// # Panics
    ///
    /// 与 [`Memo::get`] 相同：所属 owner 已释放、毒化且无最后值、或命中计算环时 panic。
    pub fn with<R>(self, f: impl FnOnce(&T) -> R) -> R {
        match self.with_result(true, false, f) {
            Ok(out) => out,
            Err(fault) => self.panic_on_read_fault(fault),
        }
    }

    /// 绑定求值读取：毒化 memo 即使保留最后值也返回 typed fault。
    pub(crate) fn try_read_binding(self) -> Result<T, zenui_view::ReadFault> {
        self.read_result(false, true)
    }

    /// memo 克隆读取：先走单借用零 `Rc::clone` 干净快路径，
    /// 随后在释放 `State` 借用之外还原类型化值 `T`。
    #[inline]
    fn read_result(self, track: bool, fault_on_poison: bool) -> Result<T, zenui_view::ReadFault> {
        #[cfg(feature = "test-support")]
        if let Some(result) =
            crate::test_support::memo_read::<T>(self.runtime, self.id, self.generation)
        {
            return result;
        }
        let slot = read_memo_slot(
            self.runtime,
            self.id,
            self.generation,
            track,
            fault_on_poison,
            false,
        )?;
        Ok(slot
            .into_value::<T>()
            .unwrap_or_else(|| panic!("memo {} has a different value type", self.id)))
    }

    /// memo 零拷贝借用读取：在释放 `State` 借用且持有 `read_only` 守卫期间按引用调用 `f`。
    fn with_result<R>(
        self,
        track: bool,
        fault_on_poison: bool,
        f: impl FnOnce(&T) -> R,
    ) -> Result<R, zenui_view::ReadFault> {
        #[cfg(feature = "test-support")]
        if let Some(result) =
            crate::test_support::memo_read::<T>(self.runtime, self.id, self.generation)
        {
            let value = result?;
            with_state_of(self.runtime, |state| state.read_only += 1);
            let _guard = ReadOnlyGuard {
                runtime: self.runtime,
            };
            return Ok(f(&value));
        }
        let slot = read_memo_slot(
            self.runtime,
            self.id,
            self.generation,
            track,
            fault_on_poison,
            true,
        )?;
        let _guard = ReadOnlyGuard {
            runtime: self.runtime,
        };
        Ok(slot
            .with_ref::<T, R>(f)
            .unwrap_or_else(|| panic!("memo {} has a different value type", self.id)))
    }

    /// 该 memo 最近一次被捕获的 compute panic。
    ///
    /// 毒化只影响这个 memo：依赖变化或成功重算会清除它。读取仍遵循
    /// [`Memo::get`] 的最后值规则，本方法是这个切片的 typed 诊断出口。
    pub fn last_panic(self) -> Option<PanicInfo> {
        with_state_of(self.runtime, |state| {
            let hot = state.reactive.memos_hot.get(self.id as usize)?;
            if hot.disposed()
                || hot.generation != self.generation
                || !matches!(hot.outcome(), MemoOutcome::Panicked | MemoOutcome::Cycle)
            {
                return None;
            }
            state.reactive.memo_panics.get(&self.id).cloned()
        })
    }
}

impl<T> fmt::Debug for Memo<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Memo")
            .field("runtime", &self.runtime)
            .field("id", &self.id)
            .finish()
    }
}

/// 显式快照读源：挂载时提交一次值，之后不再求值。
///
/// 由 [`once`] 构造；`view!` 把字面量属性的值包成它。与静态值共享静态
/// 依赖，但保留诊断来源。分支或行重新挂载时重新读取同一个已持有的值。
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Once<T> {
    value: T,
}

impl<T> Once<T> {
    /// 取出内部值；挂载路径用它把值提交到绑定槽。
    pub fn into_inner(self) -> T {
        self.value
    }
}

/// 隐式创建 Signal，挂到当前 owner。
///
/// 只在挂载期（组件 setup、窗口 factory、`Show`/`For` factory）与 [`Runtime::setup`]
/// 允许。事件处理器、任务交付与 memo 计算里调用会被拒绝：错误以
/// [`CreationError`] 记入本次 turn/flush 的 typed 错误通道，返回的句柄是
/// 惰性哨兵，不会创建无人持有的资源。哨兵不命中任何 Signal cell：
/// [`Signal::get`] 与 [`Signal::with`] 按同 owner 契约 panic（消息为 disposed
/// owner），[`Signal::set`] 被拒绝并记入 [`crate::MountError::Context`]
/// fault，作为绑定来源求值时报告 [`crate::ReadFault::Disposed`]。需要在这些
/// 阶段创建时用 [`signal_in`] 显式给出 [`Owner`]。
///
/// [`Runtime::setup`]: crate::Runtime::setup
///
/// # Panics
///
/// 当前线程没有安装任何 ZenUI runtime 时 panic；这是调用契约错误。
pub fn signal<T: ReactiveValue>(value: T) -> Signal<T> {
    let slot = ValueSlot::from_value(value);
    let (runtime, created) = with_state(|state| {
        let runtime = state.id;
        (runtime, state.create_signal(slot))
    });
    match created {
        Ok((id, generation)) => Signal {
            runtime,
            id,
            generation,
            _marker: PhantomData,
            _not_send: PhantomData,
        },
        Err(_) => rejected_signal(runtime),
    }
}

/// 隐式创建 Memo，挂到当前 owner。
///
/// 阶段规则与 [`signal`] 相同；memo 计算内默认拒绝，避免隐式环。被拒绝时
/// 返回惰性哨兵：[`Memo::get`] 按同 owner 契约 panic（消息为 disposed
/// owner），作为绑定来源求值报告 [`crate::ReadFault::Disposed`]。需要在
/// memo 计算里派生 memo 时用 [`memo_in`] 显式挂到给定 owner。
///
/// # Panics
///
/// 当前线程没有安装任何 ZenUI runtime 时 panic；这是调用契约错误。
pub fn memo<T: ReactiveValue>(compute: impl Fn() -> T + 'static) -> Memo<T> {
    let erased = TypedMemoComputeSlot::new_rc(compute);
    let (runtime, created) = with_state(|state| {
        let runtime = state.id;
        (runtime, state.create_memo(erased))
    });
    match created {
        Ok((id, generation)) => Memo {
            runtime,
            id,
            generation,
            _marker: PhantomData,
            _not_send: PhantomData,
        },
        Err(_) => rejected_memo(runtime),
    }
}

/// 以显式 owner 创建 Signal；事件处理器、任务交付与 memo 计算里的合法路径。
///
/// owner 必须属于当前安装的 runtime 且尚未释放；cleanup 期间一律拒绝。
/// 资源登记在给定 owner 上，随它释放。
pub fn signal_in<T: ReactiveValue>(owner: Owner, value: T) -> Result<Signal<T>, CreationError> {
    let Some(state) = current_state() else {
        return Err(CreationError::NoRuntime);
    };
    let slot = ValueSlot::from_value(value);
    let (created, needs_drain) = {
        let mut borrowed = state.borrow_mut();
        let res = borrowed.create_signal_in(owner, slot);
        let drain = borrowed.reactive.stack.is_empty()
            && (!borrowed.pending_disposals.is_empty() || !borrowed.pending_value_drops.is_empty());
        (res, drain)
    };
    if needs_drain {
        crate::runtime::drain_disposals(&state);
    }
    created.map(|(id, generation)| Signal {
        runtime: owner.runtime_id(),
        id,
        generation,
        _marker: PhantomData,
        _not_send: PhantomData,
    })
}

/// 以显式 owner 创建 Memo；规则同 [`signal_in`]。
pub fn memo_in<T: ReactiveValue>(
    owner: Owner,
    compute: impl Fn() -> T + 'static,
) -> Result<Memo<T>, CreationError> {
    let erased = TypedMemoComputeSlot::new_rc(compute);
    let Some(state) = current_state() else {
        return Err(CreationError::NoRuntime);
    };
    let (created, needs_drain) = {
        let mut borrowed = state.borrow_mut();
        let res = borrowed.create_memo_in(owner, erased);
        let drain = borrowed.reactive.stack.is_empty()
            && (!borrowed.pending_disposals.is_empty() || !borrowed.pending_value_drops.is_empty());
        (res, drain)
    };
    if needs_drain {
        crate::runtime::drain_disposals(&state);
    }
    created.map(|(id, generation)| Memo {
        runtime: owner.runtime_id(),
        id,
        generation,
        _marker: PhantomData,
        _not_send: PhantomData,
    })
}

fn rejected_signal<T>(runtime: u32) -> Signal<T> {
    Signal {
        runtime,
        id: REJECTED_SOURCE,
        generation: REJECTED_SOURCE,
        _marker: PhantomData,
        _not_send: PhantomData,
    }
}

fn rejected_memo<T>(runtime: u32) -> Memo<T> {
    Memo {
        runtime,
        id: REJECTED_SOURCE,
        generation: REJECTED_SOURCE,
        _marker: PhantomData,
        _not_send: PhantomData,
    }
}

/// 构造一个显式快照读源。
///
/// 值在挂载时写入绑定槽，之后不再求值；它与 `Signal`/`Memo`/`Field` 一样
/// 可以转换成文本、属性与 `For` 行集的读源。没有响应式依赖，也没有写入
/// 路径；需要可更新的值请用 [`signal`] 或 [`memo`]。
pub fn once<T>(value: T) -> Once<T> {
    Once { value }
}

/// 登记当前 owner 的清理回调。
///
/// 在组件 setup/挂载期间调用；owner 释放时同层回调按注册逆序执行，每个
/// 回调有独立 panic 边界（panic 记录为 [`crate::RuntimeDiagnostic::CleanupPanicked`]）。
/// 回调可以读取仍存活的 Signal/Memo，但不能创建资源、挂载节点或写
/// Signal/Store：创建以 [`CreationError`] 拒绝，写入按上下文 fault 上报。
///
/// # Panics
///
/// 不在 owner 作用域内调用、或在另一个 cleanup 内调用时 panic；挂载边界
/// 把 panic 收敛为 `MountError::Panic`。
pub fn on_cleanup(f: impl FnOnce() + 'static) {
    with_state(|state| state.push_cleanup(Box::new(f)));
}

/// 在显式 owner 上登记 cleanup；供 [`crate::MountCx::on_cleanup`] 使用。
pub(crate) fn push_cleanup_in(
    owner: Owner,
    cleanup: crate::runtime::Cleanup,
) -> Result<(), CreationError> {
    let Some(state) = current_state() else {
        return Err(CreationError::NoRuntime);
    };
    let (result, needs_drain) = {
        let mut borrowed = state.borrow_mut();
        let res = borrowed.push_cleanup_in(owner, cleanup);
        let drain = borrowed.reactive.stack.is_empty()
            && (!borrowed.pending_disposals.is_empty() || !borrowed.pending_value_drops.is_empty());
        (res, drain)
    };
    if needs_drain {
        crate::runtime::drain_disposals(&state);
    }
    result
}

impl crate::runtime::State {
    /// 隐式创建 Signal：owner 与阶段由当前作用域决定；拒绝时记录 typed 错误并延迟析构用户值。
    pub(crate) fn create_signal(&mut self, value: ValueSlot) -> Result<(u32, u32), CreationError> {
        let owner = match self.implicit_creation_owner() {
            Ok(owner) => owner,
            Err(error) => {
                self.record_creation_error(error);
                if let Some(drop_item) = value.into_pending_drop() {
                    self.pending_value_drops.push(drop_item);
                }
                return Err(error);
            }
        };
        let (id, generation) = self.reactive.alloc_signal(value);
        self.attach_to_owner_id(owner, crate::runtime::Resource::Signal(id, generation));
        Ok((id, generation))
    }

    /// 显式 owner 创建 Signal：事件处理器、任务交付与 memo 计算里的合法路径。
    pub(crate) fn create_signal_in(
        &mut self,
        owner: Owner,
        value: ValueSlot,
    ) -> Result<(u32, u32), CreationError> {
        if let Err(error) = self.validate_owner(owner) {
            if let Some(drop_item) = value.into_pending_drop() {
                self.pending_value_drops.push(drop_item);
            }
            return Err(error);
        }
        let (id, generation) = self.reactive.alloc_signal(value);
        self.attach_to_owner_id(
            owner.slot(),
            crate::runtime::Resource::Signal(id, generation),
        );
        Ok((id, generation))
    }

    /// 隐式创建允许的阶段：挂载期（Setup）与结构刷新（Binding）。
    pub(crate) fn implicit_creation_owner(&self) -> Result<u32, CreationError> {
        if self.disposing > 0 {
            return Err(CreationError::Cleanup);
        }
        let Some(owner) = self.current_owner else {
            return Err(CreationError::NoOwner { phase: self.phase });
        };
        if !matches!(self.phase, Phase::Setup | Phase::Binding) {
            return Err(CreationError::ForbiddenPhase { phase: self.phase });
        }
        Ok(owner)
    }

    /// 校验显式 owner：同一 runtime、仍存活、不在 cleanup 批次中。
    pub(crate) fn validate_owner(&self, owner: Owner) -> Result<(), CreationError> {
        if owner.runtime_id() != self.id {
            return Err(CreationError::WrongRuntime);
        }
        if self.disposing > 0 {
            return Err(CreationError::Cleanup);
        }
        if self.owner_is_live(owner.slot()) {
            Ok(())
        } else {
            Err(CreationError::StaleOwner)
        }
    }

    /// 在 `State` 借用内做 Signal 浅读并按需登记 `Eval` 帧依赖（绝不执行用户 `T::clone()`）。
    pub(crate) fn try_read_signal_slot(
        &mut self,
        id: u32,
        generation: u32,
        track: bool,
    ) -> Result<ValueSlot, zenui_view::ReadFault> {
        let Some(&hot) = self.reactive.signals_hot.get(id as usize) else {
            return Err(zenui_view::ReadFault::Disposed);
        };
        if hot.disposed() {
            return Err(zenui_view::ReadFault::Disposed);
        }
        if hot.generation != generation {
            if id != REJECTED_SOURCE {
                self.note_stale_source(id);
            }
            return Err(zenui_view::ReadFault::Disposed);
        }
        if track && self.phase == Phase::Memo {
            self.reactive.note_dep_if_eval(CompactDep::signal(id));
        }
        Ok(self.reactive.signals_cold[id as usize]
            .value
            .clone_shallow())
    }

    /// 运行时内部选择器结算专用布尔写入：跳过阶段门禁并使用 24 B 内联 `ValueSlot::Bool`，零堆分配。
    pub(crate) fn write_bool_signal_internal(
        &mut self,
        id: u32,
        generation: u32,
        value: bool,
    ) -> bool {
        let idx = id as usize;
        let Some(&hot) = self.reactive.signals_hot.get(idx) else {
            return false;
        };
        if hot.disposed() || hot.generation != generation {
            return false;
        }
        if matches!(self.reactive.signals_cold[idx].value, ValueSlot::Bool(cur) if cur == value) {
            return false;
        }
        let cold = &mut self.reactive.signals_cold[idx];
        cold.write_attempts = cold.write_attempts.wrapping_add(1);
        cold.value = ValueSlot::Bool(value);
        self.bump_compact(CompactDep::signal(id));
        true
    }

    fn reject_signal_write<T: 'static>(
        &mut self,
        operation: &'static str,
        value: T,
        phase_rejected: bool,
    ) {
        if !phase_rejected || !self.note_rejected_write(operation) {
            self.record_fault(operation, self.phase);
        }
        if let Some(drop_item) = PendingDrop::from_box(value) {
            self.pending_value_drops.push(drop_item);
        }
    }

    /// `Signal::update` 第一段：校验写门禁与槽位代际，浅读当前值并进入 `read_only` 作用域。
    fn prepare_signal_update(&mut self, id: u32, generation: u32) -> Option<ValueSlot> {
        if !matches!(self.phase, Phase::Event | Phase::Delivery)
            || self.read_only > 0
            || self.disposing > 0
        {
            if !self.note_rejected_write("Signal::update") {
                self.record_fault("Signal::update", self.phase);
            }
            return None;
        }
        let idx = id as usize;
        let Some(&hot) = self.reactive.signals_hot.get(idx) else {
            self.record_fault("Signal::update", self.phase);
            return None;
        };
        if hot.disposed() || hot.generation != generation {
            self.record_fault("Signal::update", self.phase);
            return None;
        }
        let slot = self.reactive.signals_cold[idx].value.clone_shallow();
        self.read_only += 1;
        Some(slot)
    }

    /// 纯内建类型（原语/样式/`String`/`Option<String>` 等）的零分配单借用快路径写入。
    fn write_pure_signal<T: ReactiveValue>(
        &mut self,
        id: u32,
        generation: u32,
        value: T,
        operation: &'static str,
    ) {
        if !matches!(self.phase, Phase::Event | Phase::Delivery)
            || self.read_only > 0
            || self.disposing > 0
        {
            self.reject_signal_write(operation, value, true);
            return;
        }
        let idx = id as usize;
        let Some(&hot) = self.reactive.signals_hot.get(idx) else {
            self.reject_signal_write(operation, value, false);
            return;
        };
        if hot.disposed() || hot.generation != generation {
            self.reject_signal_write(operation, value, false);
            return;
        }
        let equal = self.reactive.signals_cold[idx]
            .value
            .eq_pure_value(&value)
            .unwrap_or_else(|| panic!("signal {id} has a different value type"));
        let cold = &mut self.reactive.signals_cold[idx];
        cold.write_attempts = cold.write_attempts.wrapping_add(1);
        if equal {
            if hot.has_editor_consumer() {
                self.mark_editor_consumers_dirty_compact(CompactDep::signal(id));
            }
            return;
        }
        self.reactive.signals_cold[idx].value = ValueSlot::from_value(value);
        self.bump_compact(CompactDep::signal(id));
    }

    /// 非纯内建用户类型写入第一段：校验门禁并取出当前 `Rc<dyn Any>`，随后释放借用执行 `PartialEq`。
    fn prepare_boxed_signal_write<T: ReactiveValue>(
        &mut self,
        id: u32,
        generation: u32,
        value: T,
    ) -> Option<(Rc<dyn Any>, T)> {
        if !matches!(self.phase, Phase::Event | Phase::Delivery)
            || self.read_only > 0
            || self.disposing > 0
        {
            self.reject_signal_write("Signal::set", value, true);
            return None;
        }
        let idx = id as usize;
        let Some(&hot) = self.reactive.signals_hot.get(idx) else {
            self.reject_signal_write("Signal::set", value, false);
            return None;
        };
        if hot.disposed() || hot.generation != generation {
            self.reject_signal_write("Signal::set", value, false);
            return None;
        }
        let old_rc = self.reactive.signals_cold[idx]
            .value
            .clone_boxed()
            .unwrap_or_else(|| panic!("signal {id} has a different value type"));
        self.read_only += 1;
        Some((old_rc, value))
    }

    /// 非纯内建用户类型写入第二段：根据借用外 `PartialEq` 结果提交变更并把旧/等值对象移入延迟析构队列。
    fn commit_boxed_signal_write<T: ReactiveValue>(
        &mut self,
        id: u32,
        generation: u32,
        old_rc: Rc<dyn Any>,
        value: T,
        equal: bool,
        operation: &'static str,
    ) {
        let idx = id as usize;
        let Some(&hot) = self.reactive.signals_hot.get(idx) else {
            if Rc::strong_count(&old_rc) == 1 {
                self.pending_value_drops.push(PendingDrop::RcAny(old_rc));
            }
            self.reject_signal_write(operation, value, false);
            return;
        };
        if hot.disposed() || hot.generation != generation {
            if Rc::strong_count(&old_rc) == 1 {
                self.pending_value_drops.push(PendingDrop::RcAny(old_rc));
            }
            self.reject_signal_write(operation, value, false);
            return;
        }
        // 此时 `signals_cold[idx].value` 仍持有强引用，`drop(old_rc)` 仅递减引用计数且不触发 `T::drop`。
        drop(old_rc);
        let cold = &mut self.reactive.signals_cold[idx];
        cold.write_attempts = cold.write_attempts.wrapping_add(1);
        if equal {
            if hot.has_editor_consumer() {
                self.mark_editor_consumers_dirty_compact(CompactDep::signal(id));
            }
            if let Some(drop_item) = PendingDrop::from_box(value) {
                self.pending_value_drops.push(drop_item);
            }
            return;
        }
        let old = std::mem::replace(
            &mut self.reactive.signals_cold[idx].value,
            ValueSlot::Boxed(Rc::new(value)),
        );
        if let Some(drop_item) = old.into_pending_drop() {
            self.pending_value_drops.push(drop_item);
        }
        self.bump_compact(CompactDep::signal(id));
    }

    /// 隐式创建 memo；规则与 [`State::create_signal`] 相同。
    pub(crate) fn create_memo(
        &mut self,
        compute: Rc<dyn MemoComputeSlot>,
    ) -> Result<(u32, u32), CreationError> {
        let owner = match self.implicit_creation_owner() {
            Ok(owner) => owner,
            Err(error) => {
                self.record_creation_error(error);
                if let Some(drop_item) = PendingDrop::from_compute(compute) {
                    self.pending_value_drops.push(drop_item);
                }
                return Err(error);
            }
        };
        let (id, generation) = self.reactive.alloc_memo(compute);
        self.attach_to_owner_id(owner, crate::runtime::Resource::Memo(id, generation));
        Ok((id, generation))
    }

    /// 显式 owner 创建 memo；memo 计算内需要派生 memo 时使用。
    pub(crate) fn create_memo_in(
        &mut self,
        owner: Owner,
        compute: Rc<dyn MemoComputeSlot>,
    ) -> Result<(u32, u32), CreationError> {
        if let Err(error) = self.validate_owner(owner) {
            if let Some(drop_item) = PendingDrop::from_compute(compute) {
                self.pending_value_drops.push(drop_item);
            }
            return Err(error);
        }
        let (id, generation) = self.reactive.alloc_memo(compute);
        self.attach_to_owner_id(owner.slot(), crate::runtime::Resource::Memo(id, generation));
        Ok((id, generation))
    }

    /// 若指定字段当前已有存活观察者（memo 订阅或 UI 消费者），推进其值版本并触发失效；
    /// 未观察字段零写入、零分配。
    pub(crate) fn bump_field_if_observed(&mut self, key: crate::node::FieldKey) {
        let compact_key = CompactFieldKey::from_field_key(key);
        if let Some(fid) = self.reactive.fields.lookup(compact_key) {
            self.bump_compact(CompactDep::field(fid));
        }
    }

    /// 字段写入尝试代数：每次应用写入都推进，相等写入也算；
    /// 与脏依赖代数分开，避免相等写入让依赖失效。
    pub(crate) fn field_write_epoch(&self, key: crate::node::FieldKey) -> u64 {
        self.reactive
            .fields
            .write_attempt_epoch(CompactFieldKey::from_field_key(key))
    }

    /// 行删除后丢弃它的字段写入历史，并把候选回收槽位排入静默回收队列。
    pub(crate) fn purge_row_history(&mut self, rows: &[zenui_core::model::RowId]) {
        if rows.is_empty() {
            return;
        }
        self.reactive
            .fields
            .purge_rows_into(rows, &mut self.reactive.pending_field_reclaims);
        self.reactive.drain_pending_field_reclaims();
    }

    /// 记录一次应用字段写入尝试；由 `Store` 事务在提交时调用。
    ///
    /// 仅当该字段挂有已挂载的编辑器消费者时推进写尝试代数，避免未挂载行污染字段历史表。
    pub(crate) fn note_field_write(
        &mut self,
        store: zenui_core::model::StoreId,
        row: zenui_core::model::RowId,
        field: zenui_core::model::FieldId,
    ) {
        let todo = self
            .todo_store_ref()
            .filter(|todo_store| store == todo_store.id())
            .and_then(|todo_store| todo_store.key_of(row))
            .map(|todo| todo.key());
        let key = crate::node::FieldKey::new(self.id, store, Some(row), field, todo);
        self.note_field_write_attempt(key);
    }

    /// 落实一次提交的更新行尝试：仅扫描该行当前已驻留的观察字段中挂有编辑器消费者的条目。
    pub(crate) fn note_row_write_attempts(
        &mut self,
        store: zenui_core::model::StoreId,
        rows: &[zenui_core::model::RowId],
    ) {
        let store_idx = store.index();
        for &row in rows {
            let observed: Vec<u32> = self.reactive.fields.observed_ids_for_row(row).to_vec();
            for fid in observed {
                let matches_editor = self.reactive.fields.get(fid).is_some_and(|entry| {
                    entry.key.store == store_idx && entry.has_editor_consumer()
                });
                if matches_editor {
                    self.reactive.fields.bump_write_attempt_by_id(fid);
                    self.mark_editor_consumers_dirty_compact(CompactDep::field(fid));
                }
            }
        }
    }

    /// 仅当该字段当前挂有已挂载文本输入 `value` 绑定（编辑器消费者）时记录写尝试并标脏编辑器。
    pub(crate) fn note_field_write_attempt(&mut self, key: crate::node::FieldKey) {
        if let Some(fid) = self
            .reactive
            .fields
            .bump_write_attempt_if_editor(CompactFieldKey::from_field_key(key))
        {
            self.mark_editor_consumers_dirty_compact(CompactDep::field(fid));
        }
    }

    /// 最后一个编辑器或普通消费者离开字段后，按需清理写尝试记录并回收空闲字段槽位。
    pub(crate) fn release_unobserved_field_history(&mut self, dep: CompactDep) {
        let Some(fid) = dep.as_field() else {
            return;
        };
        let has_editor = self
            .reactive
            .fields
            .get(fid)
            .is_some_and(|entry| entry.has_editor_consumer());
        if !has_editor {
            self.reactive.fields.clear_write_attempt(fid);
        }
        self.reactive.defer_field_reclaim(fid);
        self.reactive.drain_pending_field_reclaims();
    }

    /// 把删除行的写入历史留到本次值阶段之后丢弃。
    pub(crate) fn queue_row_purge(&mut self, rows: &[zenui_core::model::RowId]) {
        self.pending_row_purges.extend(rows.iter().copied());
    }

    /// 值阶段结束后丢弃本帧删除行的写入历史。
    pub(crate) fn purge_queued_rows(&mut self) {
        if self.pending_row_purges.is_empty() {
            return;
        }
        let rows: Vec<zenui_core::model::RowId> = self.pending_row_purges.iter().copied().collect();
        self.pending_row_purges.clear();
        self.purge_row_history(&rows);
    }

    /// 绑定槽来源的写入尝试代数；已释放、代际不符或不存在的槽按 0 处理。
    pub(crate) fn source_write_epoch(&self, source: crate::node::SourceRef) -> u64 {
        self.reactive
            .signals_hot
            .get(source.id as usize)
            .filter(|hot| !hot.disposed() && hot.generation == source.generation)
            .map_or(0, |_| {
                self.reactive.signals_cold[source.id as usize].write_attempts
            })
    }

    /// 绑定槽来源 memo 的真实值版本（仅值变更时递增，供文本编辑器观测）。
    pub(crate) fn source_memo_value_rev(&self, source: crate::node::SourceRef) -> u64 {
        self.reactive
            .memos_hot
            .get(source.id as usize)
            .filter(|hot| !hot.disposed() && hot.generation == source.generation)
            .map_or(0, |_| {
                self.reactive.memos_value[source.id as usize].value_rev
            })
    }

    /// 绑定槽来源 memo 的结果状态版本（值或 outcome 切换时递增，供普通绑定跳评估）。
    pub(crate) fn source_memo_outcome_rev(&self, source: crate::node::SourceRef) -> u64 {
        self.reactive
            .memos_hot
            .get(source.id as usize)
            .filter(|hot| !hot.disposed() && hot.generation == source.generation)
            .map_or(0, |_| self.reactive.full_outcome_rev(source.id))
    }

    /// 旧代际句柄命中复用槽位；读取已被拒绝。
    pub(crate) fn note_stale_source(&mut self, slot: u32) {
        self.push_diagnostic(crate::runtime::RuntimeDiagnostic::StaleSource { slot });
    }

    pub(crate) fn record_fault(&mut self, operation: &'static str, phase: Phase) {
        if self.fault.is_none() {
            self.fault = Some(crate::context::ContextFault { operation, phase });
        }
    }

    /// 记录一次被拒绝的隐式创建；同一批错误只保留第一条。
    pub(crate) fn record_creation_error(&mut self, error: CreationError) {
        if self.creation_error.is_none() {
            self.creation_error = Some(error);
        }
    }
}

impl<T: ReactiveValue> zenui_view::ReadSource<T> for Signal<T> {
    fn read_once(&self) -> Result<T, zenui_view::ReadFault> {
        (*self).try_get_once()
    }

    fn read_tracked(&self) -> Result<T, zenui_view::ReadFault> {
        (*self).try_get()
    }

    fn identity(&self) -> zenui_view::ReadIdentity {
        zenui_view::ReadIdentity::Signal(self.source())
    }
}

impl<T: ReactiveValue> zenui_view::ReadSource<T> for Memo<T> {
    fn read_once(&self) -> Result<T, zenui_view::ReadFault> {
        (*self).try_get_once()
    }

    fn read_tracked(&self) -> Result<T, zenui_view::ReadFault> {
        (*self).try_get()
    }

    fn identity(&self) -> zenui_view::ReadIdentity {
        zenui_view::ReadIdentity::Memo(self.source())
    }
}

impl<T: ReactiveValue> From<Signal<T>> for zenui_view::Read<T> {
    fn from(value: Signal<T>) -> Self {
        zenui_view::Read::dynamic(Rc::new(value))
    }
}

impl<T: ReactiveValue> From<Memo<T>> for zenui_view::Read<T> {
    fn from(value: Memo<T>) -> Self {
        zenui_view::Read::dynamic(Rc::new(value))
    }
}

impl<T: ReactiveValue> From<Once<T>> for zenui_view::Read<T> {
    fn from(value: Once<T>) -> Self {
        zenui_view::Read::Once(zenui_view::OnceRead::new(value.into_inner()))
    }
}

impl From<Once<&'static str>> for zenui_view::Read<String> {
    fn from(value: Once<&'static str>) -> Self {
        zenui_view::Read::Once(zenui_view::OnceRead::new(value.into_inner().to_owned()))
    }
}

#[path = "signal_view.rs"]
mod signal_view;
