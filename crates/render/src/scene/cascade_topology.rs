//! [`RetainedCascadeTree`] 的 O(K) 拓扑增量更新（增删子树、父子序变更与窗口化行带）。
//!
//! 避免在局部插入/删除/窗口化滚动时重建整棵 [`ElementTree`]、[`TreeIndex`] 与
//! [`TreeRelationFacts`]，并保留全部幸存元素的 `computed` 级联缓存。

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use zenui_presentation::{
    NodeId, PresentationKey, PresentationSnapshot, SnapshotElement, SnapshotNode,
};
use zenui_style::cascade::{
    Environment, LogicalSiblingPosition, NodeId as CascadeNodeId, PseudoElementMask,
    PseudoStateFlags, RelationDeps,
};

use super::super::cascade_bands::apply_windowed_row_bands_for_parent_in_topology;
use super::super::interaction::{InteractionPaths, SceneEnv};
use super::{
    RetainedCascadeTree, build_node_facts, collect_focus_members_in_tree, combine_pseudo_mask,
    merge_sheet_refs,
};

impl RetainedCascadeTree {
    /// 按拓扑 delta 就地更新级联元素树、索引、关系位集与反向依赖边，并将全部需要重新解析的节点写入 `dirty`。
    ///
    /// 返回 `true` 表示增量更新成功；返回 `false` 表示触发了紧凑回收阈值、`<fieldset>`/`<legend>`、
    /// 跨父重挂载或根级行带等回退条件，调用方应重建完整 [`RetainedCascadeTree`]。
    #[allow(clippy::too_many_arguments)]
    pub(in super::super) fn apply_topology_delta<'a>(
        &mut self,
        snapshot: &'a PresentationSnapshot,
        had_row_bands: bool,
        removed_keys: &[PresentationKey],
        inserted_elements: &[(
            PresentationKey,
            Option<PresentationKey>,
            &'a SnapshotElement,
        )],
        changed_elements: &[&'a SnapshotElement],
        modified_parents: &[(PresentationKey, &'a SnapshotElement)],
        env: &SceneEnv,
        paths: &InteractionPaths,
        cascade_env: &Environment,
        dirty: &mut BTreeSet<CascadeNodeId>,
    ) -> bool {
        if !self.is_active() {
            return false;
        }
        // 1. 定期紧凑回收：空槽超过 256 且占比超过 50% 时回退整树重建，避免长驻会话 arena 稀疏膨胀。
        let projected_dead = self
            .tree
            .dead_slot_count()
            .saturating_add(removed_keys.len());
        let projected_len = self.tree.len().saturating_add(inserted_elements.len());
        if projected_dead > 256 && projected_dead.saturating_mul(2) > projected_len {
            return false;
        }

        // 2. 前置安全检查（未做任何树写入前完成，发现不适用场景零成本回退）。
        if !removed_keys.is_empty()
            || !inserted_elements.is_empty()
            || !changed_elements.is_empty()
            || !modified_parents.is_empty()
        {
            self.keyframe_cache.borrow_mut().clear();
        }
        let mut removed_element_nids: Vec<CascadeNodeId> = Vec::new();
        let mut removed_key_set: HashSet<PresentationKey> =
            HashSet::with_capacity(removed_keys.len());
        for &key in removed_keys {
            removed_key_set.insert(key);
            if let Some(&nid) = self.key_to_node.get(&key) {
                if self.tree.parent(nid).is_none() {
                    return false;
                }
                if self.tree.node(nid).is_some_and(|f| {
                    f.tag.eq_ignore_ascii_case("fieldset") || f.tag.eq_ignore_ascii_case("legend")
                }) {
                    return false;
                }
                removed_element_nids.push(nid);
            }
        }
        for &(_, parent_key, el) in inserted_elements {
            if parent_key.is_none()
                || el.tag().eq_ignore_ascii_case("fieldset")
                || el.tag().eq_ignore_ascii_case("legend")
            {
                return false;
            }
        }
        let mut modified_parent_nids: Vec<(CascadeNodeId, &'a SnapshotElement)> =
            Vec::with_capacity(modified_parents.len());
        for &(pkey, pel) in modified_parents {
            let Some(&pnid) = self.key_to_node.get(&pkey) else {
                return false;
            };
            if pel.tag().eq_ignore_ascii_case("fieldset")
                || pel.tag().eq_ignore_ascii_case("legend")
            {
                return false;
            }
            for child in pel.children() {
                if let SnapshotNode::Element(cel) = child
                    && let Some(&cnid) = self.key_to_node.get(&cel.key())
                    && self.tree.parent(cnid) != Some(pnid)
                {
                    return false;
                }
            }
            modified_parent_nids.push((pnid, pel));
        }
        // 根级窗口化行带极少见，回退全量构建保持行为一致。
        for band in snapshot.row_bands() {
            if let Some(&top_nid) = self.id_to_node.get(&band.top())
                && self.tree.parent(top_nid).is_none()
            {
                return false;
            }
        }

        // 3. 变更前快照：记录受影响父节点的作者态空子元素状态（排除合成 spacer，用于窗口化 `<For>`
        //    `0 <-> >=1` 行的 `:empty` 结构依赖唤醒）；当树内存在兄弟位置/兄弟关系/复杂 `:has()`/
        //    步数回退或行带时，额外记录幸存直接子节点的相邻兄弟身份（按槽位复用推进 generation 的
        //    `PresentationKey` 而非可复用 `CascadeNodeId`，杜绝同 delta 删插 LIFO 槽位复用导致的 ABA 漏标脏）、
        //    逻辑兄弟位与 spacer 标志。
        let parent_was_author_empty: Vec<bool> = modified_parent_nids
            .iter()
            .map(|&(pnid, _)| !self.tree.has_non_spacer_children(pnid))
            .collect();
        type SurvivingSnapshot = (
            CascadeNodeId,
            (Option<PresentationKey>, Option<PresentationKey>),
            Option<LogicalSiblingPosition>,
            bool,
        );
        let need_surviving_snapshot = self.sibling_pos_count > 0
            || self.sibling_rel_count > 0
            || self.complex_has_count > 0
            || !self.budget_fallback_nodes.is_empty()
            || had_row_bands
            || !snapshot.row_bands().is_empty();
        let mut surviving_before: Vec<SurvivingSnapshot> = Vec::new();
        if need_surviving_snapshot {
            for &(pnid, _) in &modified_parent_nids {
                for &cnid in self.tree.children(pnid) {
                    if let Some(ckey) = self.key_of(cnid)
                        && !removed_key_set.contains(&ckey)
                    {
                        let (prev_sib, next_sib) = self.tree.adjacent_siblings(cnid);
                        surviving_before.push((
                            cnid,
                            (
                                prev_sib.and_then(|n| self.key_of(n)),
                                next_sib.and_then(|n| self.key_of(n)),
                            ),
                            self.tree.effective_sibling_position(cnid),
                            self.tree.is_synthetic_spacer(cnid),
                        ));
                    }
                }
            }
        }

        // 4. 自底向上释放待删节点槽位（按深度降序保证子节点先于父节点脱离计数与反向边）。
        removed_element_nids.sort_unstable_by(|&a, &b| {
            self.depth_of(b)
                .cmp(&self.depth_of(a))
                .then_with(|| b.cmp(&a))
        });
        let mut any_was_container = false;
        for &nid in &removed_element_nids {
            let idx = nid.index();
            let key = self.node_to_key[idx];
            let id = self.node_to_id[idx];
            self.key_to_node.remove(&key);
            self.id_to_node.remove(&id);
            self.computed.remove(&key);
            self.overlay_feedback.remove(&key);
            self.budget_fallback_nodes.remove(&nid);
            for old_dep in std::mem::take(&mut self.node_consulted[idx]) {
                if let Some(set) = self.reverse_deps.get_mut(&old_dep) {
                    set.remove(&nid);
                    if set.is_empty() {
                        self.reverse_deps.remove(&old_dep);
                    }
                }
            }
            if let Some(dependents) = self.reverse_deps.remove(&nid) {
                // 同步从幸存依赖方的 `node_consulted` 剔除已删槽位，防止同一 delta 内
                // LIFO 复用该槽位时 `record_match_deps` 误判依赖未变而永久丢失 `reverse_deps`。
                for dep in dependents {
                    if let Some(consulted) = self.node_consulted.get_mut(dep.index()) {
                        consulted.retain(|&d| d != nid);
                    }
                    dirty.insert(dep);
                }
            }
            if self.node_has_container_queries[idx] {
                self.container_query_count = self.container_query_count.saturating_sub(1);
                self.node_has_container_queries[idx] = false;
            }
            self.node_effective_has_cq[idx] = false;
            if self.node_has_presence[idx] {
                self.presence_node_count = self.presence_node_count.saturating_sub(1);
                self.node_has_presence[idx] = false;
            }
            if self.node_has_complex_has[idx] {
                self.complex_has_count = self.complex_has_count.saturating_sub(1);
                self.node_has_complex_has[idx] = false;
            }
            if self.node_has_sibling_pos[idx] {
                self.sibling_pos_count = self.sibling_pos_count.saturating_sub(1);
                self.node_has_sibling_pos[idx] = false;
            }
            if self.node_has_sibling_rel[idx] {
                self.sibling_rel_count = self.sibling_rel_count.saturating_sub(1);
                self.node_has_sibling_rel[idx] = false;
            }
            self.node_self_states[idx] = PseudoStateFlags::EMPTY;
            self.node_has_structural[idx] = false;
            self.node_has_adjacent_sib_bits[idx] = false;
            self.node_has_general_sib_bits[idx] = false;
            self.node_own_desc_comps[idx].clear();
            self.node_ancestor_comps[idx].clear();
            self.node_own_desc_utils[idx].clear();
            self.node_ancestor_utils[idx].clear();
            self.node_own_pseudo_mask[idx] = PseudoElementMask::NONE;
            self.node_pseudo_mask[idx] = PseudoElementMask::NONE;
            self.viewport_index.remove_node(nid);

            let was_container = Arc::make_mut(&mut self.tree).remove_node_in_topology(nid, dirty);
            any_was_container |= was_container;
        }

        // 5. 自顶向下分配全部新插入元素槽位（复用空槽或追加），继承父级深度与祖先样式表。
        let focus_set = self.collect_focus_set_for_topology(snapshot, paths, inserted_elements);
        let mut inserted_nids: Vec<CascadeNodeId> = Vec::with_capacity(inserted_elements.len());
        for &(key, parent_key, element) in inserted_elements {
            let parent_nid = parent_key.and_then(|pk| self.key_to_node.get(&pk).copied());
            let facts = build_node_facts(
                element,
                parent_nid.is_none(),
                snapshot,
                env,
                paths,
                &focus_set,
            );
            let nid = Arc::make_mut(&mut self.tree).alloc_node_in_topology(parent_nid, facts);
            let idx = nid.index();
            self.ensure_slot_capacity(idx + 1, key, element.id());
            self.key_to_node.insert(key, nid);
            self.id_to_node.insert(element.id(), nid);
            self.node_to_key[idx] = key;
            self.node_to_id[idx] = element.id();
            self.node_depth[idx] = parent_nid.map_or(0, |p| self.node_depth[p.index()] + 1);

            let own_comps = element.style_set().descendant_component_sheets();
            let ancestor_comps = match parent_nid {
                Some(p) => merge_sheet_refs(
                    &self.node_ancestor_comps[p.index()],
                    &self.node_own_desc_comps[p.index()],
                ),
                None => Vec::new(),
            };
            let own_utils = element.style_set().descendant_utility_sheets();
            let ancestor_utils = match parent_nid {
                Some(p) => merge_sheet_refs(
                    &self.node_ancestor_utils[p.index()],
                    &self.node_own_desc_utils[p.index()],
                ),
                None => Vec::new(),
            };
            let own_mask = element.style_set().pseudo_element_mask();
            let effective_mask = combine_pseudo_mask(
                combine_pseudo_mask(own_mask, &ancestor_comps),
                &ancestor_utils,
            );
            self.node_own_desc_comps[idx] = own_comps;
            self.node_ancestor_comps[idx] = ancestor_comps;
            self.node_own_desc_utils[idx] = own_utils;
            self.node_ancestor_utils[idx] = ancestor_utils;
            self.node_own_pseudo_mask[idx] = own_mask;
            self.node_pseudo_mask[idx] = effective_mask;
            self.node_consulted[idx].clear();
            self.viewport_index.register_node_sheets(
                nid,
                element.style_set(),
                &self.node_own_desc_comps[idx],
                &self.node_own_desc_utils[idx],
            );
            inserted_nids.push(nid);
        }

        // 6. 重写受影响父节点与新插入父节点的精确子序列，并仅对涉及行带的父容器重新应用窗口化行带。
        let mut all_child_parents: Vec<CascadeNodeId> =
            Vec::with_capacity(modified_parent_nids.len());
        {
            let tree = Arc::make_mut(&mut self.tree);
            for &(pnid, pel) in &modified_parent_nids {
                let children: Vec<CascadeNodeId> = pel
                    .children()
                    .filter_map(|child| match child {
                        SnapshotNode::Element(cel) => self.key_to_node.get(&cel.key()).copied(),
                        SnapshotNode::Text(_) => None,
                    })
                    .collect();
                tree.set_children_order_in_topology(pnid, children);
                all_child_parents.push(pnid);
            }
            for (&nid, &(_, _, element)) in inserted_nids.iter().zip(inserted_elements.iter()) {
                if element.child_count() == 0 {
                    continue;
                }
                let children: Vec<CascadeNodeId> = element
                    .children()
                    .filter_map(|child| match child {
                        SnapshotNode::Element(cel) => self.key_to_node.get(&cel.key()).copied(),
                        SnapshotNode::Text(_) => None,
                    })
                    .collect();
                if !children.is_empty() {
                    tree.set_children_order_in_topology(nid, children);
                    all_child_parents.push(nid);
                }
            }
            if !snapshot.row_bands().is_empty() {
                for &pnid in &all_child_parents {
                    apply_windowed_row_bands_for_parent_in_topology(
                        tree,
                        snapshot,
                        pnid,
                        &self.id_to_node,
                    );
                }
            }
            // 7. 阶段 1：增量同步 `TreeIndex`（确保新插入节点拥有准确 `ClassIndex` 与父子序后再计算 `RelationDeps`）。
            tree.sync_tree_index_after_topology(
                &all_child_parents,
                &inserted_nids,
                &removed_element_nids,
                any_was_container,
            );
        }

        // 8. 计算新插入节点的精确有效依赖，并增量同步 `TreeRelationFacts`。
        let mut updated_deps: Vec<(CascadeNodeId, RelationDeps)> =
            Vec::with_capacity(inserted_nids.len());
        for (&nid, &(_, _, element)) in inserted_nids.iter().zip(inserted_elements.iter()) {
            let idx = nid.index();
            let (deps, effective_cq) = Self::effective_deps_and_cq(
                element,
                &self.node_ancestor_comps[idx],
                &self.node_ancestor_utils[idx],
                &self.tree,
                nid,
            );
            self.update_node_dep_flags(idx, element, &deps, effective_cq);
            updated_deps.push((nid, deps));
            dirty.insert(nid);
        }
        let any_spacer_flipped = surviving_before
            .iter()
            .any(|&(cnid, _, _, was_spacer)| self.tree.is_synthetic_spacer(cnid) != was_spacer);
        let rel_ok = !any_spacer_flipped
            && Arc::make_mut(&mut self.tree).sync_relation_facts_after_topology(
                &all_child_parents,
                &inserted_nids,
                &updated_deps,
                cascade_env,
                dirty,
            );
        // spacer 身份翻转或新引入未追踪关系位时，直接退回整树级联重建：
        // 避免在 `relation_facts` 未扩容或已被置 `None` 的状态下进入第 10 步导致越界或漏标脏。
        if !rel_ok {
            return false;
        }
        let mut need_relation_rebuild = false;

        // 9. 标脏受影响父节点、带复杂 `:has()` 的祖先链、作者态 `:empty` 翻转的结构依赖与受影响幸存兄弟节点。
        for (&(pnid, _), &was_author_empty) in modified_parent_nids
            .iter()
            .zip(parent_was_author_empty.iter())
        {
            dirty.insert(pnid);
            if was_author_empty != !self.tree.has_non_spacer_children(pnid) {
                self.push_structural_dependents(pnid, dirty);
            }
            self.push_complex_has_dependents(pnid, dirty);
            let mut ancestor = self.tree.parent(pnid);
            while let Some(a) = ancestor {
                if self.node_has_complex_has[a.index()] {
                    dirty.insert(a);
                }
                self.push_complex_has_dependents(a, dirty);
                ancestor = self.tree.parent(a);
            }
        }
        for (cnid, old_adj, old_pos, _) in surviving_before {
            let ci = cnid.index();
            let (cur_prev, cur_next) = self.tree.adjacent_siblings(cnid);
            let cur_adj = (
                cur_prev.and_then(|n| self.key_of(n)),
                cur_next.and_then(|n| self.key_of(n)),
            );
            let adj_changed = old_adj != cur_adj;
            let pos_changed = old_pos != self.tree.effective_sibling_position(cnid);
            if pos_changed {
                if self.node_has_sibling_pos[ci] {
                    dirty.insert(cnid);
                }
                self.push_sibling_pos_dependents(cnid, dirty);
            }
            if adj_changed {
                if self.node_has_adjacent_sib_bits[ci] || self.node_has_sibling_rel[ci] {
                    dirty.insert(cnid);
                }
                self.push_sibling_rel_dependents(cnid, dirty);
            }
            if self.node_has_general_sib_bits[ci]
                || (self.node_has_sibling_rel[ci] && self.node_has_structural[ci])
            {
                dirty.insert(cnid);
                self.push_sibling_rel_dependents(cnid, dirty);
            }
        }

        // 10. 同步幸存变更元素与受影响父元素的事实（例如父元素的 `:empty` / `has_text_content` / 属性变更）。
        let mut synced_keys: HashSet<PresentationKey> =
            HashSet::with_capacity(changed_elements.len() + modified_parents.len());
        for &el in changed_elements {
            if synced_keys.insert(el.key()) {
                need_relation_rebuild |= self.sync_element_facts_incremental(
                    el,
                    snapshot,
                    env,
                    paths,
                    cascade_env,
                    dirty,
                );
                if let Some(nid) = self.node_of_key(el.key()) {
                    dirty.insert(nid);
                }
            }
        }
        for &(pkey, pel) in modified_parents {
            if synced_keys.insert(pkey) {
                need_relation_rebuild |= self.sync_element_facts_incremental(
                    pel,
                    snapshot,
                    env,
                    paths,
                    cascade_env,
                    dirty,
                );
            }
        }

        if need_relation_rebuild {
            self.rebuild_relation_facts(snapshot, cascade_env);
        }
        self.sync_interaction_incremental(snapshot, env, paths, cascade_env, dirty);
        dirty.retain(|&nid| self.tree.node(nid).is_some());
        true
    }

    fn ensure_slot_capacity(
        &mut self,
        min_len: usize,
        placeholder_key: PresentationKey,
        placeholder_id: NodeId,
    ) {
        if self.node_to_key.len() < min_len {
            self.node_to_key.resize(min_len, placeholder_key);
            self.node_to_id.resize(min_len, placeholder_id);
            self.node_depth.resize(min_len, 0);
            self.node_self_states
                .resize(min_len, PseudoStateFlags::EMPTY);
            self.node_has_structural.resize(min_len, false);
            self.node_has_sibling_rel.resize(min_len, false);
            self.node_has_sibling_pos.resize(min_len, false);
            self.node_has_complex_has.resize(min_len, false);
            self.node_has_adjacent_sib_bits.resize(min_len, false);
            self.node_has_general_sib_bits.resize(min_len, false);
            self.node_has_container_queries.resize(min_len, false);
            self.node_effective_has_cq.resize(min_len, false);
            self.node_has_presence.resize(min_len, false);
            self.node_consulted.resize_with(min_len, Vec::new);
            self.node_own_desc_comps.resize_with(min_len, Vec::new);
            self.node_ancestor_comps.resize_with(min_len, Vec::new);
            self.node_own_desc_utils.resize_with(min_len, Vec::new);
            self.node_ancestor_utils.resize_with(min_len, Vec::new);
            self.node_own_pseudo_mask
                .resize(min_len, PseudoElementMask::NONE);
            self.node_pseudo_mask
                .resize(min_len, PseudoElementMask::NONE);
            self.viewport_index.ensure_capacity(min_len);
        }
    }

    fn collect_focus_set_for_topology(
        &self,
        snapshot: &PresentationSnapshot,
        paths: &InteractionPaths,
        inserted_elements: &[(PresentationKey, Option<PresentationKey>, &SnapshotElement)],
    ) -> HashSet<NodeId> {
        let Some(target) = snapshot.focus() else {
            return HashSet::new();
        };
        if paths.focused() == Some(target) {
            return paths.focus_path().iter().copied().collect();
        }
        if self.id_to_node.contains_key(&target) {
            return collect_focus_members_in_tree(
                snapshot,
                paths,
                &self.tree,
                &self.id_to_node,
                &self.node_to_id,
            )
            .into_iter()
            .collect();
        }
        // 焦点位于本次新插入节点内：沿插入表父指针回溯到树内祖先（O(depth) 零全树扫描）。
        let mut inserted_by_key: HashMap<PresentationKey, (Option<PresentationKey>, NodeId)> =
            HashMap::with_capacity(inserted_elements.len());
        let mut target_key: Option<PresentationKey> = None;
        for &(k, pk, el) in inserted_elements {
            inserted_by_key.insert(k, (pk, el.id()));
            if el.id() == target {
                target_key = Some(k);
            }
        }
        let mut set = HashSet::new();
        let mut cur_key = target_key;
        while let Some(k) = cur_key {
            if let Some(&(pk, id)) = inserted_by_key.get(&k) {
                set.insert(id);
                cur_key = pk;
            } else if let Some(&nid) = self.key_to_node.get(&k) {
                let mut cur_nid = Some(nid);
                while let Some(n) = cur_nid {
                    if let Some(&id) = self.node_to_id.get(n.index()) {
                        set.insert(id);
                    }
                    cur_nid = self.tree.parent(n);
                }
                break;
            } else {
                break;
            }
        }
        set
    }
}
