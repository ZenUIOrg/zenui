//! 响应式句柄：`Signal`、`Memo`、`Once` 与隐式/显式创建入口。
//!
//! 资源由 owner 持有并随 owner 释放；句柄是槽位加代际的 `Copy` 描述，
//! 槽位复用后旧代际读取被拒绝。`signal`/`memo` 挂到当前 owner，只在挂载期
//! 与 `Runtime::setup` 允许；事件、交付与 memo 计算里用 `signal_in`/`memo_in`
//! 显式给出 owner。读取建立依赖，`Signal::set` 在相等写入时也推进写入尝试
//! 代数，文本编辑器据此判断处理器是否处理过一次编辑。

use std::any::Any;
use std::collections::BTreeSet;
use std::fmt;
use std::marker::PhantomData;
use std::rc::Rc;

use zenui_core::{PanicInfo, catch_panic};

use crate::context::{DepKey, Phase, release_read_only, with_state, with_state_of};
use crate::owner::{CreationError, Owner};
use crate::runtime::memo_deps::MemoSlotWord;

/// 隐式创建被拒绝时返回的哨兵槽位；它不命中任何 Signal/Memo cell。
pub(crate) const REJECTED_SOURCE: u32 = u32::MAX;

/// 可参与响应式图的值：可克隆，并有值语义相等。
///
/// `Signal`、`Memo` 与 `Read` 都用这个 bound。相等判断发生在类型擦除之后
/// 的重算边界：值相等的 memo 不推进 revision，也不标脏下游。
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
/// [`memo`] 用 `T: ReactiveValue` 生成这个适配器；内部缓存只持有
/// `Box<dyn Any>`，因此下游抑制不依赖调用方再次提供类型。
pub trait MemoCompute {
    /// 执行一次计算，返回值以类型擦除形式交给 memo 缓存。
    fn call(&self) -> Box<dyn Any>;

    /// 比较同一 memo 的新旧值；任一值类型不符都是内部契约错误。
    fn eq(&self, old: &dyn Any, new: &dyn Any) -> bool;
}

struct TypedMemoCompute<T> {
    compute: Box<dyn Fn() -> T>,
}

impl<T: ReactiveValue> MemoCompute for TypedMemoCompute<T> {
    fn call(&self) -> Box<dyn Any> {
        Box::new((self.compute)())
    }

    fn eq(&self, old: &dyn Any, new: &dyn Any) -> bool {
        let old = old.downcast_ref::<T>().expect("memo old value type");
        let new = new.downcast_ref::<T>().expect("memo new value type");
        old.equivalent(new)
    }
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

impl<T: ReactiveValue> Signal<T> {
    /// 读取当前值并注册依赖。
    ///
    /// # Panics
    ///
    /// 所属 owner 已释放时 panic；在 `Memo` 计算中读取已释放的源也 panic。
    /// 可失败读取请使用 `Read`/`Field` 的 fault 路径。
    pub fn get(self) -> T {
        match with_state_of(self.runtime, |state| {
            state.try_read_signal(self.id, self.generation, true)
        }) {
            Ok(value) => value,
            Err(zenui_view::ReadFault::Disposed) => {
                panic!("signal belongs to a disposed owner")
            }
            Err(fault) => panic!("signal read failed: {fault}"),
        }
    }

    /// 可失败追踪读取：注册依赖，所属 owner 已释放时返回 `ReadFault::Disposed` 而不 panic。
    pub fn try_get(self) -> Result<T, zenui_view::ReadFault> {
        with_state_of(self.runtime, |state| {
            state.try_read_signal(self.id, self.generation, true)
        })
    }

    /// setup 阶段的一次性读取：不注册依赖，读取失败返回 typed fault。
    pub fn try_get_once(self) -> Result<T, zenui_view::ReadFault> {
        with_state_of(self.runtime, |state| {
            state.try_read_signal(self.id, self.generation, false)
        })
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
        with_state_of(self.runtime, |state| {
            state.write_signal(self.id, self.generation, value)
        });
    }

    /// 只读作用域：内部的 setter 与模型事务在改动前被拒绝。
    ///
    /// # Panics
    ///
    /// 与 [`Signal::get`] 相同：所属 owner 已释放时 panic；被拒绝的隐式
    /// 创建返回的哨兵句柄也走这条读取路径，panic 消息同为 disposed owner。
    pub fn with<R>(self, f: impl FnOnce(&T) -> R) -> R {
        struct Guard {
            runtime: u32,
        }
        impl Drop for Guard {
            fn drop(&mut self) {
                release_read_only(self.runtime);
            }
        }

        let _guard = Guard {
            runtime: self.runtime,
        };
        let value = with_state_of(self.runtime, |state| {
            state.read_only += 1;
            state.read_signal(self.id, self.generation, true)
        });
        f(&value)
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
/// 依赖，重算只在依赖推进后进行。计算闭包 panic 会毒化该 memo 并保留最后
/// 已提交值；[`Memo::get`] 按最后值规则报告，
/// [`Memo::last_panic`] 给出 typed 诊断。只能经 [`memo`] 或 [`memo_in`] 创建。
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
    /// 读取 memo 的当前值（必要时重算）并注册依赖。
    ///
    /// # Panics
    ///
    /// 所属 owner 已释放、计算闭包 panic 且没有最后值、或读到计算中的自身
    /// （memo 环）时 panic。绑定求值不走这条路径：它把同一情况转成
    /// [`zenui_view::ReadFault`] 并保留最后已提交值。
    pub fn get(self) -> T {
        match self.read_result(true, false) {
            Ok(value) => value,
            Err(zenui_view::ReadFault::Disposed) => {
                panic!("memo belongs to a disposed owner")
            }
            Err(zenui_view::ReadFault::GraphCycle) => {
                panic!("memo {} was read while computing (cycle)", self.id)
            }
            Err(zenui_view::ReadFault::ComputedPanicked) => {
                // 没有最后值时保留 compute panic 的诊断文本，调用方仍能看到
                // 用户闭包失败的原因；可失败读取则返回 typed ComputedPanicked。
                if let Some(panic) = self.last_panic() {
                    panic!("memo {} is poisoned: {panic}", self.id)
                }
                panic!("memo {} is poisoned and has no committed value", self.id)
            }
            Err(zenui_view::ReadFault::FieldMissing(error)) => {
                unreachable!("a memo read cannot produce a field fault: {error}")
            }
        }
    }

    /// 可失败追踪读取：向上游 memo 注册依赖，失败返回 typed fault 而不 panic。
    pub fn try_get(self) -> Result<T, zenui_view::ReadFault> {
        self.read_result(true, false)
    }

    /// setup 阶段的一次性读取：不向上游 memo 注册依赖，失败返回 typed fault。
    pub fn try_get_once(self) -> Result<T, zenui_view::ReadFault> {
        self.read_result(false, false)
    }

    /// 严格追踪读取：在 `memo` 计算中注册依赖，毒化 memo 即使保留最后值也返回 typed fault。
    ///
    /// 内部过渡缝隙，仅供 `zenui-ui` 安全门控实现使用；后续统一并入 Outcome-as-a-Value 读 API。
    #[doc(hidden)]
    pub fn try_get_strict(self) -> Result<T, zenui_view::ReadFault> {
        self.read_result(true, true)
    }

    /// 严格一次性读取：不注册依赖，毒化 memo 即使保留最后值也返回 typed fault。
    ///
    /// 内部过渡缝隙，仅供 `zenui-ui` 安全门控实现使用；后续统一并入 Outcome-as-a-Value 读 API。
    #[doc(hidden)]
    pub fn try_get_once_strict(self) -> Result<T, zenui_view::ReadFault> {
        self.read_result(false, true)
    }

    /// 绑定求值读取：毒化 memo 即使保留最后值也返回 typed fault。
    pub(crate) fn try_read_binding(self) -> Result<T, zenui_view::ReadFault> {
        self.read_result(false, true)
    }

    /// memo 读取的唯一实现；`track` 决定是否向正在计算的父 memo 注册依赖，
    /// `fault_on_poison` 决定毒化且仍有最后值时返回旧值还是 `ComputedPanicked`。
    fn read_result(self, track: bool, fault_on_poison: bool) -> Result<T, zenui_view::ReadFault> {
        // 差分 oracle：绕过生产 memo 缓存与 dirty 标记，按 oracle 自己的
        // 拓扑重算值；生产缓存必须保持原样，否则比较的两个结果会互相污染。
        #[cfg(feature = "test-support")]
        if let Some(result) =
            crate::test_support::memo_read::<T>(self.runtime, self.id, self.generation)
        {
            return result;
        }
        let ready = with_state_of(self.runtime, |state| {
            let result =
                state.memo_try_ready_mode::<T>(self.id, self.generation, track, fault_on_poison)?;
            if result.is_some() && track && state.phase == Phase::Memo {
                state.note_dep(DepKey::Memo(self.id));
            }
            Ok::<_, zenui_view::ReadFault>(result)
        })?;
        if let Some(value) = ready {
            return Ok(value);
        }
        let (compute, previous) = with_state_of(self.runtime, |state| {
            state.begin_memo_with_track(self.id, track)
        });
        match catch_panic(|| compute.call()) {
            Ok(value) => with_state_of(self.runtime, |state| {
                if let Some(transient) =
                    state.finish_memo_or_transient(self.id, value, previous, compute)
                {
                    return Ok(*transient.downcast::<T>().expect("memo value type"));
                }
                if track && state.phase == Phase::Memo {
                    state.note_dep(DepKey::Memo(self.id));
                }
                Ok(state.memo_value(self.id))
            }),
            Err(panic) => with_state_of(self.runtime, |state| {
                if state.abort_memo_checked(self.id, panic, previous) {
                    return Err(zenui_view::ReadFault::GraphCycle);
                }
                let index = state.memo_index(self.id);
                let word = state.memos[index].word;
                if word.disposed() || state.memos[index].generation != self.generation {
                    return Err(zenui_view::ReadFault::Disposed);
                }
                let is_cycle = word.cycle();
                if track && state.phase == Phase::Memo && state.caller_can_track_memo(self.id) {
                    state.note_dep(DepKey::Memo(self.id));
                }
                let fault = if is_cycle {
                    zenui_view::ReadFault::GraphCycle
                } else {
                    zenui_view::ReadFault::ComputedPanicked
                };
                // 严格读与环路中止直接向上传播 fault：环内节点即便残留旧缓存值也不能
                // 喂给正在计算的环路调用方；非严格普通 panic 直接读取已提交缓存值，
                // 绝不重入 `memo_try_ready_mode` 以免误清刚写入的毒化标志。
                if fault_on_poison || is_cycle {
                    return Err(fault);
                }
                match state.memos[index].value.as_ref() {
                    Some(value) => Ok(value.downcast_ref::<T>().expect("memo value type").clone()),
                    None => Err(fault),
                }
            }),
        }
    }

    /// 该 memo 最近一次被捕获的 compute panic。
    ///
    /// 毒化只影响这个 memo：依赖变化或成功重算会清除它。读取仍遵循
    /// [`Memo::get`] 的最后值规则，本方法是这个切片的 typed 诊断出口。
    pub fn last_panic(self) -> Option<PanicInfo> {
        with_state_of(self.runtime, |state| {
            let cell = state.memos.get(state.memo_index(self.id))?;
            if cell.generation != self.generation || !cell.word.poisoned() {
                return None;
            }
            state.memo_panics.get(&self.id).cloned()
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
    let (runtime, created) = with_state(|state| {
        let runtime = state.id;
        (runtime, state.create_signal(Box::new(value)))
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
    let erased: Rc<dyn MemoCompute> = Rc::new(TypedMemoCompute {
        compute: Box::new(compute),
    });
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
    let Some(state) = crate::context::current_state() else {
        return Err(CreationError::NoRuntime);
    };
    let created = {
        let mut borrowed = state.borrow_mut();
        borrowed.create_signal_in(owner, Box::new(value))
    };
    crate::runtime::drain_disposals(&state);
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
    let erased: Rc<dyn MemoCompute> = Rc::new(TypedMemoCompute {
        compute: Box::new(compute),
    });
    let Some(state) = crate::context::current_state() else {
        return Err(CreationError::NoRuntime);
    };
    let created = {
        let mut borrowed = state.borrow_mut();
        borrowed.create_memo_in(owner, erased)
    };
    crate::runtime::drain_disposals(&state);
    created.map(|(id, generation)| Memo {
        runtime: owner.runtime_id(),
        id,
        generation,
        _marker: PhantomData,
        _not_send: PhantomData,
    })
}

use self::signal_cycle::{DepsStatus, PoisonDepsState};

#[derive(Clone, Copy)]
enum CyclePeerSkip {
    None,
    PoisonedOnly,
    SettledOrPoisoned,
}

/// 正在求值的 memo 栈帧：记录本次读取的依赖、进入边界是否追踪、是否命中跨未追踪环，
/// 以及本帧内被推入 `cycle=true` 的同伴节点（供帧事后转为瞬态退出时事务性回滚）。
pub(crate) struct ComputingFrame {
    pub(crate) memo: u32,
    pub(crate) deps: Vec<DepKey>,
    pub(crate) tracked_from_parent: bool,
    pub(crate) hit_untracked_cycle: bool,
    pub(crate) cycle_entry: bool,
    pub(crate) tainted_cycle_peers: Vec<u32>,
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
    let Some(state) = crate::context::current_state() else {
        return Err(CreationError::NoRuntime);
    };
    let result = {
        let mut borrowed = state.borrow_mut();
        borrowed.push_cleanup_in(owner, cleanup)
    };
    crate::runtime::drain_disposals(&state);
    result
}

/// 类型擦除值的诊断字节估算。
///
/// `String` 按容量计——它是 SDK 主要的事实堆值；其他类型按具体值的
/// inline 大小计，`Rc<dyn Any>` 的分配再算两个计数 word。共享投影
/// （`RowSet`）的缓冲由 `MemoryReport::rowset_bytes` 单列，这里只算句柄。
fn erased_value_bytes(value: &dyn Any) -> usize {
    let payload = match value.downcast_ref::<String>() {
        Some(text) => text.capacity(),
        None => std::mem::size_of_val(value),
    };
    payload + 2 * std::mem::size_of::<usize>()
}

pub(crate) struct SignalCell {
    pub(crate) value: Rc<dyn Any>,
    /// 应用写入代数。相等写入同样推进：文本编辑器据此判断处理器是否处理过
    /// 一次编辑，而不是比较写入前后的值。
    pub(crate) writes: u64,
    pub(crate) disposed: bool,
    /// 槽位复用代际；旧句柄必须与当前代际一致才能读写。
    pub(crate) generation: u32,
    /// 值自身的诊断字节估算；内存门禁按 live 槽累加。
    pub(crate) value_bytes: usize,
}

pub(crate) struct MemoCell {
    pub(crate) compute: Option<Rc<dyn MemoCompute>>,
    pub(crate) value: Option<Rc<dyn Any>>,
    /// 计算值变化时推进的代数。值绑定用它近似“处理器写过绑定”；
    /// 相等写入无法与推迟写入区分。
    pub(crate) revision: u64,
    /// 槽位复用代际；旧句柄必须与当前代际一致才能读取。
    pub(crate) generation: u32,
    /// 依赖列表句柄与热标志；`Vec` 与 `PanicInfo` 已移出槽位。
    pub(crate) word: MemoSlotWord,
}

const _: () = assert!(std::mem::size_of::<MemoCell>() == 48);

impl MemoCell {
    pub(crate) fn new(compute: Rc<dyn MemoCompute>, deps: u32) -> Self {
        Self {
            compute: Some(compute),
            value: None,
            revision: 0,
            generation: 0,
            word: MemoSlotWord::new(deps),
        }
    }

    /// 已提交值的诊断字节估算。
    ///
    /// 报告按需从已提交值重算：值替换时同步更新字段没有意义的冗余状态，
    /// 槽位也不为诊断付 8 B。判定规则与 Signal 相同（`String` 按容量计）。
    pub(crate) fn value_bytes(&self) -> usize {
        self.value.as_deref().map_or(0, erased_value_bytes)
    }
}

impl crate::runtime::State {
    fn signal_index(&self, id: u32) -> usize {
        id as usize
    }

    fn memo_index(&self, id: u32) -> usize {
        id as usize
    }

    /// 隐式创建：owner 与阶段由当前作用域决定；拒绝时记录 typed 错误。
    ///
    /// 被拒绝的 `value` 不在借用内析构：它登记到
    /// [`crate::runtime::State::pending_value_drops`]，由公开入口在借用之外
    /// 的 [`crate::runtime::drain_disposals`] 析构。用户 `Drop` 里的重入读取
    /// 因此不会命中 `RefCell` borrow panic，单条 panic 收敛为
    /// `CleanupPanicked`。
    pub(crate) fn create_signal(
        &mut self,
        value: Box<dyn Any>,
    ) -> Result<(u32, u32), CreationError> {
        let owner = match self.implicit_creation_owner() {
            Ok(owner) => owner,
            Err(error) => {
                self.record_creation_error(error);
                self.defer_rejected_value(value);
                return Err(error);
            }
        };
        let (id, generation) = self.alloc_signal(value);
        self.attach_to_owner_id(owner, crate::runtime::Resource::Signal(id, generation));
        Ok((id, generation))
    }

    /// 显式 owner 创建：事件处理器、任务交付与 memo 计算里的合法路径。
    ///
    /// 拒绝时 `value` 的析构规则同 [`State::create_signal`]：登记到延迟析构
    /// 队列，在 State 借用之外执行。
    pub(crate) fn create_signal_in(
        &mut self,
        owner: Owner,
        value: Box<dyn Any>,
    ) -> Result<(u32, u32), CreationError> {
        if let Err(error) = self.validate_owner(owner) {
            self.defer_rejected_value(value);
            return Err(error);
        }
        let (id, generation) = self.alloc_signal(value);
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

    fn alloc_signal(&mut self, value: Box<dyn Any>) -> (u32, u32) {
        let value_bytes = erased_value_bytes(&*value);
        if let Some(id) = self.free_signals.pop() {
            let cell = &mut self.signals[id as usize];
            debug_assert!(cell.generation != u32::MAX, "retired slots never return");
            let generation = cell.generation.wrapping_add(1);
            *cell = SignalCell {
                value: Rc::from(value),
                writes: 0,
                disposed: false,
                generation,
                value_bytes,
            };
            (id, generation)
        } else {
            let id = u32::try_from(self.signals.len()).expect("signal arena exhausted");
            self.signals.push(SignalCell {
                value: Rc::from(value),
                writes: 0,
                disposed: false,
                generation: 0,
                value_bytes,
            });
            (id, 0)
        }
    }

    pub(crate) fn read_signal<T: ReactiveValue>(
        &mut self,
        id: u32,
        generation: u32,
        track: bool,
    ) -> T {
        match self.try_read_signal(id, generation, track) {
            Ok(value) => value,
            Err(zenui_view::ReadFault::Disposed) => {
                panic!("signal belongs to a disposed owner")
            }
            Err(fault) => panic!("signal read failed: {fault}"),
        }
    }

    pub(crate) fn try_read_signal<T: ReactiveValue>(
        &mut self,
        id: u32,
        generation: u32,
        track: bool,
    ) -> Result<T, zenui_view::ReadFault> {
        // 被拒绝的隐式创建返回哨兵句柄；它不命中任何 cell，读取按 Disposed 拒绝。
        let Some(cell) = self.signals.get(self.signal_index(id)) else {
            return Err(zenui_view::ReadFault::Disposed);
        };
        if cell.disposed {
            return Err(zenui_view::ReadFault::Disposed);
        }
        if cell.generation != generation {
            if id != REJECTED_SOURCE {
                self.note_stale_source(id);
            }
            return Err(zenui_view::ReadFault::Disposed);
        }
        let cell = &self.signals[self.signal_index(id)];
        let value = cell
            .value
            .downcast_ref::<T>()
            .unwrap_or_else(|| panic!("signal {id} has a different value type"))
            .clone();
        if track && self.phase == Phase::Memo {
            self.note_dep(DepKey::Signal(id));
        }
        Ok(value)
    }

    /// 运行时内部选择器结算专用布尔写入：跳过阶段门禁并使用零堆分配共享单例。
    /// 返回 `true` 表示信号值确实发生翻转并标脏了下游，`false` 表示值未变或已释放。
    pub(crate) fn write_bool_signal_internal(
        &mut self,
        id: u32,
        generation: u32,
        value: bool,
    ) -> bool {
        let index = self.signal_index(id);
        let Some(cell) = self.signals.get(index) else {
            return false;
        };
        if cell.disposed || cell.generation != generation {
            return false;
        }
        if cell
            .value
            .downcast_ref::<bool>()
            .is_some_and(|current| *current == value)
        {
            return false;
        }
        let shared = if value {
            Rc::clone(&self.bool_true)
        } else {
            Rc::clone(&self.bool_false)
        };
        let cell = &mut self.signals[index];
        cell.writes = cell.writes.wrapping_add(1);
        cell.value_bytes = erased_value_bytes(&*shared);
        cell.value = shared;
        self.bump(DepKey::Signal(id));
        true
    }

    /// 写入 Signal；每次拒绝与等值写入都先把值登记到延迟析构队列。
    ///
    /// `value` 不在 State 借用内析构（当 `needs_drop::<T>()` 为真时）：公开入口
    /// `Signal::set` 在借用之外调用
    /// [`crate::runtime::drain_disposals`]。用户 `Drop` 里的重入读取因此不会
    /// 命中 `RefCell` borrow panic，单条 panic 收敛为 `CleanupPanicked`。
    /// 被接受的写入语义不变。
    pub(crate) fn write_signal<T: ReactiveValue>(&mut self, id: u32, generation: u32, value: T) {
        if !matches!(self.phase, Phase::Event | Phase::Delivery)
            || self.read_only > 0
            || self.disposing > 0
        {
            // 结构 staging 的写入由 StructureWriteRejected 单独报告；不再
            // 同时留下 Context fault，避免同一拒绝以两种错误重复出现。
            if !self.note_rejected_write("Signal::set") {
                self.record_fault("Signal::set", self.phase);
            }
            if std::mem::needs_drop::<T>() {
                self.defer_value_drop(Some(value));
            }
            return;
        }
        let index = self.signal_index(id);
        let Some(cell) = self.signals.get(index) else {
            self.record_fault("Signal::set", self.phase);
            if std::mem::needs_drop::<T>() {
                self.defer_value_drop(Some(value));
            }
            return;
        };
        if cell.disposed || cell.generation != generation {
            self.record_fault("Signal::set", self.phase);
            if std::mem::needs_drop::<T>() {
                self.defer_value_drop(Some(value));
            }
            return;
        }
        let equal = {
            let cell = &self.signals[index];
            let current = cell
                .value
                .downcast_ref::<T>()
                .unwrap_or_else(|| panic!("signal {id} has a different value type"));
            current.equivalent(&value)
        };
        // 相等写入不改变值，但仍是应用对这次写入的处理；编辑器依赖这个区别。
        self.signals[index].writes = self.signals[index].writes.wrapping_add(1);
        if equal {
            // 只有文本输入的 value 绑定需要重新观察一次写入尝试。
            self.mark_editor_consumers_dirty(DepKey::Signal(id));
            // `needs_drop::<T>()` 为假时析构不可重入，跳过装箱与延迟析构。
            if std::mem::needs_drop::<T>() {
                self.defer_value_drop(Some(value));
            }
            return;
        }
        let value_bytes = erased_value_bytes(&value);
        let old = std::mem::replace(&mut self.signals[index].value, Rc::new(value));
        self.signals[index].value_bytes = value_bytes;
        if std::mem::needs_drop::<T>() {
            self.pending_value_drops.push(Box::new(old));
        }
        self.bump(DepKey::Signal(id));
    }

    /// 隐式创建 memo；规则与 [`State::create_signal`] 相同。
    ///
    /// 被拒绝的 `compute` 与被拒绝的 Signal 值走同一条延迟析构队列。
    pub(crate) fn create_memo(
        &mut self,
        compute: Rc<dyn MemoCompute>,
    ) -> Result<(u32, u32), CreationError> {
        let owner = match self.implicit_creation_owner() {
            Ok(owner) => owner,
            Err(error) => {
                self.record_creation_error(error);
                self.defer_value_drop(Some(compute));
                return Err(error);
            }
        };
        let (id, generation) = self.alloc_memo(compute);
        self.attach_to_owner_id(owner, crate::runtime::Resource::Memo(id, generation));
        Ok((id, generation))
    }

    /// 显式 owner 创建 memo；memo 计算内需要派生 memo 时使用。
    ///
    /// 拒绝时 `compute` 的析构规则同 [`State::create_signal_in`]。
    pub(crate) fn create_memo_in(
        &mut self,
        owner: Owner,
        compute: Rc<dyn MemoCompute>,
    ) -> Result<(u32, u32), CreationError> {
        if let Err(error) = self.validate_owner(owner) {
            self.defer_value_drop(Some(compute));
            return Err(error);
        }
        let (id, generation) = self.alloc_memo(compute);
        self.attach_to_owner_id(owner.slot(), crate::runtime::Resource::Memo(id, generation));
        Ok((id, generation))
    }

    #[inline]
    fn enqueue_dirty_memo(&mut self, index: usize, id: u32) {
        if !self.memos[index].word.in_dirty_queue() {
            self.memos[index].word.set_in_dirty_queue(true);
            self.dirty_memos.push(id);
        }
    }

    fn alloc_memo(&mut self, compute: Rc<dyn MemoCompute>) -> (u32, u32) {
        let deps = self.memo_deps.alloc();
        let (id, generation) = if let Some(id) = self.free_memos.pop() {
            let cell = &mut self.memos[id as usize];
            let was_in_queue = cell.word.in_dirty_queue();
            let generation = cell.generation.wrapping_add(1);
            *cell = MemoCell::new(compute, deps);
            cell.generation = generation;
            cell.word.set_in_dirty_queue(was_in_queue);
            (id, generation)
        } else {
            let id = u32::try_from(self.memos.len()).expect("memo arena exhausted");
            self.memos.push(MemoCell::new(compute, deps));
            (id, 0)
        };
        self.enqueue_dirty_memo(id as usize, id);
        self.subtree_structure.created_memo_epoch =
            self.subtree_structure.created_memo_epoch.wrapping_add(1);
        (id, generation)
    }

    /// 当前正在求值的父 memo 是否允许记录对 `target` 的反向依赖边。
    ///
    /// 只要父 memo 不是 `target` 本身即记录依赖边（`reverse` 与 `memo_deps` 的所有
    /// 图遍历均带已访问集合防环）：这样环外严格读下游（如 fail-closed 安全门控包装
    /// memo）以及多节点环的内部参与者，都能在上游解除异常后收到失效并自动恢复。
    fn caller_can_track_memo(&self, target: u32) -> bool {
        self.computing
            .last()
            .is_some_and(|frame| frame.memo != target)
    }

    fn memo_try_ready_mode<T: ReactiveValue>(
        &mut self,
        id: u32,
        generation: u32,
        track: bool,
        fault_on_poison: bool,
    ) -> Result<Option<T>, zenui_view::ReadFault> {
        let index = self.memo_index(id);
        // 被拒绝的隐式创建返回哨兵句柄；读取按 Disposed 拒绝。
        let Some(cell) = self.memos.get(index) else {
            return Err(zenui_view::ReadFault::Disposed);
        };
        if cell.word.disposed() {
            return Err(zenui_view::ReadFault::Disposed);
        }
        if cell.generation != generation {
            if id != REJECTED_SOURCE {
                self.note_stale_source(id);
            }
            return Err(zenui_view::ReadFault::Disposed);
        }
        if self.memos[index].word.computing() {
            let start = self
                .computing
                .iter()
                .rposition(|frame| frame.memo == id)
                .unwrap_or(0);
            if let Some(boundary) = self.transient_boundary_for(start) {
                // 跨越了父帧的非追踪 `try_get_once()` 边界，或区间内已有受污染的瞬态帧：
                // 从最外层瞬态边界到栈顶全部标为瞬态环，防止提交伪环、伪毒化或兜底缓存。
                self.mark_untracked_computing_frames(boundary);
                return Err(zenui_view::ReadFault::GraphCycle);
            }
            if track && self.phase == Phase::Memo {
                // 仅当从 `id` 到当前读取的整条链全为追踪边且区间内无瞬态环污染时，
                // 才持久化 `cycle=true` 与依赖边，并把内层同伴登记在 `computing[start]` 供回滚。
                let cycle: Vec<u32> = self.computing[start..]
                    .iter()
                    .map(|frame| frame.memo)
                    .collect();
                for &memo in &cycle {
                    self.set_memo_cycle(memo as usize, true);
                }
                self.computing[start].cycle_entry = true;
                self.computing[start]
                    .tainted_cycle_peers
                    .extend(cycle.iter().copied().skip(1));
                if self.caller_can_track_memo(id) {
                    self.note_dep(DepKey::Memo(id));
                }
            }
            return Err(zenui_view::ReadFault::GraphCycle);
        }
        if self.memos[index].word.poisoned() {
            // 区分三种上游状态：未毒化的非计算中脏/已释放上游（旧毒化过期，清除重算）、
            // 命中当前计算栈祖先（活跃环路，直接标记环成员并返回 GraphCycle，不喂旧缓存也不清毒化）、
            // 其余情况保持已毒化稳态。
            match self.poison_deps_state(id) {
                PoisonDepsState::Retry => {
                    let index = self.memo_index(id);
                    self.memos[index].word.set_recovering_poison(true);
                    self.memos[index].word.set_poisoned(false);
                    self.set_memo_cycle(index, false);
                    self.wave_cycle_roots.remove(&id);
                    self.memos[index].word.set_dirty(true);
                    self.enqueue_dirty_memo(index, id);
                    self.memo_panics.remove(&id);
                    return Ok(None);
                }
                PoisonDepsState::HitsComputing {
                    min_tracked,
                    min_untracked_boundary,
                } => {
                    if let Some(boundary) = min_untracked_boundary {
                        self.mark_untracked_computing_frames(boundary);
                        return Err(zenui_view::ReadFault::GraphCycle);
                    }
                    if let Some(start) = min_tracked
                        && track
                        && self.phase == Phase::Memo
                    {
                        let tracked_root = self.tracked_computing_root();
                        let cycle: Vec<u32> = self.computing[start..]
                            .iter()
                            .map(|frame| frame.memo)
                            .collect();
                        for &memo in &cycle {
                            self.set_memo_cycle(memo as usize, true);
                        }
                        self.computing[start].cycle_entry = true;
                        self.computing[start]
                            .tainted_cycle_peers
                            .extend(cycle.iter().copied().skip(1));
                        let members = self.collect_poisoned_cycle_members(id, tracked_root);
                        if self.caller_can_track_memo(id) {
                            self.note_dep(DepKey::Memo(id));
                        }
                        let mut transitioned = Vec::new();
                        for member in members {
                            let member_idx = self.memo_index(member);
                            let was_cycle = self.memos[member_idx].word.cycle();
                            self.set_memo_cycle(member_idx, true);
                            if !was_cycle {
                                transitioned.push(member);
                            }
                        }
                        self.computing[start]
                            .tainted_cycle_peers
                            .extend(transitioned.iter().copied());
                        for member in transitioned {
                            self.mark_consumers_dirty(DepKey::Memo(member));
                            self.invalidate_dependents_mode(
                                DepKey::Memo(member),
                                CyclePeerSkip::PoisonedOnly,
                            );
                        }
                    }
                    return Err(zenui_view::ReadFault::GraphCycle);
                }
                PoisonDepsState::Settled => {}
            }
            let is_cycle = self.memos[index].word.cycle();
            // 环外下游（例如 fail-closed 严格读包装 memo）在读取毒化/环路上游时仍须
            // 保留依赖边，否则上游解除异常后下游不会重算恢复。
            if track && self.phase == Phase::Memo && self.caller_can_track_memo(id) {
                self.note_dep(DepKey::Memo(id));
            }
            if fault_on_poison || is_cycle {
                return Err(if is_cycle {
                    zenui_view::ReadFault::GraphCycle
                } else {
                    zenui_view::ReadFault::ComputedPanicked
                });
            }
            if let Some(value) = &self.memos[index].value {
                return Ok(Some(
                    value.downcast_ref::<T>().expect("memo value type").clone(),
                ));
            }
            return Err(if is_cycle {
                zenui_view::ReadFault::GraphCycle
            } else {
                zenui_view::ReadFault::ComputedPanicked
            });
        }
        let cell = &self.memos[index];
        if cell.word.dirty() {
            return Ok(None);
        }
        // 失效只标直接消费者，因此一个仍 clean 的下游可能藏着已脏的上游。
        // 若唯一未结算原因是命中活动计算栈且当前读取未形成全追踪闭环（例如非追踪
        // `try_get_once()`），直接返回 `GraphCycle` 而不标脏或重算该 clean memo。
        match self.memo_deps_status(id) {
            DepsStatus::Settled => {}
            DepsStatus::NeedsRecompute => {
                let index = self.memo_index(id);
                self.wave_cycle_roots.remove(&id);
                self.memos[index].word.set_dirty(true);
                self.enqueue_dirty_memo(index, id);
                return Ok(None);
            }
            DepsStatus::HitsComputing {
                min_tracked,
                min_untracked_boundary,
            } => {
                if let Some(boundary) = min_untracked_boundary {
                    self.mark_untracked_computing_frames(boundary);
                    return Err(zenui_view::ReadFault::GraphCycle);
                }
                if min_tracked.is_some() && track && self.phase == Phase::Memo {
                    let index = self.memo_index(id);
                    self.memos[index].word.set_dirty(true);
                    self.enqueue_dirty_memo(index, id);
                    return Ok(None);
                }
                return Err(zenui_view::ReadFault::GraphCycle);
            }
        }
        let cell = &self.memos[index];
        Ok(cell
            .value
            .as_ref()
            .map(|value| value.downcast_ref::<T>().expect("memo value type").clone()))
    }

    /// flush 前的 memo worklist：反复结算脏 memo，直到没有可重算的节点。
    ///
    /// 毒化且依赖未变的 memo 跳过；依赖变化会先清除 poison 再标脏。
    pub(crate) fn next_dirty_live_memo(&self, live: &BTreeSet<u32>) -> Option<u32> {
        live.iter().copied().find(|id| {
            let cell = &self.memos[self.memo_index(*id)];
            cell.word.dirty()
                && !cell.word.disposed()
                && !cell.word.computing()
                && !cell.word.poisoned()
        })
    }

    /// 无 quarantine 时的 O(dirty) 活 memo 选择器：仅从 `dirty_memos` 出发沿反向边
    /// 验证是否可达已挂载消费者或存活选择器，避免遍历整棵挂载树。
    pub(crate) fn next_dirty_live_memo_fast(&mut self) -> Option<u32> {
        let mut best: Option<u32> = None;
        let mut write = 0usize;
        let len = self.dirty_memos.len();
        for read in 0..len {
            let id = self.dirty_memos[read];
            let index = self.memo_index(id);
            let Some(cell) = self.memos.get_mut(index) else {
                continue;
            };
            if !cell.word.dirty() || cell.word.disposed() {
                cell.word.set_in_dirty_queue(false);
                continue;
            }
            // 保留仍 dirty 的条目（如毒化或暂未消费的惰性 memo），顺带压紧 vec。
            self.dirty_memos[write] = id;
            write += 1;
            if cell.word.computing() || cell.word.poisoned() {
                continue;
            }
            if best.is_some_and(|current| id >= current) {
                continue;
            }
            if self.memo_reaches_live_consumer(id) {
                best = Some(id);
            }
        }
        self.dirty_memos.truncate(write);
        best
    }

    pub(crate) fn memo_value<T: ReactiveValue>(&mut self, id: u32) -> T {
        let cell = &self.memos[self.memo_index(id)];
        cell.value
            .as_ref()
            .expect("memo was not computed")
            .downcast_ref::<T>()
            .expect("memo value type")
            .clone()
    }

    pub(crate) fn begin_memo(&mut self, id: u32) -> (Rc<dyn MemoCompute>, Phase) {
        self.begin_memo_with_track(id, false)
    }

    fn begin_memo_with_track(&mut self, id: u32, track: bool) -> (Rc<dyn MemoCompute>, Phase) {
        let index = self.memo_index(id);
        let cell = &mut self.memos[index];
        assert!(!cell.word.disposed(), "memo belongs to a disposed owner");
        assert!(!cell.word.computing(), "memo {id} is already computing");
        let compute = cell
            .compute
            .as_ref()
            .expect("memo compute closure is present")
            .clone();
        cell.word.set_computing(true);
        self.set_memo_cycle(index, false);
        let previous = self.phase;
        let tracked_from_parent = track && previous == Phase::Memo && !self.computing.is_empty();
        self.phase = Phase::Memo;
        self.computing.push(ComputingFrame {
            memo: id,
            deps: Vec::new(),
            tracked_from_parent,
            hit_untracked_cycle: false,
            cycle_entry: false,
            tainted_cycle_peers: Vec::new(),
        });
        (compute, previous)
    }

    /// 本轮依赖集整体替换旧依赖；只有值变化才使下游失效。
    /// 依赖边用于定向标脏，避免无关节点重新求值。
    pub(crate) fn finish_memo(
        &mut self,
        id: u32,
        value: Box<dyn Any>,
        previous_phase: Phase,
        compute: Rc<dyn MemoCompute>,
    ) {
        let _ = self.finish_memo_or_transient(id, value, previous_phase, compute);
    }

    fn finish_memo_or_transient(
        &mut self,
        id: u32,
        value: Box<dyn Any>,
        previous_phase: Phase,
        compute: Rc<dyn MemoCompute>,
    ) -> Option<Box<dyn Any>> {
        self.phase = previous_phase;
        self.memo_recomputes = self.memo_recomputes.saturating_add(1);
        let frame = self.computing.pop().expect("memo compute stack");
        let index = self.memo_index(id);
        if frame.hit_untracked_cycle {
            // 本帧因跨未追踪 `try_get_once()` 边界命中祖先而拿到了临时兜底值：保留原缓存
            // 与 dirty 状态，待祖先退出后由结算回路或后续读取重算真实值。
            let cell = &mut self.memos[index];
            cell.word.set_computing(false);
            cell.word.set_dirty(true);
            cell.compute = Some(compute);
            self.set_memo_cycle(index, false);
            self.wave_cycle_roots.remove(&id);
            self.enqueue_dirty_memo(index, id);
            self.subtree_structure.dirty_memo_epoch =
                self.subtree_structure.dirty_memo_epoch.wrapping_add(1);
            let stamp = self.alloc_inv_walk_stamp();
            self.mark_consumers_dirty(DepKey::Memo(id));
            self.inv_walk_seen[index] = stamp;
            self.inv_walk_stack.push(id);
            self.flush_inv_walk_consumers(stamp);
            self.release_transient_tainted_peers(frame.tainted_cycle_peers);
            return Some(value);
        }
        let cell = &mut self.memos[index];
        cell.word.set_computing(false);
        cell.word.set_dirty(false);
        // 相等比较由 compute 的类型擦除适配器完成；缓存只保存 Any。
        let changed = match &cell.value {
            Some(current) => !compute.eq(&**current, &*value),
            None => true,
        };
        let was_poisoned = cell.word.poisoned() || cell.word.recovering_poison();
        cell.compute = Some(compute);
        if was_poisoned {
            cell.word.set_poisoned(false);
            cell.word.set_recovering_poison(false);
            self.memo_panics.remove(&id);
        }
        // `begin_memo_with_track` 已在求值入口清零 `cycle`；若此刻仍为 `true`，说明本帧
        // 通过 `try_get` 捕获并提交了依赖环内的兜底结果，保留标记以便后续断环或外层瞬态回滚唤醒。
        if changed {
            cell.revision = cell.revision.wrapping_add(1);
        }
        cell.value = Some(Rc::from(value));

        self.replace_memo_deps(id, &frame.deps);
        if self.wave_active {
            if frame.cycle_entry {
                self.wave_cycle_roots.insert(id);
            } else if !self.memos[index].word.cycle() {
                self.wave_cycle_roots.remove(&id);
            }
        }
        // 毒化恢复（即使恢复后与旧缓存值相等）也须唤醒严格读下游 memo，使其从安全态恢复；
        // 若存在带 `cycle` 标记的成员，按活跃图可达性跳过同环的已毒化同伴及本波次已作为环
        // 入口提交过的干净捕获同伴，既让未求值环同伴有机会暴露真实 panic，也防止嵌套捕获环乒乓。
        if changed || was_poisoned {
            let skip = if self.cycle_memo_count > 0 {
                CyclePeerSkip::SettledOrPoisoned
            } else {
                CyclePeerSkip::None
            };
            self.invalidate_dependents_mode(DepKey::Memo(id), skip);
        }
        // 值变化让绑定重新求值；毒化清除时，之前带 fault 的绑定也要重试。
        if changed || was_poisoned {
            let visible = self.mark_consumers_dirty(DepKey::Memo(id));
            // 写入证据在值真正传播到已挂载绑定的一刻记账：memo 链的每一跳
            // 只有在自己重算出不同值时才走到这里。相等重算与毒化重试不改
            // 变呈现，不能冒充处理器写入。
            if changed && visible {
                self.visible_writes = self.visible_writes.wrapping_add(1);
            }
        }
        None
    }

    /// 用新依赖集合原子替换 memo 的反向边与 `SubtreeStructure` 观察者登记。
    pub(super) fn replace_memo_deps(&mut self, id: u32, deps: &[DepKey]) {
        let index = self.memo_index(id);
        let list = self.memos[index].word.list();
        let old_len = self.memo_deps.len(list);
        let track_dropped = self.cycle_memo_count > 0;
        let mut dropped_memos = Vec::new();
        for offset in 0..old_len {
            let key = self.memo_deps.entry(list, offset);
            if track_dropped
                && let DepKey::Memo(old_dep) = key
                && !deps.contains(&key)
            {
                dropped_memos.push(old_dep);
            }
            let empty = self.reverse.get_mut(&key).is_some_and(|dependents| {
                dependents.remove(&id);
                dependents.is_empty()
            });
            if empty && let DepKey::SubtreeStructure(watched) = key {
                self.reverse.remove(&key);
                self.subtree_structure.watchers.remove(&watched);
            }
        }
        for key in deps {
            self.reverse.entry(*key).or_default().insert(id);
            if let DepKey::SubtreeStructure(watched) = *key {
                self.subtree_structure.watchers.insert(watched);
                self.note_staged_subtree_watcher(watched);
            }
        }
        self.memo_deps.replace(list, deps);
        if !dropped_memos.is_empty() {
            self.wake_broken_cycle_peers(id, &dropped_memos, false);
        }
    }

    /// compute panic 后恢复求值栈与 phase，并把 memo 标为毒化。
    ///
    /// 类型擦除的计算闭包始终保留在 `MemoCell`；最后已提交值留在 `value`
    /// 中，[`Memo::get`] 在毒化期间返回它；panic 前已读取的合法依赖会被保留，
    /// 使首次计算即 panic 的 memo 在上游恢复后也能自动重试摆脱毒化。
    pub(crate) fn abort_memo(&mut self, id: u32, panic: PanicInfo, previous_phase: Phase) {
        let _ = self.abort_memo_checked(id, panic, previous_phase);
    }

    /// 返回 `true` 表示本次中止由跨非追踪 `try_get_once()` 边界命中活动祖先触发：
    /// 目标节点不入毒化集、保留 `dirty` 等祖先退出后正常结算，本次读取返回 `GraphCycle`。
    fn abort_memo_checked(&mut self, id: u32, panic: PanicInfo, previous_phase: Phase) -> bool {
        self.phase = previous_phase;
        let frame = if matches!(self.computing.last(), Some(top) if top.memo == id) {
            self.computing.pop()
        } else if let Some(pos) = self.computing.iter().rposition(|frame| frame.memo == id) {
            // 防御性恢复：嵌套 panic 可能已经弹出更深的栈项；摘除并取出当前 memo 的部分依赖。
            Some(self.computing.remove(pos))
        } else {
            None
        };
        let index = self.memo_index(id);
        if frame.as_ref().is_some_and(|f| f.hit_untracked_cycle) {
            let frame = frame.expect("checked transient frame");
            let cell = &mut self.memos[index];
            cell.word.set_computing(false);
            cell.word.set_dirty(true);
            cell.word.set_poisoned(false);
            self.set_memo_cycle(index, false);
            self.wave_cycle_roots.remove(&id);
            self.enqueue_dirty_memo(index, id);
            self.subtree_structure.dirty_memo_epoch =
                self.subtree_structure.dirty_memo_epoch.wrapping_add(1);
            let stamp = self.alloc_inv_walk_stamp();
            self.mark_consumers_dirty(DepKey::Memo(id));
            self.inv_walk_seen[index] = stamp;
            self.inv_walk_stack.push(id);
            self.flush_inv_walk_consumers(stamp);
            self.release_transient_tainted_peers(frame.tainted_cycle_peers);
            return true;
        }
        let id_in_cycle = self.memos[index].word.cycle();
        self.wave_cycle_roots.remove(&id);
        let cell = &mut self.memos[index];
        cell.word.set_computing(false);
        cell.word.set_dirty(true);
        cell.word.set_poisoned(true);
        cell.word.set_recovering_poison(false);
        self.memo_panics.insert(id, panic);
        if let Some(frame) = frame {
            let filtered: Vec<DepKey> = frame
                .deps
                .into_iter()
                .filter(|dep| match *dep {
                    DepKey::Memo(m) => {
                        m != id
                            && self
                                .memos
                                .get(m as usize)
                                .is_some_and(|c| !c.word.disposed())
                    }
                    DepKey::Signal(s) => self.signals.get(s as usize).is_some_and(|c| !c.disposed),
                    DepKey::SubtreeStructure(slot) => self
                        .element_refs
                        .get(slot as usize)
                        .is_some_and(|c| !c.disposed),
                    _ => true,
                })
                .collect();
            if !filtered.is_empty() {
                self.replace_memo_deps(id, &filtered);
            } else {
                self.prune_cyclic_memo_deps(id);
            }
        }
        // 依赖它的绑定在下一帧读到 typed fault，同时唤醒非环路下游 memo（如 fail-closed
        // 严格读包装 memo）在同一轮重算并进入安全态；若本次因成环中止则跳过同环节点避免重入。
        // 干净节点转毒化时仅跳过已毒化同环同伴：本节点本身已成毒化屏障不会再乒乓回弹，
        // 必须唤醒此前提交过旧值的干净依赖方（含本波次已结算的环入口）以防 fail-open。
        self.mark_consumers_dirty(DepKey::Memo(id));
        let skip = if id_in_cycle {
            CyclePeerSkip::PoisonedOnly
        } else {
            CyclePeerSkip::None
        };
        self.invalidate_dependents_mode(DepKey::Memo(id), skip);
        false
    }

    /// 记录一次源读取；依赖集合去重，重复读取同一来源不占额外条目。
    pub(crate) fn note_dep(&mut self, key: DepKey) {
        if let Some(frame) = self.computing.last_mut()
            && !frame.deps.contains(&key)
        {
            frame.deps.push(key);
        }
    }

    pub(crate) fn bump(&mut self, key: DepKey) {
        let epoch = self.write_epochs.entry(key).or_insert(0);
        *epoch = epoch.wrapping_add(1);
        // 直接命中已挂载消费者的值失效就是可见写入。只被 memo 链读取的
        // 信号不能在这里按“存在 memo 边”乐观计数：memo 可能重算相等，
        // 只有真正传播到绑定的一跳才由 `finish_memo` 记账。等值写入不推进
        // 代数、也不经过这里；受控控件的本地默认/回滚只标元素，同样不经过。
        let direct = self.mark_consumers_dirty(key);
        self.invalidate_dependents(key);
        if direct {
            self.visible_writes = self.visible_writes.wrapping_add(1);
        }
    }

    /// 字段写入尝试代数：每次应用写入都推进，相等写入也算；
    /// 与脏依赖代数分开，避免相等写入让依赖失效。
    pub(crate) fn field_write_epoch(&self, key: crate::node::FieldKey) -> u64 {
        self.field_writes.get(&key).copied().unwrap_or(0)
    }

    /// 行删除后丢弃它的字段写入历史。
    ///
    /// 行身份 `RowId` 删除后不复用，因此这些代数不会再有读者；保留它们会让
    /// 交互历史随删除行数无界增长。调用方必须在本次 flush 的值阶段之后才
    /// 执行本方法（[`Self::queue_row_purge`]）：删除提交先推进代数，绑定本帧
    /// 才能读到 `FieldMissing`；提前清除会让代数回落到 0，绑定按“没有变化”
    /// 跳过求值。
    pub(crate) fn purge_row_history(&mut self, rows: &[zenui_core::model::RowId]) {
        if rows.is_empty() {
            return;
        }
        let removed: BTreeSet<zenui_core::model::RowId> = rows.iter().copied().collect();
        self.field_writes
            .retain(|key, _| key.row.is_none_or(|row| !removed.contains(&row)));
        self.write_epochs.retain(|key, _| {
            !matches!(key, DepKey::Field(field) if field.row.is_some_and(|row| removed.contains(&row)))
        });
    }

    /// 记录一次应用字段写入尝试；由 `Store` 事务在提交时调用。
    pub(crate) fn note_field_write(
        &mut self,
        store: zenui_core::model::StoreId,
        row: zenui_core::model::RowId,
        field: zenui_core::model::FieldId,
    ) {
        let todo = if store == self.todo_store.id() {
            self.todo_store.key_of(row).map(|todo| todo.key())
        } else {
            None
        };
        let key = crate::node::FieldKey::new(self.id, store, Some(row), field, todo);
        self.note_field_key_write(key);
    }

    /// 按键记录一次字段写入尝试，不看绑定表。
    ///
    /// Todo SDK 的写事务显式记录尝试（两个字段有界），删除提交也用它保证
    /// 本帧读到的失效代数与已挂载编辑器一致。
    pub(crate) fn note_field_key_write(&mut self, key: crate::node::FieldKey) {
        let epoch = self.field_writes.entry(key).or_insert(0);
        *epoch = epoch.wrapping_add(1);
        // 与 Signal 写入相同：相等写入也要让编辑器绑定重新观察。
        self.mark_editor_consumers_dirty(DepKey::Field(key));
    }

    /// 落实一次提交的更新行尝试：每行对该 Store 的全部已注册字段推进
    /// 已有编辑器消费者的尝试代数。
    ///
    /// 相等写入没有字段差异，提交只能按行报告；字段集合由 Store schema
    /// 决定，没有编辑器消费者的字段不留条目。调用方负责 turn/flush 归属
    /// 与“只应用一次”的切片清空。
    pub(crate) fn note_row_write_attempts(
        &mut self,
        store: zenui_core::model::StoreId,
        rows: &[zenui_core::model::RowId],
    ) {
        let Some(fields) = self.store_field_ids(store) else {
            return;
        };
        for row in rows {
            for field in fields.iter() {
                self.note_field_write_attempt(crate::node::FieldKey::new(
                    self.id,
                    store,
                    Some(*row),
                    *field,
                    None,
                ));
            }
        }
    }

    /// 通用行 Store 的写尝试：只有已挂载的文本输入 `value` 绑定需要观察。
    ///
    /// 通用 Store 的字段集合由应用决定，按行记录全部字段的尝试会让
    /// `field_writes` 随未被编辑的字段增长；相等写入也只结算消费该字段的
    /// 编辑器。没有编辑器消费者时既不留条目也不标脏。
    pub(crate) fn note_field_write_attempt(&mut self, key: crate::node::FieldKey) {
        let bound = self
            .consumer_edges
            .get(&DepKey::Field(key))
            .is_some_and(|edges| {
                edges
                    .iter()
                    .any(|consumer| consumer.kind() == crate::node::ConsumerKind::Editor)
            });
        if !bound {
            return;
        }
        self.note_field_key_write(key);
    }

    /// 最后一个编辑器消费者离开后释放该字段的写尝试代数。
    ///
    /// 通用行字段的尝试条目按 `StoreId + RowId + FieldId` 记录，只在有编辑器
    /// 消费者时创建；行删除由 [`Self::purge_row_history`] 在值阶段之后清理。
    /// 控件卸载、分支移除与窗口关闭是另一条结束路径：Store 可能仍然存活，
    /// 条目却不再有读者。节点卸载时在最后一条编辑器边消失后同步回收，
    /// `field_writes` 因此不会随已释放 Store 的字段历史常驻到 runtime 结束。
    ///
    /// 失效代数还服务普通值绑定，只有该键不再有任何消费者边时才一并回收：
    /// 仍有绑定在求值时，删除会让绑定槽记录的代数与新分配的值产生歧义。
    pub(crate) fn release_unobserved_field_history(&mut self, key: DepKey) {
        let DepKey::Field(field) = key else {
            return;
        };
        let has_editor = self.consumer_edges.get(&key).is_some_and(|edges| {
            edges
                .iter()
                .any(|consumer| consumer.kind() == crate::node::ConsumerKind::Editor)
        });
        if !has_editor {
            self.field_writes.remove(&field);
        }
        if self
            .consumer_edges
            .get(&key)
            .is_none_or(|edges| edges.is_empty())
        {
            self.write_epochs.remove(&key);
        }
    }

    /// 把删除行的写入历史留到本次值阶段之后丢弃。
    ///
    /// 删除提交先推进字段代数，保留的绑定本帧才能读到 `FieldMissing`；历史
    /// 不能在值阶段之前消失，否则代数回落到 0，绑定按“未变化”跳过求值。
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

    /// 绑定槽来源的写入代数；已释放、代际不符或不存在的槽按 0 处理。
    pub(crate) fn source_write_epoch(&self, source: crate::node::SourceRef) -> u64 {
        self.signals
            .get(source.id as usize)
            .filter(|cell| cell.generation == source.generation)
            .map_or(0, |cell| cell.writes)
    }

    /// 绑定槽来源 memo 的已提交 revision；相等重算不推进。
    pub(crate) fn source_memo_revision(&self, source: crate::node::SourceRef) -> u64 {
        self.memos
            .get(source.id as usize)
            .filter(|cell| cell.generation == source.generation)
            .map_or(0, |cell| cell.revision)
    }

    pub(super) fn alloc_inv_walk_stamp(&mut self) -> u32 {
        let mut stamp = self.inv_walk_stamp.wrapping_add(1);
        if stamp == 0 {
            stamp = 1;
            self.inv_walk_seen.fill(0);
        }
        self.inv_walk_stamp = stamp;
        if self.inv_walk_seen.len() < self.memos.len() {
            self.inv_walk_seen.resize(self.memos.len(), 0);
        }
        self.inv_walk_stack.clear();
        stamp
    }

    pub(super) fn wake_memo_slot(&mut self, memo: u32, stamp: u32) {
        let index = self.memo_index(memo);
        // 依赖变化或环路断裂也是毒化的解药：清除 poison 并记录待恢复标志，以便成功重算
        // （即使恢复后值与旧缓存相等）时唤醒严格读下游 memo。
        if self.memos[index].word.poisoned() {
            self.memos[index].word.set_recovering_poison(true);
        }
        self.memos[index].word.set_poisoned(false);
        self.set_memo_cycle(index, false);
        self.wave_cycle_roots.remove(&memo);
        self.memos[index].word.set_dirty(true);
        self.enqueue_dirty_memo(index, memo);
        self.subtree_structure.dirty_memo_epoch =
            self.subtree_structure.dirty_memo_epoch.wrapping_add(1);
        self.memo_panics.remove(&memo);
        // 读取该 memo 的绑定也要重新求值：即使 settle 后值相等，绑定
        // 读取本身也是 quarantined memo 的惰性结算路径。
        self.mark_consumers_dirty(DepKey::Memo(memo));
        if self.inv_walk_seen[index] != stamp {
            self.inv_walk_seen[index] = stamp;
            self.inv_walk_stack.push(memo);
        }
    }

    pub(super) fn flush_inv_walk_consumers(&mut self, stamp: u32) {
        // 沿 memo 反向边传递唤醒下游绑定消费者（不把下游 memo 本身标脏）：
        // 若直接依赖处于 quarantined 行，worklist 跳过它后，多跳下游 memo
        // （例如 Field -> done -> tint -> <text>）在保留行的值阶段仍须经
        // `dirty_value_nodes` 唤醒并凭 `memo_deps_unsettled` 惰性结算；非
        // quarantined 路径若上游重算相等，下游绑定凭 epoch + `!is_dirty` 零求值跳过。
        while let Some(curr) = self.inv_walk_stack.pop() {
            let Some(next_memos) = self.reverse.remove(&DepKey::Memo(curr)) else {
                continue;
            };
            for &next in &next_memos {
                let idx = self.memo_index(next);
                if self.inv_walk_seen[idx] == stamp {
                    continue;
                }
                self.inv_walk_seen[idx] = stamp;
                if self.memos[idx].word.disposed() || self.memos[idx].word.computing() {
                    continue;
                }
                self.mark_consumers_dirty(DepKey::Memo(next));
                self.inv_walk_stack.push(next);
            }
            self.reverse.insert(DepKey::Memo(curr), next_memos);
        }
    }

    /// 标脏直接依赖的 memo 与它们的已挂载消费者。
    pub(crate) fn invalidate_dependents(&mut self, key: DepKey) {
        self.invalidate_dependents_mode(key, CyclePeerSkip::None);
    }

    fn invalidate_dependents_mode(&mut self, key: DepKey, skip_cycle_peers: CyclePeerSkip) {
        // 移出反向边再放回：集合本身不需要在每次源写入时克隆。
        let Some(dependents) = self.reverse.remove(&key) else {
            return;
        };
        let has_skip_candidates = match skip_cycle_peers {
            CyclePeerSkip::None => false,
            CyclePeerSkip::PoisonedOnly => {
                !self.memo_panics.is_empty() && self.cycle_memo_count > 0
            }
            CyclePeerSkip::SettledOrPoisoned => {
                self.cycle_memo_count > 0
                    && (!self.memo_panics.is_empty() || !self.wave_cycle_roots.is_empty())
            }
        };
        let is_skip_candidate =
            |state: &Self, dep: u32, word: crate::runtime::memo_deps::MemoSlotWord| {
                match skip_cycle_peers {
                    CyclePeerSkip::None => false,
                    CyclePeerSkip::PoisonedOnly => word.poisoned() && word.cycle(),
                    CyclePeerSkip::SettledOrPoisoned => {
                        word.cycle() && (word.poisoned() || state.wave_cycle_roots.contains(&dep))
                    }
                }
            };
        let reach_stamps = if has_skip_candidates
            && let DepKey::Memo(source) = key
            && dependents.iter().any(|&dep| {
                let word = self.memos[self.memo_index(dep)].word;
                !word.disposed() && !word.computing() && is_skip_candidate(self, dep, word)
            }) {
            Some(self.mark_forward_reachability_stamps(source))
        } else {
            None
        };
        let stamp = self.alloc_inv_walk_stamp();
        for memo in &dependents {
            let index = self.memo_index(*memo);
            let word = self.memos[index].word;
            let skip = reach_stamps.is_some_and(|(clean_stamp, any_stamp)| {
                if !is_skip_candidate(self, *memo, word) {
                    return false;
                }
                let seen = self.memo_walk_seen.borrow()[index];
                if word.poisoned() {
                    seen == clean_stamp || seen == any_stamp
                } else {
                    seen == clean_stamp
                }
            });
            if word.disposed() || word.computing() || skip {
                continue;
            }
            // 只标直接消费者。它们重算后若值变化，再自行传播；相等重算因此
            // 不会把下游 memo/binding 拉进 worklist。
            self.wake_memo_slot(*memo, stamp);
        }
        self.reverse.insert(key, dependents);
        self.flush_inv_walk_consumers(stamp);
    }

    /// 旧代际句柄命中复用槽位；读取已被拒绝。诊断按值与记录时的窗口键
    /// 去重：同一窗口键下同一槽位只上报一次，无窗口键的读取共享 `None` 桶。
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

    fn read_once_strict(&self) -> Result<T, zenui_view::ReadFault> {
        (*self).try_get_once_strict()
    }

    fn read_tracked_strict(&self) -> Result<T, zenui_view::ReadFault> {
        (*self).try_get_strict()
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

#[path = "signal_cycle.rs"]
mod signal_cycle;
#[path = "signal_view.rs"]
mod signal_view;
