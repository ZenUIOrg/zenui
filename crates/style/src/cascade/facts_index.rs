//! [`ElementTree`](super::facts::ElementTree) 的惰性 O(N) 关系与容器元数据索引。
//!
//! 由于 `ElementTree::add_node` 严格保证父节点下标小于子节点下标（拓扑自顶向下顺序），
//! 冻结树上的单次前向迭代即可在 O(N) 时间内建立全部兄弟类型序号、`:scope`/`:lang()`/`:dir()`
//! 继承结果以及最近 inline/block/具名容器链，将全树 resolve 期间的全部祖先与兄弟扫描降为 O(1)。

use std::collections::{BTreeSet, HashMap};

use super::deps::{RelationDeps, TreeRelationFacts};
use super::facts::{
    ContainerTypeFact, ElementTree, ElementTreeError, Environment, LogicalSiblingPosition,
    NodeFacts, NodeId, PseudoStateFlags, TreeNode, next_tree_instance_id,
};
use super::types::CascadeDirection;

/// 节点 class 数量达到该阈值时建立排序下标/字节区间索引，将高频 `.class` 匹配从 O(K) 降至 O(log K)。
pub(crate) const CLASS_INDEX_THRESHOLD: usize = 16;

/// 零字符串复制的排序 class 索引：分别覆盖 `NodeFacts.classes` 与显式 `attrs["class"]` 两种事实源。
#[derive(Debug)]
pub(crate) enum ClassIndex {
    /// 指向 `NodeFacts.classes` 的按字典序排列下标。
    VecIndices(Vec<usize>),
    /// 指向 `NodeFacts.attrs["class"]` 的按字典序排列 ASCII 空白分词字节区间。
    AttrSpans(Vec<(usize, usize)>),
}

fn collect_attr_class_spans(raw: &str) -> Vec<(usize, usize)> {
    let bytes = raw.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if start < i {
            spans.push((start, i));
        }
    }
    spans
}

/// 为大 class 集合构建零字符串复制的排序索引（显式 `attrs["class"]` 优先于 `NodeFacts.classes`）。
pub(crate) fn build_class_index_for_node(node: &NodeFacts) -> Option<ClassIndex> {
    if let Some(raw) = node.attrs.get("class") {
        let mut spans = collect_attr_class_spans(raw);
        if spans.len() < CLASS_INDEX_THRESHOLD {
            return None;
        }
        spans.sort_unstable_by(|&(s1, e1), &(s2, e2)| raw[s1..e1].cmp(&raw[s2..e2]));
        return Some(ClassIndex::AttrSpans(spans));
    }
    if node.classes.len() < CLASS_INDEX_THRESHOLD {
        return None;
    }
    let mut indices: Vec<usize> = (0..node.classes.len()).collect();
    indices.sort_unstable_by(|&a, &b| node.classes[a].as_str().cmp(node.classes[b].as_str()));
    Some(ClassIndex::VecIndices(indices))
}

/// 借助可选排序索引检查 `node` 的有效 class 集合是否包含 `target`。
pub(crate) fn has_class_for_node(
    node: &NodeFacts,
    index: Option<&ClassIndex>,
    target: &str,
) -> bool {
    if target.is_empty() {
        return false;
    }
    match index {
        Some(ClassIndex::AttrSpans(spans)) => node.attrs.get("class").is_some_and(|raw| {
            spans
                .binary_search_by(|&(s, e)| raw[s..e].cmp(target))
                .is_ok()
        }),
        Some(ClassIndex::VecIndices(sorted)) => sorted
            .binary_search_by(|&idx| node.classes[idx].as_str().cmp(target))
            .is_ok(),
        None => node.has_class(target),
    }
}

/// 单棵 [`ElementTree`](super::facts::ElementTree) 的只读 O(1) 关系索引快照。
#[derive(Debug)]
pub(crate) struct TreeIndex {
    /// 每个作者节点在同父非合成 spacer 兄弟中的 `(1-based 位置, 总数)`。
    author_child_pos: Vec<(usize, usize)>,
    /// 每个节点在同父同 ASCII 小写标签兄弟中的 `(1-based 位置, 总数)`（自动跳过合成 spacer）。
    type_pos: Vec<(usize, usize)>,
    /// 节点自身或任一祖先是否带有 `PseudoStateFlags::SCOPE`。
    has_scope_chain: Vec<bool>,
    /// 节点自身或最近祖先声明非空 HTML `lang` 的节点 ID（显式 `lang=""` 重置为 `None`；无命名空间 HTML `xml:lang` 不参与 `:lang()`）。
    resolved_lang_node: Vec<Option<NodeId>>,
    /// 节点自身或最近祖先声明的 `NodeFacts.direction` / `dir` 方向提示。
    resolved_dir: Vec<Option<CascadeDirection>>,
    /// 节点按 HTML `contenteditable` 继承语义解析出的可编辑状态（`""`/`"true"`/`"plaintext-only"` 启用，`"false"` 阻断继承，非法值继续继承）。
    resolved_contenteditable: Vec<bool>,
    /// 节点是否处于已禁用 `<fieldset disabled>` 后代中且不在其首个直接 `<legend>` 子节点内。
    disabled_by_fieldset: Vec<bool>,
    /// 最近严格祖先中的 inline-size / size 容器节点。
    nearest_inline_container: Vec<Option<NodeId>>,
    /// 最近严格祖先中的 size 容器节点（支持 block 轴容器查询）。
    nearest_block_container: Vec<Option<NodeId>>,
    /// 最近严格祖先中的任意非 `Normal` 容器节点。
    nearest_any_container: Vec<Option<NodeId>>,
    /// 最近严格祖先中带非空 `container_names` 的非 `Normal` 容器节点（用于跳过所有非具名或仅样式祖先）。
    nearest_named_container: Vec<Option<NodeId>>,
    /// 最近严格祖先中带非空 `container_names` 的任意容器节点（含 `Normal`，用于纯具名 `@container foo` 查询）。
    nearest_named_any_container: Vec<Option<NodeId>>,
    /// 每个大 class 列表节点的排序索引（低于阈值保持 `None`）。
    class_indices: Vec<Option<ClassIndex>>,
}

fn single_node_dir(facts: &NodeFacts) -> Option<CascadeDirection> {
    if let Some(dir) = facts.direction {
        return Some(dir);
    }
    let attr_dir = facts.raw_attr("dir")?;
    if attr_dir.eq_ignore_ascii_case("rtl") {
        Some(CascadeDirection::Rtl)
    } else if attr_dir.eq_ignore_ascii_case("ltr") {
        Some(CascadeDirection::Ltr)
    } else {
        None
    }
}

fn single_node_lang_attr(facts: &NodeFacts) -> Option<&str> {
    facts.raw_attr("lang")
}

/// 解析单节点 `contenteditable` 属性的显式覆盖值：`None` 表示缺失或非法值（需向祖先继承）。
pub(crate) fn single_node_contenteditable(facts: &NodeFacts) -> Option<bool> {
    let raw = facts.raw_attr("contenteditable")?;
    if raw.is_empty()
        || raw.eq_ignore_ascii_case("true")
        || raw.eq_ignore_ascii_case("plaintext-only")
    {
        Some(true)
    } else if raw.eq_ignore_ascii_case("false") {
        Some(false)
    } else {
        None
    }
}

fn is_disabled_fieldset(facts: &NodeFacts) -> bool {
    facts.tag.eq_ignore_ascii_case("fieldset")
        && (facts.raw_attr("disabled").is_some()
            || facts.states.contains(PseudoStateFlags::DISABLED))
}

/// 按所有存活根节点构造 DFS 拓扑前序索引列表（严格保证父节点先于子节点，兼容槽位复用）。
pub(crate) fn preorder_indices(nodes: &[TreeNode]) -> Vec<usize> {
    let mut order = Vec::with_capacity(nodes.len());
    let mut stack: Vec<usize> = Vec::new();
    for i in (0..nodes.len()).rev() {
        if nodes[i].alive && nodes[i].parent.is_none() {
            stack.push(i);
        }
    }
    while let Some(idx) = stack.pop() {
        order.push(idx);
        for &child in nodes[idx].children.iter().rev() {
            let ci = child.index();
            if ci < nodes.len() && nodes[ci].alive {
                stack.push(ci);
            }
        }
    }
    order
}

impl TreeIndex {
    /// 以单次 O(N) 拓扑前序迭代为完整 `nodes` 切片构建索引。
    pub(crate) fn build(nodes: &[TreeNode]) -> Self {
        let len = nodes.len();
        let mut author_child_pos = vec![(1usize, 1usize); len];
        let mut type_pos = vec![(1usize, 1usize); len];
        let mut has_scope_chain = vec![false; len];
        let mut resolved_lang_node = vec![None; len];
        let mut resolved_dir = vec![None; len];
        let mut resolved_contenteditable = vec![false; len];
        let mut disabled_by_fieldset = vec![false; len];
        let mut first_legend_child: Vec<Option<NodeId>> = vec![None; len];
        let mut nearest_inline_container = vec![None; len];
        let mut nearest_block_container = vec![None; len];
        let mut nearest_any_container = vec![None; len];
        let mut nearest_named_container = vec![None; len];
        let mut nearest_named_any_container = vec![None; len];
        let mut class_indices: Vec<Option<ClassIndex>> = Vec::with_capacity(len);
        class_indices.resize_with(len, || None);

        let mut tag_counts: HashMap<String, usize> = HashMap::new();
        let mut tag_seen: HashMap<String, usize> = HashMap::new();
        let preorder = preorder_indices(nodes);

        for &i in &preorder {
            let node = &nodes[i];
            let parent_idx = node.parent.map(NodeId::index);
            class_indices[i] = build_class_index_for_node(&node.facts);

            let own_scope = node.facts.states.contains(PseudoStateFlags::SCOPE);
            has_scope_chain[i] = own_scope || parent_idx.is_some_and(|p| has_scope_chain[p]);

            resolved_lang_node[i] = if let Some(val) = single_node_lang_attr(&node.facts) {
                (!val.is_empty()).then_some(NodeId::from_index(i))
            } else {
                parent_idx.and_then(|p| resolved_lang_node[p])
            };

            resolved_dir[i] =
                single_node_dir(&node.facts).or_else(|| parent_idx.and_then(|p| resolved_dir[p]));

            resolved_contenteditable[i] = match single_node_contenteditable(&node.facts) {
                Some(v) => v,
                None => parent_idx.is_some_and(|p| resolved_contenteditable[p]),
            };

            if is_disabled_fieldset(&node.facts) {
                first_legend_child[i] = node.children.iter().copied().find(|&child| {
                    nodes
                        .get(child.index())
                        .is_some_and(|cn| cn.alive && cn.facts.tag.eq_ignore_ascii_case("legend"))
                });
            }

            if let Some(p) = parent_idx {
                let p_id = NodeId::from_index(p);
                let pf = &nodes[p].facts;
                disabled_by_fieldset[i] = disabled_by_fieldset[p]
                    || (is_disabled_fieldset(pf)
                        && first_legend_child[p] != Some(NodeId::from_index(i)));
                let p_ct = pf.container_type;
                nearest_inline_container[i] = if matches!(
                    p_ct,
                    ContainerTypeFact::InlineSize | ContainerTypeFact::Size
                ) {
                    Some(p_id)
                } else {
                    nearest_inline_container[p]
                };
                nearest_block_container[i] = if p_ct == ContainerTypeFact::Size {
                    Some(p_id)
                } else {
                    nearest_block_container[p]
                };
                nearest_any_container[i] = if p_ct != ContainerTypeFact::Normal {
                    Some(p_id)
                } else {
                    nearest_any_container[p]
                };
                nearest_named_container[i] =
                    if p_ct != ContainerTypeFact::Normal && !pf.container_names.is_empty() {
                        Some(p_id)
                    } else {
                        nearest_named_container[p]
                    };
                nearest_named_any_container[i] = if !pf.container_names.is_empty() {
                    Some(p_id)
                } else {
                    nearest_named_any_container[p]
                };
            }

            // 为每个父节点的直接子集一次性计算作者兄弟序号与同标签兄弟的 `(1-based idx, total)`（跳过合成 spacer）。
            Self::recompute_children_positions(
                &node.children,
                nodes,
                &mut author_child_pos,
                &mut type_pos,
                &mut tag_counts,
                &mut tag_seen,
            );
        }

        Self {
            author_child_pos,
            type_pos,
            has_scope_chain,
            resolved_lang_node,
            resolved_dir,
            resolved_contenteditable,
            disabled_by_fieldset,
            nearest_inline_container,
            nearest_block_container,
            nearest_any_container,
            nearest_named_container,
            nearest_named_any_container,
            class_indices,
        }
    }

    fn recompute_children_positions(
        children: &[NodeId],
        nodes: &[TreeNode],
        author_child_pos: &mut [(usize, usize)],
        type_pos: &mut [(usize, usize)],
        tag_counts: &mut HashMap<String, usize>,
        tag_seen: &mut HashMap<String, usize>,
    ) {
        if children.is_empty() {
            return;
        }
        let len = nodes.len();
        if children.len() == 1 {
            let only = children[0].index();
            if only < len && nodes[only].alive && !nodes[only].synthetic_spacer {
                author_child_pos[only] = (1, 1);
                type_pos[only] = (1, 1);
            }
            return;
        }
        tag_counts.clear();
        tag_seen.clear();
        let mut author_total = 0usize;
        for &child in children {
            if let Some(cn) = nodes.get(child.index())
                && cn.alive
                && !cn.synthetic_spacer
            {
                author_total += 1;
                let key = cn.facts.tag.to_ascii_lowercase();
                *tag_counts.entry(key).or_insert(0) += 1;
            }
        }
        let mut author_seen = 0usize;
        for &child in children {
            if let Some(cn) = nodes.get(child.index())
                && cn.alive
                && !cn.synthetic_spacer
            {
                author_seen += 1;
                author_child_pos[child.index()] = (author_seen, author_total);
                let key = cn.facts.tag.to_ascii_lowercase();
                let total = tag_counts.get(&key).copied().unwrap_or(1);
                let entry = tag_seen.entry(key).or_insert(0);
                *entry += 1;
                type_pos[child.index()] = (*entry, total);
            }
        }
    }

    /// 尝试按拓扑增量更新 `TreeIndex`（仅触及新增节点与子序变更的父节点）；遇到 `<fieldset disabled>` 返回 `false` 整表重建。
    pub(crate) fn try_update_after_topology(
        &mut self,
        modified_parents: &[NodeId],
        inserted_preorder: &[NodeId],
        removed_slots: &[NodeId],
        nodes: &[TreeNode],
    ) -> bool {
        let len = nodes.len();
        if self.author_child_pos.len() < len {
            self.author_child_pos.resize(len, (1, 1));
            self.type_pos.resize(len, (1, 1));
            self.has_scope_chain.resize(len, false);
            self.resolved_lang_node.resize(len, None);
            self.resolved_dir.resize(len, None);
            self.resolved_contenteditable.resize(len, false);
            self.disabled_by_fieldset.resize(len, false);
            self.nearest_inline_container.resize(len, None);
            self.nearest_block_container.resize(len, None);
            self.nearest_any_container.resize(len, None);
            self.nearest_named_container.resize(len, None);
            self.nearest_named_any_container.resize(len, None);
            self.class_indices.resize_with(len, || None);
        }
        for &dead in removed_slots {
            let idx = dead.index();
            if idx < self.class_indices.len() {
                self.class_indices[idx] = None;
            }
        }
        for &p in modified_parents {
            let pi = p.index();
            if pi < len && is_disabled_fieldset(&nodes[pi].facts) {
                return false;
            }
        }
        for &nid in inserted_preorder {
            let i = nid.index();
            let node = &nodes[i];
            if !node.alive {
                continue;
            }
            if is_disabled_fieldset(&node.facts) {
                return false;
            }
            // 先重置位置槽为 `(1, 1)`，与全量 `TreeIndex::build` 保持一致；
            // `recompute_children_positions` 会跳过合成 spacer，若不重置将残留前任槽位的位置缓存。
            self.author_child_pos[i] = (1, 1);
            self.type_pos[i] = (1, 1);
            let parent_idx = node.parent.map(NodeId::index);
            self.class_indices[i] = build_class_index_for_node(&node.facts);
            let own_scope = node.facts.states.contains(PseudoStateFlags::SCOPE);
            self.has_scope_chain[i] =
                own_scope || parent_idx.is_some_and(|p| self.has_scope_chain[p]);
            self.resolved_lang_node[i] = if let Some(val) = single_node_lang_attr(&node.facts) {
                (!val.is_empty()).then_some(nid)
            } else {
                parent_idx.and_then(|p| self.resolved_lang_node[p])
            };
            self.resolved_dir[i] = single_node_dir(&node.facts)
                .or_else(|| parent_idx.and_then(|p| self.resolved_dir[p]));
            self.resolved_contenteditable[i] = match single_node_contenteditable(&node.facts) {
                Some(v) => v,
                None => parent_idx.is_some_and(|p| self.resolved_contenteditable[p]),
            };
            if let Some(p) = parent_idx {
                let p_id = NodeId::from_index(p);
                let pf = &nodes[p].facts;
                self.disabled_by_fieldset[i] = self.disabled_by_fieldset[p];
                let p_ct = pf.container_type;
                self.nearest_inline_container[i] = if matches!(
                    p_ct,
                    ContainerTypeFact::InlineSize | ContainerTypeFact::Size
                ) {
                    Some(p_id)
                } else {
                    self.nearest_inline_container[p]
                };
                self.nearest_block_container[i] = if p_ct == ContainerTypeFact::Size {
                    Some(p_id)
                } else {
                    self.nearest_block_container[p]
                };
                self.nearest_any_container[i] = if p_ct != ContainerTypeFact::Normal {
                    Some(p_id)
                } else {
                    self.nearest_any_container[p]
                };
                self.nearest_named_container[i] =
                    if p_ct != ContainerTypeFact::Normal && !pf.container_names.is_empty() {
                        Some(p_id)
                    } else {
                        self.nearest_named_container[p]
                    };
                self.nearest_named_any_container[i] = if !pf.container_names.is_empty() {
                    Some(p_id)
                } else {
                    self.nearest_named_any_container[p]
                };
            } else {
                self.disabled_by_fieldset[i] = false;
                self.nearest_inline_container[i] = None;
                self.nearest_block_container[i] = None;
                self.nearest_any_container[i] = None;
                self.nearest_named_container[i] = None;
                self.nearest_named_any_container[i] = None;
            }
        }
        let mut tag_counts: HashMap<String, usize> = HashMap::new();
        let mut tag_seen: HashMap<String, usize> = HashMap::new();
        for &p in modified_parents {
            let pi = p.index();
            if pi < len && nodes[pi].alive {
                Self::recompute_children_positions(
                    &nodes[pi].children,
                    nodes,
                    &mut self.author_child_pos,
                    &mut self.type_pos,
                    &mut tag_counts,
                    &mut tag_seen,
                );
            }
        }
        true
    }

    pub(crate) fn clear_slot(&mut self, idx: usize) {
        if idx < self.class_indices.len() {
            self.class_indices[idx] = None;
        }
    }

    pub(crate) fn class_index(&self, id: NodeId) -> Option<&ClassIndex> {
        self.class_indices.get(id.index()).and_then(Option::as_ref)
    }

    pub(crate) fn has_class(&self, id: NodeId, node: &NodeFacts, target: &str) -> bool {
        let idx = self.class_index(id);
        has_class_for_node(node, idx, target)
    }

    pub(crate) fn author_child_position(&self, id: NodeId) -> Option<(usize, usize)> {
        self.author_child_pos.get(id.index()).copied()
    }

    pub(crate) fn type_position(&self, id: NodeId) -> Option<(usize, usize)> {
        self.type_pos.get(id.index()).copied()
    }

    pub(crate) fn has_scope_chain(&self, id: NodeId) -> bool {
        self.has_scope_chain
            .get(id.index())
            .copied()
            .unwrap_or(false)
    }

    pub(crate) fn resolved_lang_node(&self, id: NodeId) -> Option<NodeId> {
        self.resolved_lang_node.get(id.index()).copied().flatten()
    }

    pub(crate) fn resolved_dir(&self, id: NodeId) -> Option<CascadeDirection> {
        self.resolved_dir.get(id.index()).copied().flatten()
    }

    pub(crate) fn resolved_contenteditable(&self, id: NodeId) -> bool {
        self.resolved_contenteditable
            .get(id.index())
            .copied()
            .unwrap_or(false)
    }

    pub(crate) fn disabled_by_fieldset(&self, id: NodeId) -> bool {
        self.disabled_by_fieldset
            .get(id.index())
            .copied()
            .unwrap_or(false)
    }

    pub(crate) fn nearest_inline_container(&self, id: NodeId) -> Option<NodeId> {
        self.nearest_inline_container
            .get(id.index())
            .copied()
            .flatten()
    }

    pub(crate) fn nearest_block_container(&self, id: NodeId) -> Option<NodeId> {
        self.nearest_block_container
            .get(id.index())
            .copied()
            .flatten()
    }

    pub(crate) fn nearest_any_container(&self, id: NodeId) -> Option<NodeId> {
        self.nearest_any_container
            .get(id.index())
            .copied()
            .flatten()
    }

    pub(crate) fn nearest_named_container(&self, id: NodeId) -> Option<NodeId> {
        self.nearest_named_container
            .get(id.index())
            .copied()
            .flatten()
    }

    pub(crate) fn nearest_named_any_container(&self, id: NodeId) -> Option<NodeId> {
        self.nearest_named_any_container
            .get(id.index())
            .copied()
            .flatten()
    }
}

impl ElementTree {
    /// 添加一个节点，可选挂接到父节点末尾并维护兄弟链表。
    ///
    /// # Errors
    ///
    /// 当 `parent` 为 `Some(id)` 且 `id` 不属于当前元素树（越界或已释放）时返回
    /// [`ElementTreeError::ParentOutOfBounds`]，不修改树状态且绝不 panic。
    pub fn add_node(
        &mut self,
        parent: Option<NodeId>,
        facts: NodeFacts,
    ) -> Result<NodeId, ElementTreeError> {
        if let Some(p) = parent
            && (p.index() >= self.nodes.len() || !self.nodes[p.index()].alive)
        {
            return Err(ElementTreeError::ParentOutOfBounds {
                parent: p,
                len: self.nodes.len(),
            });
        }
        let id = NodeId::from_index(self.nodes.len());
        let (prev_sibling, child_index, sibling_segment) = match parent {
            Some(p) => {
                let siblings = &self.nodes[p.index()].children;
                let segment = siblings
                    .last()
                    .map_or(0, |&last| self.nodes[last.index()].sibling_segment);
                let prev = siblings
                    .iter()
                    .rev()
                    .copied()
                    .take_while(|&sib| self.nodes[sib.index()].sibling_segment == segment)
                    .find(|&sib| !self.nodes[sib.index()].synthetic_spacer);
                (prev, siblings.len(), segment)
            }
            None => (None, 0, 0),
        };
        let _ = self.index.take();
        self.relation_facts = None;
        self.instance_id = next_tree_instance_id();
        self.nodes.push(TreeNode {
            facts,
            parent,
            children: Vec::new(),
            child_index,
            prev_sibling,
            next_sibling: None,
            logical_position: None,
            sibling_segment,
            synthetic_spacer: false,
            alive: true,
        });
        if let Some(prev) = prev_sibling
            && let Some(prev_node) = self.nodes.get_mut(prev.index())
        {
            prev_node.next_sibling = Some(id);
        }
        if let Some(p) = parent
            && let Some(parent_node) = self.nodes.get_mut(p.index())
        {
            parent_node.children.push(id);
        }
        Ok(id)
    }

    /// 标记本元素树为脱离原父节点的独立子树（如 Presence 退出幽灵微场景）。
    ///
    /// 开启后，顶层无父节点的元素不再匹配 `:root`，避免 UA `:root` 默认字号/行高覆盖卸载前父级继承值。
    pub fn set_detached_subtree(&mut self, detached: bool) {
        self.detached_subtree = detached;
        if detached {
            for node in &mut self.nodes {
                if node.alive && node.parent.is_none() {
                    node.facts.states = node.facts.states.without(PseudoStateFlags::ROOT);
                }
            }
        }
        let _ = self.index.take();
        self.relation_facts = None;
        self.instance_id = next_tree_instance_id();
    }

    /// 为指定节点配置逻辑兄弟序号（供窗口化 `For` 已挂载行覆盖 `:nth-child`/`first`/`last`/`odd`/`even`）。
    pub fn set_logical_sibling_position(&mut self, id: NodeId, position: LogicalSiblingPosition) {
        if let Some(node) = self.nodes.get_mut(id.index()).filter(|n| n.alive) {
            node.logical_position = Some(position);
        }
    }

    /// 查询节点当前生效的逻辑兄弟序号（优先返回显式覆盖，其次由树索引推导；脱离树顶层节点返回 `None`）。
    pub fn effective_sibling_position(&self, id: NodeId) -> Option<LogicalSiblingPosition> {
        let tn = self.tree_node(id)?;
        if let Some(pos) = tn.logical_position {
            return Some(pos);
        }
        if tn.parent.is_none() && self.is_detached_subtree() {
            return None;
        }
        let (index_1based, total) = if tn.parent.is_none() {
            (1, 1)
        } else {
            self.tree_index().author_child_position(id)?
        };
        let (of_type_from_start, of_type_from_end) = self
            .tree_index()
            .type_position(id)
            .map_or((None, None), |(idx, tot)| {
                (Some(idx), Some(tot.saturating_sub(idx) + 1))
            });
        Some(LogicalSiblingPosition {
            index_1based,
            total,
            of_type_from_start,
            of_type_from_end,
        })
    }

    /// 标记当前树为脱离原父节点的独立幽灵子树，并为顶层节点注入卸载前捕获的兄弟序号（若有）。
    pub fn set_detached_subtree_with_root_position(
        &mut self,
        root_pos: Option<LogicalSiblingPosition>,
    ) {
        self.set_detached_subtree(true);
        if let Some(pos) = root_pos {
            for node in &mut self.nodes {
                if node.alive && node.parent.is_none() {
                    node.logical_position = Some(pos);
                }
            }
        }
    }

    /// 将节点标记为窗口化 `For` 合成定位 spacer：将其从兄弟链表摘除并重新衔接相邻真实兄弟，
    /// 使 `:first-child`/`:last-child`/`:nth-child`/`:empty`/`+`/`~` 完全不可见该占位元素。
    pub fn set_synthetic_spacer(&mut self, id: NodeId) {
        let Some(node) = self.nodes.get_mut(id.index()).filter(|n| n.alive) else {
            return;
        };
        if node.synthetic_spacer {
            return;
        }
        node.synthetic_spacer = true;
        let prev = node.prev_sibling.take();
        let next = node.next_sibling.take();
        if let Some(p) = prev
            && let Some(pn) = self.nodes.get_mut(p.index())
        {
            pn.next_sibling = next;
        }
        if let Some(n) = next
            && let Some(nn) = self.nodes.get_mut(n.index())
        {
            nn.prev_sibling = prev;
        }
        let _ = self.index.take();
        self.relation_facts = None;
        self.instance_id = next_tree_instance_id();
    }

    /// 在 `id` 之前截断同父兄弟链并开启新的兄弟分段（用于窗口化 `For` 未挂载行边界，
    /// 阻止 `+`/`~`/`peer-*`/`:has(+)`/`:has(~)` 跨越未挂载断档错误匹配）。
    ///
    /// 独立根节点（`parent == None`）不存在兄弟链，调用本方法为安全空操作。
    pub fn break_sibling_chain_before(&mut self, id: NodeId) {
        let Some(parent_id) = self
            .nodes
            .get(id.index())
            .filter(|n| n.alive)
            .and_then(|n| n.parent)
        else {
            return;
        };
        let siblings = self.nodes[parent_id.index()].children.clone();
        let mut after = false;
        let mut first_author: Option<NodeId> = None;
        for sib in siblings {
            if sib == id {
                after = true;
            }
            if after && let Some(sn) = self.nodes.get_mut(sib.index()) {
                sn.sibling_segment = sn.sibling_segment.saturating_add(1);
                if first_author.is_none() && !sn.synthetic_spacer {
                    first_author = Some(sib);
                }
            }
        }
        if let Some(first_id) = first_author {
            let prev = self.nodes[first_id.index()].prev_sibling.take();
            if let Some(p) = prev
                && let Some(pn) = self.nodes.get_mut(p.index())
            {
                pn.next_sibling = None;
            }
        }
        let _ = self.index.take();
        self.relation_facts = None;
        self.instance_id = next_tree_instance_id();
    }

    /// 为当前冻结拓扑构建树级关系位集索引；若树内无任何关系位集订阅则返回 `false`（零分配）。
    pub fn init_relation_facts(&mut self, node_deps: Vec<RelationDeps>, env: &Environment) -> bool {
        if node_deps.len() != self.nodes.len() {
            self.relation_facts = None;
            return false;
        }
        let tree_index = self.index.get_or_init(|| TreeIndex::build(&self.nodes));
        self.relation_facts = TreeRelationFacts::build(&self.nodes, tree_index, node_deps, env);
        self.relation_facts.is_some()
    }

    /// 就地更新节点交互伪类状态位集并增量同步关系位集，保留未受影响的 `TreeIndex` 与树实例标识。
    ///
    /// 返回实际翻转的状态位掩码（`old ^ new`），并将关系位集受影响节点写入 `dirty_out`。
    pub fn set_interaction_states(
        &mut self,
        id: NodeId,
        states: PseudoStateFlags,
        env: &Environment,
        dirty_out: &mut BTreeSet<NodeId>,
    ) -> PseudoStateFlags {
        let Some(node) = self.nodes.get_mut(id.index()).filter(|n| n.alive) else {
            return PseudoStateFlags::EMPTY;
        };
        let old = node.facts.states;
        let changed_bits = old.bits() ^ states.bits();
        if changed_bits == 0 {
            return PseudoStateFlags::EMPTY;
        }
        node.facts.states = states;
        let changed = PseudoStateFlags::from_bits_raw(changed_bits);
        let index_sensitive = PseudoStateFlags::SCOPE.bits() | PseudoStateFlags::DISABLED.bits();
        if (changed_bits & index_sensitive) != 0 {
            let _ = self.index.take();
        }
        if let Some(mut rel) = self.relation_facts.take() {
            let tree_index = self.index.get_or_init(|| TreeIndex::build(&self.nodes));
            rel.update_node(id, changed, false, &self.nodes, tree_index, env, dirty_out);
            self.relation_facts = Some(rel);
        }
        changed
    }

    /// 就地更新单个节点的指定属性并同步关系索引（用于 `data-drag-over` 或浮层翻转后的 `data-side`/`data-align`）。
    pub fn set_node_attr(
        &mut self,
        id: NodeId,
        name: &str,
        value: Option<String>,
        env: &Environment,
        dirty_out: &mut BTreeSet<NodeId>,
    ) -> bool {
        let Some(node) = self.nodes.get_mut(id.index()).filter(|n| n.alive) else {
            return false;
        };
        let key = name.to_ascii_lowercase();
        let changed = match value {
            Some(v) => {
                if node.facts.attrs.get(&key).map(String::as_str) == Some(v.as_str()) {
                    false
                } else {
                    node.facts.attrs.insert(key, v);
                    true
                }
            }
            None => node.facts.attrs.remove(&key).is_some(),
        };
        if !changed {
            return false;
        }
        let _ = self.index.take();
        if env.capability.profile() != super::capability::CapabilityProfile::Current {
            self.instance_id = next_tree_instance_id();
        }
        if let Some(mut rel) = self.relation_facts.take() {
            let tree_index = self.index.get_or_init(|| TreeIndex::build(&self.nodes));
            rel.update_node(
                id,
                PseudoStateFlags::EMPTY,
                true,
                &self.nodes,
                tree_index,
                env,
                dirty_out,
            );
            self.relation_facts = Some(rel);
        }
        true
    }

    /// 就地替换节点事实并保留未受影响的 `TreeIndex` 与关系位集索引；返回事实是否实际变化。
    pub fn update_node_facts_in_place(
        &mut self,
        id: NodeId,
        fresh: NodeFacts,
        env: &Environment,
        dirty_out: &mut BTreeSet<NodeId>,
    ) -> bool {
        let Some(node) = self.nodes.get_mut(id.index()).filter(|n| n.alive) else {
            return false;
        };
        if node.facts == fresh {
            return false;
        }
        let state_xor = node.facts.states.bits() ^ fresh.states.bits();
        let container_changed = node.facts.container_type != fresh.container_type
            || node.facts.container_names != fresh.container_names
            || node.facts.container_size != fresh.container_size
            || node.facts.container_font_size != fresh.container_font_size
            || node.facts.container_line_height != fresh.container_line_height;
        let index_changed = node.facts.tag != fresh.tag
            || node.facts.classes != fresh.classes
            || node.facts.attrs != fresh.attrs
            || node.facts.direction != fresh.direction
            || node.facts.container_type != fresh.container_type
            || node.facts.container_names != fresh.container_names
            || (state_xor & (PseudoStateFlags::SCOPE.bits() | PseudoStateFlags::DISABLED.bits()))
                != 0;
        let is_current = env.capability.profile() == super::capability::CapabilityProfile::Current;
        let bump_instance = container_changed
            || (!is_current
                && (node.facts.attrs != fresh.attrs
                    || node.facts.id != fresh.id
                    || node.facts.classes != fresh.classes));
        node.facts = fresh;
        if index_changed {
            let _ = self.index.take();
        }
        if bump_instance {
            self.instance_id = next_tree_instance_id();
        }
        if let Some(mut rel) = self.relation_facts.take() {
            let tree_index = self.index.get_or_init(|| TreeIndex::build(&self.nodes));
            rel.update_node(
                id,
                PseudoStateFlags::EMPTY,
                true,
                &self.nodes,
                tree_index,
                env,
                dirty_out,
            );
            self.relation_facts = Some(rel);
        }
        true
    }

    /// 就地回写派生容器元数据（`container_type` / `container_names`），保留关系位集索引；
    /// 返回元数据是否实际变化。
    pub fn set_container_metadata(
        &mut self,
        id: NodeId,
        container_type: ContainerTypeFact,
        container_names: Vec<String>,
    ) -> bool {
        let Some(node) = self.nodes.get_mut(id.index()).filter(|n| n.alive) else {
            return false;
        };
        if node.facts.container_type == container_type
            && node.facts.container_names == container_names
        {
            return false;
        }
        node.facts.container_type = container_type;
        node.facts.container_names = container_names;
        let _ = self.index.take();
        self.instance_id = next_tree_instance_id();
        true
    }

    /// 就地回写已测量的容器内容盒尺寸，同时保留 `TreeIndex` 与关系位集索引；
    /// 返回尺寸是否实际变化。
    pub fn set_container_size(
        &mut self,
        id: NodeId,
        size: Option<(super::FixedPx, super::FixedPx)>,
    ) -> bool {
        let Some(node) = self.nodes.get_mut(id.index()).filter(|n| n.alive) else {
            return false;
        };
        if node.facts.container_size == size {
            return false;
        }
        node.facts.container_size = size;
        self.instance_id = next_tree_instance_id();
        true
    }

    /// 读取已初始化关系位集索引中登记的节点依赖摘要。
    pub fn node_relation_deps(&self, id: NodeId) -> Option<&RelationDeps> {
        self.relation_facts.as_ref().and_then(|rf| rf.node_deps(id))
    }

    /// 增量拓扑批处理：按后序释放单个待删节点槽位，并同步清理 `relation_facts` 中的父/祖先计数。
    pub fn remove_node_in_topology(
        &mut self,
        id: NodeId,
        dirty_out: &mut BTreeSet<NodeId>,
    ) -> bool {
        let idx = id.index();
        if idx >= self.nodes.len() || !self.nodes[idx].alive {
            return false;
        }
        if let Some(index) = self.index.get_mut() {
            index.clear_slot(idx);
        }
        let was_container = self.nodes[idx].facts.container_type != ContainerTypeFact::Normal
            || !self.nodes[idx].facts.container_names.is_empty();
        if let Some(mut rel) = self.relation_facts.take() {
            rel.remove_node(id, &self.nodes, dirty_out);
            self.relation_facts = Some(rel);
        }
        let prev = self.nodes[idx].prev_sibling.take();
        let next = self.nodes[idx].next_sibling.take();
        if let Some(p) = prev
            && let Some(pn) = self.nodes.get_mut(p.index())
        {
            pn.next_sibling = next;
        }
        if let Some(n) = next
            && let Some(nn) = self.nodes.get_mut(n.index())
        {
            nn.prev_sibling = prev;
        }
        let node = &mut self.nodes[idx];
        node.alive = false;
        node.parent = None;
        node.children.clear();
        node.logical_position = None;
        node.sibling_segment = 0;
        node.synthetic_spacer = false;
        node.facts = NodeFacts::new("");
        self.free_slots.push(idx);
        was_container
    }

    /// 增量拓扑批处理：在回收空槽或末尾分配一个新节点（暂不挂入父级 `children`，由 `set_children_order_in_topology` 统一排布）。
    pub fn alloc_node_in_topology(&mut self, parent: Option<NodeId>, facts: NodeFacts) -> NodeId {
        let tree_node = TreeNode {
            facts,
            parent,
            children: Vec::new(),
            child_index: 0,
            prev_sibling: None,
            next_sibling: None,
            logical_position: None,
            sibling_segment: 0,
            synthetic_spacer: false,
            alive: true,
        };
        if let Some(slot) = self.free_slots.pop() {
            self.nodes[slot] = tree_node;
            NodeId::from_index(slot)
        } else {
            let idx = self.nodes.len();
            self.nodes.push(tree_node);
            NodeId::from_index(idx)
        }
    }

    /// 增量拓扑批处理：设置父节点的精确子序列并重建该层兄弟链表（不丢弃 `TreeIndex` / `TreeRelationFacts`）。
    pub fn set_children_order_in_topology(&mut self, parent: NodeId, children: Vec<NodeId>) {
        let pi = parent.index();
        if pi >= self.nodes.len() || !self.nodes[pi].alive {
            return;
        }
        let mut prev: Option<NodeId> = None;
        for (idx, &cid) in children.iter().enumerate() {
            let ci = cid.index();
            if let Some(cn) = self.nodes.get_mut(ci) {
                cn.parent = Some(parent);
                cn.child_index = idx;
                cn.prev_sibling = prev;
                cn.next_sibling = None;
                cn.logical_position = None;
                cn.sibling_segment = 0;
                cn.synthetic_spacer = false;
            }
            if let Some(p_sib) = prev
                && let Some(pn) = self.nodes.get_mut(p_sib.index())
            {
                pn.next_sibling = Some(cid);
            }
            prev = Some(cid);
        }
        self.nodes[pi].children = children;
    }

    /// 增量拓扑批处理专用：标记合成 spacer 而不提前丢弃 `TreeIndex` / `TreeRelationFacts`（由批末 `finish_topology_batch` 统一同步）。
    pub fn set_synthetic_spacer_in_topology(&mut self, id: NodeId) {
        let Some(node) = self.nodes.get_mut(id.index()) else {
            return;
        };
        if !node.alive || node.synthetic_spacer {
            return;
        }
        node.synthetic_spacer = true;
        let prev = node.prev_sibling.take();
        let next = node.next_sibling.take();
        if let Some(p) = prev
            && let Some(pn) = self.nodes.get_mut(p.index())
        {
            pn.next_sibling = next;
        }
        if let Some(n) = next
            && let Some(nn) = self.nodes.get_mut(n.index())
        {
            nn.prev_sibling = prev;
        }
    }

    /// 增量拓扑批处理专用：在 `id` 之前截断同父兄弟链而不提前丢弃 `TreeIndex` / `TreeRelationFacts`。
    pub fn break_sibling_chain_before_in_topology(&mut self, id: NodeId) {
        let Some(parent_id) = self
            .nodes
            .get(id.index())
            .filter(|n| n.alive)
            .and_then(|n| n.parent)
        else {
            return;
        };
        let siblings = self.nodes[parent_id.index()].children.clone();
        let mut after = false;
        let mut first_author: Option<NodeId> = None;
        for sib in siblings {
            if sib == id {
                after = true;
            }
            if after && let Some(sn) = self.nodes.get_mut(sib.index()) {
                sn.sibling_segment = sn.sibling_segment.saturating_add(1);
                if first_author.is_none() && !sn.synthetic_spacer {
                    first_author = Some(sib);
                }
            }
        }
        if let Some(first_id) = first_author {
            let prev = self.nodes[first_id.index()].prev_sibling.take();
            if let Some(p) = prev
                && let Some(pn) = self.nodes.get_mut(p.index())
            {
                pn.next_sibling = None;
            }
        }
    }

    /// 增量拓扑批处理阶段 1：在 O(K + sum deg(p)) 内同步 `TreeIndex`（含新节点 `ClassIndex` 与父子序）。
    pub fn sync_tree_index_after_topology(
        &mut self,
        modified_parents: &[NodeId],
        inserted_preorder: &[NodeId],
        removed_slots: &[NodeId],
        bump_instance_id: bool,
    ) {
        if bump_instance_id {
            self.instance_id = next_tree_instance_id();
        }
        if let Some(idx) = self.index.get_mut()
            && !idx.try_update_after_topology(
                modified_parents,
                inserted_preorder,
                removed_slots,
                &self.nodes,
            )
        {
            let _ = self.index.take();
        }
    }

    /// 增量拓扑批处理阶段 2：在 `TreeIndex` 已就绪后同步 `TreeRelationFacts`。
    ///
    /// 返回 `true` 表示增量同步完成；返回 `false` 表示引入了新关系复合选择器或新追踪轴，
    /// 调用方需传入全量 `node_deps` 调用 [`Self::init_relation_facts`] 重建一次关系位集。
    pub fn sync_relation_facts_after_topology(
        &mut self,
        modified_parents: &[NodeId],
        inserted_preorder: &[NodeId],
        updated_deps: &[(NodeId, RelationDeps)],
        env: &Environment,
        dirty_out: &mut BTreeSet<NodeId>,
    ) -> bool {
        if let Some(mut rel) = self.relation_facts.take() {
            let tree_index = self.index.get_or_init(|| TreeIndex::build(&self.nodes));
            let ok = rel.try_sync_after_topology(
                modified_parents,
                inserted_preorder,
                updated_deps,
                &self.nodes,
                tree_index,
                env,
                dirty_out,
            );
            if ok {
                self.relation_facts = Some(rel);
                true
            } else {
                false
            }
        } else {
            let any_new_relation = updated_deps
                .iter()
                .any(|(_, d)| !d.all_relation_compounds().is_empty());
            !any_new_relation
        }
    }

    /// 读取节点的直接前后兄弟节点（供增量拓扑脏扩散判定相邻兄弟变更）。
    pub fn adjacent_siblings(&self, id: NodeId) -> (Option<NodeId>, Option<NodeId>) {
        self.nodes
            .get(id.index())
            .filter(|n| n.alive)
            .map_or((None, None), |n| (n.prev_sibling, n.next_sibling))
    }

    /// 读取节点的显式窗口化 `For` 逻辑兄弟位覆盖。
    pub fn logical_sibling_position(&self, id: NodeId) -> Option<LogicalSiblingPosition> {
        self.nodes
            .get(id.index())
            .filter(|n| n.alive)
            .and_then(|n| n.logical_position)
    }

    /// 节点是否存在至少一个非合成 spacer 的作者子元素（与 `:empty` 匹配共享单源语义）。
    pub fn has_non_spacer_children(&self, id: NodeId) -> bool {
        self.nodes
            .get(id.index())
            .filter(|n| n.alive)
            .is_some_and(|n| {
                n.children
                    .iter()
                    .any(|&child| !self.is_synthetic_spacer(child))
            })
    }
}

#[cfg(test)]
mod topology_index_tests {
    use super::*;

    #[test]
    fn reused_slot_synthetic_spacer_resets_tree_index_positions_to_fresh_parity() {
        let mut tree = ElementTree::new();
        let root = tree.add_node(None, NodeFacts::new("view")).expect("root");
        let a = tree
            .add_node(Some(root), NodeFacts::new("view"))
            .expect("a");
        let b = tree
            .add_node(Some(root), NodeFacts::new("view"))
            .expect("b");
        let c = tree
            .add_node(Some(root), NodeFacts::new("view"))
            .expect("c");

        // 先构建初始 TreeIndex：c 为第 3/3 个子节点。
        assert_eq!(tree.tree_index().author_child_position(c), Some((3, 3)));
        assert_eq!(tree.tree_index().type_position(c), Some((3, 3)));

        // 同 delta 移除 c 并插入复用该槽位的合成 spacer。
        tree.remove_node_in_topology(c, &mut BTreeSet::new());
        let spacer = tree.alloc_node_in_topology(Some(root), NodeFacts::new("view"));
        assert_eq!(spacer, c, "LIFO free_slots must reuse slot c");
        tree.set_children_order_in_topology(root, vec![a, b, spacer]);
        tree.set_synthetic_spacer_in_topology(spacer);
        tree.sync_tree_index_after_topology(&[root], &[spacer], &[c], false);

        // 与全量 `TreeIndex::build` 对比：spacer 槽位必须归零到 `(1, 1)`，绝不残留前任 `(3, 3)`。
        let fresh = TreeIndex::build(&tree.nodes);
        assert_eq!(
            tree.tree_index().author_child_position(spacer),
            fresh.author_child_position(spacer),
        );
        assert_eq!(
            tree.tree_index().author_child_position(spacer),
            Some((1, 1))
        );
        assert_eq!(
            tree.tree_index().type_position(spacer),
            fresh.type_position(spacer),
        );
        assert_eq!(tree.tree_index().type_position(spacer), Some((1, 1)));
        assert_eq!(tree.tree_index().author_child_position(a), Some((1, 2)));
        assert_eq!(tree.tree_index().author_child_position(b), Some((2, 2)));
    }
}
