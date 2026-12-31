//! [`TreeRelationFacts`] 的 O(K) 拓扑增量同步辅助（增删子树与父节点子序变更）。

use std::collections::{BTreeSet, HashMap};

use super::super::facts::{Environment, NodeId, PseudoStateFlags, TreeNode};
use super::super::facts_index::{TreeIndex, preorder_indices};
use super::super::matcher::match_local_compound;
use super::super::relation::{CompoundId, RelationBitset, snapshot_active_compounds};
use super::{RelationDeps, SiblingCoord, SiblingSubscriberMap, TreeRelationFacts};

impl TreeRelationFacts {
    /// 为整棵冻结拓扑树构建一次 O(N) 关系位集索引；若树内无任何关系复合位则返回 `None`（零分配）。
    pub(crate) fn build(
        nodes: &[TreeNode],
        tree_index: &TreeIndex,
        node_deps: Vec<RelationDeps>,
        env: &Environment,
    ) -> Option<Self> {
        let len = nodes.len();
        debug_assert_eq!(len, node_deps.len());

        let mut active_compounds = RelationBitset::EMPTY;
        let mut tree_ancestor_deps = RelationBitset::EMPTY;
        let mut tree_child_deps = RelationBitset::EMPTY;
        let mut tree_descendant_deps = RelationBitset::EMPTY;
        for (i, deps) in node_deps.iter().enumerate() {
            if !nodes[i].alive {
                continue;
            }
            active_compounds.union_with(&deps.all_relation_compounds());
            tree_ancestor_deps.union_with(deps.ancestor_bits());
            tree_child_deps.union_with(deps.child_bits());
            tree_descendant_deps.union_with(deps.descendant_bits());
        }
        if active_compounds.is_empty() {
            return None;
        }

        let active_entries = snapshot_active_compounds(&active_compounds);
        let preorder = preorder_indices(nodes);

        // 1. 计算每个有父作者节点的分段兄弟坐标（独立根节点 `parent == None` 不存在兄弟链，
        //    跳过合成 spacer 本身但仍为挂载在 spacer 下的非 spacer 子节点建立兄弟坐标，
        //    按 `sibling_segment` 隔离窗口化断档，与结构匹配器保持严格一致）。
        let mut sibling_coords = vec![None; len];
        for &i in &preorder {
            let node = &nodes[i];
            if node.children.is_empty() {
                continue;
            }
            let mut seg_ord: HashMap<u32, usize> = HashMap::new();
            for &child in &node.children {
                let ci = child.index();
                if let Some(cn) = nodes.get(ci)
                    && cn.alive
                    && !cn.synthetic_spacer
                {
                    let ord = seg_ord.entry(cn.sibling_segment).or_insert(0);
                    sibling_coords[ci] = Some(SiblingCoord {
                        parent: Some(NodeId::from_index(i)),
                        segment: cn.sibling_segment,
                        ordinal: *ord,
                    });
                    *ord += 1;
                }
            }
        }

        // 2. 登记父订阅表与分段兄弟订阅表。
        let mut segment_tracked_bits: HashMap<(Option<NodeId>, u32), RelationBitset> =
            HashMap::new();
        let mut parent_tracked_segments: HashMap<NodeId, Vec<u32>> = HashMap::new();
        let mut preceding_subscribers: SiblingSubscriberMap = HashMap::new();
        let mut following_subscribers: SiblingSubscriberMap = HashMap::new();
        let mut parent_subscribers: HashMap<(NodeId, CompoundId), Vec<NodeId>> = HashMap::new();

        for &i in &preorder {
            let deps = &node_deps[i];
            let id = NodeId::from_index(i);
            if !deps.parent_bits().is_empty()
                && let Some(parent) = nodes[i].parent
            {
                for bit in deps.parent_bits().iter_ones() {
                    parent_subscribers
                        .entry((parent, bit))
                        .or_default()
                        .push(id);
                }
            }
            if let Some(coord) = sibling_coords[i] {
                if deps.has_general_sibling_bits()
                    && let Some(p) = coord.parent
                {
                    let segs = parent_tracked_segments.entry(p).or_default();
                    if !segs.contains(&coord.segment) {
                        segs.push(coord.segment);
                    }
                }
                if !deps.preceding_bits().is_empty() {
                    let tracked = segment_tracked_bits
                        .entry((coord.parent, coord.segment))
                        .or_default();
                    tracked.union_with(deps.preceding_bits());
                    for bit in deps.preceding_bits().iter_ones() {
                        preceding_subscribers
                            .entry((coord.parent, coord.segment, bit))
                            .or_default()
                            .push((coord.ordinal, id));
                    }
                }
                if !deps.following_bits().is_empty() {
                    let tracked = segment_tracked_bits
                        .entry((coord.parent, coord.segment))
                        .or_default();
                    tracked.union_with(deps.following_bits());
                    for bit in deps.following_bits().iter_ones() {
                        following_subscribers
                            .entry((coord.parent, coord.segment, bit))
                            .or_default()
                            .push((coord.ordinal, id));
                    }
                }
            }
        }
        for list in preceding_subscribers.values_mut() {
            list.sort_unstable();
        }
        for list in following_subscribers.values_mut() {
            list.sort_unstable();
        }

        // 3. 按拓扑前序自顶向下计算 `own`、`ancestors` 与兄弟分段下标集合（严格父先于子）。
        let track_ancestors = !tree_ancestor_deps.is_empty();
        let mut own = vec![RelationBitset::EMPTY; len];
        let mut ancestors = if track_ancestors {
            vec![RelationBitset::EMPTY; len]
        } else {
            Vec::new()
        };
        let mut sibling_bit_indices: HashMap<(Option<NodeId>, u32, CompoundId), BTreeSet<usize>> =
            HashMap::new();

        for &i in &preorder {
            let node = &nodes[i];
            let id = NodeId::from_index(i);
            // 叶子 spacer 跳过求值；若外部调用方在 spacer 下挂接了子节点，仍计算 `own`
            // 使其子节点的 `Parent`/`Ancestor` 位集查询与结构匹配器严格一致。
            if !node.synthetic_spacer || !node.children.is_empty() {
                let class_idx = tree_index.class_index(id);
                let mut bits = RelationBitset::EMPTY;
                for (cid, entry) in &active_entries {
                    if match_local_compound(&entry.selector, &node.facts, class_idx, env) {
                        bits.insert(*cid);
                    }
                }
                if let Some(coord) = sibling_coords[i]
                    && let Some(tracked) = segment_tracked_bits.get(&(coord.parent, coord.segment))
                {
                    let matched = bits.bitand(tracked);
                    for bit in matched.iter_ones() {
                        sibling_bit_indices
                            .entry((coord.parent, coord.segment, bit))
                            .or_default()
                            .insert(coord.ordinal);
                    }
                }
                own[i] = bits;
            }
            if track_ancestors && let Some(parent) = node.parent {
                let mut ancestor = ancestors[parent.index()].clone();
                ancestor.union_with(&own[parent.index()]);
                ancestors[i] = ancestor;
            }
        }

        // 4. 按拓扑逆前序自底向上计算 `subtree_ancestor_deps` 与 `child_counts`/`descendant_counts`。
        let mut subtree_ancestor_deps = if track_ancestors {
            node_deps
                .iter()
                .enumerate()
                .map(|(i, d)| {
                    if nodes[i].alive {
                        d.ancestor_bits().clone()
                    } else {
                        RelationBitset::EMPTY
                    }
                })
                .collect()
        } else {
            Vec::new()
        };
        let mut child_counts = if !tree_child_deps.is_empty() {
            vec![Vec::new(); len]
        } else {
            Vec::new()
        };
        let mut descendant_counts = if !tree_descendant_deps.is_empty() {
            vec![Vec::new(); len]
        } else {
            Vec::new()
        };

        for &i in preorder.iter().rev() {
            let Some(parent) = nodes[i].parent else {
                continue;
            };
            let pi = parent.index();
            if track_ancestors {
                let child_sub = subtree_ancestor_deps[i].clone();
                subtree_ancestor_deps[pi].union_with(&child_sub);
            }
            if !tree_child_deps.is_empty() && !nodes[i].synthetic_spacer {
                let matched_child = own[i].bitand(&tree_child_deps);
                for bit in matched_child.iter_ones() {
                    add_count(&mut child_counts[pi], bit, 1);
                }
            }
            if !tree_descendant_deps.is_empty() && !nodes[i].synthetic_spacer {
                let matched_desc = own[i].bitand(&tree_descendant_deps);
                for bit in matched_desc.iter_ones() {
                    add_count(&mut descendant_counts[pi], bit, 1);
                }
                let child_desc: Vec<(CompoundId, u32)> = descendant_counts[i].clone();
                for (bit, cnt) in child_desc {
                    add_count(&mut descendant_counts[pi], bit, cnt);
                }
            }
        }

        Some(Self {
            active_entries,
            node_deps,
            own,
            ancestors,
            subtree_ancestor_deps,
            tree_child_deps,
            tree_descendant_deps,
            child_counts,
            descendant_counts,
            sibling_coords,
            segment_tracked_bits,
            sibling_bit_indices,
            preceding_subscribers,
            following_subscribers,
            parent_subscribers,
            parent_tracked_segments,
        })
    }

    /// 节点槽位释放前清理其对父/祖先计数、父订阅表与自身位集的贡献，并将受影响的 `:has()` 订阅者写入 `dirty_out`。
    pub(crate) fn remove_node(
        &mut self,
        id: NodeId,
        nodes: &[TreeNode],
        dirty_out: &mut BTreeSet<NodeId>,
    ) {
        let idx = id.index();
        if idx >= self.own.len() {
            return;
        }
        let Some(node) = nodes.get(idx) else {
            return;
        };
        if !self.tree_child_deps.is_empty()
            && !node.synthetic_spacer
            && let Some(parent) = node.parent
        {
            let pi = parent.index();
            if pi < self.child_counts.len() {
                let matched = self.own[idx].bitand(&self.tree_child_deps);
                for bit in matched.iter_ones() {
                    if adjust_count(&mut self.child_counts[pi], bit, false)
                        && self.node_deps[pi].child_bits().contains(bit)
                    {
                        dirty_out.insert(parent);
                    }
                }
            }
        }
        if !self.tree_descendant_deps.is_empty() && !node.synthetic_spacer {
            let matched = self.own[idx].bitand(&self.tree_descendant_deps);
            if !matched.is_empty() {
                let mut cursor = node.parent;
                while let Some(ancestor) = cursor {
                    let ai = ancestor.index();
                    if ai < self.descendant_counts.len() {
                        for bit in matched.iter_ones() {
                            if adjust_count(&mut self.descendant_counts[ai], bit, false)
                                && self.node_deps[ai].descendant_bits().contains(bit)
                            {
                                dirty_out.insert(ancestor);
                            }
                        }
                    }
                    if nodes.get(ai).is_none_or(|n| n.synthetic_spacer) {
                        break;
                    }
                    cursor = nodes[ai].parent;
                }
            }
        }
        if !self.node_deps[idx].parent_bits().is_empty()
            && let Some(parent) = node.parent
        {
            for bit in self.node_deps[idx].parent_bits().iter_ones() {
                if let Some(list) = self.parent_subscribers.get_mut(&(parent, bit)) {
                    list.retain(|&child| child != id);
                    if list.is_empty() {
                        self.parent_subscribers.remove(&(parent, bit));
                    }
                }
            }
        }
        self.own[idx] = RelationBitset::EMPTY;
        self.node_deps[idx] = RelationDeps::default();
        self.sibling_coords[idx] = None;
        if idx < self.ancestors.len() {
            self.ancestors[idx] = RelationBitset::EMPTY;
        }
        if idx < self.subtree_ancestor_deps.len() {
            self.subtree_ancestor_deps[idx] = RelationBitset::EMPTY;
        }
        if idx < self.child_counts.len() {
            self.child_counts[idx].clear();
        }
        if idx < self.descendant_counts.len() {
            self.descendant_counts[idx].clear();
        }
        // 清理已卸载父节点对应的全部兄弟分段追踪桶，避免跨复用周期泄漏。
        if let Some(old_segs) = self.parent_tracked_segments.remove(&id) {
            for seg in old_segs {
                if let Some(bits) = self.segment_tracked_bits.remove(&(Some(id), seg)) {
                    for bit in bits.iter_ones() {
                        let key = (Some(id), seg, bit);
                        self.sibling_bit_indices.remove(&key);
                        self.preceding_subscribers.remove(&key);
                        self.following_subscribers.remove(&key);
                    }
                }
            }
        }
    }

    /// 尝试在 O(K * depth + sum deg(p)) 内增量同步拓扑变更；
    /// 若引入了尚未在 `active_entries` / 轴掩码中追踪的新复合位则返回 `false` 让调用方整树重建一次。
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn try_sync_after_topology(
        &mut self,
        modified_parents: &[NodeId],
        inserted_preorder: &[NodeId],
        updated_deps: &[(NodeId, RelationDeps)],
        nodes: &[TreeNode],
        tree_index: &TreeIndex,
        env: &Environment,
        dirty_out: &mut BTreeSet<NodeId>,
    ) -> bool {
        // 1. 校验所有新增/更新依赖均已被当前 `active_entries` 与轴开关覆盖。
        let track_ancestors = !self.ancestors.is_empty();
        for (_, deps) in updated_deps {
            if !deps.ancestor_bits().is_empty() && !track_ancestors {
                return false;
            }
            if !deps.child_bits().is_empty() {
                for bit in deps.child_bits().iter_ones() {
                    if !self.tree_child_deps.contains(bit) {
                        return false;
                    }
                }
            }
            if !deps.descendant_bits().is_empty() {
                for bit in deps.descendant_bits().iter_ones() {
                    if !self.tree_descendant_deps.contains(bit) {
                        return false;
                    }
                }
            }
            let all = deps.all_relation_compounds();
            if !all.is_empty() {
                for bit in all.iter_ones() {
                    if !self.active_entries.iter().any(|(cid, _)| *cid == bit) {
                        return false;
                    }
                }
            }
        }

        // 2. 扩容并行数组以容纳新分配槽位。
        let len = nodes.len();
        if self.node_deps.len() < len {
            self.node_deps.resize(len, RelationDeps::default());
            self.own.resize(len, RelationBitset::EMPTY);
            self.sibling_coords.resize(len, None);
            if track_ancestors {
                self.ancestors.resize(len, RelationBitset::EMPTY);
                self.subtree_ancestor_deps
                    .resize(len, RelationBitset::EMPTY);
            }
            if !self.tree_child_deps.is_empty() {
                self.child_counts.resize_with(len, Vec::new);
            }
            if !self.tree_descendant_deps.is_empty() {
                self.descendant_counts.resize_with(len, Vec::new);
            }
        }

        // 3. 应用全部更新后的 `node_deps`（若已有存活节点变更了 `parent_bits` 或 `ancestor_bits`，同步登记）。
        for (nid, deps) in updated_deps {
            let i = nid.index();
            let old_parent_bits = self.node_deps[i].parent_bits().clone();
            if old_parent_bits != *deps.parent_bits()
                && let Some(parent) = nodes[i].parent
            {
                for bit in old_parent_bits.iter_ones() {
                    if !deps.parent_bits().contains(bit)
                        && let Some(list) = self.parent_subscribers.get_mut(&(parent, bit))
                    {
                        list.retain(|&c| c != *nid);
                        if list.is_empty() {
                            self.parent_subscribers.remove(&(parent, bit));
                        }
                    }
                }
                for bit in deps.parent_bits().iter_ones() {
                    if !old_parent_bits.contains(bit) {
                        let list = self.parent_subscribers.entry((parent, bit)).or_default();
                        if !list.contains(nid) {
                            list.push(*nid);
                        }
                    }
                }
            }
            if track_ancestors && !deps.ancestor_bits().is_empty() {
                let mut cur = Some(*nid);
                while let Some(an) = cur {
                    let ai = an.index();
                    self.subtree_ancestor_deps[ai].union_with(deps.ancestor_bits());
                    cur = nodes[ai].parent;
                }
            }
            self.node_deps[i] = deps.clone();
        }

        // 4. 按父先于子顺序初始化全部新插入节点的 `own`、`ancestors`、`child_counts` 与 `descendant_counts`。
        for &nid in inserted_preorder {
            let i = nid.index();
            let node = &nodes[i];
            if !node.alive {
                continue;
            }
            let mut bits = RelationBitset::EMPTY;
            if !node.synthetic_spacer || !node.children.is_empty() {
                let class_idx = tree_index.class_index(nid);
                for (cid, entry) in &self.active_entries {
                    if match_local_compound(&entry.selector, &node.facts, class_idx, env) {
                        bits.insert(*cid);
                    }
                }
            }
            self.own[i] = bits;
            if track_ancestors {
                let mut ancestor_bits = RelationBitset::EMPTY;
                if let Some(parent) = node.parent {
                    let pi = parent.index();
                    ancestor_bits = self.ancestors[pi].clone();
                    ancestor_bits.union_with(&self.own[pi]);
                }
                self.ancestors[i] = ancestor_bits;
            }
            if !self.tree_child_deps.is_empty()
                && !node.synthetic_spacer
                && let Some(parent) = node.parent
            {
                let pi = parent.index();
                let matched = self.own[i].bitand(&self.tree_child_deps);
                for bit in matched.iter_ones() {
                    if adjust_count(&mut self.child_counts[pi], bit, true)
                        && self.node_deps[pi].child_bits().contains(bit)
                    {
                        dirty_out.insert(parent);
                    }
                }
            }
            if !self.tree_descendant_deps.is_empty() && !node.synthetic_spacer {
                let matched = self.own[i].bitand(&self.tree_descendant_deps);
                if !matched.is_empty() {
                    let mut cursor = node.parent;
                    while let Some(ancestor) = cursor {
                        let ai = ancestor.index();
                        for bit in matched.iter_ones() {
                            if adjust_count(&mut self.descendant_counts[ai], bit, true)
                                && self.node_deps[ai].descendant_bits().contains(bit)
                            {
                                dirty_out.insert(ancestor);
                            }
                        }
                        if nodes[ai].synthetic_spacer {
                            break;
                        }
                        cursor = nodes[ai].parent;
                    }
                }
            }
        }

        // 5. 仅对发生子序列变更的父节点 O(deg(p)) 重建其兄弟分段坐标、追踪位与有序下标集。
        for &p in modified_parents {
            self.rebuild_parent_siblings(p, nodes, dirty_out);
        }
        true
    }

    fn rebuild_parent_siblings(
        &mut self,
        parent: NodeId,
        nodes: &[TreeNode],
        dirty_out: &mut BTreeSet<NodeId>,
    ) {
        let Some(pnode) = nodes.get(parent.index()) else {
            return;
        };
        if !pnode.alive {
            return;
        }
        // 清理该父节点旧的分段追踪桶（O(old_segments)）。
        if let Some(old_segs) = self.parent_tracked_segments.remove(&parent) {
            for seg in old_segs {
                if let Some(bits) = self.segment_tracked_bits.remove(&(Some(parent), seg)) {
                    for bit in bits.iter_ones() {
                        let key = (Some(parent), seg, bit);
                        self.sibling_bit_indices.remove(&key);
                        self.preceding_subscribers.remove(&key);
                        self.following_subscribers.remove(&key);
                    }
                }
            }
        }

        // 重算 `sibling_coords` 与每段订阅表。
        let mut seg_ord: HashMap<u32, usize> = HashMap::new();
        let mut new_segs: Vec<u32> = Vec::new();
        for &child in &pnode.children {
            let ci = child.index();
            let Some(cn) = nodes.get(ci) else {
                continue;
            };
            if !cn.alive || cn.synthetic_spacer {
                self.sibling_coords[ci] = None;
                continue;
            }
            let ord = seg_ord.entry(cn.sibling_segment).or_insert(0);
            let coord = SiblingCoord {
                parent: Some(parent),
                segment: cn.sibling_segment,
                ordinal: *ord,
            };
            self.sibling_coords[ci] = Some(coord);
            *ord += 1;

            let deps = &self.node_deps[ci];
            if deps.has_general_sibling_bits() {
                dirty_out.insert(child);
                if !new_segs.contains(&coord.segment) {
                    new_segs.push(coord.segment);
                }
                let tracked = self
                    .segment_tracked_bits
                    .entry((coord.parent, coord.segment))
                    .or_default();
                if !deps.preceding_bits().is_empty() {
                    tracked.union_with(deps.preceding_bits());
                    for bit in deps.preceding_bits().iter_ones() {
                        self.preceding_subscribers
                            .entry((coord.parent, coord.segment, bit))
                            .or_default()
                            .push((coord.ordinal, child));
                    }
                }
                if !deps.following_bits().is_empty() {
                    tracked.union_with(deps.following_bits());
                    for bit in deps.following_bits().iter_ones() {
                        self.following_subscribers
                            .entry((coord.parent, coord.segment, bit))
                            .or_default()
                            .push((coord.ordinal, child));
                    }
                }
            }
        }
        if !new_segs.is_empty() {
            for &child in &pnode.children {
                let ci = child.index();
                if let Some(coord) = self.sibling_coords[ci]
                    && let Some(tracked) = self
                        .segment_tracked_bits
                        .get(&(coord.parent, coord.segment))
                {
                    let matched = self.own[ci].bitand(tracked);
                    for bit in matched.iter_ones() {
                        self.sibling_bit_indices
                            .entry((coord.parent, coord.segment, bit))
                            .or_default()
                            .insert(coord.ordinal);
                    }
                }
            }
            self.parent_tracked_segments.insert(parent, new_segs);
        }
    }
}

/// 迭代保守判定复合选择器静态事实是否可能命中节点（零调用栈递归，覆盖深层 `FULL_CASCADE` 脱糖 `:is`/`:where`）。
pub(super) fn compound_static_may_match(
    root: &zenui_css_value_parse::selector::CompoundSelector,
    node: &super::super::facts::NodeFacts,
    class_index: Option<&super::super::facts_index::ClassIndex>,
) -> bool {
    use zenui_css_value_parse::selector::{CompoundSelector, PseudoClass, SimpleSelector};
    enum Frame<'a> {
        And(&'a CompoundSelector, usize),
        Or(
            &'a [zenui_css_value_parse::selector::ComplexSelector],
            usize,
        ),
    }

    let check_non_recursive = |comp: &CompoundSelector| -> Option<usize> {
        if !super::super::matcher_attr::element_matches_tag(comp.element.as_ref(), &node.tag) {
            return None;
        }
        Some(0)
    };
    let Some(_) = check_non_recursive(root) else {
        return false;
    };
    let mut stack: Vec<Frame<'_>> = vec![Frame::And(root, 0)];
    let mut last_result = true;

    while let Some(top) = stack.last_mut() {
        match top {
            Frame::And(comp, idx) => {
                if !last_result {
                    stack.pop();
                    continue;
                }
                let mut pushed_or = false;
                let mut failed = false;
                while *idx < comp.simples.len() {
                    let simple = &comp.simples[*idx];
                    *idx += 1;
                    match simple {
                        SimpleSelector::Nesting => {
                            failed = true;
                            break;
                        }
                        SimpleSelector::Class(c) => {
                            if !super::super::facts_index::has_class_for_node(node, class_index, c)
                            {
                                failed = true;
                                break;
                            }
                        }
                        SimpleSelector::Id(id) => {
                            if node.effective_id() != Some(id.as_str()) {
                                failed = true;
                                break;
                            }
                        }
                        SimpleSelector::Attribute(attr) => {
                            if super::is_runtime_injected_attr(&attr.name) {
                                continue;
                            }
                            if !super::super::matcher_attr::attr_matches_node(attr, node) {
                                failed = true;
                                break;
                            }
                        }
                        SimpleSelector::PseudoClass(
                            PseudoClass::Is(list) | PseudoClass::Where(list),
                        ) => {
                            if list.is_empty() {
                                failed = true;
                                break;
                            }
                            stack.push(Frame::Or(list.as_slice(), 0));
                            last_result = false;
                            pushed_or = true;
                            break;
                        }
                        SimpleSelector::PseudoClass(_) => {}
                    }
                }
                if !pushed_or {
                    last_result = !failed;
                    stack.pop();
                }
            }
            Frame::Or(list, idx) => {
                if last_result {
                    stack.pop();
                    continue;
                }
                let mut pushed_and = false;
                while *idx < list.len() {
                    let subj = list[*idx].subject();
                    *idx += 1;
                    if check_non_recursive(subj).is_some() {
                        stack.push(Frame::And(subj, 0));
                        last_result = true;
                        pushed_and = true;
                        break;
                    }
                }
                if !pushed_and {
                    last_result = false;
                    stack.pop();
                }
            }
        }
    }
    last_result
}

impl TreeRelationFacts {
    /// 节点事实更新后增量同步位集并将受影响的关系依赖节点写入 `dirty_out`。
    ///
    /// - `changed_states` 非空且 `full_facts_changed == false` 时，仅重评估 `state_deps` 与
    ///   `changed_states` 有交集的激活复合选择器；
    /// - 全部八条轴均按订阅掩码剪枝，不触发全树扫描。
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn update_node(
        &mut self,
        node_id: NodeId,
        changed_states: PseudoStateFlags,
        full_facts_changed: bool,
        nodes: &[TreeNode],
        tree_index: &TreeIndex,
        env: &Environment,
        dirty_out: &mut BTreeSet<NodeId>,
    ) {
        let idx = node_id.index();
        let Some(node) = nodes.get(idx) else {
            return;
        };
        if node.synthetic_spacer && node.children.is_empty() {
            return;
        }
        let class_idx = tree_index.class_index(node_id);
        let old_own = self.own[idx].clone();
        let mut new_own = old_own.clone();
        for (cid, entry) in &self.active_entries {
            if !full_facts_changed && (entry.state_deps.bits() & changed_states.bits()) == 0 {
                continue;
            }
            if match_local_compound(&entry.selector, &node.facts, class_idx, env) {
                new_own.insert(*cid);
            } else {
                new_own.remove(*cid);
            }
        }
        let delta = old_own.xor(&new_own);
        if delta.is_empty() {
            return;
        }
        self.own[idx] = new_own;

        // 1. 直接父节点订阅者（`A > B` / `*:`）。
        for bit in delta.iter_ones() {
            if let Some(subs) = self.parent_subscribers.get(&(node_id, bit)) {
                for &child in subs {
                    dirty_out.insert(child);
                }
            }
        }

        // 2. 后代祖先位传播（`A B` / `group-*` / `**:` / `in-*`），按 `subtree_ancestor_deps` O(1) 剪枝。
        if !self.ancestors.is_empty() {
            let mut prop_delta = RelationBitset::EMPTY;
            for bit in delta.iter_ones() {
                if !self.ancestors[idx].contains(bit) {
                    prop_delta.insert(bit);
                }
            }
            if !prop_delta.is_empty() {
                let mut stack: Vec<(NodeId, RelationBitset)> = Vec::new();
                for &child in &node.children {
                    let child_d = prop_delta.bitand(&self.subtree_ancestor_deps[child.index()]);
                    if !child_d.is_empty() {
                        stack.push((child, child_d));
                    }
                }
                while let Some((cur, d)) = stack.pop() {
                    let ci = cur.index();
                    for bit in d.iter_ones() {
                        if self.ancestors[ci].contains(bit) {
                            self.ancestors[ci].remove(bit);
                        } else {
                            self.ancestors[ci].insert(bit);
                        }
                    }
                    if self.node_deps[ci].ancestor_bits().intersects(&d) {
                        dirty_out.insert(cur);
                    }
                    let mut next_d = RelationBitset::EMPTY;
                    for bit in d.iter_ones() {
                        if !self.own[ci].contains(bit) {
                            next_d.insert(bit);
                        }
                    }
                    if !next_d.is_empty() {
                        for &grandchild in &nodes[ci].children {
                            let gc_d =
                                next_d.bitand(&self.subtree_ancestor_deps[grandchild.index()]);
                            if !gc_d.is_empty() {
                                stack.push((grandchild, gc_d));
                            }
                        }
                    }
                }
            }
        }

        // 3. 直接子节点计数（`:has(> C)`，O(1)）。
        if !self.tree_child_deps.is_empty()
            && !node.synthetic_spacer
            && let Some(parent) = node.parent
        {
            let pi = parent.index();
            let relevant = delta.bitand(&self.tree_child_deps);
            for bit in relevant.iter_ones() {
                let added = self.own[idx].contains(bit);
                let flipped = adjust_count(&mut self.child_counts[pi], bit, added);
                if flipped && self.node_deps[pi].child_bits().contains(bit) {
                    dirty_out.insert(parent);
                }
            }
        }

        // 4. 后代计数（`:has(C)`，沿父链 O(depth)；合成 spacer 阻断子树继续向上透传，与匹配器一致）。
        if !self.tree_descendant_deps.is_empty() && !node.synthetic_spacer {
            let relevant = delta.bitand(&self.tree_descendant_deps);
            if !relevant.is_empty() {
                let mut cursor = node.parent;
                while let Some(ancestor) = cursor {
                    let ai = ancestor.index();
                    for bit in relevant.iter_ones() {
                        let added = self.own[idx].contains(bit);
                        let flipped = adjust_count(&mut self.descendant_counts[ai], bit, added);
                        if flipped && self.node_deps[ai].descendant_bits().contains(bit) {
                            dirty_out.insert(ancestor);
                        }
                    }
                    if nodes[ai].synthetic_spacer {
                        break;
                    }
                    cursor = nodes[ai].parent;
                }
            }
        }

        // 5. 相邻兄弟（`+` 与 `:has(+ C)`，O(1)）。
        if let Some(next_sib) = node.next_sibling
            && self.node_deps[next_sib.index()]
                .prev_sibling_bits()
                .intersects(&delta)
        {
            dirty_out.insert(next_sib);
        }
        if let Some(prev_sib) = node.prev_sibling
            && self.node_deps[prev_sib.index()]
                .next_sibling_bits()
                .intersects(&delta)
        {
            dirty_out.insert(prev_sib);
        }

        // 6. 通用兄弟（`~`/`peer-*` 与 `:has(~ C)`，分段有序下标 O(log m)）。
        if let Some(coord) = self.sibling_coords[idx]
            && let Some(tracked) = self
                .segment_tracked_bits
                .get(&(coord.parent, coord.segment))
        {
            let relevant = delta.bitand(tracked);
            for bit in relevant.iter_ones() {
                let key = (coord.parent, coord.segment, bit);
                let set = self.sibling_bit_indices.entry(key).or_default();
                let old_min = set.first().copied();
                let old_max = set.last().copied();
                if self.own[idx].contains(bit) {
                    set.insert(coord.ordinal);
                } else {
                    set.remove(&coord.ordinal);
                }
                let new_min = set.first().copied();
                let new_max = set.last().copied();

                if old_min != new_min
                    && let Some(subs) = self.preceding_subscribers.get(&key)
                {
                    let a = old_min.unwrap_or(usize::MAX);
                    let b = new_min.unwrap_or(usize::MAX);
                    let lo = a.min(b);
                    let hi = a.max(b);
                    let start = subs.partition_point(|&(ord, _)| ord <= lo);
                    for &(ord, sub_id) in &subs[start..] {
                        if ord > hi {
                            break;
                        }
                        dirty_out.insert(sub_id);
                    }
                }
                if old_max != new_max
                    && let Some(subs) = self.following_subscribers.get(&key)
                {
                    let a = old_max.unwrap_or(0);
                    let b = new_max.unwrap_or(0);
                    let lo = a.min(b);
                    let hi = a.max(b);
                    let start = subs.partition_point(|&(ord, _)| ord < lo);
                    for &(ord, sub_id) in &subs[start..] {
                        if ord >= hi {
                            break;
                        }
                        dirty_out.insert(sub_id);
                    }
                }
            }
        }
    }
}

fn add_count(map: &mut Vec<(CompoundId, u32)>, bit: CompoundId, delta: u32) {
    if delta == 0 {
        return;
    }
    match map.binary_search_by_key(&bit, |&(k, _)| k) {
        Ok(idx) => map[idx].1 = map[idx].1.saturating_add(delta),
        Err(idx) => map.insert(idx, (bit, delta)),
    }
}

pub(super) fn adjust_count(map: &mut Vec<(CompoundId, u32)>, bit: CompoundId, added: bool) -> bool {
    match map.binary_search_by_key(&bit, |&(k, _)| k) {
        Ok(idx) => {
            if added {
                map[idx].1 = map[idx].1.saturating_add(1);
                false
            } else {
                map[idx].1 = map[idx].1.saturating_sub(1);
                if map[idx].1 == 0 {
                    map.remove(idx);
                    true
                } else {
                    false
                }
            }
        }
        Err(idx) => {
            if added {
                map.insert(idx, (bit, 1));
                true
            } else {
                false
            }
        }
    }
}
