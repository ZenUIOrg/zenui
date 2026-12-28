//! `test-support` feature 的测试钩子：供 `zenui-test-support` 的差分 oracle
//! 读取绑定表、memo 槽与已提交树快照。
//!
//! 只有验证 crate 启用该 feature。钩子集中在这里，runtime 的普通构建不
//! 编译本模块，也不依赖 `zenui-test-support`；signal 的 memo 读取通过一个
//! 类型擦除的回调反转到 oracle，避免 runtime 依赖测试 crate。
//!
//! 这里的 `pub` 只在 feature 打开时可见；默认构建中相关类型仍隐藏在私有
//! 模块里。测试 crate 只能用这些只读访问器与显式篡改入口，不直接改状态。

#![allow(missing_docs)]

use std::any::Any;
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;

use zenui_presentation::PresentationSnapshot;
use zenui_view::ReadFault;

pub use crate::node::{BindingRef, BindingTable, BindingValue, ReadSlot, TreeKey};
use crate::runtime::{Runtime, TreeSlot as InternalTreeSlot};
use crate::signal::{MemoCompute, ReactiveValue};

/// 一次 oracle memo 读取的类型擦除结果。
///
/// oracle 的独立拓扑缓存保存 `Rc<dyn Any>`；由 oracle 侧按真实值类型构造，
/// runtime 侧再下转为调用方请求的 `T`。`None` 表示没有安装 oracle，读取
/// 走生产路径。
pub type MemoReadHook = fn(u32, u32, u32) -> Option<Result<Rc<dyn Any>, ReadFault>>;

thread_local! {
    static MEMO_READ_HOOK: RefCell<Option<MemoReadHook>> = const { RefCell::new(None) };
}

/// 安装 oracle 的 memo 读取钩子；由 `OracleSession` 在验证期间调用。
pub fn install_memo_hook(hook: MemoReadHook) {
    MEMO_READ_HOOK.with(|cell| *cell.borrow_mut() = Some(hook));
}

/// 卸载 memo 读取钩子，恢复生产读取路径。
pub fn clear_memo_hook() {
    MEMO_READ_HOOK.with(|cell| *cell.borrow_mut() = None);
}

/// signal 读取路径的入口：把 oracle 的类型擦除值下转为 `T`。
pub fn memo_read<T: ReactiveValue>(
    runtime: u32,
    id: u32,
    generation: u32,
) -> Option<Result<T, ReadFault>> {
    let hook = MEMO_READ_HOOK.with(|cell| *cell.borrow())?;
    hook(runtime, id, generation).map(|result| {
        result.map(|value| {
            (*value
                .downcast::<T>()
                .expect("oracle memo value type matches the reader"))
            .clone()
        })
    })
}

/// 已挂载树槽位的镜像；测试 crate 不需要依赖 runtime 的私有 `TreeSlot`。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum TreeSlot {
    Root,
    Window(&'static str),
}

fn mirror(slot: InternalTreeSlot) -> TreeSlot {
    match slot {
        InternalTreeSlot::Root => TreeSlot::Root,
        InternalTreeSlot::Window(key) => TreeSlot::Window(key),
    }
}

/// runtime 的全局 id；oracle 缓存按它校验读取归属。
pub fn runtime_id(runtime: &Runtime) -> u32 {
    runtime.state.borrow().id
}

/// 在指定 runtime 的上下文里执行闭包；oracle 独立重算需要安装状态。
pub fn install<R>(runtime: &Runtime, f: impl FnOnce() -> R) -> R {
    crate::context::install(&runtime.state, f)
}

/// 全部已挂载树的键。
pub fn trees(runtime: &Runtime) -> Vec<TreeKey> {
    runtime.state.borrow().oracle_trees()
}

/// 读取一棵树的绑定表；表不存在时返回 `None`。
pub fn with_binding_table<R>(
    runtime: &Runtime,
    tree: TreeKey,
    f: impl FnOnce(&BindingTable) -> R,
) -> Option<R> {
    let state = runtime.state.borrow();
    state.oracle_binding_table(tree).map(f)
}

/// 修改一棵树的绑定表；用于证明 oracle 能检测被篡改的槽。
pub fn with_binding_table_mut<R>(
    runtime: &Runtime,
    tree: TreeKey,
    f: impl FnOnce(&mut BindingTable) -> R,
) -> R {
    let mut state = runtime.state.borrow_mut();
    let table = state
        .oracle_binding_table_mut(tree)
        .expect("a mounted tree has a binding table");
    f(table)
}

/// 每棵已挂载树的可见性与已提交快照（包括隐藏窗口）。
pub fn tree_snapshots(runtime: &Runtime) -> Vec<(TreeSlot, bool, PresentationSnapshot)> {
    runtime
        .state
        .borrow()
        .oracle_tree_snapshots()
        .into_iter()
        .map(|(slot, visible, snapshot)| (mirror(slot), visible, snapshot))
        .collect()
}

/// 存活 memo 的槽位 id；按 id 排序。
pub fn live_memos(runtime: &Runtime) -> BTreeSet<u32> {
    runtime.state.borrow().live_memo_set(&BTreeSet::new())
}

/// 一个 memo 槽的只读快照；字段是克隆出来的值，不借用 `State`。
pub struct MemoState {
    pub compute: Option<Rc<dyn MemoCompute>>,
    pub value: Option<Rc<dyn Any>>,
    pub generation: u32,
    pub dirty: bool,
    pub disposed: bool,
    pub poisoned: bool,
}

/// 读取指定 runtime 的一个 memo 槽；越界或不存在返回 `None`。
///
/// 只借用当前安装的 `State`，不触发 owner 释放批次：oracle 在验证期间
/// 观察生产状态，不能因为读取顺序改变 disposals 的结算时机。
pub fn memo_state(runtime: u32, id: u32) -> Option<MemoState> {
    use crate::reactive::graph::{MemoOutcome, MemoState as EngineMemoState};

    let state =
        crate::context::current_state().expect("state access requires an installed ZenUI runtime");
    let state = state.borrow();
    assert_eq!(
        state.id, runtime,
        "a handle from another ZenUI Runtime must not access this one"
    );
    let idx = id as usize;
    let hot = *state.reactive.memos_hot.get(idx)?;
    let compute: Option<Rc<dyn MemoCompute>> = state.reactive.memos_compute[idx]
        .as_ref()
        .map(|slot| Rc::clone(slot) as Rc<dyn MemoCompute>);
    let value = state.reactive.memos_value[idx].last_good.to_rc_any();
    let dirty = match hot.state() {
        EngineMemoState::Dirty => true,
        EngineMemoState::Check => {
            // Check 节点仅在任一依赖已失效或非 Clean 时对外呈 dirty，与惰性验证语义一致。
            let mut stale = false;
            let mut link = hot.deps_head();
            while link != crate::reactive::LINK_NONE {
                let entry = state.reactive.links.get(link);
                link = entry.next_dep;
                if let Some(dep) = entry.dep {
                    if state.reactive.dep_is_disposed(dep)
                        || state.reactive.dep_version(dep) != entry.seen_version
                    {
                        stale = true;
                        break;
                    }
                    if let Some(dep_memo) = dep.as_memo()
                        && state
                            .reactive
                            .memos_hot
                            .get(dep_memo as usize)
                            .is_some_and(|m| m.state() != EngineMemoState::Clean)
                    {
                        stale = true;
                        break;
                    }
                }
            }
            stale
        }
        _ => false,
    };
    Some(MemoState {
        compute,
        value,
        generation: hot.generation,
        dirty,
        disposed: hot.disposed(),
        poisoned: matches!(hot.outcome(), MemoOutcome::Panicked | MemoOutcome::Cycle),
    })
}

/// 把一个存活 memo 标记为未结算；用于证明 oracle 能检测 dirty 的 memo。
pub fn set_memo_dirty(runtime: &Runtime, id: u32) {
    runtime.state.borrow_mut().reactive.memos_hot[id as usize]
        .set_state(crate::reactive::graph::MemoState::Dirty);
}

/// 被拒绝的隐式创建使用的哨兵槽位。
pub const fn rejected_source() -> u32 {
    crate::signal::REJECTED_SOURCE
}
