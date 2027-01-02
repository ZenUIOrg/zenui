//! 基于 `PresentationSnapshot` 持久化 `Arc` 结构共享的 O(K * depth) 增量快照差分与校验。
//!
//! 取代每帧 `try_apply` 入口处 O(N) 构建双表 `SnapshotIndex` 的热路径开销：
//! - 通过 `SnapshotElement::children_shared_with` 与 16 项块 `Arc::ptr_eq` 跳过全部未变更子树；
//! - 精确校验 `PresentationDelta` 的 `inserted` / `removed` / `changed` / `layout_roots` 完整性；
//! - 产出按父先于子排序的新增节点清单、变更父容器清单与差分路径节点缓存；
//! - 遇到跨父重挂载或非标准测试 delta 时安全返回 [`DiffOutcome::FallbackToIndex`] 由传统路径兜底。

use std::collections::{BTreeSet, HashMap, HashSet};

use taffy::NodeId as TaffyNodeId;
use taffy::prelude::Style;
use zenui_presentation::{
    PresentationDelta, PresentationKey, PresentationSnapshot, SnapshotElement, SnapshotNode,
};

use crate::SceneError;
use crate::layout::geometry::Viewport;
use crate::layout::{layout_error, text_leaf_style};
use crate::text::{TextContext, TextShaper, TextStyle};

use super::build::{OverlayRoot, is_overlay_element};
use super::cascade_tree::RetainedCascadeTree;
use super::interaction::{InteractionPaths, SceneEnv};
use super::motion::Motion;
use super::pseudo::PseudoSlot;
use super::retained::{NodeMeta, RetainedLayout, compute_layout, invalidate};
use super::style::{Intrinsic, ResolvedStyle, SizeContext};

/// 差分校验结果。
pub(super) enum DiffOutcome<'a> {
    /// 快速 `Arc` 共享差分与完整性校验全部通过。
    Fast(SnapshotDiff<'a>),
    /// 遇到跨父重挂载或非标准测试 delta，回退到 `SnapshotIndex` 验证路径。
    FallbackToIndex,
    /// delta 与保留树基线不匹配，直接丢弃保留树全量重建。
    Mismatch,
}

/// 快速差分产出的增量结构摘要。
pub(super) struct SnapshotDiff<'a> {
    /// 本次新插入节点，严格按父先于子（前序）排列：`(key, parent_key, node)`。
    pub(super) inserted_preorder: Vec<(PresentationKey, Option<PresentationKey>, &'a SnapshotNode)>,
    /// 本次实际从旧快照移除的节点 key 集合（已校验全部归属 `delta.removed()`）。
    pub(super) removed_set: HashSet<PresentationKey>,
    /// 子序列发生增删或重排的幸存父元素。
    pub(super) child_order_parents: Vec<(PresentationKey, &'a SnapshotElement)>,
    /// 差分路径上访问到的新快照节点缓存（避免重复 `O(depth)` 查树）。
    pub(super) visited: HashMap<PresentationKey, (Option<PresentationKey>, &'a SnapshotNode)>,
    seen_inserted: HashSet<PresentationKey>,
}

enum DiffStep {
    Ok,
    Fallback,
    Mismatch,
}

/// 对比已应用快照 `old_snapshot` 与新快照 `new_snapshot`，在 O(K * depth) 内校验 `delta`
/// 并提取增量拓扑变化。
pub(super) fn diff_snapshots<'a>(
    old_snapshot: &PresentationSnapshot,
    new_snapshot: &'a PresentationSnapshot,
    delta: &PresentationDelta,
    retained_nodes: &HashMap<PresentationKey, TaffyNodeId>,
) -> DiffOutcome<'a> {
    let old_roots = old_snapshot.roots();
    let new_roots = new_snapshot.roots();
    if old_roots.len() != new_roots.len() {
        return DiffOutcome::Mismatch;
    }

    let removed: HashSet<PresentationKey> = delta.removed().iter().copied().collect();
    let inserted: HashSet<PresentationKey> = delta.inserted().iter().copied().collect();

    let mut diff = SnapshotDiff {
        inserted_preorder: Vec::with_capacity(inserted.len()),
        removed_set: HashSet::with_capacity(removed.len()),
        child_order_parents: Vec::new(),
        visited: HashMap::new(),
        seen_inserted: HashSet::with_capacity(inserted.len()),
    };

    for (old_root, new_root) in old_roots.iter().zip(new_roots.iter()) {
        match diff_pair(
            old_root,
            new_root,
            None,
            &removed,
            &inserted,
            retained_nodes,
            &mut diff,
        ) {
            DiffStep::Ok => {}
            DiffStep::Fallback => return DiffOutcome::FallbackToIndex,
            DiffStep::Mismatch => return DiffOutcome::Mismatch,
        }
    }

    // 所有 `delta.inserted()` 均必须实际落在新快照中且原保留树不存在。
    if diff.seen_inserted.len() != inserted.len() {
        return DiffOutcome::Mismatch;
    }
    // 若 `delta.removed()` 声称移除了某存活节点，但该节点仍在新快照中，交给旧路径处理以保持兼容。
    for &rk in delta.removed() {
        if retained_nodes.contains_key(&rk) && !diff.removed_set.contains(&rk) {
            return DiffOutcome::FallbackToIndex;
        }
    }
    for &ck in delta.changed() {
        if !retained_nodes.contains_key(&ck) || diff.removed_set.contains(&ck) {
            return DiffOutcome::Mismatch;
        }
    }
    for &lk in delta.layout_roots() {
        if !retained_nodes.contains_key(&lk) && !inserted.contains(&lk) && !removed.contains(&lk) {
            return DiffOutcome::Mismatch;
        }
    }

    DiffOutcome::Fast(diff)
}

fn diff_pair<'a>(
    old_node: &SnapshotNode,
    new_node: &'a SnapshotNode,
    parent_key: Option<PresentationKey>,
    removed: &HashSet<PresentationKey>,
    inserted: &HashSet<PresentationKey>,
    retained_nodes: &HashMap<PresentationKey, TaffyNodeId>,
    diff: &mut SnapshotDiff<'a>,
) -> DiffStep {
    let key = new_node.key();
    if old_node.key() != key {
        return DiffStep::Fallback;
    }
    diff.visited.insert(key, (parent_key, new_node));

    match (old_node, new_node) {
        (SnapshotNode::Text(_), SnapshotNode::Text(_)) => DiffStep::Ok,
        (SnapshotNode::Element(old_el), SnapshotNode::Element(new_el)) => {
            if old_el.children_shared_with(new_el) {
                return DiffStep::Ok;
            }
            if old_el.child_count() == new_el.child_count() {
                let mut unshared_pairs: Vec<(&SnapshotNode, &'a SnapshotNode)> = Vec::new();
                let mut key_mismatch = false;
                let ok = old_el.diff_matching_children(new_el, |_idx, oc, nc| {
                    if oc.key() != nc.key() {
                        key_mismatch = true;
                        return false;
                    }
                    unshared_pairs.push((oc, nc));
                    true
                });
                if ok && !key_mismatch {
                    for (oc, nc) in unshared_pairs {
                        let step =
                            diff_pair(oc, nc, Some(key), removed, inserted, retained_nodes, diff);
                        if !matches!(step, DiffStep::Ok) {
                            return step;
                        }
                    }
                    return DiffStep::Ok;
                }
            }
            diff_child_list(key, old_el, new_el, removed, inserted, retained_nodes, diff)
        }
        _ => DiffStep::Fallback,
    }
}

fn diff_child_list<'a>(
    parent_key: PresentationKey,
    old_el: &SnapshotElement,
    new_el: &'a SnapshotElement,
    removed: &HashSet<PresentationKey>,
    inserted: &HashSet<PresentationKey>,
    retained_nodes: &HashMap<PresentationKey, TaffyNodeId>,
    diff: &mut SnapshotDiff<'a>,
) -> DiffStep {
    diff.child_order_parents.push((parent_key, new_el));
    let mut old_by_key: HashMap<PresentationKey, &SnapshotNode> =
        HashMap::with_capacity(old_el.child_count());
    for oc in old_el.children() {
        old_by_key.insert(oc.key(), oc);
    }

    for nc in new_el.children() {
        let ck = nc.key();
        if let Some(oc) = old_by_key.remove(&ck) {
            if std::ptr::eq(oc, nc) {
                continue;
            }
            let step = diff_pair(
                oc,
                nc,
                Some(parent_key),
                removed,
                inserted,
                retained_nodes,
                diff,
            );
            if !matches!(step, DiffStep::Ok) {
                return step;
            }
        } else {
            let step =
                collect_inserted_subtree(nc, Some(parent_key), inserted, retained_nodes, diff);
            if !matches!(step, DiffStep::Ok) {
                return step;
            }
        }
    }

    for oc in old_by_key.into_values() {
        let step = collect_removed_subtree(oc, removed, diff);
        if !matches!(step, DiffStep::Ok) {
            return step;
        }
    }
    DiffStep::Ok
}

fn collect_inserted_subtree<'a>(
    node: &'a SnapshotNode,
    parent_key: Option<PresentationKey>,
    inserted: &HashSet<PresentationKey>,
    retained_nodes: &HashMap<PresentationKey, TaffyNodeId>,
    diff: &mut SnapshotDiff<'a>,
) -> DiffStep {
    let key = node.key();
    if retained_nodes.contains_key(&key) {
        // 跨父重挂载的存活节点，交给传统路径兜底。
        return DiffStep::Fallback;
    }
    if !inserted.contains(&key) {
        return DiffStep::Mismatch;
    }
    if !diff.seen_inserted.insert(key) {
        return DiffStep::Fallback;
    }
    diff.inserted_preorder.push((key, parent_key, node));
    diff.visited.insert(key, (parent_key, node));
    if let SnapshotNode::Element(el) = node {
        for child in el.children() {
            let step = collect_inserted_subtree(child, Some(key), inserted, retained_nodes, diff);
            if !matches!(step, DiffStep::Ok) {
                return step;
            }
        }
    }
    DiffStep::Ok
}

fn collect_removed_subtree(
    node: &SnapshotNode,
    removed: &HashSet<PresentationKey>,
    diff: &mut SnapshotDiff<'_>,
) -> DiffStep {
    let key = node.key();
    if !removed.contains(&key) {
        // 可能是跨父重挂载或漏报 removed，交由传统路径判定。
        return DiffStep::Fallback;
    }
    diff.removed_set.insert(key);
    if let SnapshotNode::Element(el) = node {
        for child in el.children() {
            let step = collect_removed_subtree(child, removed, diff);
            if !matches!(step, DiffStep::Ok) {
                return step;
            }
        }
    }
    DiffStep::Ok
}

impl RetainedLayout {
    /// 零 `SnapshotIndex` 的快路径 delta 应用（覆盖常规非拓扑变更与局部拓扑增删/滚动）。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn try_apply_fast_diff(
        &mut self,
        snapshot: &PresentationSnapshot,
        delta: &PresentationDelta,
        diff: SnapshotDiff<'_>,
        viewport: Viewport,
        env: &SceneEnv,
        paths: &InteractionPaths,
        motion: &Motion,
        shaper: &mut TextShaper,
    ) -> Result<Option<(u64, u64)>, SceneError> {
        let row_bands_changed = !self.snapshot.row_bands_eq(snapshot);
        let cascade_env = self.cascade_env_for(snapshot, viewport, env);

        if diff.inserted_preorder.is_empty()
            && diff.removed_set.is_empty()
            && diff.child_order_parents.is_empty()
            && !row_bands_changed
        {
            let mut invalidated: HashSet<TaffyNodeId> = HashSet::new();
            self.last_style_dirty_nodes.clear();
            self.last_layout_was_full = false;
            let mut vp_dirty = BTreeSet::new();
            let viewport_size_changed = self.apply_viewport_change(viewport, env, &mut vp_dirty)?;
            let Some(mut styles_resolved) = self.try_apply_cascade_non_topology(
                snapshot,
                delta,
                viewport,
                env,
                paths,
                motion,
                &cascade_env,
                vp_dirty,
                &mut invalidated,
            )?
            else {
                return Ok(None);
            };
            styles_resolved += self.refresh_registry_nodes(
                snapshot,
                viewport,
                env,
                paths,
                motion,
                &cascade_env,
                &mut invalidated,
            )?;
            self.size_conditions =
                self.cascade.has_any_container_queries() || !self.measures.is_empty();
            self.any_presence_nodes = self.cascade.has_any_presence();
            if !invalidated.is_empty() || viewport_size_changed {
                compute_layout(&mut self.tree, self.root, viewport, shaper)?;
            }
            self.record_inputs(snapshot, env, paths);
            return Ok(Some((invalidated.len() as u64, styles_resolved)));
        }

        // 1. 变更前校验：确保所有幸存变更元素的 intrinsic 未发生变化，并收集变更元素与文本。
        let inserted_keys: HashSet<PresentationKey> = delta.inserted().iter().copied().collect();
        let mut candidates: Vec<PresentationKey> = delta
            .changed()
            .iter()
            .chain(delta.layout_roots())
            .copied()
            .collect();
        candidates.sort_unstable();
        candidates.dedup();

        let mut changed_elements: Vec<&SnapshotElement> = Vec::new();
        let mut changed_texts: Vec<(PresentationKey, Option<PresentationKey>, String)> = Vec::new();
        for key in candidates {
            if diff.removed_set.contains(&key) || inserted_keys.contains(&key) {
                continue;
            }
            let node = diff
                .visited
                .get(&key)
                .map(|(_, n)| *n)
                .or_else(|| self.lookup_snapshot_node(snapshot, key));
            let Some(node) = node else {
                return Ok(None);
            };
            match node {
                SnapshotNode::Element(element) => {
                    let Some(&tnode) = self.nodes.get(&key) else {
                        return Ok(None);
                    };
                    let intrinsic = Intrinsic::from_tag(element.tag()).ok_or_else(|| {
                        SceneError::UnsupportedTag {
                            node: element.id(),
                            tag: element.tag(),
                        }
                    })?;
                    if self.meta.get(&tnode).and_then(|m| m.intrinsic) != Some(intrinsic) {
                        return Ok(None);
                    }
                    changed_elements.push(element);
                }
                SnapshotNode::Text(text) => {
                    let parent_key = diff.visited.get(&key).and_then(|(pk, _)| *pk).or_else(|| {
                        self.nodes
                            .get(&key)
                            .and_then(|tn| self.meta.get(tn))
                            .and_then(|m| m.logical_parent)
                    });
                    changed_texts.push((key, parent_key, text.text().to_owned()));
                }
            }
        }

        // 2. 删除已移除的 Taffy 节点并记录幸存祖先失效集合。
        let mut invalidated: HashSet<TaffyNodeId> = HashSet::new();
        let mut removed_nodes: HashSet<TaffyNodeId> = HashSet::new();
        for key in delta.removed() {
            if let Some(node) = self.nodes.remove(key) {
                let mut parent = self.tree.parent(node);
                while let Some(ancestor) = parent {
                    if ancestor == self.root {
                        break;
                    }
                    invalidated.insert(ancestor);
                    parent = self.tree.parent(ancestor);
                }
                self.remove_pseudo_nodes_for(node, &mut removed_nodes)?;
                removed_nodes.insert(node);
                self.icon_nodes.remove(&node);
                self.image_nodes.remove(&node);
                self.meta.remove(&node);
                self.tree.remove(node).map_err(layout_error)?;
                self.target_layout_dirty = true;
            }
        }
        invalidated.retain(|node| !removed_nodes.contains(node));
        self.overlays
            .retain(|overlay| self.nodes.contains_key(&overlay.key));

        // 3. 更新变更父容器的 Taffy 子序列与新建骨架节点，确保所有平移后幸存子树的 `meta.child_index`
        //    已刷新，再解析行带变更涉及的幸存父容器。
        let mut modified_parents = diff.child_order_parents;
        for &(pkey, pel) in &modified_parents {
            self.sync_element_skeleton(viewport, pkey, pel, &mut invalidated)?;
        }

        // 4. 收集行带变更涉及的幸存父容器（此时 `meta.child_index` 已与新快照对齐）。
        let mut seen_mod_parents: HashSet<PresentationKey> =
            modified_parents.iter().map(|&(k, _)| k).collect();
        let mut has_root_or_unresolved_row_band = false;
        let had_row_bands = !self.snapshot.row_bands().is_empty();
        if row_bands_changed {
            let mut band_tops: Vec<PresentationKey> = Vec::new();
            for band in self.snapshot.row_bands().iter().chain(snapshot.row_bands()) {
                band_tops.push(band.top().presentation_key());
            }
            for top_key in band_tops {
                let parent_key = if let Some(&tnode) = self.nodes.get(&top_key) {
                    self.meta.get(&tnode).and_then(|m| m.logical_parent)
                } else if let Some(&(pk, _)) = diff.visited.get(&top_key) {
                    pk
                } else {
                    continue;
                };
                match parent_key {
                    None => has_root_or_unresolved_row_band = true,
                    Some(pk) => {
                        if diff.removed_set.contains(&pk)
                            || inserted_keys.contains(&pk)
                            || seen_mod_parents.contains(&pk)
                        {
                            continue;
                        }
                        let pel = diff
                            .visited
                            .get(&pk)
                            .and_then(|(_, n)| match n {
                                SnapshotNode::Element(el) => Some(el),
                                SnapshotNode::Text(_) => None,
                            })
                            .or_else(|| self.lookup_snapshot_element(snapshot, pk));
                        if let Some(el) = pel {
                            seen_mod_parents.insert(pk);
                            modified_parents.push((pk, el));
                        } else {
                            has_root_or_unresolved_row_band = true;
                        }
                    }
                }
            }
        }

        // 5. 更新幸存文本节点内容，并将其父元素并入 `changed_elements` 以保持 `:empty` / `has_text_content` 同步。
        for (tkey, parent_key, text) in changed_texts {
            let Some(&tnode) = self.nodes.get(&tkey) else {
                continue;
            };
            let parent_meta = parent_key
                .and_then(|pk| self.nodes.get(&pk))
                .and_then(|pnode| self.meta.get(pnode));
            let parent_style = parent_meta
                .and_then(|m| m.resolved)
                .map(ResolvedStyle::text_style)
                .unwrap_or(TextStyle::DEFAULT);
            let parent_target_style = parent_meta
                .and_then(|m| m.target_resolved.or(m.resolved))
                .map(ResolvedStyle::text_style)
                .unwrap_or(TextStyle::DEFAULT);
            let desired = TextContext::new(text.clone(), parent_style);
            let desired_target = TextContext::new(text, parent_target_style);
            let current = self.tree.get_node_context(tnode);
            let equal =
                current.is_some_and(|ctx| ctx.text == desired.text && ctx.style == desired.style);
            if !equal {
                self.tree
                    .set_node_context(tnode, Some(desired.clone()))
                    .map_err(layout_error)?;
                invalidate(&self.tree, self.root, tnode, &mut invalidated);
                self.target_layout_dirty = true;
            }
            if let Some(meta) = self.meta.get_mut(&tnode) {
                if meta.target_text.as_ref() != Some(&desired_target) {
                    self.target_layout_dirty = true;
                }
                meta.text = Some(desired);
                meta.target_text = Some(desired_target);
            }
            if let Some(pk) = parent_key
                && let Some(pel) = self.lookup_snapshot_element(snapshot, pk)
            {
                changed_elements.push(pel);
            }
        }

        // 6. O(K) 增量更新级联元素树与脏工作集；命中紧凑回收/回退条件时无缝退化为全量级联重建。
        let inserted_elements: Vec<(PresentationKey, Option<PresentationKey>, &SnapshotElement)> =
            diff.inserted_preorder
                .iter()
                .filter_map(|&(k, pk, node)| match node {
                    SnapshotNode::Element(el) => Some((k, pk, el)),
                    SnapshotNode::Text(_) => None,
                })
                .collect();
        let mut dirty: BTreeSet<zenui_style::cascade::NodeId> = BTreeSet::new();
        let viewport_size_changed = self.apply_viewport_change(viewport, env, &mut dirty)?;
        let incremental_ok = !has_root_or_unresolved_row_band
            && self.cascade.apply_topology_delta(
                snapshot,
                had_row_bands,
                delta.removed(),
                &inserted_elements,
                &changed_elements,
                &modified_parents,
                env,
                paths,
                &cascade_env,
                &mut dirty,
            );
        let styles_resolved = if incremental_ok {
            let mut resolved = self.run_cascade_dirty_worklist(
                snapshot,
                viewport,
                env,
                paths,
                motion,
                &cascade_env,
                dirty,
                &mut invalidated,
            )?;
            resolved += self.refresh_registry_nodes(
                snapshot,
                viewport,
                env,
                paths,
                motion,
                &cascade_env,
                &mut invalidated,
            )?;
            resolved
        } else {
            self.cascade = RetainedCascadeTree::build(snapshot, env, paths, &cascade_env);
            self.refresh_all_top_down(
                snapshot,
                viewport,
                env,
                paths,
                motion,
                &cascade_env,
                &mut invalidated,
            )?
        };

        if !invalidated.is_empty() || !diff.inserted_preorder.is_empty() || viewport_size_changed {
            self.target_layout_dirty = true;
            if !invalidated.is_empty() || viewport_size_changed {
                compute_layout(&mut self.tree, self.root, viewport, shaper)?;
            }
        }
        self.last_style_dirty_nodes.clear();
        self.last_layout_was_full = true;
        self.any_presence_nodes = self.cascade.has_any_presence();
        self.size_conditions =
            self.cascade.has_any_container_queries() || !self.measures.is_empty();
        self.record_inputs(snapshot, env, paths);
        Ok(Some((invalidated.len() as u64, styles_resolved)))
    }

    /// 零 `SnapshotIndex` 的父容器子序列同步（专供级联激活时的拓扑增量路径创建 Taffy 骨架）。
    fn sync_element_skeleton(
        &mut self,
        viewport: Viewport,
        parent_key: PresentationKey,
        element: &SnapshotElement,
        invalidated: &mut HashSet<TaffyNodeId>,
    ) -> Result<(), SceneError> {
        let tnode = self.nodes[&parent_key];
        let parent_meta = self.meta.get(&tnode);
        let parent_text = parent_meta
            .and_then(|m| m.resolved)
            .map(ResolvedStyle::text_style)
            .unwrap_or(TextStyle::DEFAULT);
        let parent_target_text = parent_meta
            .and_then(|m| m.target_resolved.or(m.resolved))
            .map(ResolvedStyle::text_style)
            .unwrap_or(TextStyle::DEFAULT);
        let mut children = Vec::with_capacity(element.child_count() + 2);
        if let Some(before_node) = self.pseudo_box_node(tnode, PseudoSlot::Before) {
            children.push(before_node);
        }
        for (idx, child) in element.children().enumerate() {
            let child_key = child.key();
            let child_node = match self.nodes.get(&child_key) {
                Some(&node) => {
                    if let Some(meta) = self.meta.get_mut(&node) {
                        meta.logical_parent = Some(parent_key);
                        meta.child_index = idx;
                    }
                    node
                }
                None => self.create_skeleton_node(
                    viewport,
                    child,
                    Some(parent_key),
                    idx,
                    parent_text,
                    parent_target_text,
                    false,
                    invalidated,
                )?,
            };
            if matches!(child, SnapshotNode::Element(el) if is_overlay_element(el)) {
                continue;
            }
            children.push(child_node);
        }
        if let Some(after_node) = self.pseudo_box_node(tnode, PseudoSlot::After) {
            children.push(after_node);
        }
        let current = self.tree.children(tnode).map_err(layout_error)?;
        if current != children {
            self.tree
                .set_children(tnode, &children)
                .map_err(layout_error)?;
            invalidate(&self.tree, self.root, tnode, invalidated);
        }
        let new_keys: Vec<PresentationKey> = element.children().map(SnapshotNode::key).collect();
        self.meta
            .get_mut(&tnode)
            .expect("a retained element node")
            .child_keys = new_keys;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn create_skeleton_node(
        &mut self,
        viewport: Viewport,
        node: &SnapshotNode,
        parent_key: Option<PresentationKey>,
        child_index: usize,
        parent_text: TextStyle,
        parent_target_text: TextStyle,
        in_overlay: bool,
        invalidated: &mut HashSet<TaffyNodeId>,
    ) -> Result<TaffyNodeId, SceneError> {
        let viewport_size = SizeContext::viewport(viewport.width(), viewport.height());
        match node {
            SnapshotNode::Element(element) => {
                let intrinsic = Intrinsic::from_tag(element.tag()).ok_or_else(|| {
                    SceneError::UnsupportedTag {
                        node: element.id(),
                        tag: element.tag(),
                    }
                })?;
                let child_in_overlay = in_overlay || intrinsic == Intrinsic::Overlay;
                let made = match intrinsic {
                    Intrinsic::TextInput => self
                        .tree
                        .new_leaf_with_context(
                            Style::DEFAULT,
                            TextContext::new(String::new(), TextStyle::DEFAULT),
                        )
                        .map_err(layout_error)?,
                    Intrinsic::Icon | Intrinsic::Image => {
                        self.tree.new_leaf(Style::DEFAULT).map_err(layout_error)?
                    }
                    Intrinsic::Button
                    | Intrinsic::Checkbox
                    | Intrinsic::Text
                    | Intrinsic::View
                    | Intrinsic::Form
                    | Intrinsic::Overlay => {
                        let mut children = Vec::with_capacity(element.child_count());
                        for (c_idx, child) in element.children().enumerate() {
                            let child_made = self.create_skeleton_node(
                                viewport,
                                child,
                                Some(element.key()),
                                c_idx,
                                TextStyle::DEFAULT,
                                TextStyle::DEFAULT,
                                child_in_overlay,
                                invalidated,
                            )?;
                            if matches!(child, SnapshotNode::Element(el) if is_overlay_element(el))
                            {
                                continue;
                            }
                            children.push(child_made);
                        }
                        self.tree
                            .new_with_children(Style::DEFAULT, &children)
                            .map_err(layout_error)?
                    }
                };
                if !child_in_overlay {
                    invalidated.insert(made);
                }
                let key = element.key();
                if intrinsic == Intrinsic::Overlay {
                    self.overlays.push(OverlayRoot { key, node: made });
                }
                let child_keys: Vec<PresentationKey> =
                    element.children().map(SnapshotNode::key).collect();
                self.nodes.insert(key, made);
                match intrinsic {
                    Intrinsic::Icon => {
                        self.icon_nodes.insert(made);
                    }
                    Intrinsic::Image => {
                        self.image_nodes.insert(made);
                    }
                    _ => {}
                }
                self.meta.insert(
                    made,
                    NodeMeta::element_skeleton(
                        element.id(),
                        key,
                        intrinsic,
                        parent_key,
                        child_index,
                        child_keys,
                        viewport_size,
                    ),
                );
                Ok(made)
            }
            SnapshotNode::Text(text) => {
                let context = TextContext::new(text.text().to_owned(), parent_text);
                let target_context = TextContext::new(text.text().to_owned(), parent_target_text);
                let made = self
                    .tree
                    .new_leaf_with_context(text_leaf_style(), context.clone())
                    .map_err(layout_error)?;
                if !in_overlay {
                    invalidated.insert(made);
                }
                let key = text.key();
                let mut meta = NodeMeta::text_leaf(context, parent_key, child_index, viewport_size);
                meta.target_text = Some(target_context);
                self.nodes.insert(key, made);
                self.meta.insert(made, meta);
                Ok(made)
            }
        }
    }
}
