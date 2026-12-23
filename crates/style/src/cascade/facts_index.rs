//! [`ElementTree`](super::facts::ElementTree) 的惰性 O(N) 关系与容器元数据索引。
//!
//! 由于 `ElementTree::add_node` 严格保证父节点下标小于子节点下标（拓扑自顶向下顺序），
//! 冻结树上的单次前向迭代即可在 O(N) 时间内建立全部兄弟类型序号、`:scope`/`:lang()`/`:dir()`
//! 继承结果以及最近 inline/block/具名容器链，将全树 resolve 期间的全部祖先与兄弟扫描降为 O(1)。

use std::collections::{BTreeSet, HashMap};

use super::deps::{RelationDeps, TreeRelationFacts};
use super::facts::{
    ContainerTypeFact, ElementTree, Environment, LogicalSiblingPosition, NodeFacts, NodeId,
    PseudoStateFlags, TreeNode, next_tree_instance_id,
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

impl TreeIndex {
    /// 以单次 O(N) 自顶向下迭代为完整 `nodes` 切片构建索引。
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
        let mut class_indices = Vec::with_capacity(len);

        let mut tag_counts: HashMap<String, usize> = HashMap::new();
        let mut tag_seen: HashMap<String, usize> = HashMap::new();

        for (i, node) in nodes.iter().enumerate() {
            let parent_idx = node.parent.map(NodeId::index);
            class_indices.push(build_class_index_for_node(&node.facts));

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
                        .is_some_and(|cn| cn.facts.tag.eq_ignore_ascii_case("legend"))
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
            if !node.children.is_empty() {
                if node.children.len() == 1 {
                    let only = node.children[0].index();
                    if only < len && !nodes[only].synthetic_spacer {
                        author_child_pos[only] = (1, 1);
                        type_pos[only] = (1, 1);
                    }
                } else {
                    tag_counts.clear();
                    tag_seen.clear();
                    let mut author_total = 0usize;
                    for &child in &node.children {
                        if let Some(cn) = nodes.get(child.index())
                            && !cn.synthetic_spacer
                        {
                            author_total += 1;
                            let key = cn.facts.tag.to_ascii_lowercase();
                            *tag_counts.entry(key).or_insert(0) += 1;
                        }
                    }
                    let mut author_seen = 0usize;
                    for &child in &node.children {
                        if let Some(cn) = nodes.get(child.index())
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
            }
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
    /// 为指定节点配置逻辑兄弟序号（供窗口化 `For` 已挂载行覆盖 `:nth-child`/`first`/`last`/`odd`/`even`）。
    pub fn set_logical_sibling_position(&mut self, id: NodeId, position: LogicalSiblingPosition) {
        if let Some(node) = self.nodes.get_mut(id.index()) {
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
                if node.parent.is_none() {
                    node.logical_position = Some(pos);
                }
            }
        }
    }

    /// 将节点标记为窗口化 `For` 合成定位 spacer：将其从兄弟链表摘除并重新衔接相邻真实兄弟，
    /// 使 `:first-child`/`:last-child`/`:nth-child`/`:empty`/`+`/`~` 完全不可见该占位元素。
    pub fn set_synthetic_spacer(&mut self, id: NodeId) {
        let Some(node) = self.nodes.get_mut(id.index()) else {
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
        let Some(parent_id) = self.nodes.get(id.index()).and_then(|n| n.parent) else {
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
        let Some(node) = self.nodes.get_mut(id.index()) else {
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
        let Some(node) = self.nodes.get_mut(id.index()) else {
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
        let Some(node) = self.nodes.get_mut(id.index()) else {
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
        let Some(node) = self.nodes.get_mut(id.index()) else {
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
        let Some(node) = self.nodes.get_mut(id.index()) else {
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
}
