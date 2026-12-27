//! Owner 释放批次、延迟用户析构与响应式依赖解绑。

use super::*;

/// 执行 owner 释放批次的 cleanup 与资源释放，并在借用之外析构延迟值。
///
/// 批次内先按后序执行全部 cleanup，再按三段式释放资源，保证父/子 cleanup
/// 都能看到本批次的存活状态，同时让跨子树幸存的派生 memo（如安全门控包装
/// memo）在来源卸载的同一 turn 内立即失效重算。
pub(crate) fn drain_disposals(state: &Rc<RefCell<State>>) {
    loop {
        let mut batch = {
            let mut borrowed = state.borrow_mut();
            if borrowed.pending_disposals.is_empty() {
                break;
            }
            std::mem::take(&mut borrowed.pending_disposals)
        };
        state.borrow_mut().disposing += 1;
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
        state.borrow_mut().disposing -= 1;
    }
    // 防御性收尾：析构登记不依赖释放批次的存在；登记后即使批次已经被
    // 内层 drain 取走，也要在借用之外执行。
    drop_pending_values(state);
}

/// 在 State 借用之外析构释放批次取出的用户值。
///
/// 每条 `Drop` 独立捕获 panic；panic 记为 `CleanupPanicked` 后继续析构
/// 同批次其余值。`Drop` 里重新进入 runtime（读取存活 Signal、cleanup）
/// 时借用已经释放，不会再触发 `RefCell` borrow panic。
pub(super) fn drop_pending_values(state: &Rc<RefCell<State>>) {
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
    /// Pass 1 先释放本批次全部待销毁节点并标记全部待销毁 Signal/Memo 为 disposed；
    /// Pass 2 在解绑反向边前只向仍存活的依赖方 memo 与其消费者传播失效（自包含子树卸载零额外开销）；
    /// Pass 3 完成值摘除、反向边清理、槽位回收与其他资源释放。用户值仍登记到
    /// [`State::pending_value_drops`]，在 State 借用之外由 [`drop_pending_values`] 析构。
    pub(super) fn release_disposal_batch(&mut self, batch: &mut [Disposal]) {
        for disposal in batch.iter() {
            for resource in &disposal.resources {
                if let Resource::Node(node) = *resource {
                    self.retire_node(node);
                }
            }
        }

        let mut disposed_sources: Vec<DepKey> = Vec::new();
        for disposal in batch.iter() {
            for resource in &disposal.resources {
                match *resource {
                    Resource::Signal(signal, generation) => {
                        if let Some(cell) = self.signals.get_mut(signal as usize)
                            && cell.generation == generation
                            && !cell.disposed
                        {
                            cell.disposed = true;
                            disposed_sources.push(DepKey::Signal(signal));
                        }
                    }
                    Resource::Memo(memo, generation) => {
                        if let Some(cell) = self.memos.get_mut(memo as usize)
                            && cell.generation == generation
                            && !cell.word.disposed()
                        {
                            cell.word.set_disposed(true);
                            disposed_sources.push(DepKey::Memo(memo));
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
                            disposed_sources.push(DepKey::SubtreeStructure(slot));
                        }
                    }
                    _ => {}
                }
            }
        }

        for &key in &disposed_sources {
            self.invalidate_dependents(key);
        }
        if self.cycle_memo_count > 0 {
            for &key in &disposed_sources {
                if let DepKey::Memo(memo) = key {
                    let list = self.memos[memo as usize].word.list();
                    let dropped: Vec<u32> = self
                        .memo_deps
                        .slice(list)
                        .iter()
                        .filter_map(|dep| match *dep {
                            DepKey::Memo(m) => Some(m),
                            _ => None,
                        })
                        .collect();
                    self.wake_broken_cycle_peers(memo, &dropped, true);
                }
            }
        }

        for key in disposed_sources {
            match key {
                DepKey::Signal(signal) => {
                    let Some(cell) = self.signals.get_mut(signal as usize) else {
                        continue;
                    };
                    let value = std::mem::replace(
                        &mut cell.value,
                        std::rc::Rc::new(()) as std::rc::Rc<dyn Any>,
                    );
                    cell.value_bytes = 0;
                    let retired = cell.generation == u32::MAX;
                    self.pending_value_drops.push(Box::new(value));
                    self.unlink_consumers(key);
                    self.detach_source_consumers(key);
                    self.write_epochs.remove(&key);
                    if !retired {
                        self.free_signals.push(signal);
                    }
                }
                DepKey::Memo(memo) => {
                    self.set_memo_cycle(memo as usize, false);
                    self.wave_cycle_roots.remove(&memo);
                    let Some(cell) = self.memos.get_mut(memo as usize) else {
                        continue;
                    };
                    let compute = cell.compute.take();
                    let value = cell.value.take();
                    cell.word.set_dirty(true);
                    cell.word.set_poisoned(false);
                    cell.word.set_recovering_poison(false);
                    let retired = cell.generation == u32::MAX;
                    let list = cell.word.list();
                    cell.word.set_list(crate::runtime::memo_deps::EMPTY_LIST);
                    let deps_len = self.memo_deps.len(list);
                    if let Some(compute) = compute {
                        self.pending_value_drops.push(Box::new(compute));
                    }
                    if let Some(value) = value {
                        self.pending_value_drops.push(Box::new(value));
                    }
                    for offset in 0..deps_len {
                        let dep = self.memo_deps.entry(list, offset);
                        let empty = self.reverse.get_mut(&dep).is_some_and(|consumers| {
                            consumers.remove(&memo);
                            consumers.is_empty()
                        });
                        if empty {
                            self.reverse.remove(&dep);
                            if let DepKey::SubtreeStructure(watched) = dep {
                                self.subtree_structure.watchers.remove(&watched);
                            }
                        }
                    }
                    self.memo_deps.release(list);
                    self.memo_panics.remove(&memo);
                    self.unlink_consumers(key);
                    self.detach_source_consumers(key);
                    self.write_epochs.remove(&key);
                    if !retired {
                        self.free_memos.push(memo);
                    }
                }
                DepKey::SubtreeStructure(slot) => {
                    self.subtree_structure.watchers.remove(&slot);
                    self.unlink_consumers(key);
                    self.write_epochs.remove(&key);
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
                        let Some(cell) = self.selectors.get_mut(slot as usize) else {
                            continue;
                        };
                        if cell.generation != generation || cell.disposed {
                            continue;
                        }
                        cell.disposed = true;
                        if let Some(reconcile) = cell.reconcile.take() {
                            self.pending_value_drops.push(Box::new(reconcile));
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
                                self.pending_value_drops.push(Box::new(handler));
                            }
                        }
                    }
                    Resource::Deadline(slot, generation) => {
                        if let Some(source) = self.deadline.remove(slot, generation) {
                            self.pending_value_drops.push(Box::new(source));
                            self.bump_deadline_revision();
                        }
                    }
                    Resource::Observation(tree, id) => {
                        if let Some(entries) = self.observations.get_mut(&tree)
                            && let Some(index) = entries.iter().position(|entry| entry.id == id)
                        {
                            let entry = entries.remove(index);
                            self.pending_value_drops.push(Box::new(entry.callback));
                        }
                    }
                }
            }
        }
    }

    /// 移除一个来源的反向边，并从每个消费方 memo 的依赖表中删掉该来源。
    pub(super) fn unlink_consumers(&mut self, key: DepKey) {
        let Some(consumers) = self.reverse.remove(&key) else {
            return;
        };
        for consumer in consumers {
            if let Some(cell) = self.memos.get_mut(consumer as usize) {
                let list = cell.word.list();
                self.memo_deps.retain(list, |dep| *dep != key);
            }
        }
    }
}
