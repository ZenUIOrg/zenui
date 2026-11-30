//! runtime `observe` 子模块。
//!
//! 观察面：presentation/snapshot 收集、诊断与计数、节点与呈现访问器。

use super::input::*;
use super::state::*;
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

impl RuntimeDiagnostic {
    /// 面向开发者的可执行建议；没有固定修复写法时返回 `None`。
    ///
    /// [`RuntimeDiagnostic::MemoValueBinding`] 返回推荐的 Signal 绑定形式，
    /// 宿主可以直接展示；`value` 直接绑定 `Signal<String>` 才能让相等写入
    /// 也结算文本编辑。
    pub const fn suggestion(&self) -> Option<&'static str> {
        match self {
            Self::MemoValueBinding { .. } => Some(
                "bind `value` to a Signal<String> instead: `value={draft}` with \
                 `on:input={move |value: String| draft.set(value)}`",
            ),
            Self::NonWindowedFor { .. }
            | Self::StaleSource { .. }
            | Self::CleanupPanicked(_)
            | Self::WindowRequestFailed(_)
            | Self::CloseConfirmationNotShown { .. } => None,
        }
    }
}

impl fmt::Display for RuntimeDiagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NonWindowedFor { total_rows } => write!(
                f,
                "For mounted {total_rows} rows without a declared row-height; every row is mounted \
                 eagerly (the warning threshold is {NON_WINDOWED_FOR_WARN_ROWS})"
            ),
            Self::StaleSource { slot } => write!(
                f,
                "a stale Signal/Memo handle read reused slot {slot}; the read was rejected"
            ),
            Self::CleanupPanicked(panic) => write!(f, "cleanup panicked: {panic}"),
            Self::WindowRequestFailed(error) => write!(f, "window request failed: {error}"),
            Self::CloseConfirmationNotShown { window, key } => write!(
                f,
                "window {key} kept close request {window:?} without a visible confirmation window"
            ),
            Self::MemoValueBinding { node } => write!(
                f,
                "text-input `value` binding for {node:?} is a Memo while the element also declares \
                 `on:input`"
            ),
        }?;
        // 建议只有一份来源：Display 附加 suggestion() 的文本，不另写一份。
        if let Some(suggestion) = self.suggestion() {
            write!(f, "; {suggestion}")?;
        }
        Ok(())
    }
}

/// 已挂载的用户动作集合；焦点/组合等运行时事件不在此投影里。
pub(super) fn actions_for_events(state: &State, events: &[usize]) -> SnapshotActions {
    let mut actions = SnapshotActions::default();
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
    /// 按仍挂载的元素重建一棵树最近提交时的已发布帧。
    pub(super) fn refresh_committed_presentation(&mut self, key: TreeSlot) {
        // 与快照使用同一焦点判定：`presented_focus_in` 还会过滤已失去
        // 可聚焦性的元素，影子才不会记录宿主从未看到的焦点。身份用于比较
        // 焦点是否换了元素，槽位用于查找焦点元素自己的帧。
        let focused_element = self.presented_focus_in(key);
        let focused = focused_element.map(|element| self.elements[element].id);
        let Some(tree) = self.trees.get(&key) else {
            return;
        };
        let mut presentation = CommittedPresentation {
            focused,
            focused_element,
            ..CommittedPresentation::default()
        };
        let mut structure = DefaultHasher::new();
        let mut content = DefaultHasher::new();
        collect_committed_presentation(
            self,
            &tree.nodes,
            &mut presentation,
            &mut structure,
            &mut content,
        );
        presentation.structure = structure.finish();
        presentation.content = content.finish();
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
        self.presentation_builds
            .set(self.presentation_builds.get().wrapping_add(1));
        let mut roots = Vec::new();
        collect_snapshot(self, &tree.nodes, &mut roots);
        let mut row_bands = Vec::new();
        collect_row_bands(self, &tree.nodes, &mut row_bands);
        let focus = self
            .presented_focus_in(key)
            .map(|element| self.elements[element].id);
        let snapshot =
            PresentationSnapshot::new(roots, focus, self.appearance, row_bands, tree.revision);
        *tree.snapshot.borrow_mut() = Some(snapshot.clone());
        Some(snapshot)
    }

    /// 发布当前快照及相对上次成功发布的累计 delta。
    ///
    /// 发布基线按树保存；隐藏窗口在 hide 时清空，重新显示后的首次发布是
    /// 完整根（`delta == None`）。读取快照本身不发布，也不推进基线。
    pub(super) fn presentation_update(&self, key: TreeSlot) -> Option<PresentationUpdate> {
        let tree = self.tree(key)?;
        let snapshot = self.snapshot(key)?;
        let previous = tree.published.borrow().clone();
        let delta = previous
            .as_ref()
            .and_then(|previous| PresentationDelta::between(previous, &snapshot));
        *tree.published.borrow_mut() = Some(snapshot.clone());
        Some(PresentationUpdate::new(snapshot, delta))
    }

    /// 记录一条开发诊断，归属当前生命周期动作的窗口。
    ///
    /// `CleanupPanicked` 与 `StaleSource` 按值与记录时的窗口键去重：同一
    /// 窗口键下，同一条诊断在一次排空前只上报第一次；不同窗口键下即使消息
    /// 或槽位相同也各保留一条。`MemoValueBinding` 只在挂载时记录，每次挂载
    /// 都分配新的节点身份，因此它的按值去重只是防御性措施，正常路径上不会
    /// 合并任何一次挂载；刷新从不重新记录这条诊断。没有窗口键的诊断共享
    /// `None` 桶，同一桶内同值只保留一条。
    ///
    /// `NonWindowedFor` 不去重，因为每个 `For` 节点自己的
    /// `non_windowed_warned` 已经保证只上报一次；值去重会把总行数相同的
    /// 不同 `For`（可能属于不同窗口）合并成一条，让后者的归属丢失。
    ///
    /// 这个运行时队列**没有**条数上限，`WindowRequestFailed` 与
    /// `CloseConfirmationNotShown` 也不在上面按值去重的范围内。反复触发
    /// 失败却不排空的 headless 调用方会让队列持续增长；这类调用方应在
    /// 重试之间通过 [`Runtime::take_diagnostics`]、
    /// [`Runtime::take_diagnostics_with_windows`] 或 [`Runtime::refresh`]
    /// 排空诊断。
    pub(crate) fn push_diagnostic(&mut self, diagnostic: RuntimeDiagnostic) {
        let dedupe = matches!(
            &diagnostic,
            RuntimeDiagnostic::CleanupPanicked(_)
                | RuntimeDiagnostic::StaleSource { .. }
                | RuntimeDiagnostic::MemoValueBinding { .. }
        );
        if dedupe
            && self.diagnostics.iter().any(|entry| {
                entry.window == self.diagnostic_window && entry.diagnostic == diagnostic
            })
        {
            return;
        }
        self.diagnostics.push(DiagnosticEntry {
            window: self.diagnostic_window,
            diagnostic,
        });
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

impl DiagnosticWindowGuard {
    pub(super) fn enter(state: &Rc<RefCell<State>>, window: &'static str) -> Self {
        let previous = state.borrow_mut().diagnostic_window.replace(window);
        Self {
            state: Rc::clone(state),
            previous,
        }
    }
}

impl Drop for DiagnosticWindowGuard {
    fn drop(&mut self) {
        self.state.borrow_mut().diagnostic_window = self.previous;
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

    pub fn setup_count(&self, label: &str) -> u64 {
        self.state
            .borrow()
            .setup_counts
            .get(label)
            .copied()
            .unwrap_or(0)
    }

    pub fn once_reads(&self) -> u64 {
        self.state.borrow().once_reads
    }

    pub fn live_signals(&self) -> usize {
        self.state
            .borrow()
            .signals
            .iter()
            .filter(|cell| !cell.disposed)
            .count()
    }

    pub fn live_memos(&self) -> usize {
        self.state
            .borrow()
            .memos
            .iter()
            .filter(|cell| !cell.disposed)
            .count()
    }

    pub fn unmounts(&self) -> u64 {
        self.state.borrow().unmounts
    }

    pub fn counters(&self) -> Counters {
        self.state.borrow().store_counters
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

    /// 取走自上次 [`Runtime::refresh`] 或本方法调用以来累积的开发诊断。
    ///
    /// headless 调用方通常改用 [`Runtime::refresh`]，同一次刷新报告会携带
    /// 这些诊断。各入口共享同一条队列，每条诊断只会被其中一次取走；原生
    /// 宿主需要窗口归属时改用 [`Runtime::take_diagnostics_with_windows`]。
    pub fn take_diagnostics(&mut self) -> Vec<RuntimeDiagnostic> {
        std::mem::take(&mut self.state.borrow_mut().diagnostics)
            .into_iter()
            .map(|entry| entry.diagnostic)
            .collect()
    }

    /// 取走累积的开发诊断，并附上产生时的窗口目录键。
    ///
    /// 归属由运行时在产生诊断的生命周期动作中记录：`show`/`open_window`
    /// 挂载、`hide`、关闭与确认协议释放 owner 产生的诊断归到该窗口；窗口
    /// turn 内的刷新、任务交付，以及没有窗口的根挂载返回 `None`。目录窗口
    /// 在宿主接管前的挂载仍保留自己的目录键；宿主在 `Host::open` 的启动
    /// 排空里整体取走它们，并在公开队列里报告为无窗口。与
    /// [`Runtime::take_diagnostics`] 和 [`Runtime::refresh`] 的报告共享同一
    /// 队列，每条诊断只从其中一个入口交付一次。
    pub fn take_diagnostics_with_windows(
        &mut self,
    ) -> Vec<(Option<&'static str>, RuntimeDiagnostic)> {
        std::mem::take(&mut self.state.borrow_mut().diagnostics)
            .into_iter()
            .map(|entry| (entry.window, entry.diagnostic))
            .collect()
    }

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

    pub fn focused(&self) -> Option<FocusInfo> {
        let state = self.state.borrow();
        let element = state.presented_focus()?;
        Some(FocusInfo {
            tag: state.element_tag(element),
            label: state.element_label_text(element).map(ToOwned::to_owned),
        })
    }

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
pub(super) fn collect_committed_presentation(
    state: &State,
    nodes: &[MountedNode],
    out: &mut CommittedPresentation,
    structure: &mut DefaultHasher,
    content: &mut DefaultHasher,
) {
    for node in nodes {
        match node {
            MountedNode::Text(id) => {
                0u8.hash(structure);
                id.hash(structure);
                hash_committed_text(state, *id, content);
            }
            MountedNode::Element(id) => {
                1u8.hash(structure);
                id.hash(structure);
                match state.element_local(*id) {
                    LocalState::TextInput(editor) => {
                        out.frames
                            .insert(*id, (state.elements[*id].id, TextFrame::of(editor)));
                    }
                    LocalState::Checkbox { checked } => {
                        out.checkboxes
                            .insert(*id, (state.elements[*id].id, *checked));
                    }
                    LocalState::None => {}
                }
                hash_committed_element_content(state, *id, content);
                collect_committed_presentation(
                    state,
                    &state.elements[*id].children,
                    out,
                    structure,
                    content,
                );
            }
            MountedNode::Component(id) => {
                2u8.hash(structure);
                id.hash(structure);
                collect_committed_presentation(
                    state,
                    &state.components[*id].children,
                    out,
                    structure,
                    content,
                );
            }
            MountedNode::Show(payload) => {
                3u8.hash(structure);
                payload.hash(structure);
                let show = state.nodes.show(*payload);
                if let Some(branch) = &show.active {
                    collect_committed_presentation(
                        state,
                        &branch.children,
                        out,
                        structure,
                        content,
                    );
                }
            }
            MountedNode::For(payload) => {
                4u8.hash(structure);
                payload.hash(structure);
                let for_node = state.nodes.for_node(*payload);
                // 只有窗口化 For 的行带属于已提交呈现：快照仅在行高与
                // spacer 同时存在时发布 `row_bands`，此时已挂载行不变而
                // 总行数/窗口起点移动也已经改变滚动几何与 spacer 高度。
                // 未窗口化 For 的这两个字段不在快照里；静态行集里从未挂载
                // 的已删除行消失只改变 `total_rows`。`window_count` 只是
                // 宿主请求的跨度，快照不暴露、也不标脏，同样不能进入指纹。
                if for_node.host_row_band().is_some() {
                    for_node.first_row.hash(structure);
                    for_node.total_rows.hash(structure);
                }
                if let Some((top, _)) = for_node.spacers {
                    5u8.hash(structure);
                    top.hash(structure);
                    // spacer 与普通元素一样经 `collect_element` 进入快照：
                    // 它的 role 与高度样式属于渲染内容。
                    hash_committed_element_content(state, top, content);
                }
                for key in &for_node.order {
                    key.hash(structure);
                    if let Some(item) = for_node.items.get(key) {
                        collect_committed_presentation(
                            state,
                            &item.children,
                            out,
                            structure,
                            content,
                        );
                    }
                }
                if let Some((_, bottom)) = for_node.spacers {
                    6u8.hash(structure);
                    bottom.hash(structure);
                    hash_committed_element_content(state, bottom, content);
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

/// 哈希元素在已提交快照里渲染的属性与样式值。
///
/// 逐项复现 [`snapshot_attrs`] 与 [`snapshot_styles`] 的渲染：没有绑定表、
/// 没有已提交值或类型不是 text/bool/样式值的条目都不进入指纹；文本输入与
/// 复选框的本地 `value`/`checked` 覆盖与快照一致（这些本地值也已在
/// `frames`/`checkboxes` 里比较，这里保持指纹与快照同形）。class 声明虽由
/// 挂载计划静态给出，也按快照顺序廉价哈希，指纹才与 `snapshot_styles` 的
/// 输出一一对应。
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
        let Some(table) = table else {
            break;
        };
        let rendered = if table.is_text(attr.binding) {
            table.text_current(attr.binding).map(RenderedValue::Text)
        } else if table.is_bool(attr.binding) {
            table.bool_current(attr.binding).map(RenderedValue::Bool)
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
    for style in state.element_class_styles(element) {
        8u8.hash(hasher);
        style.property().hash(hasher);
        style.value().hash(hasher);
        style.condition().hash(hasher);
    }
    let Some(table) = table else {
        return;
    };
    for style in state.element_inline_styles(element) {
        let Some(value) = table.inline_style(style.binding) else {
            continue;
        };
        9u8.hash(hasher);
        style.property.hash(hasher);
        value.hash(hasher);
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
                // 禁用元素的子树整体退出焦点顺序，不能只跳过元素本身。
                if !state.element_is_disabled(*id) {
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

/// 只复制已提交的文本、属性值与本地编辑状态；不重新求值 slot，也不改变任何界面状态。
pub(super) fn collect_snapshot(state: &State, nodes: &[MountedNode], out: &mut Vec<SnapshotNode>) {
    for node in nodes {
        match node {
            MountedNode::Text(payload) => {
                let key = PresentationKey::from_node(state.nodes.text(*payload).node);
                out.push(SnapshotNode::Text(SnapshotText::new(
                    key,
                    state.text_value(*payload),
                )));
            }
            MountedNode::Element(id) => collect_element(state, *id, out),
            MountedNode::Component(id) => {
                collect_snapshot(state, &state.components[*id].children, out);
            }
            MountedNode::Show(payload) => {
                let show = state.nodes.show(*payload);
                if let Some(branch) = &show.active {
                    collect_snapshot(state, &branch.children, out);
                }
            }
            MountedNode::For(payload) => {
                let for_node = state.nodes.for_node(*payload);
                if let Some((top, _)) = for_node.spacers {
                    collect_element(state, top, out);
                }
                for key in &for_node.order {
                    if let Some(item) = for_node.items.get(key) {
                        collect_snapshot(state, &item.children, out);
                    }
                }
                if let Some((_, bottom)) = for_node.spacers {
                    collect_element(state, bottom, out);
                }
            }
        }
    }
}

pub(super) fn collect_element(state: &State, id: usize, out: &mut Vec<SnapshotNode>) {
    let element = &state.elements[id];
    let mut children = Vec::new();
    collect_snapshot(state, &element.children, &mut children);
    out.push(SnapshotNode::Element(SnapshotElement::new(
        element.id,
        state.element_tag(id),
        snapshot_attrs(state, id),
        snapshot_styles(state, id),
        snapshot_edit(state.element_local(id)),
        state.element_semantics(id),
        children,
    )));
}

/// 收集窗口化 For 的行带元数据；窗口外行没有节点，几何全靠这条记录定位。
pub(super) fn collect_row_bands(
    state: &State,
    nodes: &[MountedNode],
    out: &mut Vec<SnapshotRowBand>,
) {
    for node in nodes {
        match node {
            MountedNode::Text(_) => {}
            MountedNode::Element(id) => {
                collect_row_bands(state, &state.elements[*id].children, out);
            }
            MountedNode::Component(id) => {
                collect_row_bands(state, &state.components[*id].children, out);
            }
            MountedNode::Show(payload) => {
                let show = state.nodes.show(*payload);
                if let Some(branch) = &show.active {
                    collect_row_bands(state, &branch.children, out);
                }
            }
            MountedNode::For(payload) => {
                let for_node = state.nodes.for_node(*payload);
                if let Some((row_height, top)) = for_node.host_row_band() {
                    out.push(SnapshotRowBand::new(
                        for_node.band,
                        state.elements[top].id,
                        row_height,
                        for_node.first_row,
                        for_node.total_rows,
                    ));
                }
                for key in &for_node.order {
                    if let Some(item) = for_node.items.get(key) {
                        collect_row_bands(state, &item.children, out);
                    }
                }
            }
        }
    }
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

/// 只复制已提交的声明；inline 槽的当前值在刷新时已经算好。
/// 没有 inline 声明时借用 class 切片，避免每个元素都分配。
pub(super) fn snapshot_styles(
    state: &State,
    element: usize,
) -> std::borrow::Cow<'static, [zenui_style::StyleDeclaration]> {
    let class_styles = state.element_class_styles(element);
    let inline_styles = state.element_inline_styles(element);
    if inline_styles.is_empty() {
        return std::borrow::Cow::Borrowed(class_styles);
    }
    let table = state.element_binding_table(element);
    let mut styles = class_styles.to_vec();
    styles.extend(inline_styles.iter().filter_map(|style| {
        let value = table.and_then(|table| table.inline_style(style.binding))?;
        Some(zenui_style::StyleDeclaration::inline(style.property, value))
    }));
    std::borrow::Cow::Owned(styles)
}

pub(super) fn snapshot_attrs(state: &State, element: usize) -> Vec<SnapshotAttr> {
    let table = state.element_binding_table(element);
    let mut attrs: Vec<SnapshotAttr> = state
        .element_attrs(element)
        .iter()
        .filter_map(|attr| {
            let table = table?;
            if table.is_text(attr.binding) {
                table
                    .text_current(attr.binding)
                    .map(|text| SnapshotAttr::new(attr.name, SnapshotValue::Text(text.to_owned())))
            } else if table.is_bool(attr.binding) {
                table
                    .bool_current(attr.binding)
                    .map(|value| SnapshotAttr::new(attr.name, SnapshotValue::Bool(value)))
            } else {
                None
            }
        })
        .collect();
    // 无 `checked` 绑定的 checkbox 由本地编辑状态决定呈现；有绑定时两者在已提交帧一致。
    if let LocalState::Checkbox { checked } = state.element_local(element) {
        match attrs.iter_mut().find(|attr| attr.name() == "checked") {
            Some(attr) => attr.set_value(SnapshotValue::Bool(*checked)),
            None => attrs.push(SnapshotAttr::new("checked", SnapshotValue::Bool(*checked))),
        }
    }
    // 文本输入无条件发布编辑器文本：没有 `value` 绑定的输入同样要呈现
    // 已提交的本地编辑，Scene 与 UIA 都读取这个属性。
    if let LocalState::TextInput(editor) = state.element_local(element) {
        match attrs.iter_mut().find(|attr| attr.name() == "value") {
            Some(attr) => attr.set_value(SnapshotValue::Text(editor.value.clone())),
            None => attrs.push(SnapshotAttr::new(
                "value",
                SnapshotValue::Text(editor.value.clone()),
            )),
        }
    }
    attrs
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
