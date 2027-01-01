//! Owner 释放批次、延迟用户析构与响应式依赖解绑。

use crate::reactive::compact_dep::{CompactDep, CompactDepKind};
use crate::reactive::value_slot::PendingDrop;

use super::*;

struct DisposingGuard {
    state: Rc<RefCell<State>>,
}

impl DisposingGuard {
    fn enter(state: &Rc<RefCell<State>>) -> Self {
        state.borrow_mut().disposing += 1;
        Self {
            state: Rc::clone(state),
        }
    }
}

impl Drop for DisposingGuard {
    fn drop(&mut self) {
        let mut borrowed = self.state.borrow_mut();
        borrowed.disposing = borrowed.disposing.saturating_sub(1);
    }
}

/// 执行 owner 释放批次的 cleanup 与资源释放，并在借用之外析构延迟值。
///
/// 批次内先按后序执行全部 cleanup，再按三段式释放资源，保证父/子 cleanup
/// 都能看到本批次的存活状态，同时让跨子树幸存的派生 memo（含曾处于环中的同伴）
/// 在来源卸载的同一 turn 内立即失效重算。
pub(crate) fn drain_disposals(state: &Rc<RefCell<State>>) {
    {
        let borrowed = state.borrow();
        if !borrowed.reactive.stack.is_empty() || borrowed.reactive.is_draining_panic_lifts() {
            return;
        }
    }
    loop {
        let mut batch = {
            let mut borrowed = state.borrow_mut();
            if borrowed.pending_disposals.is_empty() {
                break;
            }
            std::mem::take(&mut borrowed.pending_disposals)
        };
        let _guard = DisposingGuard::enter(state);
        for disposal in &mut batch {
            // 同层 cleanup 按注册逆序执行；每条独立捕获 panic。
            for cleanup in disposal.cleanups.drain(..).rev() {
                if let Err(panic) = catch_panic(cleanup) {
                    state.borrow_mut().record_cleanup_panic(panic);
                }
            }
        }
        {
            let mut borrowed = state.borrow_mut();
            borrowed.release_disposal_batch(&mut batch);
        }
        drop_pending_values(state);
    }
    // 防御性收尾：延迟析构同样在 `disposing > 0` 守卫下于借用之外执行，
    // 禁止用户 `Drop` 隐式写入信号或创建资源，允许只读存活状态。
    drop_pending_values(state);
}

/// 在 State 借用之外析构释放批次取出的用户值。
///
/// 每条 `Drop` 独立捕获 panic；panic 记为 `CleanupPanicked` 后继续析构
/// 同批次其余值。`Drop` 里重新进入 runtime 读取存活 Signal 时借用已经释放，
/// 不会再触发 `RefCell` borrow panic。
pub(super) fn drop_pending_values(state: &Rc<RefCell<State>>) {
    let has_values = {
        let borrowed = state.borrow();
        borrowed.reactive.stack.is_empty()
            && !borrowed.reactive.is_draining_panic_lifts()
            && !borrowed.pending_value_drops.is_empty()
    };
    if !has_values {
        return;
    }
    let _guard = DisposingGuard::enter(state);
    loop {
        let values = std::mem::take(&mut state.borrow_mut().pending_value_drops);
        if values.is_empty() {
            return;
        }
        for value in values {
            if let Err(panic) = catch_panic(move || drop(value)) {
                state.borrow_mut().record_cleanup_panic(panic);
            }
        }
    }
}

impl State {
    /// 按三段式批次释放一批 owner 的资源，保证跨子树存活依赖方在来源卸载时同一 turn 失效。
    ///
    /// Pass 1 先释放本批次全部待销毁节点并标记全部待销毁 Signal/Memo/ElementRef 为 disposed；
    /// Pass 2 在解绑反向边前通过 `push_invalidate` + `detach_source_consumers` 唤醒存活订阅者与消费者；
    /// Pass 3 完成值摘除、`Link32` 双向解绑、槽位回收与其他资源释放。
    pub(super) fn release_disposal_batch(&mut self, batch: &mut [Disposal]) {
        for disposal in batch.iter() {
            for resource in &disposal.resources {
                if let Resource::Node(node) = *resource {
                    self.retire_node(node);
                }
            }
        }

        let mut disposed_sources: Vec<CompactDep> = Vec::new();
        for disposal in batch.iter() {
            for resource in &disposal.resources {
                match *resource {
                    Resource::Signal(signal, generation) => {
                        if let Some(hot) = self.reactive.signals_hot.get_mut(signal as usize)
                            && hot.generation == generation
                            && !hot.disposed()
                        {
                            hot.set_disposed(true);
                            disposed_sources.push(CompactDep::signal(signal));
                        }
                    }
                    Resource::Memo(memo, generation) => {
                        if let Some(hot) = self.reactive.memos_hot.get_mut(memo as usize)
                            && hot.generation == generation
                            && !hot.disposed()
                        {
                            hot.set_disposed(true);
                            disposed_sources.push(CompactDep::memo(memo));
                        }
                    }
                    Resource::ElementRef(slot, generation) => {
                        if let Some(cell) = self.element_refs.get_mut(slot as usize)
                            && cell.generation == generation
                            && !cell.disposed
                        {
                            cell.disposed = true;
                            if !cell.bindings.is_empty() {
                                self.element_ref_binding_version =
                                    self.element_ref_binding_version.wrapping_add(1);
                            }
                            cell.bindings.clear();
                            self.reactive.mark_subtree_disposed(slot);
                            disposed_sources.push(CompactDep::subtree_structure(slot));
                        }
                    }
                    _ => {}
                }
            }
        }

        // Pass 2：在拆边之前向跨子树存活依赖方与 UI 消费者推送失效。
        for &dep in &disposed_sources {
            let _ = self.push_invalidate(dep, &[]);
            self.detach_source_consumers(dep);
        }

        // Pass 3：摘除依赖边、反向订阅边与槽位值，回收槽位至空闲表。
        let mut removed_fields: Vec<u32> = Vec::new();
        let mut removed_filters: Vec<u32> = Vec::new();
        for dep in disposed_sources {
            match dep.kind() {
                CompactDepKind::Signal(signal) => {
                    self.reactive.unlink_all_subscribers(dep);
                    self.reactive
                        .finish_dispose_signal(signal, &mut self.pending_value_drops);
                }
                CompactDepKind::Memo(memo) => {
                    removed_fields.clear();
                    removed_filters.clear();
                    self.reactive.clear_memo_deps_with_hook(memo, |d| {
                        if let Some(fid) = d.as_field() {
                            removed_fields.push(fid);
                        } else if let Some(fid) = d.as_filter() {
                            removed_filters.push(fid);
                        }
                    });
                    for &fid in &removed_fields {
                        self.reactive.defer_field_reclaim(fid);
                    }
                    for &fid in &removed_filters {
                        self.reactive.defer_filter_reclaim(fid);
                    }
                    self.reactive.drain_pending_field_reclaims();
                    self.reactive.unlink_all_subscribers(dep);
                    self.detach_all_selectors_for_memo(memo);
                    self.reactive
                        .finish_dispose_memo(memo, &mut self.pending_value_drops);
                }
                CompactDepKind::SubtreeStructure(slot) => {
                    self.reactive.unlink_all_subscribers(dep);
                    if let Some(cell) = self.element_refs.get(slot as usize)
                        && cell.generation != u32::MAX
                    {
                        self.free_element_refs.push(slot);
                    }
                }
                _ => {}
            }
        }

        for disposal in batch.iter_mut() {
            for resource in std::mem::take(&mut disposal.resources) {
                match resource {
                    Resource::Node(_)
                    | Resource::Signal(_, _)
                    | Resource::Memo(_, _)
                    | Resource::ElementRef(_, _) => {}
                    Resource::Selector(slot, generation) => {
                        let is_live = self
                            .selectors
                            .get(slot as usize)
                            .is_some_and(|cell| cell.generation == generation && !cell.disposed);
                        if !is_live {
                            continue;
                        }
                        self.unlink_selector_from_memo(slot);
                        let cell = &mut self.selectors[slot as usize];
                        cell.disposed = true;
                        cell.in_dirty_queue = false;
                        if let Some(reconcile) = cell.reconcile.take()
                            && let Some(drop_item) = PendingDrop::from_selector(reconcile)
                        {
                            self.pending_value_drops.push(drop_item);
                        }
                        if cell.generation != u32::MAX {
                            self.free_selectors.push(slot);
                        }
                    }
                    Resource::Event(event) => {
                        if let Some(cell) = self.events.get_mut(event) {
                            let handler = cell.take();
                            self.free_events.push(event);
                            if let Some(handler) = handler {
                                self.pending_value_drops
                                    .push(PendingDrop::BoxAny(Box::new(handler)));
                            }
                        }
                    }
                    Resource::Deadline(slot, generation) => {
                        if let Some(source) = self.deadline.remove(slot, generation) {
                            self.pending_value_drops
                                .push(PendingDrop::BoxAny(Box::new(source)));
                            self.bump_deadline_revision();
                        }
                    }
                    Resource::Observation(tree, id) => {
                        if let Some(entries) = self.observations.get_mut(&tree)
                            && let Some(index) = entries.iter().position(|entry| entry.id == id)
                        {
                            let entry = entries.remove(index);
                            self.pending_value_drops
                                .push(PendingDrop::BoxAny(Box::new(entry.callback)));
                        }
                    }
                }
            }
        }
    }
}
