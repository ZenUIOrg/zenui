//! runtime `observe` 子模块。
//!
//! 观察面：presentation/snapshot 收集、计数与节点/呈现访问器。

use super::input::*;
use super::text::*;
use super::turn::*;
use super::*;

impl RevealFlags {
    /// 焦点节点发生了变化。
    pub const fn focus_changed(self) -> bool {
        self.focus_changed
    }

    /// 聚焦输入的 caret 或 selection 发生了变化；节点目标 keydown 的
    /// caret 默认作用在不持有焦点的输入上时，也报告该输入的已提交变化。
    pub const fn caret_changed(self) -> bool {
        self.caret_changed
    }

    /// 组合的 preedit 发生了变化。
    pub const fn composition_changed(self) -> bool {
        self.composition_changed
    }

    /// 任一位置变化需要宿主执行显露。
    pub const fn needs_reveal(self) -> bool {
        self.focus_changed || self.caret_changed || self.composition_changed
    }

    pub(super) fn merge(&mut self, other: Self) {
        self.focus_changed |= other.focus_changed;
        self.caret_changed |= other.caret_changed;
        self.composition_changed |= other.composition_changed;
    }
}

impl RevealProbe {
    pub(super) fn diff(before: &Self, after: &Self) -> RevealFlags {
        let focus_changed = before.focused != after.focused;
        // 焦点换了输入时 caret 数值没有可比性，只报告焦点变化。选择区间由
        // caret/anchor 派生，不单独比较存储编码：折叠选择的 `None` 与
        // `Some((c, c))` 表示同一位置。
        let caret_changed =
            !focus_changed && (before.caret != after.caret || before.anchor != after.anchor);
        RevealFlags {
            focus_changed,
            caret_changed,
            composition_changed: before.preedit != after.preedit,
        }
    }
}

impl RoutedKeyFrame {
    pub(super) fn reveal(self) -> RevealFlags {
        RevealFlags {
            focus_changed: self.focus_changed,
            caret_changed: self.caret_changed,
            composition_changed: self.composition_changed,
        }
    }
}

impl CommittedPresentation {
    /// 两次提交之间的呈现是否不同。
    pub(super) fn differs(&self, after: &Self) -> bool {
        self.structure != after.structure
            || self.content != after.content
            || self.focused != after.focused
            || self.frames != after.frames
            || self.checkboxes != after.checkboxes
    }

    /// 焦点元素自己的已提交文本帧；焦点不是文本输入时为空。
    pub(super) fn focused_frame(&self) -> Option<&(NodeId, TextFrame)> {
        self.frames.get(&self.focused_element?)
    }
}

/// 两次已提交影子之间的路由帧差异。
///
/// 焦点变化按身份比较；caret/selection 只在焦点没有换元素时比较焦点元素，
/// 另加被路由元素自己的已提交变化（节点目标的 caret 默认可以作用在不持有
/// 焦点的输入上）。preedit 比较树内所有仍挂载的输入：组合移除与外部替换
/// 取消组合都是这棵树的呈现变化，即使被路由的是别的节点。
pub(super) fn committed_routed_frame(
    before: &CommittedPresentation,
    after: &CommittedPresentation,
    routed: Option<(usize, NodeId)>,
    focused_before: Option<(usize, NodeId)>,
) -> RoutedKeyFrame {
    let focus_changed = before.focused != after.focused;
    let mut caret_changed = false;
    if !focus_changed {
        caret_changed |= committed_caret_moved(before, after, focused_before);
    }
    caret_changed |= committed_caret_moved(before, after, routed);
    let composition_changed = before.frames.iter().any(|(element, (node, frame))| {
        after
            .frames
            .get(element)
            .is_some_and(|(after_node, after_frame)| {
                after_node == node && after_frame.preedit != frame.preedit
            })
    });
    RoutedKeyFrame {
        moved: before.differs(after),
        focus_changed,
        caret_changed,
        composition_changed,
    }
}

/// 同一个仍挂载的元素在两次提交之间的 caret/anchor 是否变化。
pub(super) fn committed_caret_moved(
    before: &CommittedPresentation,
    after: &CommittedPresentation,
    identity: Option<(usize, NodeId)>,
) -> bool {
    let Some((element, node)) = identity else {
        return false;
    };
    let Some((before_node, before_frame)) = before.frames.get(&element) else {
        return false;
    };
    let Some((after_node, after_frame)) = after.frames.get(&element) else {
        return false;
    };
    *before_node == node
        && *after_node == node
        && (before_frame.caret != after_frame.caret || before_frame.anchor != after_frame.anchor)
}

impl CommittedFrameBaseline {
    /// 记录当前所有树的已提交影子。
    pub(super) fn capture() -> Self {
        Self {
            trees: with_state(|state| {
                state
                    .trees
                    .iter()
                    .map(|(key, tree)| (*key, tree.revision, tree.committed.clone()))
                    .collect()
            }),
        }
    }

    /// 收尾之后与 turn 开始时的影子比较。
    ///
    /// `reveal_tree` 的已提交焦点、caret/selection 与 preedit 差异同时作为
    /// 显露标志返回；changed 覆盖所有推进了 revision 的树，即使变化发生在
    /// 被处理元素之外。
    pub(super) fn diff_since(&self, reveal_tree: Option<TreeSlot>) -> CommittedFrameDiff {
        self.diff_matching(|key| Some(key) == reveal_tree)
    }

    /// 收尾之后与 turn 开始时的影子比较，并入每棵受影响树的显露差异。
    ///
    /// 窗口命令与拖放没有单一目标树：收尾 flush、排队 Intent 与跨窗口
    /// 写入都可能结算任意树的焦点或编辑位置，因此这里合并所有推进了
    /// revision 且帧有差异的树的显露标志。
    pub(super) fn diff_since_all(&self) -> CommittedFrameDiff {
        self.diff_matching(|_| true)
    }

    /// 逐树比较影子；`reveal` 选中的树才并入显露差异。
    pub(super) fn diff_matching(&self, reveal: impl Fn(TreeSlot) -> bool) -> CommittedFrameDiff {
        with_state(|state| {
            let mut diff = CommittedFrameDiff::default();
            for (key, revision, before) in &self.trees {
                let Some(tree) = state.tree(*key) else {
                    continue;
                };
                if tree.revision == *revision {
                    continue;
                }
                let (Some(before), Some(after)) = (before.as_deref(), tree.committed.as_deref())
                else {
                    // 影子在首次提交时才建立；缺失时不能证明帧相同。
                    diff.moved = true;
                    continue;
                };
                if !before.differs(after) {
                    continue;
                }
                diff.moved = true;
                if reveal(*key) {
                    diff.reveal.merge(committed_reveal(before, after));
                }
            }
            diff
        })
    }
}

/// 两次已提交影子之间的显露差异。
///
/// 判定与 [`RevealProbe::diff`] 一致，但读取已提交帧而不是本地帧：焦点换了
/// 输入时只报告焦点变化；caret/selection 只在焦点没有换元素时比较焦点元素；
/// preedit 比较焦点元素在两次提交中的 preedit。
pub(super) fn committed_reveal(
    before: &CommittedPresentation,
    after: &CommittedPresentation,
) -> RevealFlags {
    let focus_changed = before.focused != after.focused;
    let caret_changed = !focus_changed
        && match (before.focused_frame(), after.focused_frame()) {
            (Some((before_node, before_frame)), Some((after_node, after_frame))) => {
                before_node == after_node
                    && (before_frame.caret != after_frame.caret
                        || before_frame.anchor != after_frame.anchor)
            }
            _ => false,
        };
    let composition_changed = focused_preedit(before) != focused_preedit(after);
    RevealFlags {
        focus_changed,
        caret_changed,
        composition_changed,
    }
}

/// 已提交影子里焦点元素的 preedit；没有焦点或焦点不是文本输入时为空。
pub(super) fn focused_preedit(presentation: &CommittedPresentation) -> Option<&str> {
    presentation
        .focused_frame()
        .and_then(|(_, frame)| frame.preedit.as_deref())
}

/// 已提交影子缺失时的防御性回退：按派发前后的本地帧计算路由差异。
///
/// 每棵已挂载树在首次提交时都会建立影子，公开入口走不到这里；保留它只为
/// 让缺失快照的内部路径不静默丢失 reveal 与 changed。
pub(super) fn live_routed_frame(
    frame_before: Option<&(TreeSlot, RevealProbe)>,
    hit_frame_before: Option<&(usize, NodeId, TextFrame)>,
) -> (RoutedKeyFrame, bool) {
    let mut frame = RoutedKeyFrame::default();
    if let Some((tree, before)) = frame_before {
        let diff = with_state(|state| RevealProbe::diff(before, &state.reveal_probe(*tree)));
        frame.focus_changed = diff.focus_changed();
        frame.caret_changed = diff.caret_changed();
        frame.composition_changed = diff.composition_changed();
    }
    if let Some((element, node, before)) = hit_frame_before {
        let after = with_state(|state| text_frame(state, *node, *element));
        frame.moved = after.as_ref() != Some(before);
        frame.caret_changed |= after
            .as_ref()
            .is_some_and(|after| after.caret != before.caret || after.anchor != before.anchor);
        frame.composition_changed |= after
            .as_ref()
            .is_some_and(|after| after.preedit != before.preedit);
    }
    let moved =
        frame.moved || frame.focus_changed || frame.caret_changed || frame.composition_changed;
    (frame, moved)
}

/// 已挂载的用户动作集合；焦点/组合等运行时事件不在此投影里。
///
/// `type="submit"` 的按钮没有 click 处理器也由内建默认激活；快照如实记录
/// Click 动作，辅助技术才能 Invoke 提交。
pub(super) fn actions_for_events(state: &State, events: &[usize], submit: bool) -> SnapshotActions {
    let mut actions = SnapshotActions::default();
    if submit {
        actions.insert(SnapshotAction::Click);
    }
    for id in events {
        let Some(event) = state.events.get(*id).and_then(Option::as_ref) else {
            continue;
        };
        match event_kind(event) {
            EventKind::Click => actions.insert(SnapshotAction::Click),
            EventKind::Change => actions.insert(SnapshotAction::Change),
            EventKind::Input => actions.insert(SnapshotAction::Input),
            _ => {}
        }
    }
    actions
}

impl State {
    /// 按仍挂载的元素增量或全量更新一棵树最近提交时的已发布帧。
    ///
    /// 结构未变时仅对本帧脏元素与脏文本做 $O(\text{dirty})$ 差量哈希与帧/复选更新，
    /// 结构变化或首次提交时执行一次全树初始化并建立节点级缓存。
    pub(super) fn refresh_committed_presentation(&mut self, key: TreeSlot) {
        // 与快照使用同一焦点判定：`presented_focus_in` 还会过滤已失去
        // 可聚焦性的元素，影子才不会记录宿主从未看到的焦点。身份用于比较
        // 焦点是否换了元素，槽位用于查找焦点元素自己的帧。
        let focused_element = self.presented_focus_in(key);
        let focused = focused_element.map(|element| self.elements[element].id);
        if !self.trees.contains_key(&key) {
            return;
        }
        let mut cache = self.committed_caches.remove(&key).unwrap_or_default();
        let can_incremental = cache.initialized && !cache.structure_dirty;
        let mut incremental_ok = can_incremental;
        if incremental_ok {
            let dirty_elements = std::mem::take(&mut cache.dirty_elements);
            let dirty_texts = std::mem::take(&mut cache.dirty_texts);
            for element in dirty_elements {
                let Some(old_hash) = cache.element_hashes.get(&element).copied() else {
                    incremental_ok = false;
                    break;
                };
                let new_hash = hash_single_element(self, element);
                if new_hash != old_hash {
                    cache.content_acc = cache
                        .content_acc
                        .wrapping_sub(old_hash)
                        .wrapping_add(new_hash);
                    cache.element_hashes.insert(element, new_hash);
                }
                match self.element_local(element) {
                    LocalState::TextInput(editor) => {
                        let entry = (self.elements[element].id, TextFrame::of(editor));
                        if cache.frames.get(&element) != Some(&entry) {
                            Rc::make_mut(&mut cache.frames).insert(element, entry);
                        }
                    }
                    LocalState::Checkbox { checked } => {
                        let entry = (self.elements[element].id, *checked);
                        if cache.checkboxes.get(&element) != Some(&entry) {
                            Rc::make_mut(&mut cache.checkboxes).insert(element, entry);
                        }
                    }
                    LocalState::None => {}
                }
            }
            if incremental_ok {
                for payload in dirty_texts {
                    let Some(old_hash) = cache.text_hashes.get(&payload).copied() else {
                        incremental_ok = false;
                        break;
                    };
                    let new_hash = hash_single_text(self, payload);
                    if new_hash != old_hash {
                        cache.content_acc = cache
                            .content_acc
                            .wrapping_sub(old_hash)
                            .wrapping_add(new_hash);
                        cache.text_hashes.insert(payload, new_hash);
                    }
                }
            }
        }
        if !incremental_ok {
            cache.element_hashes.clear();
            cache.text_hashes.clear();
            cache.dirty_elements.clear();
            cache.dirty_texts.clear();
            cache.content_acc = 0;
            let mut frames = BTreeMap::new();
            let mut checkboxes = BTreeMap::new();
            let mut structure = DefaultHasher::new();
            if let Some(tree) = self.trees.get(&key) {
                collect_committed_presentation_cached(
                    self,
                    &tree.nodes,
                    &mut frames,
                    &mut checkboxes,
                    &mut structure,
                    &mut cache.content_acc,
                    &mut cache.element_hashes,
                    &mut cache.text_hashes,
                );
            }
            cache.structure_hash = structure.finish();
            cache.frames = Rc::new(frames);
            cache.checkboxes = Rc::new(checkboxes);
            cache.structure_dirty = false;
            cache.initialized = true;
        }
        let presentation = CommittedPresentation {
            structure: cache.structure_hash,
            content: cache.content_acc,
            frames: Rc::clone(&cache.frames),
            checkboxes: Rc::clone(&cache.checkboxes),
            focused,
            focused_element,
        };
        self.committed_caches.insert(key, cache);
        if let Some(tree) = self.trees.get_mut(&key) {
            tree.committed = Some(Rc::new(presentation));
        }
    }

    /// 树在显露相关状态上的指纹：焦点节点与聚焦输入的 caret/selection/preedit。
    pub(super) fn reveal_probe(&self, key: TreeSlot) -> RevealProbe {
        let focused = self.focused_in(key);
        let node = focused.map(|element| self.elements[element].id);
        let Some(editor) = focused.and_then(|element| match self.element_local(element) {
            LocalState::TextInput(editor) => Some(editor),
            LocalState::None | LocalState::Checkbox { .. } => None,
        }) else {
            return RevealProbe {
                focused: node,
                caret: 0,
                anchor: 0,
                preedit: None,
            };
        };
        RevealProbe {
            focused: node,
            caret: editor.caret,
            anchor: editor.anchor,
            preedit: editor
                .composition
                .as_ref()
                .map(|composition| composition.preedit.clone()),
        }
    }

    /// 焦点窗口中的呈现焦点：仍在已提交树中且可聚焦。
    pub(super) fn presented_focus(&self) -> Option<usize> {
        self.active_tree_key()
            .and_then(|key| self.presented_focus_in(key))
    }

    pub(super) fn presented_focus_in(&self, key: TreeSlot) -> Option<usize> {
        self.focused_in(key)
            .filter(|element| self.element_is_mounted(*element) && self.is_focusable(*element))
    }

    pub(super) fn snapshot(&self, key: TreeSlot) -> Option<PresentationSnapshot> {
        let tree = self.tree(key)?;
        // revision 未推进时已构建的根仍然精确；重复读取只克隆 `Arc`。
        if let Some(cached) = tree.snapshot.borrow().as_ref()
            && cached.revision() == tree.revision
        {
            return Some(cached.clone());
        }
        self.build_snapshot(key)
    }

    /// 发布当前快照及相对上次成功发布的累计 delta。
    ///
    /// 发布基线按树保存；隐藏窗口在 hide 时清空，重新显示后的首次发布是
    /// 完整根（`delta == None`）。构建记录只在它的基线就是已发布根时
    /// 可用；跳过的发布或重新显示的窗口按完整根发布。读取快照本身不发布，
    /// 也不推进基线。
    pub(super) fn presentation_update(&self, key: TreeSlot) -> Option<PresentationUpdate> {
        let tree = self.tree(key)?;
        let snapshot = self.snapshot(key)?;
        let previous = tree.published.borrow().clone();
        let built = self.built_snapshot_delta(key);
        let delta = match (&previous, built) {
            (Some(previous), Some(delta))
                if previous.revision() == delta.from_revision()
                    && snapshot.revision() == delta.to_revision() =>
            {
                Some(delta)
            }
            _ => None,
        };
        *tree.published.borrow_mut() = Some(snapshot.clone());
        Some(PresentationUpdate::new(snapshot, delta))
    }

    /// 判定一个 Node ID 相对已提交界面的状态。
    pub(super) fn node_status(&self, node: NodeId) -> NodeStatus {
        if node.runtime_id() != self.id || !self.nodes.slot_exists(node.node()) {
            return NodeStatus::Unknown;
        }
        let Some(element) = self.element_slot(node) else {
            return NodeStatus::Stale;
        };
        if self.element_is_mounted(element) {
            NodeStatus::Live
        } else {
            NodeStatus::Stale
        }
    }
}

impl Runtime {
    /// 命中节点最终会激活的元素；`None` 表示没有可用的 click 目标。
    ///
    /// 宿主在按下时解析并记住该目标，松开时再用同一目标比较，避免容器
    /// 子节点或槽位复用把激活落到错误元素。自身或祖先禁用返回 `None`。
    pub fn click_target(&self, node: NodeId) -> Result<Option<NodeId>, DispatchError> {
        let state = self.state.borrow();
        match state.closest_click_target(node)? {
            Some(element) => Ok(Some(state.elements[element].id)),
            None => Ok(None),
        }
    }

    /// 命中节点最终会触发的 dblclick 元素；`None` 表示没有可用的双击目标。
    ///
    /// 宿主在按下时与 [`Self::click_target`] 分开解析并记住该目标：它只在
    /// 松开时 `click_count >= 2` 且普通 click 目标为空时接管，因此单次点击
    /// 的分派不变。自身或祖先禁用返回 `None`。
    pub fn dblclick_target(&self, node: NodeId) -> Result<Option<NodeId>, DispatchError> {
        let state = self.state.borrow();
        let element = state.element_for_node(node)?;
        if state.element_effectively_disabled(element) {
            return Ok(None);
        }
        Ok(state
            .closest_dblclick_target(element)
            .map(|element| state.elements[element].id))
    }

    /// 节点是否处于禁用子树；宿主据此抑制 hover/press 与激活。
    pub fn node_effectively_disabled(&self, node: NodeId) -> Result<bool, DispatchError> {
        let state = self.state.borrow();
        let element = state.element_for_node(node)?;
        Ok(state.element_effectively_disabled(element))
    }

    /// 当前焦点窗口中的文本；多窗口下不会混入其他窗口。
    pub fn texts(&self) -> Vec<String> {
        let state = self.state.borrow();
        let mut texts = Vec::new();
        if let Some(tree) = state.active_tree_key().and_then(|key| state.tree(key)) {
            collect_texts(&state, &tree.nodes, &mut texts);
        }
        texts
    }

    /// 当前焦点窗口中的 `For` 行；多窗口下不会混入其他窗口。
    pub fn for_items(&self) -> Vec<ItemInfo> {
        let state = self.state.borrow();
        let mut items = Vec::new();
        if let Some(tree) = state.active_tree_key().and_then(|key| state.tree(key)) {
            collect_items(&state, &tree.nodes, &mut items);
        }
        items
    }

    /// 组件 `label` 的 setup 累计运行次数；没有运行过时为 0。
    ///
    /// 每次组件挂载（含 `Show` 分支与 `For` 行重新挂载）各计一次；子组件按
    /// 自己的 label 单独计数。诊断与验收用它验证字段更新没有重跑组件 setup。
    pub fn setup_count(&self, label: &str) -> u64 {
        self.state
            .borrow()
            .setup_counts
            .get(label)
            .copied()
            .unwrap_or(0)
    }

    /// 字段一次性读取（`Field::read_once`）的累计次数。
    ///
    /// 诊断用：字段更新不应触发已挂载组件重新读取一次性值，因此它应与
    /// `setup_count` 一起保持不变。
    pub fn once_reads(&self) -> u64 {
        self.state.borrow().once_reads
    }

    /// 当前未释放的 Signal 数；已释放但槽位尚未回收的不计入。
    pub fn live_signals(&self) -> usize {
        self.state.borrow().reactive.live_signal_count()
    }

    /// 当前未释放的 Memo 数；已释放但槽位尚未回收的不计入。
    pub fn live_memos(&self) -> usize {
        self.state.borrow().reactive.live_memo_count()
    }

    /// 卸载时释放 owner 的累计次数。
    ///
    /// 每次结构释放（`Show` 分支切换、`For` 行移出窗口、组件或窗口树释放）
    /// 按拥有的节点逐个计数，因此它是节点级计数，不是逻辑卸载事件数。
    /// 诊断用，不表示当前存活数量。
    pub fn unmounts(&self) -> u64 {
        self.state.borrow().unmounts
    }

    /// 当前 live 数据的内存报告；UI/For 持久内存与共享 `RowSet` 分开计。
    ///
    /// 诊断与内存门禁使用；见 [`MemoryReport`] 的计费边界。报告只观察，
    /// 不触发回收：已释放 Store 的读取器条目要到下一次 turn 开始或 flush
    /// 结束才移除。`memory_report` 的 live 计数已经过滤释放条目。
    pub fn memory_report(&self) -> MemoryReport {
        self.state.borrow().memory_report()
    }

    /// arena 存储与依赖图的容量报告；反复 churn 后应与高水位持平。
    ///
    /// [`StorageReport::store_reader_entries`] 是原始映射长度，回收滞后会
    /// 直接出现在这里；[`StorageReport::store_readers`] 只计存活 Store。
    pub fn storage_report(&self) -> StorageReport {
        self.state.borrow().storage_report()
    }

    /// 测试/差分：当前未消费的提交日志长度。
    #[cfg(test)]
    pub(crate) fn pending_change_count(&self) -> usize {
        self.state.borrow().pending.borrow().len()
    }

    /// 当前焦点窗口的呈现 revision。
    ///
    /// 每个树维护自己的计数器；这里只读取当前活动树的版本，不再混合
    /// 全局计数器或其他窗口的变化。
    pub fn presentation_revision(&self) -> u64 {
        let state = self.state.borrow();
        state
            .active_tree_key()
            .and_then(|key| state.tree(key))
            .map_or(0, |tree| tree.revision)
    }

    /// 一棵已提交树的 revision；树不存在时为 0。
    ///
    /// 失败的 flush 只有在 `refresh_tree_once` 已经提交 revision 后才把
    /// 焦点/caret 写进 presentation；刷新之前的失败保持旧 revision，宿主
    /// 的已提交帧不会包含这次变化。
    pub(super) fn tree_revision(&self, tree: TreeSlot) -> u64 {
        self.state
            .borrow()
            .tree(tree)
            .map_or(0, |tree| tree.revision)
    }

    /// 指定窗口所属树的呈现 revision；隐藏但存活的窗口也可以读取。
    pub fn presentation_revision_of(&self, window: WindowCtx) -> Result<u64, WindowError> {
        let state = self.state.borrow();
        if window.runtime != state.id {
            return Err(WindowError::WrongRuntime);
        }
        if !state.window_live_in_tree(window) {
            return Err(WindowError::Stale);
        }
        state
            .tree(TreeSlot::Window(window.key))
            .map(|tree| tree.revision)
            .ok_or(WindowError::Stale)
    }

    /// 动态绑定槽求值总次数；静态/once 槽与 setup 读取不计入。
    ///
    /// 性能门禁按 turn 读取差值；该计数与 Store 指标独立。
    pub fn binding_evaluations(&self) -> u64 {
        self.state.borrow().binding_evaluations
    }

    /// 完成的 memo compute 总次数；相等值与毒化恢复都按一次结算计数。
    pub fn memo_recomputes(&self) -> u64 {
        self.state.borrow().memo_recomputes
    }

    /// 实际构建 presentation snapshot 根的总次数；revision 未变的读取复用
    /// 共享根、不计数。用于验证滚动与指针输入不重建快照。
    pub fn presentation_builds(&self) -> u64 {
        self.state.borrow().presentation_builds.get()
    }

    /// 快照路径复制新分配的元素与文本节点累计数；完整根记全部节点。
    ///
    /// 这是构建成本，不是 delta 范围：`snapshot_nodes_rebuilt` 仍统计
    /// changed + inserted。
    pub fn snapshot_nodes_copied(&self) -> u64 {
        self.state.borrow().snapshot_nodes_copied.get()
    }

    /// 快照构建中以共享句柄挂接、未复制的子树根累计数；趋势与 soak 观察。
    pub fn snapshot_subtrees_reused(&self) -> u64 {
        self.state.borrow().snapshot_subtrees_reused.get()
    }

    /// label 对应的文本输入当前的本地 caret 字符偏移。
    ///
    /// 找不到该 label、目标不是文本输入时返回 `None`。偏移是编辑器本地
    /// 状态，可能领先于模型已提交值。
    pub fn caret(&self, label: &str) -> Option<usize> {
        self.state
            .borrow()
            .text_input(&FindTarget::Label(label.to_owned()))
    }

    /// 当前编辑器本地的 preedit；未在组合中时为 `None`。
    pub fn preedit(&self, label: &str) -> Option<String> {
        let state = self.state.borrow();
        let element = state.find_element(&FindTarget::Label(label.to_owned()))?;
        match state.element_local(element) {
            LocalState::TextInput(editor) => editor
                .composition
                .as_ref()
                .map(|composition| composition.preedit.clone()),
            _ => None,
        }
    }

    /// 把 label 对应的文本输入 caret 移到 `offset`（按字符计）并折叠选区。
    ///
    /// 返回是否接受了这次移动：找不到目标、目标不接受输入（禁用）或正在
    /// IME 组合时返回 `false` 且状态不变。偏移不做夹取，越界值会原样写入
    /// 本地编辑状态；调用方应按当前文本长度传值。位置变化会推进树
    /// revision，宿主据此显露新 caret。
    pub fn set_caret(&mut self, label: &str, offset: usize) -> bool {
        self.state
            .borrow_mut()
            .set_text_input_caret(&FindTarget::Label(label.to_owned()), offset)
    }

    /// 当前接收输入的窗口；没有可见窗口时为 `None`。
    pub fn focused_window(&self) -> Option<WindowCtx> {
        let state = self.state.borrow();
        state
            .focused_window
            .filter(|key| state.window_is_visible(key))
            .and_then(|key| state.window_ctx(key))
    }

    /// 当前呈现焦点的 tag 与可访问标签；没有焦点时返回 `None`。
    ///
    /// 读取的是已提交呈现的焦点，而不是派发中的本地状态。
    pub fn focused(&self) -> Option<FocusInfo> {
        let state = self.state.borrow();
        let element = state.presented_focus()?;
        Some(FocusInfo {
            tag: state.element_tag(element),
            label: state.element_label_text(element).map(ToOwned::to_owned),
        })
    }

    /// label 对应的复选框当前的本地 checked 值。
    ///
    /// 找不到该 label 或目标不是复选框时返回 `None`。受控复选框在 flush
    /// 后会与 `checked` 绑定对齐；这之前读到的是本地切换值。
    pub fn checked(&self, label: &str) -> Option<bool> {
        let state = self.state.borrow();
        let element = state.find_element(&FindTarget::Label(label.to_owned()))?;
        match state.element_local(element) {
            LocalState::Checkbox { checked } => Some(*checked),
            _ => None,
        }
    }

    /// 焦点窗口最近一次提交界面的只读呈现描述；生成过程不执行用户闭包，也不改变界面。
    pub fn presentation(&self) -> Result<PresentationSnapshot, MountError> {
        let state = self.state.borrow();
        state
            .active_tree_key()
            .and_then(|key| state.snapshot(key))
            .ok_or(MountError::Component(
                "presentation snapshot requires a visible committed interface",
            ))
    }

    /// 指定窗口的呈现快照；窗口已关闭、属于其他 Runtime 或没有已提交树时拒绝。
    ///
    /// 这是给 UIA、测试与查询使用的便捷入口，不发布 delta，也不推进发布基线。
    pub fn presentation_of(&self, window: WindowCtx) -> Result<PresentationSnapshot, WindowError> {
        let state = self.state.borrow();
        if window.runtime != state.id {
            return Err(WindowError::WrongRuntime);
        }
        if !state.window_is_live(window.key, window.activation, window.owner) {
            return Err(WindowError::Stale);
        }
        if !state.window_is_visible(window.key) {
            return Err(WindowError::Hidden);
        }
        state
            .snapshot(TreeSlot::Window(window.key))
            .ok_or(WindowError::Stale)
    }

    /// 当前活动树的呈现发布单位：快照与相对上次成功发布的累计 delta。
    ///
    /// 首次发布、隐藏窗口重新显示后的首次发布，或没有可安全累计的基线时，
    /// [`PresentationUpdate::delta`] 为 `None`，消费方按完整根重建。
    pub fn presentation_update(&self) -> Result<PresentationUpdate, MountError> {
        let state = self.state.borrow();
        state
            .active_tree_key()
            .and_then(|key| state.presentation_update(key))
            .ok_or(MountError::Component(
                "presentation update requires a visible committed interface",
            ))
    }

    /// 指定窗口的呈现发布单位；隐藏窗口拒绝发布，显示后的首次发布是完整根。
    pub fn presentation_update_of(
        &self,
        window: WindowCtx,
    ) -> Result<PresentationUpdate, WindowError> {
        let state = self.state.borrow();
        if window.runtime != state.id {
            return Err(WindowError::WrongRuntime);
        }
        if !state.window_is_live(window.key, window.activation, window.owner) {
            return Err(WindowError::Stale);
        }
        if !state.window_is_visible(window.key) {
            return Err(WindowError::Hidden);
        }
        state
            .presentation_update(TreeSlot::Window(window.key))
            .ok_or(WindowError::Stale)
    }

    /// 当前应用外观。
    pub fn appearance(&self) -> Appearance {
        self.state.borrow().appearance
    }

    /// 设置应用外观；只失效依赖外观的 memo，并在已挂载时刷新一帧。
    ///
    /// 这是宿主/应用边界上的结构 turn：外观写入会让所有树重新结算依赖
    /// 外观的 memo 与结构触发。报告收集每一条 typed 失败（包括多棵树的
    /// flush 失败），不把第一棵树的错误变成入口错误。
    ///
    /// 当前实现**总是**返回 `Ok(report)`：`Runtime` 自己持有状态，这条路径
    /// 没有“运行时不可用”的分支；保留 `Result` 是为了与其它宿主 turn 入口
    /// （例如带窗口校验的 `set_row_windows`）同型，并为将来的前置校验保留
    /// 错误位。
    pub fn set_appearance(&mut self, appearance: Appearance) -> Result<TurnReport, MountError> {
        let state = self.state.clone();
        context::install(&state, || {
            let mut report = TurnReport::default();
            with_state(|state| state.set_appearance(appearance));
            if with_state(|state| state.trees.is_empty()) {
                // 外观写入确实发生了，但没有界面进入刷新；与其它无树
                // 入口一样在这里结算延迟清理与提交日志。
                self.settle_windowless_cleanup();
                return Ok(report);
            }
            let before = with_state(|state| state.next_tree_revision);
            with_state(State::begin_turn);
            if let Err(error) = self.refresh_internal() {
                report.push_error(turn_error_from_mount(error));
            }
            if with_state(|state| state.next_tree_revision) != before {
                report.mark_changed();
            }
            self.drain_turn_state(&mut report);
            Ok(report)
        })
    }

    /// 对照当前已提交界面判定一个 Node ID：存活、已卸载或从未分配。
    pub fn node_status(&self, node: NodeId) -> NodeStatus {
        self.state.borrow().node_status(node)
    }
}

/// 收集一棵树的已发布帧：文本/复选本地值、树内焦点、挂载结构指纹与快照
/// 渲染的其余内容指纹。
///
/// 结构指纹按遍历顺序写入每个挂载节点的身份；值刷新不会改变挂载节点身份，
/// Show 分支切换、For 已挂载行集变化与挂载/卸载会。窗口化 For 的行带
/// 字段（`first_row`/`total_rows`）也属于指纹：它们经快照的 `row_bands`
/// 发布。未窗口化 For 不发布行带，这两个字段不参与。指纹在提交时从
/// **已提交的挂载树**计算，拟议结构回滚后的临时挂载不会留在基线里。
///
/// 内容指纹只覆盖快照渲染、但不在 `frames`/`checkboxes`/结构里的已提交
/// 状态：纯文本节点文本、属性值与样式值。绑定槽仍是值权威，这里读取已
/// 提交值而不重新求值。
#[inline]
fn mix_committed_hash(mut x: u64) -> u64 {
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

fn hash_single_text(state: &State, payload: u32) -> u64 {
    let mut hasher = DefaultHasher::new();
    0u8.hash(&mut hasher);
    payload.hash(&mut hasher);
    hash_committed_text(state, payload, &mut hasher);
    mix_committed_hash(hasher.finish())
}

fn hash_single_element(state: &State, element: usize) -> u64 {
    let mut hasher = DefaultHasher::new();
    1u8.hash(&mut hasher);
    element.hash(&mut hasher);
    hash_committed_element_content(state, element, &mut hasher);
    mix_committed_hash(hasher.finish())
}

#[allow(clippy::too_many_arguments)]
fn collect_committed_presentation_cached(
    state: &State,
    nodes: &[MountedNode],
    frames: &mut BTreeMap<usize, (NodeId, TextFrame)>,
    checkboxes: &mut BTreeMap<usize, (NodeId, bool)>,
    structure: &mut DefaultHasher,
    content_acc: &mut u64,
    element_hashes: &mut std::collections::HashMap<usize, u64>,
    text_hashes: &mut std::collections::HashMap<u32, u64>,
) {
    for node in nodes {
        match node {
            MountedNode::Text(id) => {
                0u8.hash(structure);
                id.hash(structure);
                let h = hash_single_text(state, *id);
                *content_acc = content_acc.wrapping_add(h);
                text_hashes.insert(*id, h);
            }
            MountedNode::Element(id) => {
                1u8.hash(structure);
                id.hash(structure);
                match state.element_local(*id) {
                    LocalState::TextInput(editor) => {
                        frames.insert(*id, (state.elements[*id].id, TextFrame::of(editor)));
                    }
                    LocalState::Checkbox { checked } => {
                        checkboxes.insert(*id, (state.elements[*id].id, *checked));
                    }
                    LocalState::None => {}
                }
                let h = hash_single_element(state, *id);
                *content_acc = content_acc.wrapping_add(h);
                element_hashes.insert(*id, h);
                collect_committed_presentation_cached(
                    state,
                    &state.elements[*id].children,
                    frames,
                    checkboxes,
                    structure,
                    content_acc,
                    element_hashes,
                    text_hashes,
                );
            }
            MountedNode::Component(id) => {
                2u8.hash(structure);
                id.hash(structure);
                collect_committed_presentation_cached(
                    state,
                    &state.components[*id].children,
                    frames,
                    checkboxes,
                    structure,
                    content_acc,
                    element_hashes,
                    text_hashes,
                );
            }
            MountedNode::Show(payload) => {
                3u8.hash(structure);
                payload.hash(structure);
                let show = state.nodes.show(*payload);
                if let Some(branch) = &show.active {
                    collect_committed_presentation_cached(
                        state,
                        &branch.children,
                        frames,
                        checkboxes,
                        structure,
                        content_acc,
                        element_hashes,
                        text_hashes,
                    );
                }
            }
            MountedNode::For(payload) => {
                4u8.hash(structure);
                payload.hash(structure);
                let for_node = state.nodes.for_node(*payload);
                let has_row_band = for_node.host_row_band().is_some();
                if has_row_band {
                    for_node.first_row.hash(structure);
                    for_node.total_rows.hash(structure);
                }
                if let Some((top, _)) = for_node.spacers {
                    5u8.hash(structure);
                    top.hash(structure);
                    let h = hash_single_element(state, top);
                    *content_acc = content_acc.wrapping_add(h);
                    element_hashes.insert(top, h);
                }
                for key in &for_node.order {
                    key.hash(structure);
                    if let Some(item) = for_node.items.get(key) {
                        if has_row_band {
                            item.row_index.hash(structure);
                        }
                        collect_committed_presentation_cached(
                            state,
                            &item.children,
                            frames,
                            checkboxes,
                            structure,
                            content_acc,
                            element_hashes,
                            text_hashes,
                        );
                    }
                }
                if let Some((_, bottom)) = for_node.spacers {
                    6u8.hash(structure);
                    bottom.hash(structure);
                    let h = hash_single_element(state, bottom);
                    *content_acc = content_acc.wrapping_add(h);
                    element_hashes.insert(bottom, h);
                }
            }
        }
    }
}

/// 哈希纯文本节点在已提交快照里渲染的文本。
///
/// 与 [`State::text_value`] 的渲染一致：没有绑定表或首次求值尚未成功时
/// 呈现为空串，因此指纹也按空串计。
pub(super) fn hash_committed_text(state: &State, payload: u32, hasher: &mut DefaultHasher) {
    let text = state.nodes.text(payload);
    let committed = state
        .nodes
        .binding_table(text.tree)
        .and_then(|table| table.text_current(text.binding))
        .unwrap_or_default();
    7u8.hash(hasher);
    committed.hash(hasher);
}

/// 哈希元素在已提交快照里渲染的数据属性、类型化语义与样式值。
///
/// 逐项复现 [`snapshot_attrs`] 与 [`snapshot_styles`] 的渲染：没有绑定表、
/// 没有已提交值或类型不是 text/bool/role/样式值的条目都不进入指纹；文本
/// 输入与复选框的本地 `value`/`checked` 覆盖与快照一致（这些本地值也已在
/// `frames`/`checkboxes` 里比较，这里保持指纹与快照同形）。语义属性不进入
/// 快照属性列表，但投影为富语义，因此仍按绑定值与数据属性一样进入内容指纹。
/// class 声明虽由挂载计划静态给出，也按快照顺序廉价哈希，指纹才与
/// `snapshot_styles` 的输出一一对应。
pub(super) fn hash_committed_element_content(
    state: &State,
    element: usize,
    hasher: &mut DefaultHasher,
) {
    let table = state.element_binding_table(element);
    let local = state.element_local(element);
    let mut rendered_value = false;
    let mut rendered_checked = false;
    for attr in state.element_attrs(element) {
        // 引用关系目标没有绑定槽；它的变化由结构指纹覆盖（绑定只在元素
        // 挂载/卸载时改变），这里不重复计入内容哈希。
        let Some(binding) = attr.binding else {
            continue;
        };
        let Some(table) = table else {
            break;
        };
        let rendered = if table.is_text(binding) {
            table.text_current(binding).map(RenderedValue::Text)
        } else if table.is_opt_text(binding) {
            table
                .opt_text_current(binding)
                .flatten()
                .map(RenderedValue::Text)
        } else if table.is_bool(binding) {
            table.bool_current(binding).map(RenderedValue::Bool)
        } else if table.is_role(binding) {
            table.role_current(binding).map(RenderedValue::Role)
        } else if table.is_icon(binding) {
            table.icon_current(binding).map(RenderedValue::Icon)
        } else if table.is_image(binding) {
            table.image_current(binding).map(RenderedValue::Image)
        } else {
            None
        };
        let Some(rendered) = rendered else {
            continue;
        };
        // 快照在绑定值之后用本地状态覆盖同名属性，位置保持不变。
        match (attr.name, local) {
            ("value", LocalState::TextInput(editor)) => {
                rendered_value = true;
                hash_rendered_attr(hasher, attr.name, RenderedValue::Text(&editor.value));
            }
            ("checked", LocalState::Checkbox { checked }) => {
                rendered_checked = true;
                hash_rendered_attr(hasher, attr.name, RenderedValue::Bool(*checked));
            }
            _ => {
                rendered_value |= attr.name == "value";
                rendered_checked |= attr.name == "checked";
                hash_rendered_attr(hasher, attr.name, rendered);
            }
        }
    }
    // 快照为没有同名已渲染属性的本地状态补一条；顺序在绑定属性之后。
    if let LocalState::Checkbox { checked } = local
        && !rendered_checked
    {
        hash_rendered_attr(hasher, "checked", RenderedValue::Bool(*checked));
    }
    if let LocalState::TextInput(editor) = local
        && !rendered_value
    {
        hash_rendered_attr(hasher, "value", RenderedValue::Text(&editor.value));
    }
    let style_set = state.element_style_set(element);
    if style_set != zenui_style::cascade::StyleSet::EMPTY {
        11u8.hash(hasher);
        style_set.hash(hasher);
    }
    let dyn_inline = style_mount::snapshot_dynamic_inline_decls(state, element);
    for decl in &dyn_inline {
        12u8.hash(hasher);
        decl.hash(hasher);
    }
}

/// 哈希一个已渲染属性；组件类型标签区分同名但不同值类型的属性。
pub(super) fn hash_rendered_attr(
    hasher: &mut DefaultHasher,
    name: &'static str,
    value: RenderedValue<'_>,
) {
    10u8.hash(hasher);
    name.hash(hasher);
    match value {
        RenderedValue::Text(text) => {
            0u8.hash(hasher);
            text.hash(hasher);
        }
        RenderedValue::Bool(value) => {
            1u8.hash(hasher);
            value.hash(hasher);
        }
        RenderedValue::Role(role) => {
            2u8.hash(hasher);
            role.hash(hasher);
        }
        RenderedValue::Icon(glyph) => {
            3u8.hash(hasher);
            glyph.hash(hasher);
        }
        RenderedValue::Image(handle) => {
            4u8.hash(hasher);
            handle.hash(hasher);
        }
    }
}

pub(super) fn collect_elements(state: &State, nodes: &[MountedNode], order: &mut Vec<usize>) {
    for node in nodes {
        match node {
            MountedNode::Text(_) => {}
            MountedNode::Element(id) => {
                order.push(*id);
                collect_elements(state, &state.elements[*id].children, order);
            }
            MountedNode::Component(id) => {
                collect_elements(state, &state.components[*id].children, order);
            }
            MountedNode::Show(payload) => {
                let show = state.nodes.show(*payload);
                if let Some(branch) = &show.active {
                    collect_elements(state, &branch.children, order);
                }
            }
            MountedNode::For(payload) => {
                let for_node = state.nodes.for_node(*payload);
                if let Some((top, _)) = for_node.spacers {
                    order.push(top);
                }
                for key in &for_node.order {
                    if let Some(item) = for_node.items.get(key) {
                        collect_elements(state, &item.children, order);
                    }
                }
                if let Some((_, bottom)) = for_node.spacers {
                    order.push(bottom);
                }
            }
        }
    }
}

pub(super) fn collect_focusable(state: &State, nodes: &[MountedNode], order: &mut Vec<usize>) {
    for node in nodes {
        match node {
            MountedNode::Text(_) => {}
            MountedNode::Element(id) => {
                if state.is_focusable(*id) {
                    order.push(*id);
                }
                // 禁用或 `inert` 元素的子树整体退出焦点顺序，不能只跳过元素本身。
                if !state.element_is_disabled(*id)
                    && state.element_attr_bool(*id, "inert") != Some(true)
                {
                    collect_focusable(state, &state.elements[*id].children, order);
                }
            }
            MountedNode::Component(id) => {
                collect_focusable(state, &state.components[*id].children, order);
            }
            MountedNode::Show(payload) => {
                let show = state.nodes.show(*payload);
                if let Some(branch) = &show.active {
                    collect_focusable(state, &branch.children, order);
                }
            }
            MountedNode::For(payload) => {
                let for_node = state.nodes.for_node(*payload);
                for key in &for_node.order {
                    if let Some(item) = for_node.items.get(key) {
                        collect_focusable(state, &item.children, order);
                    }
                }
            }
        }
    }
}

/// 元素是否按独立静态事实对垂直轴建立裁剪（规则与渲染层 `ResolvedStyle::effective_overflow_y().clips()` 一致）。
///
/// 按 CSS Overflow 3：任一轴为 `hidden` / `scroll` / `auto` 时另一轴的 `visible` 计算为 `auto`
/// 因而两轴都裁剪；但 `overflow-x: clip; overflow-y: visible` 仅裁剪水平轴，不裁剪垂直轴。
/// 运行时侧仅基于元素自身静态样式集与默认环境做最佳努力归属；依赖祖先传播工具类或尺寸条件的
/// 溢出由渲染层 `SceneRowBand` 在最终场景构建时权威重解析。
pub(super) fn element_clips_vertically(state: &State, element: usize) -> bool {
    let style_set = state.element_style_set(element);
    let dyn_inline = style_mount::snapshot_dynamic_inline_decls(state, element);
    if !style_set.has_compiled_cascade() && dyn_inline.is_empty() {
        return false;
    }
    let elem_attrs = snapshot_attrs(state, element);
    let (cascade_ox, cascade_oy) = style_mount::element_style_set_overflow(
        state.element_tag(element),
        &elem_attrs.attrs,
        &elem_attrs.semantics,
        state.element_is_disabled(element),
        style_set,
        &dyn_inline,
    );
    let overflow_x = cascade_ox.unwrap_or(zenui_style::cascade::OverflowVal::Visible);
    let overflow_y = cascade_oy.unwrap_or(zenui_style::cascade::OverflowVal::Visible);
    !matches!(overflow_y, zenui_style::cascade::OverflowVal::Visible)
        || matches!(
            overflow_x,
            zenui_style::cascade::OverflowVal::Hidden
                | zenui_style::cascade::OverflowVal::Scroll
                | zenui_style::cascade::OverflowVal::Auto
        )
}

#[cfg(test)]
pub(crate) fn element_clips_vertically_for_test(state: &State, element: usize) -> bool {
    element_clips_vertically(state, element)
}

pub(super) fn snapshot_edit(local: &LocalState) -> Option<TextEditState> {
    let LocalState::TextInput(editor) = local else {
        return None;
    };
    Some(TextEditState::new(
        editor.caret,
        editor.anchor,
        editor.selection,
        editor
            .composition
            .as_ref()
            .map(|composition| composition.preedit.clone()),
        editor
            .composition
            .as_ref()
            .map(|composition| composition.base_range()),
    ))
}

/// 快照元素载荷：数据属性与从同一份已提交值投影出的类型化语义。
pub(super) struct SnapshotElementAttrs {
    pub(super) attrs: Vec<SnapshotAttr>,
    pub(super) semantics: SnapshotSemantics,
}

/// 只复制已提交的数据属性，并同步投影类型化语义。
///
/// 挂载时写入的是固有可聚焦性与已挂载动作；角色、名称、状态、方向、层级、
/// 值范围与关系必须在每次构建时从当前已提交属性重新投影，动态绑定变化才会
/// 进入快照与增量。角色绑定保存类型化 `Role`，直接写入语义；其余语义键按
/// 词汇登记的键投影，不进入属性列表。数据属性按源码拼写保留。
pub(super) fn snapshot_attrs(state: &State, element: usize) -> SnapshotElementAttrs {
    let table = state.element_binding_table(element);
    let mut semantics = state.element_semantics(element);
    let mut attrs: Vec<SnapshotAttr> = Vec::new();
    for attr in state.element_attrs(element) {
        // 引用关系在每次构建时解析成当前绑定的节点身份；目标未挂载或
        // 引用失效时不发布关系，不回退到字符串 id 或相邻元素。
        if !attr.relation_refs.is_empty() {
            if let Some(key) = attr.key {
                let targets: Vec<NodeId> = attr
                    .relation_refs
                    .iter()
                    .filter_map(|reference| state.relation_target_in_tree(*reference, element))
                    .collect();
                semantics.apply_relation_nodes(key, &targets);
            }
            continue;
        }
        let Some(binding) = attr.binding else {
            continue;
        };
        let Some(table) = table else {
            break;
        };
        if table.is_role(binding) {
            if attr.key == Some(AttrKey::Role)
                && let Some(role) = table.role_current(binding)
            {
                semantics.set_role(role);
            }
            continue;
        }
        let value = if table.is_text(binding) {
            table.text_current(binding).map(SnapshotValue::text)
        } else if table.is_opt_text(binding) {
            table
                .opt_text_current(binding)
                .flatten()
                .map(SnapshotValue::text)
        } else if table.is_bool(binding) {
            table.bool_current(binding).map(SnapshotValue::Bool)
        } else if table.is_icon(binding) {
            table.icon_current(binding).map(SnapshotValue::Icon)
        } else if table.is_image(binding) {
            table.image_current(binding).map(SnapshotValue::Image)
        } else {
            None
        };
        let Some(value) = value else {
            continue;
        };
        let semantic = attr.key.is_some_and(AttrKey::is_semantic);
        if let Some(key) = attr.key {
            semantics.apply_attr(key, &value);
        }
        if !semantic {
            attrs.push(SnapshotAttr::new(attr.name, value));
        }
    }
    if state.element_tab_index(element).is_some() {
        semantics.set_focusable(true);
    }
    // 动态 active descendant 覆盖静态关系属性：目标仍挂载且在同一棵树时
    // 发布动态目标；能力接管过而目标失效时清除同键静态关系，不回退到
    // 其它项。
    match state.element_active_descendant_override(element) {
        Some(Some(target)) => semantics.apply_relation_node(AttrKey::ActiveDescendant, target),
        Some(None) => semantics.clear_relation_node(AttrKey::ActiveDescendant),
        None => {}
    }
    // 无 `checked` 绑定的 checkbox 由本地编辑状态决定呈现；有绑定时两者在已提交帧一致。
    if let LocalState::Checkbox { checked } = state.element_local(element) {
        match attrs.iter_mut().find(|attr| attr.name() == "checked") {
            Some(attr) => attr.set_value(SnapshotValue::Bool(*checked)),
            None => attrs.push(SnapshotAttr::new("checked", SnapshotValue::Bool(*checked))),
        }
        semantics.apply_attr(AttrKey::Checked, &SnapshotValue::Bool(*checked));
    }
    // 文本输入无条件发布编辑器文本：没有 `value` 绑定的输入同样要呈现
    // 已提交的本地编辑，Scene 与 UIA 都读取这个属性。
    if let LocalState::TextInput(editor) = state.element_local(element) {
        match attrs.iter_mut().find(|attr| attr.name() == "value") {
            Some(attr) => attr.set_value(SnapshotValue::text(editor.value.as_str())),
            None => attrs.push(SnapshotAttr::new(
                "value",
                SnapshotValue::text(editor.value.as_str()),
            )),
        }
    }
    SnapshotElementAttrs { attrs, semantics }
}

pub(super) fn collect_texts(state: &State, nodes: &[MountedNode], texts: &mut Vec<String>) {
    for node in nodes {
        match node {
            MountedNode::Text(payload) => texts.push(state.text_value(*payload)),
            MountedNode::Element(id) => collect_texts(state, &state.elements[*id].children, texts),
            MountedNode::Component(id) => {
                collect_texts(state, &state.components[*id].children, texts);
            }
            MountedNode::Show(payload) => {
                let show = state.nodes.show(*payload);
                if let Some(branch) = &show.active {
                    collect_texts(state, &branch.children, texts);
                }
            }
            MountedNode::For(payload) => {
                let for_node = state.nodes.for_node(*payload);
                for key in &for_node.order {
                    if let Some(item) = for_node.items.get(key) {
                        collect_texts(state, &item.children, texts);
                    }
                }
            }
        }
    }
}

pub(super) fn collect_items(state: &State, nodes: &[MountedNode], items: &mut Vec<ItemInfo>) {
    for node in nodes {
        match node {
            MountedNode::Text(_) => {}
            MountedNode::Element(id) => {
                collect_items(state, &state.elements[*id].children, items);
            }
            MountedNode::Component(id) => {
                collect_items(state, &state.components[*id].children, items);
            }
            MountedNode::Show(payload) => {
                let show = state.nodes.show(*payload);
                if let Some(branch) = &show.active {
                    collect_items(state, &branch.children, items);
                }
            }
            MountedNode::For(payload) => {
                let for_node = state.nodes.for_node(*payload);
                for id in &for_node.order {
                    if let Some(item) = for_node.items.get(id) {
                        items.push(ItemInfo {
                            store: for_node.store,
                            row: *id,
                            instance: item.instance,
                            owner: item.owner,
                        });
                        collect_items(state, &item.children, items);
                    }
                }
            }
        }
    }
}

pub(super) fn event_kind_name(kind: EventKind) -> &'static str {
    match kind {
        EventKind::Click => "click",
        EventKind::ClickCapture => "click_capture",
        EventKind::ClickBubble => "click_bubble",
        EventKind::DblClick => "dblclick",
        EventKind::ContextMenu => "contextmenu",
        EventKind::ContextMenuCapture => "contextmenu_capture",
        EventKind::ContextMenuBubble => "contextmenu_bubble",
        EventKind::Input => "input",
        EventKind::Change => "change",
        EventKind::Submit => "submit",
        EventKind::Reset => "reset",
        EventKind::KeyDown => "keydown",
        EventKind::KeyDownCapture => "keydown_capture",
        EventKind::KeyDownBubble => "keydown_bubble",
        EventKind::KeyUp => "keyup",
        EventKind::KeyUpCapture => "keyup_capture",
        EventKind::KeyUpBubble => "keyup_bubble",
        EventKind::Focus => "focus",
        EventKind::Blur => "blur",
        EventKind::FocusIn => "focusin",
        EventKind::FocusOut => "focusout",
        EventKind::CompositionStart => "compositionstart",
        EventKind::CompositionUpdate => "compositionupdate",
        EventKind::CompositionEnd => "compositionend",
        EventKind::CompositionCancel => "compositioncancel",
        EventKind::BeforeInput => "beforeinput",
        EventKind::Copy => "copy",
        EventKind::Paste => "paste",
        EventKind::Cut => "cut",
        EventKind::SelectionChange => "selectionchange",
        EventKind::Scroll => "scroll",
        EventKind::ScrollEnd => "scrollend",
        EventKind::Resize => "resize",
        EventKind::PointerDown => "pointerdown",
        EventKind::PointerDownCapture => "pointerdown_capture",
        EventKind::PointerDownBubble => "pointerdown_bubble",
        EventKind::PointerMove => "pointermove",
        EventKind::PointerMoveCapture => "pointermove_capture",
        EventKind::PointerMoveBubble => "pointermove_bubble",
        EventKind::PointerUp => "pointerup",
        EventKind::PointerUpCapture => "pointerup_capture",
        EventKind::PointerUpBubble => "pointerup_bubble",
        EventKind::PointerCancel => "pointercancel",
        EventKind::PointerCancelCapture => "pointercancel_capture",
        EventKind::PointerCancelBubble => "pointercancel_bubble",
        EventKind::PointerEnter => "pointerenter",
        EventKind::PointerLeave => "pointerleave",
        EventKind::LostPointerCapture => "lostpointercapture",
        EventKind::GestureTap => "tap",
        EventKind::GestureLongPress => "longpress",
        EventKind::GesturePanStart => "panstart",
        EventKind::GesturePanMove => "panmove",
        EventKind::GesturePanEnd => "panend",
        EventKind::GesturePanCancel => "pancancel",
        EventKind::GesturePinchStart => "pinchstart",
        EventKind::GesturePinchMove => "pinchmove",
        EventKind::GesturePinchEnd => "pinchend",
        EventKind::GesturePinchCancel => "pinchcancel",
        EventKind::Wheel => "wheel",
        EventKind::WheelCapture => "wheel_capture",
        EventKind::WheelBubble => "wheel_bubble",
        EventKind::AnchorVisibility => "anchorvisibility",
        EventKind::AnchorLost => "anchorlost",
        EventKind::WindowHidden => "windowhidden",
        EventKind::WindowClosed => "windowclosed",
        EventKind::EnterFinished => "enterfinished",
        EventKind::ExitFinished => "exitfinished",
    }
}
