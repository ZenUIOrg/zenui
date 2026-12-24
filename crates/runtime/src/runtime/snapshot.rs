//! runtime `snapshot` 子模块。
//!
//! 快照路径复制：按 flush 的已提交变更集只重建脏路径，未变化的子树直接
//! 挂接上一次构建的共享句柄；delta 在构建过程中记录，不再对两棵根做全树
//! 比较。
//!
//! 不变量：每个进入已构建根的元素/文本节点在槽位里缓存自己的快照句柄，
//! 构建只沿 `dirty` 闭包下钻；无法证明未变化的节点一律重建。缓存与跟踪
//! 记录都不复制快照数据，旧发布根持有的句柄在后续 revision 中仍然有效。

use super::observe::*;
use super::*;
use zenui_presentation::{SnapshotChildren, SnapshotElementParts};

/// 变更集跟踪上限：超过时退化为完整根，保持不发布窗口的驻留内存有界。
const TRACK_LIMIT: usize = 8 * 1024;

/// 一棵树待反映到快照的已提交变化，以及下一次构建的基线。
#[derive(Default)]
pub(crate) struct SnapshotTreeTrack {
    /// 载荷/文本变化的节点及其祖先闭包；构建只沿这些路径下钻。
    dirty: BTreeSet<NodeRef>,
    /// 退役节点 → 退役时的 arena 父节点。
    ///
    /// 结构节点在快照中透明、没有自己的缓存；穿过已释放的透明节点追溯
    /// 最近的快照父元素依赖这条链。
    retired: BTreeMap<NodeRef, Option<NodeRef>>,
    /// 退役且属于上次已构建根的节点 → 退役时的快照父 key。
    removed: BTreeMap<PresentationKey, Option<PresentationKey>>,
    /// 下一次构建必须是完整根：首次构建、隐藏后重新显示，或变更集超限。
    full: bool,
    /// 任一 `Show`/`For` 结构变化后重新收集行带；行带是根字段。
    row_bands_dirty: bool,
    /// 上次构建快照时的 `ElementRef` 绑定版本号；未变时带引用关系的元素也能复用缓存子树。
    last_ref_binding_version: u64,
    /// 上次构建产出的 delta；相对上次已构建根。`None` 表示完整根。
    built_delta: Option<PresentationDelta>,
}

impl SnapshotTreeTrack {
    fn enforce_limit(&mut self) {
        if self.dirty.len() > TRACK_LIMIT
            || self.retired.len() > TRACK_LIMIT
            || self.removed.len() > TRACK_LIMIT
        {
            self.full = true;
            self.dirty.clear();
            self.retired.clear();
            self.removed.clear();
        }
    }
}

/// 每树快照跟踪；树在刷新期间被临时取出，因此与 `dirty_trees` 一样存在
/// 树外，而不是 `MountedTree` 内。
#[derive(Default)]
pub(crate) struct SnapshotTrack {
    pub(super) trees: BTreeMap<TreeSlot, SnapshotTreeTrack>,
}

impl State {
    fn snapshot_tree_slot(&self, node: NodeRef) -> Option<TreeSlot> {
        let tree = self.nodes.tree_of(node)?;
        self.arena_tree_slots.get(&tree).copied()
    }

    /// 节点当前缓存的快照句柄。
    fn node_snapshot(&self, node: NodeRef) -> Option<Arc<SnapshotNode>> {
        let slot = self.nodes.get(node).ok()?;
        let cached = slot.snapshot.take();
        slot.snapshot.set(cached.clone());
        cached
    }

    fn cache_node_snapshot(&self, node: NodeRef, snapshot: Arc<SnapshotNode>) {
        if let Ok(slot) = self.nodes.get(node) {
            slot.snapshot.set(Some(snapshot));
        }
    }

    /// 标记一个元素/文本节点的快照载荷变化，并沿 arena 父链标到根。
    ///
    /// 祖先闭包让构建从根出发时只沿脏路径下钻：路径上的元素都必须重建
    /// 自己的子序列，未出现在集合里的元素可以整体复用旧句柄。
    pub(super) fn mark_snapshot_node(&mut self, node: NodeRef) {
        let Some(tree) = self.snapshot_tree_slot(node) else {
            return;
        };
        let mut track = self.snapshot_track.borrow_mut();
        let entry = track.trees.entry(tree).or_default();
        if entry.full {
            return;
        }
        let mut current = Some(node);
        while let Some(node) = current {
            entry.dirty.insert(node);
            current = self.nodes.get(node).ok().and_then(|slot| slot.parent);
        }
        entry.enforce_limit();
    }

    /// 标记一个 `Show`/`For` 结构节点的子树结构变化。
    ///
    /// 结构节点在快照中透明：变化归属于最近的快照父元素，由父元素重建
    /// 子序列时展开新结构；行带元数据属于根字段，构建时重新收集。
    pub(super) fn mark_snapshot_structure(&mut self, node: NodeRef) {
        let Some(tree) = self.snapshot_tree_slot(node) else {
            return;
        };
        self.mark_committed_structure_dirty(tree);
        let mut track = self.snapshot_track.borrow_mut();
        let entry = track.trees.entry(tree).or_default();
        if entry.full {
            return;
        }
        entry.row_bands_dirty = true;
        let mut current = Some(node);
        while let Some(node) = current {
            entry.dirty.insert(node);
            current = self.nodes.get(node).ok().and_then(|slot| slot.parent);
        }
        entry.enforce_limit();
    }

    /// 退役节点前记录它在快照中的消失。
    ///
    /// 只有已经进入上次已构建根的节点（槽位里有缓存句柄）才产生 delta
    /// 记录；从未构建就卸载的节点从未出现在发布根里。
    pub(super) fn record_snapshot_retirement(&mut self, node: NodeRef) {
        let Some(tree) = self.snapshot_tree_slot(node) else {
            return;
        };
        let (cached, parent) = match self.nodes.get(node) {
            Ok(slot) => (slot.snapshot.take(), slot.parent),
            Err(_) => return,
        };
        let mut track = self.snapshot_track.borrow_mut();
        let entry = track.trees.entry(tree).or_default();
        if entry.full {
            return;
        }
        entry.retired.insert(node, parent);
        if let Some(cached) = cached {
            let key = cached.key();
            let parent = snapshot_parent_key(entry, &self.nodes, parent);
            entry.removed.insert(key, parent);
        }
        entry.enforce_limit();
    }

    /// 新树从完整根开始；同时丢弃同槽位上一次生命周期的残留记录。
    pub(super) fn reset_snapshot_track(&mut self, key: TreeSlot) {
        self.reset_committed_cache(key);
        self.snapshot_track.borrow_mut().trees.insert(
            key,
            SnapshotTreeTrack {
                full: true,
                ..SnapshotTreeTrack::default()
            },
        );
    }

    /// 最近一次构建产出的 delta；相对上次已构建根，`None` 表示完整根。
    pub(super) fn built_snapshot_delta(&self, key: TreeSlot) -> Option<PresentationDelta> {
        self.snapshot_track
            .borrow()
            .trees
            .get(&key)
            .and_then(|track| track.built_delta.clone())
    }

    /// 强制下一次构建完整；隐藏窗口重新显示后的首次构建走这里。
    pub(super) fn mark_snapshot_full(&mut self, key: TreeSlot) {
        let mut track = self.snapshot_track.borrow_mut();
        let entry = track.trees.entry(key).or_default();
        entry.full = true;
        entry.dirty.clear();
        entry.retired.clear();
        entry.removed.clear();
        entry.built_delta = None;
    }

    /// 构建一棵树的快照；revision 未变时调用方直接复用缓存。
    ///
    /// 构建输入只有上次已构建根（逐节点的缓存句柄）与本树变更集：不重新
    /// 求值绑定、不执行用户闭包、不遍历干净子树。
    pub(super) fn build_snapshot(&self, key: TreeSlot) -> Option<PresentationSnapshot> {
        let tree = self.tree(key)?;
        let previous = tree.snapshot.borrow().clone();
        let track = self.snapshot_track.borrow_mut().trees.remove(&key);
        // 缺失的跟踪记录不能证明任何子树未变；按完整根处理。
        let full = track.as_ref().is_none_or(|track| track.full) || previous.is_none();
        let track = track.unwrap_or_default();
        let refs_unchanged = track.last_ref_binding_version == self.element_ref_binding_version;
        let mut builder = SnapshotBuilder {
            state: self,
            full,
            refs_unchanged,
            dirty: &track.dirty,
            copied: 0,
            reused: 0,
            path: Vec::new(),
            parents: BTreeMap::new(),
            changed: BTreeSet::new(),
            inserted: BTreeSet::new(),
        };
        let roots = builder.build_roots(&tree.nodes);
        let copied = builder.copied;
        let reused = builder.reused;
        self.presentation_builds
            .set(self.presentation_builds.get().wrapping_add(1));
        self.snapshot_nodes_copied
            .set(self.snapshot_nodes_copied.get().wrapping_add(copied));
        self.snapshot_subtrees_reused
            .set(self.snapshot_subtrees_reused.get().wrapping_add(reused));
        let (row_bands, row_band_rows) = match previous.as_ref() {
            Some(previous) if !full && !track.row_bands_dirty => (
                previous.row_bands().to_vec(),
                previous.row_band_rows_cloned(),
            ),
            _ => {
                let mut row_bands = Vec::new();
                let mut row_band_rows = Vec::new();
                let windowed_fors = self
                    .nodes
                    .forces
                    .live_values()
                    .filter(|for_node| for_node.host_row_band().is_some())
                    .count();
                if windowed_fors > 0 {
                    let mut ancestors = Vec::new();
                    let mut clips_cache = std::collections::HashMap::new();
                    collect_row_bands(
                        self,
                        &tree.nodes,
                        windowed_fors,
                        &mut ancestors,
                        &mut clips_cache,
                        &mut row_bands,
                        &mut row_band_rows,
                    );
                }
                (row_bands, row_band_rows)
            }
        };
        let focus = self
            .presented_focus_in(key)
            .map(|element| self.elements[element].id);
        let snapshot =
            PresentationSnapshot::new(roots, focus, self.appearance, row_bands, tree.revision)
                .with_row_band_rows(row_band_rows);
        let delta = match previous.as_ref() {
            Some(previous) if !full => build_delta(&builder, &track, previous, &snapshot),
            _ => None,
        };
        *tree.snapshot.borrow_mut() = Some(snapshot.clone());
        self.snapshot_track.borrow_mut().trees.insert(
            key,
            SnapshotTreeTrack {
                last_ref_binding_version: self.element_ref_binding_version,
                built_delta: delta.clone(),
                ..SnapshotTreeTrack::default()
            },
        );
        Some(snapshot)
    }
}

/// 追溯已退役节点最近的快照父元素 key。
///
/// 沿 arena 父链上溯；透明结构节点继续上溯，已释放的祖先查退役记录里的
/// 原始父链。找不到可证明的父节点时按根级处理。
fn snapshot_parent_key(
    entry: &SnapshotTreeTrack,
    nodes: &NodeArena,
    start: Option<NodeRef>,
) -> Option<PresentationKey> {
    let mut current = start;
    let mut steps = 0;
    while let Some(node) = current {
        steps += 1;
        if steps > TRACK_LIMIT {
            return None;
        }
        let key = PresentationKey::from_node(node);
        if entry.removed.contains_key(&key) {
            return Some(key);
        }
        match nodes.get(node) {
            Ok(slot) => {
                if slot.kind == Some(NodeKindTag::Element) {
                    return Some(key);
                }
                current = slot.parent;
            }
            Err(_) => current = entry.retired.get(&node).copied().flatten(),
        }
    }
    None
}

/// 路径复制构建器：只沿脏路径下钻，把未变化的子树以共享句柄挂回。
struct SnapshotBuilder<'a> {
    state: &'a State,
    /// 完整根：忽略缓存与变更集，重建全部节点。
    full: bool,
    /// 上次构建以来没有任何 `ElementRef` 绑定/解绑/释放，带关系的元素也可复用缓存句柄。
    refs_unchanged: bool,
    dirty: &'a BTreeSet<NodeRef>,
    /// 本次构建新分配的元素与文本节点数。
    copied: u64,
    /// 本次构建以缓存句柄挂接、未复制的子树根数。
    reused: u64,
    /// 当前元素的祖先路径；用于记录 delta 的父链。
    path: Vec<PresentationKey>,
    parents: BTreeMap<PresentationKey, Option<PresentationKey>>,
    changed: BTreeSet<PresentationKey>,
    inserted: BTreeSet<PresentationKey>,
}

impl SnapshotBuilder<'_> {
    fn build_roots(&mut self, nodes: &[MountedNode]) -> Vec<SnapshotNode> {
        let mut handles = Vec::new();
        self.collect(nodes, &mut handles);
        handles.into_iter().map(|node| (*node).clone()).collect()
    }

    /// 展开已提交挂载节点；结构节点透明，展开其子节点。
    fn collect(&mut self, nodes: &[MountedNode], out: &mut Vec<Arc<SnapshotNode>>) {
        let state = self.state;
        for node in nodes {
            match node {
                MountedNode::Text(payload) => {
                    let handle = self.build_text(*payload);
                    out.push(handle);
                }
                MountedNode::Element(id) => {
                    let handle = self.build_element(*id);
                    out.push(handle);
                }
                MountedNode::Component(id) => {
                    self.collect(&state.components[*id].children, out);
                }
                MountedNode::Show(payload) => {
                    if let Some(branch) = &state.nodes.show(*payload).active {
                        self.collect(&branch.children, out);
                    }
                }
                MountedNode::For(payload) => {
                    let for_node = state.nodes.for_node(*payload);
                    if let Some((top, _)) = for_node.spacers {
                        let handle = self.build_element(top);
                        out.push(handle);
                    }
                    for key in &for_node.order {
                        if let Some(item) = for_node.items.get(key) {
                            self.collect(&item.children, out);
                        }
                    }
                    if let Some((_, bottom)) = for_node.spacers {
                        let handle = self.build_element(bottom);
                        out.push(handle);
                    }
                }
            }
        }
    }

    fn build_text(&mut self, payload: u32) -> Arc<SnapshotNode> {
        let state = self.state;
        let text = state.nodes.text(payload);
        let node = text.node;
        let key = PresentationKey::from_node(node);
        self.parents.insert(key, self.path.last().copied());
        let previous = state.node_snapshot(node);
        let value = state.text_value(payload);
        if !self.full
            && let Some(previous) = &previous
            && previous.as_text() == Some(value.as_str())
        {
            self.reused += 1;
            return Arc::clone(previous);
        }
        if !self.full {
            match &previous {
                None => {
                    self.inserted.insert(key);
                }
                Some(_) => {
                    self.changed.insert(key);
                }
            }
        }
        let snapshot = Arc::new(SnapshotNode::Text(SnapshotText::new(key, value)));
        state.cache_node_snapshot(node, Arc::clone(&snapshot));
        self.copied += 1;
        snapshot
    }

    fn build_element(&mut self, id: usize) -> Arc<SnapshotNode> {
        let state = self.state;
        let element = &state.elements[id];
        let node = element.id.node();
        let key = element.id.presentation_key();
        self.parents.insert(key, self.path.last().copied());
        let previous = state.node_snapshot(node);
        // 干净子树整体复用：载荷与全部后代都未变化，不向下遍历。声明了
        // 引用关系的元素不在复用范围内：关系目标可以在元素之外的子树里
        // 挂载或卸载，必须每次重新解析语义。
        if !self.full
            && !self.dirty.contains(&node)
            && (self.refs_unchanged || !state.element_has_ref_relations(id))
            && let Some(previous) = &previous
        {
            self.reused += 1;
            return Arc::clone(previous);
        }
        let attrs = snapshot_attrs(state, id);
        let parts = SnapshotElementParts::new(
            element.id,
            state.element_tag(id),
            attrs.attrs,
            snapshot_edit(state.element_local(id)),
            attrs.semantics,
        )
        .with_style_set(state.element_style_set(id))
        .with_inline_decls(style_mount::snapshot_dynamic_inline_decls(state, id));
        let payload_changed = previous
            .as_deref()
            .and_then(SnapshotNode::as_element)
            .is_none_or(|old| !parts.matches(old));
        let before = self.changed.len();
        self.path.push(key);
        let mut handles = Vec::new();
        self.collect(&element.children, &mut handles);
        self.path.pop();
        let descendant_changed = self.changed.len() != before;
        let old_element = previous.as_deref().and_then(SnapshotNode::as_element);
        let child_keys_changed = old_element.is_some_and(|old| !same_child_keys(old, &handles));
        let children =
            SnapshotChildren::rebuild(old_element.map(SnapshotElement::children_sequence), handles);
        let rebuilt = match old_element {
            Some(old) if !self.full => SnapshotElement::rebuilt(old, parts, children),
            _ => Some(parts.into_element(children)),
        };
        let Some(rebuilt) = rebuilt else {
            self.reused += 1;
            return previous.expect("a reused element has a cached handle");
        };
        let snapshot = Arc::new(SnapshotNode::Element(rebuilt));
        state.cache_node_snapshot(node, Arc::clone(&snapshot));
        self.copied += 1;
        if !self.full {
            match &previous {
                None => {
                    self.inserted.insert(key);
                }
                Some(_) => {
                    if payload_changed || child_keys_changed || descendant_changed {
                        self.changed.insert(key);
                    }
                }
            }
        }
        snapshot
    }
}

/// 旧元素与新的子句柄序列是否保持同一组 key（只有内容变化时仍相等）。
fn same_child_keys(old: &SnapshotElement, new: &[Arc<SnapshotNode>]) -> bool {
    old.child_count() == new.len()
        && old
            .children()
            .zip(new.iter())
            .all(|(old, new)| old.key() == new.key())
}

/// 由构建记录装配 delta；构造不出安全累计时返回 `None`（发布完整根）。
///
/// 公共语义与全量比较一致：`changed` 含祖先路径，`inserted` 是新子树里的
/// 每个节点，`removed_subtrees` 是被移除子树里没有已移除祖先的根，
/// `layout_roots` 是脏集合的最上层。顶层根 key 序列变化时没有父节点可标记，
/// 发布完整根。
fn build_delta(
    builder: &SnapshotBuilder<'_>,
    track: &SnapshotTreeTrack,
    previous: &PresentationSnapshot,
    current: &PresentationSnapshot,
) -> Option<PresentationDelta> {
    let old_roots = previous.roots().iter().map(SnapshotNode::key);
    let new_roots = current.roots().iter().map(SnapshotNode::key);
    if !old_roots.eq(new_roots) {
        return None;
    }
    let removed: BTreeSet<PresentationKey> = track.removed.keys().copied().collect();
    let removed_subtrees: Vec<PresentationKey> = removed
        .iter()
        .copied()
        .filter(|key| {
            track
                .removed
                .get(key)
                .copied()
                .flatten()
                .is_none_or(|parent| !removed.contains(&parent))
        })
        .collect();
    let changed: Vec<PresentationKey> = builder.changed.iter().copied().collect();
    let inserted: Vec<PresentationKey> = builder.inserted.iter().copied().collect();
    let mut layout = builder.changed.clone();
    for key in &builder.inserted {
        let parent = builder.parents.get(key).copied().flatten();
        if parent.is_none_or(|parent| !builder.inserted.contains(&parent)) {
            layout.insert(*key);
        }
    }
    layout.extend(removed_subtrees.iter().copied());
    let parent_of = |key: PresentationKey| -> Option<PresentationKey> {
        match builder.parents.get(&key) {
            Some(parent) => *parent,
            None => track.removed.get(&key).copied().flatten(),
        }
    };
    let layout_roots: Vec<PresentationKey> = layout
        .iter()
        .copied()
        .filter(|key| {
            let mut parent = parent_of(*key);
            while let Some(key) = parent {
                if layout.contains(&key) {
                    return false;
                }
                parent = parent_of(key);
            }
            true
        })
        .collect();
    Some(PresentationDelta::from_build(
        previous.revision(),
        current.revision(),
        changed,
        inserted,
        removed.into_iter().collect(),
        removed_subtrees,
        layout_roots,
        previous.focus() != current.focus(),
        previous.appearance() != current.appearance(),
        !previous.row_bands_eq(current),
    ))
}

/// 收集窗口化 For 的行带元数据与逐行逻辑下标/直接元素计数。
///
/// 仅在真正遇到窗口化 `For` 时才沿祖先栈回溯查找最近的垂直裁剪祖先元素（并按元素缓存
/// `element_clips_vertically` 结果），避免对不含窗口化 `For` 的子树或上千个行内节点
/// 重复执行级联溢出判定；收集完运行期全部窗口化 `For` 后立即提前终止遍历。
fn collect_row_bands(
    state: &State,
    nodes: &[MountedNode],
    max_windowed_fors: usize,
    ancestors: &mut Vec<usize>,
    clips_cache: &mut std::collections::HashMap<usize, bool>,
    out: &mut Vec<SnapshotRowBand>,
    out_rows: &mut Vec<Arc<[zenui_presentation::SnapshotMountedRow]>>,
) {
    if out.len() >= max_windowed_fors {
        return;
    }
    for node in nodes {
        if out.len() >= max_windowed_fors {
            return;
        }
        match node {
            MountedNode::Text(_) => {}
            MountedNode::Element(element) => {
                ancestors.push(*element);
                collect_row_bands(
                    state,
                    &state.elements[*element].children,
                    max_windowed_fors,
                    ancestors,
                    clips_cache,
                    out,
                    out_rows,
                );
                ancestors.pop();
            }
            MountedNode::Component(id) => {
                collect_row_bands(
                    state,
                    &state.components[*id].children,
                    max_windowed_fors,
                    ancestors,
                    clips_cache,
                    out,
                    out_rows,
                );
            }
            MountedNode::Show(payload) => {
                let show = state.nodes.show(*payload);
                if let Some(branch) = &show.active {
                    collect_row_bands(
                        state,
                        &branch.children,
                        max_windowed_fors,
                        ancestors,
                        clips_cache,
                        out,
                        out_rows,
                    );
                }
            }
            MountedNode::For(payload) => {
                let for_node = state.nodes.for_node(*payload);
                if let Some((row_height, top, bottom)) = for_node.host_row_band() {
                    let container = ancestors.iter().rev().copied().find_map(|ancestor| {
                        let clips = *clips_cache
                            .entry(ancestor)
                            .or_insert_with(|| element_clips_vertically(state, ancestor));
                        clips.then(|| state.elements[ancestor].id)
                    });
                    let mut mounted_rows = Vec::with_capacity(for_node.order.len());
                    for key in &for_node.order {
                        if let Some(item) = for_node.items.get(key) {
                            let elems = count_direct_snapshot_elements(state, &item.children);
                            mounted_rows.push(zenui_presentation::SnapshotMountedRow::new(
                                item.row_index,
                                elems,
                            ));
                        }
                    }
                    out.push(SnapshotRowBand::new(
                        for_node.band,
                        state.elements[top].id,
                        state.elements[bottom].id,
                        container,
                        row_height,
                        for_node.first_row,
                        mounted_rows.len(),
                        for_node.total_rows,
                    ));
                    out_rows.push(Arc::from(mounted_rows));
                    if out.len() >= max_windowed_fors {
                        return;
                    }
                }
                for key in &for_node.order {
                    if out.len() >= max_windowed_fors {
                        return;
                    }
                    if let Some(item) = for_node.items.get(key) {
                        collect_row_bands(
                            state,
                            &item.children,
                            max_windowed_fors,
                            ancestors,
                            clips_cache,
                            out,
                            out_rows,
                        );
                    }
                }
            }
        }
    }
}

/// 统计已挂载节点切片在快照同级展开时直接贡献的元素节点数（不含纯文本节点）。
///
/// 与 `SnapshotBuilder::collect` 保持完全同源的透明节点展开规则：
/// `Element` 计 `1`，`Text` 计 `0`，`Component`/`Show`/`For` 迭代展开，嵌套 `For` 携带
/// `spacers` 时计入其上下两个 spacer 元素。
fn count_direct_snapshot_elements(state: &State, nodes: &[MountedNode]) -> usize {
    let mut count = 0usize;
    let mut stack: Vec<&[MountedNode]> = vec![nodes];
    while let Some(slice) = stack.pop() {
        for node in slice {
            match node {
                MountedNode::Text(_) => {}
                MountedNode::Element(_) => count += 1,
                MountedNode::Component(id) => {
                    stack.push(&state.components[*id].children);
                }
                MountedNode::Show(payload) => {
                    if let Some(branch) = &state.nodes.show(*payload).active {
                        stack.push(&branch.children);
                    }
                }
                MountedNode::For(payload) => {
                    let for_node = state.nodes.for_node(*payload);
                    if for_node.spacers.is_some() {
                        count += 2;
                    }
                    for key in &for_node.order {
                        if let Some(item) = for_node.items.get(key) {
                            stack.push(&item.children);
                        }
                    }
                }
            }
        }
    }
    count
}
