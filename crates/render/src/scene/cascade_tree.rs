//! 保留式级联元素树（[`RetainedCascadeTree`]）与环境桥。
//!
//! 长期随 `RetainedLayout` 持有 [`ElementTree`]：快照拓扑未变时，悬停/按下/焦点与
//! `@container` 尺寸测量均通过 `ElementTree::node_mut` 就地更新受影响节点事实，
//! 不重建整棵树；快照拓扑变化时整体重建以保持 `TreeIndex` 一致。

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use zenui_presentation::{
    Appearance, NodeId, PresentationKey, PresentationSnapshot, SnapshotAttr, SnapshotElement,
    SnapshotNode, SnapshotState, SnapshotValue,
};
use zenui_style::cascade::motion_ir::collect_active_keyframes;
use zenui_style::cascade::{
    CapabilityMatrix, CascadeDirection, ColorRgba, ColorSchemePref, ComputedStyle,
    ContainerTypeFact, ContainerTypeVal, ContrastPref, CustomPropId, ElementTree, Environment,
    Facts, FixedFactor, FixedPx, ForcedColorsPref, Inherited, KeyframesDef, LogicalSiblingPosition,
    MatchDepRecorder, NodeFacts, NodeId as CascadeNodeId, PseudoElementMask, PseudoStateFlags,
    ReducedMotionPref, RelationDeps, Resolve, ResolveInput, SheetRef, StyleLayers,
    SystemColorPalette, ThemeGeneration, ThemeVars, ViewportUseFlags,
};
use zenui_style::theme::ThemeMode;
use zenui_style::token::ColorToken;
use zenui_style::vocabulary::{Intrinsic as VocabIntrinsic, Role};
use zenui_style::{Cursor, Direction};

use crate::layout::geometry::Viewport;

use super::cascade_bands::apply_windowed_row_bands;
use super::conditions::ContainerMeasure;
use super::interaction::{InteractionPaths, SceneEnv, hovered_path_contains, press_path_contains};
use super::style::Intrinsic;

#[path = "cascade_topology.rs"]
mod cascade_topology;
#[path = "cascade_viewport.rs"]
mod cascade_viewport;

use self::cascade_viewport::TreeViewportIndex;
pub(super) use self::cascade_viewport::ViewportChangeOutcome;

/// 交互瞬态伪类位掩码（与 `SCOPE`/`DISABLED` 互斥，就地更新时不触发 `TreeIndex` 重建）。
const INTERACTION_STATE_BITS: u64 = PseudoStateFlags::HOVER.bits()
    | PseudoStateFlags::ACTIVE.bits()
    | PseudoStateFlags::FOCUS.bits()
    | PseudoStateFlags::FOCUS_VISIBLE.bits()
    | PseudoStateFlags::FOCUS_WITHIN.bits();

/// 单个元素的级联计算样式缓存。
#[derive(Clone)]
pub(super) struct CachedComputed {
    pub(super) style: Arc<ComputedStyle>,
    pub(super) read_parent_non_inherited: bool,
}

/// 浮层放置阶段回填到 `<overlay>` 根的瞬态反馈（纯堆内字符串，不写入全局 `VALUE_POOL`）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct OverlayFeedback {
    pub(super) side: String,
    pub(super) align: String,
    pub(super) custom_props: Option<[(CustomPropId, String); 6]>,
}

/// 生效 `@keyframes` 缓存键：覆盖元素身份、样式集与全部 `@media`/`@supports` 判定环境维度。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct KeyframeCacheKey {
    key: PresentationKey,
    style_set: zenui_style::cascade::StyleSet,
    viewport_width: zenui_style::cascade::FixedPx,
    viewport_height: zenui_style::cascade::FixedPx,
    device_pixel_ratio: zenui_style::cascade::FixedFactor,
    initial_root_font_size: zenui_style::cascade::FixedPx,
    root_font_size: zenui_style::cascade::FixedPx,
    text_scale: zenui_style::cascade::FixedFactor,
    direction: zenui_style::cascade::CascadeDirection,
    media_type: zenui_style::cascade::CascadeMediaType,
    color_scheme: zenui_style::cascade::ColorSchemePref,
    reduced_motion: zenui_style::cascade::ReducedMotionPref,
    contrast: zenui_style::cascade::ContrastPref,
    forced_colors: zenui_style::cascade::ForcedColorsPref,
    pointer: zenui_style::cascade::PointerPref,
    any_pointer: zenui_style::cascade::PointerPref,
    hover: zenui_style::cascade::HoverPref,
    any_hover: zenui_style::cascade::HoverPref,
    capability: zenui_style::cascade::CapabilityMatrix,
}

impl KeyframeCacheKey {
    #[cfg_attr(not(feature = "motion"), allow(dead_code))]
    fn new(
        key: PresentationKey,
        style_set: zenui_style::cascade::StyleSet,
        env: &Environment,
    ) -> Self {
        Self {
            key,
            style_set,
            viewport_width: env.viewport_width,
            viewport_height: env.viewport_height,
            device_pixel_ratio: env.device_pixel_ratio,
            initial_root_font_size: env.initial_root_font_size,
            root_font_size: env.root_font_size,
            text_scale: env.text_scale,
            direction: env.direction,
            media_type: env.media_type,
            color_scheme: env.color_scheme,
            reduced_motion: env.reduced_motion,
            contrast: env.contrast,
            forced_colors: env.forced_colors,
            pointer: env.pointer,
            any_pointer: env.any_pointer,
            hover: env.hover,
            any_hover: env.any_hover,
            capability: env.capability,
        }
    }
}

/// 保留在 `RetainedLayout` 中的级联元素树、依赖索引与样式缓存。
pub(super) struct RetainedCascadeTree {
    tree: Arc<ElementTree>,
    key_to_node: HashMap<PresentationKey, CascadeNodeId>,
    id_to_node: HashMap<NodeId, CascadeNodeId>,
    node_to_key: Vec<PresentationKey>,
    node_to_id: Vec<NodeId>,
    /// 每节点在元素树中的深度（根为 0），供回收槽位后工作集仍严格按父先于子顺序弹出。
    node_depth: Vec<u32>,
    /// 每节点自身订阅的伪类状态位。
    node_self_states: Vec<PseudoStateFlags>,
    /// 每节点是否声明了需要结构匹配器求值的选择器（`:nth-*`/`:empty`/复杂 `:has()` 等）。
    node_has_structural: Vec<bool>,
    /// 每节点是否声明了兄弟关系选择器（`+`/`~`/`peer-*`/`:has(+)`/`:has(~)`）。
    node_has_sibling_rel: Vec<bool>,
    /// 每节点是否声明了依赖同父兄弟位置的选择器（`:first-child`/`:nth-*`/`:*-of-type`）。
    node_has_sibling_pos: Vec<bool>,
    /// 每节点是否声明了复杂 `:has(...)` 选择器。
    node_has_complex_has: Vec<bool>,
    /// 每节点是否订阅了相邻兄弟位（`prev_sibling_bits`/`next_sibling_bits`）。
    node_has_adjacent_sib_bits: Vec<bool>,
    /// 每节点是否订阅了通用兄弟位（`preceding_bits`/`following_bits`）。
    node_has_general_sib_bits: Vec<bool>,
    /// 每节点是否含 `@container` 查询（配合 `container_query_count` 做 O(1) 判定）。
    node_has_container_queries: Vec<bool>,
    /// 每节点按静态主体过滤后的有效 `@container` 依赖（独立于可选 `TreeRelationFacts`，
    /// 确保无关系选择器树在视口/DPR 增量重置时同样精确唤醒容器查询节点且不误醒无关兄弟）。
    node_effective_has_cq: Vec<bool>,
    /// 每节点是否含 Presence 入场/退场依赖（配合 `presence_node_count` 做 O(1) 判定）。
    node_has_presence: Vec<bool>,
    container_query_count: usize,
    presence_node_count: usize,
    complex_has_count: usize,
    sibling_pos_count: usize,
    sibling_rel_count: usize,
    /// 每节点最近一次结构匹配咨询的非主体节点（用于维护反向依赖边）。
    node_consulted: Vec<Vec<CascadeNodeId>>,
    /// 结构匹配反向依赖边：`dep -> {订阅 dep 的主体节点集合}`。
    reverse_deps: HashMap<CascadeNodeId, BTreeSet<CascadeNodeId>>,
    /// 曾触发匹配步数预算上限的主体节点（保守随任意变更失效）。
    budget_fallback_nodes: BTreeSet<CascadeNodeId>,
    /// 每节点自身 `StyleSet::components` 中含后代/子元素规则的表（常规节点为空，零堆分配）。
    node_own_desc_comps: Vec<Vec<SheetRef>>,
    /// 每节点从严格祖先继承的后代/子元素组件表（常规节点为空，零堆分配）。
    node_ancestor_comps: Vec<Vec<SheetRef>>,
    /// 每节点自身 `StyleSet::utilities` 中含后代/子元素规则的表（常规节点为空，零堆分配）。
    node_own_desc_utils: Vec<Vec<SheetRef>>,
    /// 每节点从严格祖先继承的后代/子元素工具类表（常规节点为空，零堆分配）。
    node_ancestor_utils: Vec<Vec<SheetRef>>,
    /// 每节点自身样式集涉及的伪元素 4 位掩码。
    node_own_pseudo_mask: Vec<PseudoElementMask>,
    /// 每节点自身与祖先传播工具类表合并后的有效伪元素 4 位掩码（供 O(1) 短路跳过）。
    node_pseudo_mask: Vec<PseudoElementMask>,
    /// 增量视口/DPR 依赖索引（编译期 `@media` 断点表 + 运行期动态视口轴集合）。
    viewport_index: TreeViewportIndex,
    /// 已解析的级联计算样式缓存（按 `PresentationKey` 索引）。
    computed: HashMap<PresentationKey, CachedComputed>,
    /// 浮层放置阶段回填到 `<overlay>` 根的 `data-side`/`data-align` 与 6 个临时自定义属性。
    overlay_feedback: HashMap<PresentationKey, OverlayFeedback>,
    /// 按 `(PresentationKey, StyleSet, 媒体环境指纹)` 缓存生效 `@keyframes`，
    /// 消除持续动画（如 `animate-spin`）逐帧重建与克隆 `BTreeMap<String, KeyframesDef>`。
    keyframe_cache:
        std::cell::RefCell<HashMap<KeyframeCacheKey, Arc<BTreeMap<String, KeyframesDef>>>>,
    /// 上一帧生效的交互成员列表（用于对称差增量失效，零全树扫描）。
    last_hover_members: Vec<NodeId>,
    last_press_members: Vec<NodeId>,
    last_focus_members: Vec<NodeId>,
    last_focus_target: Option<NodeId>,
    last_focus_visible: bool,
    last_drag_over: Option<NodeId>,
}

impl RetainedCascadeTree {
    /// 空的占位级联树（用于空快照，零节点分配）。
    pub(super) fn empty() -> Self {
        Self {
            tree: Arc::new(ElementTree::new()),
            key_to_node: HashMap::new(),
            id_to_node: HashMap::new(),
            node_to_key: Vec::new(),
            node_to_id: Vec::new(),
            node_depth: Vec::new(),
            node_self_states: Vec::new(),
            node_has_structural: Vec::new(),
            node_has_sibling_rel: Vec::new(),
            node_has_sibling_pos: Vec::new(),
            node_has_complex_has: Vec::new(),
            node_has_adjacent_sib_bits: Vec::new(),
            node_has_general_sib_bits: Vec::new(),
            node_has_container_queries: Vec::new(),
            node_effective_has_cq: Vec::new(),
            node_has_presence: Vec::new(),
            container_query_count: 0,
            presence_node_count: 0,
            complex_has_count: 0,
            sibling_pos_count: 0,
            sibling_rel_count: 0,
            node_consulted: Vec::new(),
            reverse_deps: HashMap::new(),
            budget_fallback_nodes: BTreeSet::new(),
            node_own_desc_comps: Vec::new(),
            node_ancestor_comps: Vec::new(),
            node_own_desc_utils: Vec::new(),
            node_ancestor_utils: Vec::new(),
            node_own_pseudo_mask: Vec::new(),
            node_pseudo_mask: Vec::new(),
            viewport_index: TreeViewportIndex::empty(),
            computed: HashMap::new(),
            overlay_feedback: HashMap::new(),
            keyframe_cache: std::cell::RefCell::new(HashMap::new()),
            last_hover_members: Vec::new(),
            last_press_members: Vec::new(),
            last_focus_members: Vec::new(),
            last_focus_target: None,
            last_focus_visible: false,
            last_drag_over: None,
        }
    }

    /// 从完整快照构建保留级联树、窗口化 `For` 逻辑行事实与树级关系位集。
    pub(super) fn build(
        snapshot: &PresentationSnapshot,
        env: &SceneEnv,
        paths: &InteractionPaths,
        cascade_env: &Environment,
    ) -> Self {
        if snapshot.roots().is_empty() {
            return Self::empty();
        }
        let focus_ancestors = collect_focus_ancestors(snapshot, paths);
        let mut tree = ElementTree::new();
        let mut key_to_node = HashMap::new();
        let mut id_to_node = HashMap::new();
        let mut node_to_key = Vec::new();
        let mut node_to_id = Vec::new();
        let mut elements_by_node: Vec<&SnapshotElement> = Vec::new();
        let mut root_nodes: Vec<CascadeNodeId> = Vec::new();
        for root in snapshot.roots() {
            if let SnapshotNode::Element(element) = root {
                let root_id = insert_subtree(
                    element,
                    None,
                    snapshot,
                    env,
                    paths,
                    &focus_ancestors,
                    &mut tree,
                    &mut key_to_node,
                    &mut id_to_node,
                    &mut node_to_key,
                    &mut node_to_id,
                    &mut elements_by_node,
                );
                root_nodes.push(root_id);
            }
        }
        if !snapshot.row_bands().is_empty() {
            apply_windowed_row_bands(&mut tree, snapshot, &id_to_node, &root_nodes);
        }
        let len = tree.len();
        let mut node_own_desc_comps: Vec<Vec<SheetRef>> = Vec::with_capacity(len);
        let mut node_ancestor_comps: Vec<Vec<SheetRef>> = Vec::with_capacity(len);
        let mut node_own_desc_utils: Vec<Vec<SheetRef>> = Vec::with_capacity(len);
        let mut node_ancestor_utils: Vec<Vec<SheetRef>> = Vec::with_capacity(len);
        let mut node_own_pseudo_mask: Vec<PseudoElementMask> = Vec::with_capacity(len);
        let mut node_pseudo_mask: Vec<PseudoElementMask> = Vec::with_capacity(len);
        let mut viewport_index = TreeViewportIndex::new(cascade_env.initial_root_font_size, len);
        for (i, element) in elements_by_node.iter().enumerate() {
            let nid = key_to_node[&node_to_key[i]];
            let own_comps = element.style_set().descendant_component_sheets();
            let ancestor_comps = match tree.parent(nid) {
                Some(parent_id) => merge_sheet_refs(
                    &node_ancestor_comps[parent_id.index()],
                    &node_own_desc_comps[parent_id.index()],
                ),
                None => Vec::new(),
            };
            let own = element.style_set().descendant_utility_sheets();
            let ancestor_utils = match tree.parent(nid) {
                Some(parent_id) => merge_sheet_refs(
                    &node_ancestor_utils[parent_id.index()],
                    &node_own_desc_utils[parent_id.index()],
                ),
                None => Vec::new(),
            };
            let own_mask = element.style_set().pseudo_element_mask();
            let effective_mask = combine_pseudo_mask(
                combine_pseudo_mask(own_mask, &ancestor_comps),
                &ancestor_utils,
            );
            viewport_index.register_node_sheets(nid, element.style_set(), &own_comps, &own);
            node_own_desc_comps.push(own_comps);
            node_ancestor_comps.push(ancestor_comps);
            node_own_desc_utils.push(own);
            node_ancestor_utils.push(ancestor_utils);
            node_own_pseudo_mask.push(own_mask);
            node_pseudo_mask.push(effective_mask);
        }
        let mut node_deps: Vec<RelationDeps> = Vec::with_capacity(len);
        let mut node_depth: Vec<u32> = Vec::with_capacity(len);
        let mut node_self_states: Vec<PseudoStateFlags> = Vec::with_capacity(len);
        let mut node_has_structural: Vec<bool> = Vec::with_capacity(len);
        let mut node_has_sibling_rel: Vec<bool> = Vec::with_capacity(len);
        let mut node_has_sibling_pos: Vec<bool> = Vec::with_capacity(len);
        let mut node_has_complex_has: Vec<bool> = Vec::with_capacity(len);
        let mut node_has_adjacent_sib_bits: Vec<bool> = Vec::with_capacity(len);
        let mut node_has_general_sib_bits: Vec<bool> = Vec::with_capacity(len);
        let mut node_has_container_queries: Vec<bool> = Vec::with_capacity(len);
        let mut node_effective_has_cq: Vec<bool> = Vec::with_capacity(len);
        let mut node_has_presence: Vec<bool> = Vec::with_capacity(len);
        let mut container_query_count = 0usize;
        let mut presence_node_count = 0usize;
        let mut complex_has_count = 0usize;
        let mut sibling_pos_count = 0usize;
        let mut sibling_rel_count = 0usize;
        for (i, element) in elements_by_node.iter().enumerate() {
            let nid = key_to_node[&node_to_key[i]];
            let depth = match tree.parent(nid) {
                Some(p) => node_depth[p.index()].saturating_add(1),
                None => 0,
            };
            node_depth.push(depth);
            let (deps, effective_cq) = Self::effective_deps_and_cq(
                element,
                &node_ancestor_comps[i],
                &node_ancestor_utils[i],
                &tree,
                nid,
            );
            let has_cq = effective_cq || element.style_set().has_container_queries();
            let has_pres = self_states_has_presence(deps.self_states);
            container_query_count += usize::from(has_cq);
            presence_node_count += usize::from(has_pres);
            complex_has_count += usize::from(deps.has_complex_has_selectors);
            sibling_pos_count += usize::from(deps.has_sibling_position_selectors);
            sibling_rel_count += usize::from(deps.has_sibling_relation_selectors);
            node_self_states.push(deps.self_states);
            node_has_structural.push(deps.has_structural_selectors);
            node_has_sibling_rel.push(deps.has_sibling_relation_selectors);
            node_has_sibling_pos.push(deps.has_sibling_position_selectors);
            node_has_complex_has.push(deps.has_complex_has_selectors);
            node_has_adjacent_sib_bits.push(deps.has_adjacent_sibling_bits());
            node_has_general_sib_bits.push(deps.has_general_sibling_bits());
            node_has_container_queries.push(has_cq);
            node_effective_has_cq.push(effective_cq);
            node_has_presence.push(has_pres);
            node_deps.push(deps);
        }
        tree.init_relation_facts(node_deps, cascade_env);

        let last_hover_members = effective_hover_members(env, paths);
        let last_press_members = effective_press_members(env, paths);
        let last_focus_members =
            collect_focus_members_in_tree(snapshot, paths, &tree, &id_to_node, &node_to_id);
        Self {
            tree: Arc::new(tree),
            key_to_node,
            id_to_node,
            node_to_key,
            node_to_id,
            node_depth,
            node_self_states,
            node_has_structural,
            node_has_sibling_rel,
            node_has_sibling_pos,
            node_has_complex_has,
            node_has_adjacent_sib_bits,
            node_has_general_sib_bits,
            node_has_container_queries,
            node_effective_has_cq,
            node_has_presence,
            container_query_count,
            presence_node_count,
            complex_has_count,
            sibling_pos_count,
            sibling_rel_count,
            node_consulted: vec![Vec::new(); len],
            reverse_deps: HashMap::new(),
            budget_fallback_nodes: BTreeSet::new(),
            node_own_desc_comps,
            node_ancestor_comps,
            node_own_desc_utils,
            node_ancestor_utils,
            node_own_pseudo_mask,
            node_pseudo_mask,
            viewport_index,
            computed: HashMap::new(),
            overlay_feedback: HashMap::new(),
            keyframe_cache: std::cell::RefCell::new(HashMap::new()),
            last_hover_members,
            last_press_members,
            last_focus_members,
            last_focus_target: snapshot.focus(),
            last_focus_visible: env.focus_visible(),
            last_drag_over: env.drag_over(),
        }
    }

    /// 本树是否包含任意级联元素节点。
    pub(super) fn is_active(&self) -> bool {
        !self.key_to_node.is_empty()
    }

    /// 返回指定元素从严格祖先继承的后代/子元素组件表（如父级配方中的 `[&_icon]:*`、`*:*`）。
    pub(super) fn ancestor_components(&self, key: PresentationKey) -> &[SheetRef] {
        self.key_to_node
            .get(&key)
            .and_then(|nid| self.node_ancestor_comps.get(nid.index()))
            .map_or(&[], Vec::as_slice)
    }

    /// 返回指定元素从严格祖先继承的后代/子元素工具类表（如 `space-x-*`、`*:*`、`**:*`）。
    pub(super) fn ancestor_utilities(&self, key: PresentationKey) -> &[SheetRef] {
        self.key_to_node
            .get(&key)
            .and_then(|nid| self.node_ancestor_utils.get(nid.index()))
            .map_or(&[], Vec::as_slice)
    }

    /// 查询节点卸载前生效的逻辑兄弟序号（供退出幽灵保留 `:nth-child`/`:first-child` 语义）。
    #[cfg_attr(not(feature = "motion"), allow(dead_code))]
    pub(super) fn sibling_position(&self, key: PresentationKey) -> Option<LogicalSiblingPosition> {
        self.key_to_node
            .get(&key)
            .and_then(|&nid| self.tree.effective_sibling_position(nid))
    }

    /// 标记独立幽灵子树：禁止顶层误匹配 `:root` 并可选注入卸载前兄弟序号。
    pub(super) fn mark_detached_subtree(&mut self, root_pos: Option<LogicalSiblingPosition>) {
        if self.is_active() {
            Arc::make_mut(&mut self.tree).set_detached_subtree_with_root_position(root_pos);
        }
    }

    /// 将退出幽灵卸载前捕获的祖先组件表前置注入到独立幽灵子树的所有节点。
    pub(super) fn prepend_ancestor_components(&mut self, sheets: &[SheetRef]) {
        if sheets.is_empty() {
            return;
        }
        self.keyframe_cache.borrow_mut().clear();
        self.viewport_index.note_prepended_ancestor_sheets(sheets);
        let mut extra_pseudo = PseudoElementMask::NONE;
        for sr in sheets {
            if let Ok(Some(c)) = sr.sheet().try_compiled_ref() {
                extra_pseudo = extra_pseudo.union(c.descendant_pseudo_element_mask());
            }
        }
        for comps in &mut self.node_ancestor_comps {
            let mut merged = Vec::with_capacity(sheets.len() + comps.len());
            merged.extend_from_slice(sheets);
            merged.extend_from_slice(comps);
            *comps = merged;
        }
        if !extra_pseudo.is_empty() {
            for mask in &mut self.node_pseudo_mask {
                *mask = mask.union(extra_pseudo);
            }
        }
    }

    /// 将退出幽灵卸载前捕获的祖先工具类表前置注入到独立幽灵子树的所有节点。
    pub(super) fn prepend_ancestor_utilities(&mut self, sheets: &[SheetRef]) {
        if sheets.is_empty() {
            return;
        }
        self.keyframe_cache.borrow_mut().clear();
        self.viewport_index.note_prepended_ancestor_sheets(sheets);
        let mut extra_pseudo = PseudoElementMask::NONE;
        for sr in sheets {
            if let Ok(Some(c)) = sr.sheet().try_compiled_ref() {
                extra_pseudo = extra_pseudo.union(c.descendant_pseudo_element_mask());
            }
        }
        for utils in &mut self.node_ancestor_utils {
            let mut merged = Vec::with_capacity(sheets.len() + utils.len());
            merged.extend_from_slice(sheets);
            merged.extend_from_slice(utils);
            *utils = merged;
        }
        if !extra_pseudo.is_empty() {
            for mask in &mut self.node_pseudo_mask {
                *mask = mask.union(extra_pseudo);
            }
        }
    }

    /// 返回指定元素有效伪元素 4 位掩码（自身表 ∪ 祖先传播工具类表；无伪元素规则时为空）。
    pub(super) fn pseudo_mask(&self, key: PresentationKey) -> PseudoElementMask {
        self.key_to_node
            .get(&key)
            .and_then(|nid| self.node_pseudo_mask.get(nid.index()))
            .copied()
            .unwrap_or(PseudoElementMask::NONE)
    }

    /// O(1) 检查该元素是否依赖 `@starting-style`、`[data-starting-style]` 或 `[data-entering]`。
    pub(super) fn has_enter_presence(&self, key: PresentationKey) -> bool {
        self.key_to_node
            .get(&key)
            .and_then(|nid| self.node_self_states.get(nid.index()))
            .is_some_and(|st| {
                st.contains(PseudoStateFlags::STARTING_STYLE)
                    || st.contains(PseudoStateFlags::PRESENCE_STARTING_STYLE)
                    || st.contains(PseudoStateFlags::PRESENCE_ENTERING)
            })
    }

    /// O(1) 检查该元素是否依赖 `[data-ending-style]` 或 `[data-exiting]`（决定卸载期是否保留活体退出幽灵）。
    pub(super) fn has_exit_presence(&self, key: PresentationKey) -> bool {
        self.key_to_node
            .get(&key)
            .and_then(|nid| self.node_self_states.get(nid.index()))
            .is_some_and(|st| {
                st.contains(PseudoStateFlags::PRESENCE_ENDING_STYLE)
                    || st.contains(PseudoStateFlags::PRESENCE_EXITING)
            })
    }

    /// O(1) 检查该元素是否订阅 `[data-entering]` 状态属性。
    #[cfg_attr(not(feature = "motion"), allow(dead_code))]
    pub(super) fn has_entering_attr_dep(&self, key: PresentationKey) -> bool {
        self.key_to_node
            .get(&key)
            .and_then(|nid| self.node_self_states.get(nid.index()))
            .is_some_and(|st| st.contains(PseudoStateFlags::PRESENCE_ENTERING))
    }

    /// 在当前元素可见的全部样式层内按 CSS Cascade 5 层序与条件收集生效的 `@keyframes` 表
    /// （稳态按元素键、样式集与媒体环境指纹 O(1) 缓存复用，零逐帧克隆）。
    #[cfg_attr(not(feature = "motion"), allow(dead_code))]
    pub(super) fn collect_active_keyframes(
        &self,
        element: &SnapshotElement,
        env: &Environment,
    ) -> Arc<BTreeMap<String, KeyframesDef>> {
        let cache_key = KeyframeCacheKey::new(element.key(), element.style_set(), env);
        if let Some(cached) = self.keyframe_cache.borrow().get(&cache_key) {
            return Arc::clone(cached);
        }
        let ancestor_comps = self.ancestor_components(element.key());
        let ancestor_utils = self.ancestor_utilities(element.key());
        let collected = element.style_set().with_parts(|parts| {
            let mut base = vec![super::defaults::preflight_base_sheet()];
            for sr in parts.base() {
                if let Ok(Some(s)) = sr.sheet().try_compiled_ref() {
                    base.push(s);
                }
            }
            let mut components = vec![super::defaults::intrinsic_components_sheet()];
            for sr in ancestor_comps {
                if let Ok(Some(s)) = sr.sheet().try_compiled_ref() {
                    components.push(s);
                }
            }
            for sr in parts.components() {
                if let Ok(Some(s)) = sr.sheet().try_compiled_ref() {
                    components.push(s);
                }
            }
            let mut utilities = Vec::new();
            for sr in ancestor_utils {
                if let Ok(Some(s)) = sr.sheet().try_compiled_ref() {
                    utilities.push(s);
                }
            }
            for sr in parts.utilities() {
                if let Ok(Some(s)) = sr.sheet().try_compiled_ref() {
                    utilities.push(s);
                }
            }
            // Tailwind 内置 `@keyframes`（`spin`/`ping`/`pulse`/`bounce`）语义上属于 theme 层兜底，
            // 不得覆写组件 `css!`（`Origin::Components`）中声明的同名自定义 `@keyframes`。
            let lower_layers = StyleLayers {
                base: &base,
                components: &components,
                utilities: &[],
                inline: &[],
            };
            let mut out: BTreeMap<String, KeyframesDef> =
                collect_active_keyframes(&lower_layers, env)
                    .into_iter()
                    .map(|(name, def)| (name, def.clone()))
                    .collect();
            let util_layers = StyleLayers {
                base: &[],
                components: &[],
                utilities: &utilities,
                inline: &[],
            };
            for (name, def) in collect_active_keyframes(&util_layers, env) {
                let is_tw_builtin = super::motion_engine::is_builtin_tailwind_keyframe(def);
                if is_tw_builtin && out.contains_key(&name) {
                    continue;
                }
                out.insert(name, def.clone());
            }
            Arc::new(out)
        });
        let mut cache = self.keyframe_cache.borrow_mut();
        if cache.len() >= 256 {
            cache.clear();
        }
        cache.insert(cache_key, Arc::clone(&collected));
        collected
    }

    /// 临时为指定节点叠加 Presence 瞬态（`STARTING_STYLE` 伪类位与合成 `data-*` 属性）求值计算样式，
    /// 随即无损恢复 `NodeFacts` 并保持 `TreeIndex` 完整。
    #[cfg_attr(not(feature = "motion"), allow(dead_code))]
    pub(super) fn resolve_with_presence_override(
        &mut self,
        key: PresentationKey,
        element: &SnapshotElement,
        parent_computed: Option<&ComputedStyle>,
        cascade_env: &Environment,
        starting_style: bool,
        inject_attrs: &[(&str, &str)],
    ) -> Result<Option<Arc<ComputedStyle>>, crate::SceneError> {
        let Some(&nid) = self.key_to_node.get(&key) else {
            return Ok(None);
        };
        let Some(saved) = self.tree.node(nid).cloned() else {
            return Ok(None);
        };
        let mut patched = saved.clone();
        if starting_style {
            patched.states = patched.states.union(PseudoStateFlags::STARTING_STYLE);
        }
        for &(name, val) in inject_attrs {
            patched
                .attrs
                .insert(name.to_ascii_lowercase(), val.to_owned());
        }
        let mut ignored = BTreeSet::new();
        Arc::make_mut(&mut self.tree).update_node_facts_in_place(
            nid,
            patched,
            cascade_env,
            &mut ignored,
        );
        let resolved: Result<Option<Arc<ComputedStyle>>, crate::SceneError> = (|| {
            let Some(facts) = self.facts_for(key) else {
                return Ok(None);
            };
            let ancestor_comps = self.ancestor_components(key);
            let ancestor_utils = self.ancestor_utilities(key);
            super::cascade_bridge::verify_render_capabilities(
                element.id(),
                element.style_set(),
                ancestor_comps,
                ancestor_utils,
                element.inline_decls(),
                cascade_env.theme_vars.required_caps(),
            )?;
            let inherited = match parent_computed {
                Some(parent) => Inherited::from_parent(parent),
                None => Inherited::root(cascade_env),
            };
            let ephemeral_buf: [(CustomPropId, &str); 6];
            let ephemeral_slice: &[(CustomPropId, &str)] =
                if let Some(props) = self.overlay_ephemeral_props(key) {
                    ephemeral_buf = std::array::from_fn(|i| (props[i].0, props[i].1.as_str()));
                    &ephemeral_buf
                } else {
                    &[]
                };
            let mut input = ResolveInput::new(
                element.style_set(),
                &facts,
                &inherited,
                cascade_env,
                ThemeGeneration::new(0),
            )
            .with_default_sheets(
                Some(super::defaults::preflight_base_sheet()),
                Some(super::defaults::intrinsic_components_sheet()),
            )
            .with_ancestor_components(ancestor_comps)
            .with_ancestor_utilities(ancestor_utils)
            .with_ephemeral_custom_props(ephemeral_slice);
            if let Some(parent) = parent_computed {
                input = input.with_parent_style(parent);
            }
            match Resolve::run_with_extra_inline_and_deps(input, element.inline_decls(), None) {
                Ok(out) => {
                    super::cascade_bridge::verify_computed_style_capabilities(
                        element.id(),
                        &out.style,
                    )?;
                    Ok(Some(Arc::new(out.style)))
                }
                Err(
                    err @ zenui_style::cascade::ResolveError::UnsupportedRenderCapability { .. },
                ) => Err(super::cascade_bridge::map_resolve_error(element.id(), err)),
                Err(_) => Ok(None),
            }
        })();
        Arc::make_mut(&mut self.tree).update_node_facts_in_place(
            nid,
            saved,
            cascade_env,
            &mut ignored,
        );
        resolved
    }

    /// 读取浮层放置阶段注入的 6 个逐帧临时自定义属性（不触碰全局 `VALUE_POOL`）。
    pub(super) fn overlay_ephemeral_props(
        &self,
        key: PresentationKey,
    ) -> Option<&[(CustomPropId, String); 6]> {
        self.overlay_feedback
            .get(&key)
            .and_then(|f| f.custom_props.as_ref())
    }

    /// 将浮层解析后的 `data-side`、`data-align` 属性与临时自定义属性（`--anchor-width`、
    /// `--anchor-height`、`--available-width`、`--available-height`、`--transform-origin`、
    /// `--arrow-offset`）回填到级联树与局部缓存，返回是否存在任意变更。
    pub(super) fn apply_overlay_placement_feedback(
        &mut self,
        key: PresentationKey,
        side: &str,
        align: &str,
        custom_props: Option<[(CustomPropId, String); 6]>,
        cascade_env: &Environment,
        dirty: &mut BTreeSet<CascadeNodeId>,
    ) -> bool {
        if !self.is_active() {
            return false;
        }
        let Some(&nid) = self.key_to_node.get(&key) else {
            return false;
        };
        let mut changed = false;
        let attrs_differ = self.tree.node(nid).is_some_and(|facts| {
            let cur_side = facts.attrs.get("data-side").map(String::as_str);
            let cur_align = facts.attrs.get("data-align").map(String::as_str);
            cur_side != Some(side) || cur_align != Some(align)
        });
        if attrs_differ {
            let tree = Arc::make_mut(&mut self.tree);
            if tree.set_node_attr(nid, "data-side", Some(side.to_owned()), cascade_env, dirty) {
                dirty.insert(nid);
            }
            if tree.set_node_attr(
                nid,
                "data-align",
                Some(align.to_owned()),
                cascade_env,
                dirty,
            ) {
                dirty.insert(nid);
            }
            changed = true;
        }
        let next_feedback = OverlayFeedback {
            side: side.to_owned(),
            align: align.to_owned(),
            custom_props,
        };
        let feedback_differ = self.overlay_feedback.get(&key) != Some(&next_feedback);
        if feedback_differ {
            self.overlay_feedback.insert(key, next_feedback);
            dirty.insert(nid);
            changed = true;
        }
        if changed {
            self.push_structural_dependents(nid, dirty);
            self.enqueue_subtree(nid, dirty);
        }
        changed
    }

    /// 构造指定元素的树内 [`Facts`]（主体派生容器类型/名称由本次 `Resolve` 单源产出）。
    pub(super) fn facts_for(&self, key: PresentationKey) -> Option<Facts> {
        let &node = self.key_to_node.get(&key)?;
        Some(Facts::in_tree(Arc::clone(&self.tree), node).with_ignore_subject_container_facts(true))
    }

    #[cfg(test)]
    pub(super) fn tree_arc(&self) -> Arc<ElementTree> {
        Arc::clone(&self.tree)
    }

    pub(super) fn node_of_key(&self, key: PresentationKey) -> Option<CascadeNodeId> {
        self.key_to_node.get(&key).copied()
    }

    pub(super) fn key_of(&self, nid: CascadeNodeId) -> Option<PresentationKey> {
        self.tree.node(nid)?;
        self.node_to_key.get(nid.index()).copied()
    }

    pub(super) fn depth_of(&self, nid: CascadeNodeId) -> u32 {
        self.node_depth.get(nid.index()).copied().unwrap_or(0)
    }

    pub(super) fn has_any_container_queries(&self) -> bool {
        self.container_query_count > 0
    }

    pub(super) fn has_any_presence(&self) -> bool {
        self.presence_node_count > 0
    }

    pub(super) fn children_of(&self, nid: CascadeNodeId) -> &[CascadeNodeId] {
        self.tree.children(nid)
    }

    /// 读取父节点的已缓存计算样式（供子元素构造 `Inherited::from_parent`）。
    pub(super) fn computed(&self, key: PresentationKey) -> Option<&ComputedStyle> {
        self.computed.get(&key).map(|c| c.style.as_ref())
    }

    /// 读取元素的完整缓存条目。
    pub(super) fn cached(&self, key: PresentationKey) -> Option<&CachedComputed> {
        self.computed.get(&key)
    }

    /// 写入某元素的计算样式、结构依赖边与动态视口读取标志，并在容器类型或名称变化时同步回 `NodeFacts`
    /// （保留树级关系位集索引）；返回 `(旧缓存条目, 容器元数据是否变化)`。
    pub(super) fn set_computed_cached(
        &mut self,
        key: PresentationKey,
        style: Arc<ComputedStyle>,
        read_parent_non_inherited: bool,
        dep_recorder: Option<MatchDepRecorder>,
        viewport_used: ViewportUseFlags,
    ) -> (Option<CachedComputed>, bool) {
        let container_type = match style.props.container_type {
            ContainerTypeVal::Normal => ContainerTypeFact::Normal,
            ContainerTypeVal::InlineSize => ContainerTypeFact::InlineSize,
            ContainerTypeVal::Size => ContainerTypeFact::Size,
        };
        // 保留 CSSOM 转义后的完整 `container-name` 串为单条记录，避免按 ASCII 空白拆分
        // 破坏 `\31 card` / `Foo\ Bar` 等带转义空格的合法 `<custom-ident>`。
        let container_names: Vec<String> = style
            .props
            .container_name
            .as_deref()
            .filter(|name| !name.is_empty() && !name.eq_ignore_ascii_case("none"))
            .map(|raw| vec![raw.to_owned()])
            .unwrap_or_default();
        let mut container_meta_changed = false;
        if let Some(&node_id) = self.key_to_node.get(&key) {
            let needs_update = self.tree.node(node_id).is_some_and(|f| {
                f.container_type != container_type || f.container_names != container_names
            });
            if needs_update {
                container_meta_changed = Arc::make_mut(&mut self.tree).set_container_metadata(
                    node_id,
                    container_type,
                    container_names,
                );
            }
            if let Some(recorder) = dep_recorder {
                self.record_match_deps(node_id, recorder);
            }
            self.viewport_index
                .record_dynamic_flags(node_id, viewport_used);
        }
        let prev = self.computed.insert(
            key,
            CachedComputed {
                style,
                read_parent_non_inherited,
            },
        );
        (prev, container_meta_changed)
    }

    /// 视口/DPR 变化时增量收集全部受 `@media` 断点跨越与动态视口单位影响的节点。
    pub(super) fn collect_viewport_dirty(
        &mut self,
        old_vp: Viewport,
        new_vp: Viewport,
        dirty: &mut BTreeSet<CascadeNodeId>,
    ) -> ViewportChangeOutcome {
        let tree = &self.tree;
        let key_to_node = &self.key_to_node;
        self.viewport_index.collect_dirty_on_viewport_change(
            old_vp,
            new_vp,
            |root, out| {
                let mut stack: Vec<CascadeNodeId> = tree.children(root).to_vec();
                while let Some(child) = stack.pop() {
                    out.insert(child);
                    stack.extend_from_slice(tree.children(child));
                }
            },
            |out| {
                out.extend(key_to_node.values().copied());
            },
            dirty,
        )
    }

    fn record_match_deps(&mut self, subject: CascadeNodeId, recorder: MatchDepRecorder) {
        let idx = subject.index();
        if idx >= self.node_consulted.len() {
            return;
        }
        if recorder.raw_consulted().is_empty()
            && !recorder.budget_exhausted()
            && self.node_consulted[idx].is_empty()
            && !self.budget_fallback_nodes.contains(&subject)
        {
            return;
        }
        let (new_consulted, exhausted) = recorder.into_consulted_excluding(subject);
        if exhausted {
            self.budget_fallback_nodes.insert(subject);
        } else {
            self.budget_fallback_nodes.remove(&subject);
        }
        if self.node_consulted[idx] == new_consulted {
            return;
        }
        for &old_dep in &self.node_consulted[idx] {
            if let Some(set) = self.reverse_deps.get_mut(&old_dep) {
                set.remove(&subject);
                if set.is_empty() {
                    self.reverse_deps.remove(&old_dep);
                }
            }
        }
        for &dep in &new_consulted {
            self.reverse_deps.entry(dep).or_default().insert(subject);
        }
        self.node_consulted[idx] = new_consulted;
    }

    /// 将依赖 `changed` 的全部结构反向边订阅者与步数预算回退节点并入 `dirty`。
    pub(super) fn push_structural_dependents(
        &self,
        changed: CascadeNodeId,
        dirty: &mut BTreeSet<CascadeNodeId>,
    ) {
        if let Some(deps) = self.reverse_deps.get(&changed) {
            dirty.extend(deps.iter().copied());
        }
        if !self.budget_fallback_nodes.is_empty() {
            dirty.extend(self.budget_fallback_nodes.iter().copied());
        }
    }

    /// 仅唤醒 `reverse_deps[changed]` 中声明了兄弟位置或复杂 `:has(...)` 选择器的节点。
    pub(super) fn push_sibling_pos_dependents(
        &self,
        changed: CascadeNodeId,
        dirty: &mut BTreeSet<CascadeNodeId>,
    ) {
        if (self.sibling_pos_count > 0 || self.complex_has_count > 0)
            && let Some(deps) = self.reverse_deps.get(&changed)
        {
            for &dep in deps {
                let di = dep.index();
                if self.node_has_sibling_pos.get(di).copied().unwrap_or(false)
                    || self.node_has_complex_has.get(di).copied().unwrap_or(false)
                {
                    dirty.insert(dep);
                }
            }
        }
        if !self.budget_fallback_nodes.is_empty() {
            dirty.extend(self.budget_fallback_nodes.iter().copied());
        }
    }

    /// 仅唤醒 `reverse_deps[changed]` 中声明了兄弟关系或复杂 `:has(...)` 选择器的节点。
    pub(super) fn push_sibling_rel_dependents(
        &self,
        changed: CascadeNodeId,
        dirty: &mut BTreeSet<CascadeNodeId>,
    ) {
        if (self.sibling_rel_count > 0 || self.complex_has_count > 0)
            && let Some(deps) = self.reverse_deps.get(&changed)
        {
            for &dep in deps {
                let di = dep.index();
                if self.node_has_sibling_rel.get(di).copied().unwrap_or(false)
                    || self.node_has_complex_has.get(di).copied().unwrap_or(false)
                {
                    dirty.insert(dep);
                }
            }
        }
        if !self.budget_fallback_nodes.is_empty() {
            dirty.extend(self.budget_fallback_nodes.iter().copied());
        }
    }

    /// 仅唤醒 `reverse_deps[changed]` 中声明了复杂 `:has(...)` 的节点与步数预算回退节点
    /// （供节点仅发生子序列增删而自身事实未变时的 O(1) 精确扩散，避免 `:dir()`/`:lang()` 后代惊群）。
    pub(super) fn push_complex_has_dependents(
        &self,
        changed: CascadeNodeId,
        dirty: &mut BTreeSet<CascadeNodeId>,
    ) {
        if self.complex_has_count > 0
            && let Some(deps) = self.reverse_deps.get(&changed)
        {
            for &dep in deps {
                if self
                    .node_has_complex_has
                    .get(dep.index())
                    .copied()
                    .unwrap_or(false)
                {
                    dirty.insert(dep);
                }
            }
        }
        if !self.budget_fallback_nodes.is_empty() {
            dirty.extend(self.budget_fallback_nodes.iter().copied());
        }
    }

    /// 全树自顶向下重解析前仅清空样式缓存：不预改写 `ElementTree`，确保不变容器链复用既有 `TreeIndex`。
    pub(super) fn prepare_top_down_refresh(&mut self) {
        if !self.is_active() {
            return;
        }
        self.computed.clear();
    }

    /// 按对称差增量同步悬停/按下/焦点/拖放状态：零全树扫描、零 `TreeIndex` 重建，
    /// 并将全部受影响节点写入 `dirty`。返回是否存在任意交互成员或焦点可见性变化。
    pub(super) fn sync_interaction_incremental(
        &mut self,
        snapshot: &PresentationSnapshot,
        env: &SceneEnv,
        paths: &InteractionPaths,
        cascade_env: &Environment,
        dirty: &mut BTreeSet<CascadeNodeId>,
    ) -> bool {
        if !self.is_active() {
            return false;
        }
        let new_hover = effective_hover_members(env, paths);
        let new_press = effective_press_members(env, paths);
        let new_focus_target = snapshot.focus();
        let new_focus_visible = env.focus_visible();
        let new_drag_over = env.drag_over();
        let new_focus_members = collect_focus_members_in_tree(
            snapshot,
            paths,
            &self.tree,
            &self.id_to_node,
            &self.node_to_id,
        );

        let hover_changed = self.last_hover_members != new_hover;
        let press_changed = self.last_press_members != new_press;
        let focus_target_changed = self.last_focus_target != new_focus_target;
        let focus_visible_changed = self.last_focus_visible != new_focus_visible;
        let focus_members_changed = self.last_focus_members != new_focus_members;
        let drag_changed = self.last_drag_over != new_drag_over;

        if !hover_changed
            && !press_changed
            && !focus_target_changed
            && !focus_visible_changed
            && !focus_members_changed
            && !drag_changed
        {
            return false;
        }

        let mut candidates: Vec<NodeId> = Vec::new();
        if hover_changed {
            push_symmetric_diff(&self.last_hover_members, &new_hover, &mut candidates);
        }
        if press_changed {
            push_symmetric_diff(&self.last_press_members, &new_press, &mut candidates);
        }
        if focus_members_changed {
            push_symmetric_diff(
                &self.last_focus_members,
                &new_focus_members,
                &mut candidates,
            );
        }
        if focus_target_changed {
            if let Some(id) = self.last_focus_target {
                candidates.push(id);
            }
            if let Some(id) = new_focus_target {
                candidates.push(id);
            }
        } else if focus_visible_changed && let Some(id) = new_focus_target {
            candidates.push(id);
        }
        candidates.sort_unstable();
        candidates.dedup();

        // 计算需要就地写入的 `(CascadeNodeId, next_states)`（先只读判定，无变化绝不触发 `Arc::make_mut`）。
        let mut updates: Vec<(CascadeNodeId, PseudoStateFlags)> = Vec::new();
        for id in candidates {
            let Some(&nid) = self.id_to_node.get(&id) else {
                continue;
            };
            let Some(cur_states) = self.tree.node(nid).map(|f| f.states) else {
                continue;
            };
            let base_bits = cur_states.bits() & !INTERACTION_STATE_BITS;
            let mut inter = PseudoStateFlags::EMPTY;
            if new_hover.contains(&id) {
                inter = inter.union(PseudoStateFlags::HOVER);
            }
            if new_press.contains(&id) {
                inter = inter.union(PseudoStateFlags::ACTIVE);
            }
            if new_focus_target == Some(id) {
                inter = inter.union(PseudoStateFlags::FOCUS);
                if new_focus_visible {
                    inter = inter.union(PseudoStateFlags::FOCUS_VISIBLE);
                }
            }
            if new_focus_members.contains(&id) {
                inter = inter.union(PseudoStateFlags::FOCUS_WITHIN);
            }
            let desired_bits = base_bits | inter.bits();
            if desired_bits != cur_states.bits() {
                let next = cur_states
                    .without(PseudoStateFlags::HOVER)
                    .without(PseudoStateFlags::ACTIVE)
                    .without(PseudoStateFlags::FOCUS)
                    .without(PseudoStateFlags::FOCUS_VISIBLE)
                    .without(PseudoStateFlags::FOCUS_WITHIN)
                    .union(inter);
                updates.push((nid, next));
            }
        }

        if !updates.is_empty() {
            let mut flipped_nodes = Vec::with_capacity(updates.len());
            {
                let tree = Arc::make_mut(&mut self.tree);
                for (nid, next_states) in updates {
                    let flipped = tree.set_interaction_states(nid, next_states, cascade_env, dirty);
                    if flipped != PseudoStateFlags::EMPTY {
                        flipped_nodes.push((nid, flipped));
                    }
                }
            }
            for (nid, flipped) in flipped_nodes {
                if (flipped.bits() & self.node_self_states[nid.index()].bits()) != 0 {
                    dirty.insert(nid);
                }
                self.push_structural_dependents(nid, dirty);
            }
        }

        if drag_changed {
            let old_nid = self
                .last_drag_over
                .and_then(|id| self.id_to_node.get(&id).copied());
            let new_nid = new_drag_over.and_then(|id| self.id_to_node.get(&id).copied());
            if old_nid.is_some() || new_nid.is_some() {
                let tree = Arc::make_mut(&mut self.tree);
                if let Some(nid) = old_nid
                    && tree.set_node_attr(nid, "data-drag-over", None, cascade_env, dirty)
                {
                    dirty.insert(nid);
                }
                if let Some(nid) = new_nid
                    && tree.set_node_attr(
                        nid,
                        "data-drag-over",
                        Some(String::new()),
                        cascade_env,
                        dirty,
                    )
                {
                    dirty.insert(nid);
                }
            }
            for nid in [old_nid, new_nid].into_iter().flatten() {
                self.push_structural_dependents(nid, dirty);
            }
        }

        self.last_hover_members = new_hover;
        self.last_press_members = new_press;
        self.last_focus_members = new_focus_members;
        self.last_focus_target = new_focus_target;
        self.last_focus_visible = new_focus_visible;
        self.last_drag_over = new_drag_over;
        true
    }

    /// 就地更新单个变化元素的属性、class 列表与状态（无拓扑增删时复用整棵树与关系位集）；
    /// 返回该元素的有效 [`RelationDeps`] 是否发生变化（需要重初始化树级关系位集）。
    pub(super) fn sync_element_facts_incremental(
        &mut self,
        element: &SnapshotElement,
        snapshot: &PresentationSnapshot,
        env: &SceneEnv,
        paths: &InteractionPaths,
        cascade_env: &Environment,
        dirty: &mut BTreeSet<CascadeNodeId>,
    ) -> bool {
        if !self.is_active() {
            return false;
        }
        let Some(&node_id) = self.key_to_node.get(&element.key()) else {
            return false;
        };
        let is_root = self.tree.parent(node_id).is_none();
        let focus_members = collect_focus_members_in_tree(
            snapshot,
            paths,
            &self.tree,
            &self.id_to_node,
            &self.node_to_id,
        );
        let focus_set: HashSet<NodeId> = focus_members.into_iter().collect();
        let mut fresh = build_node_facts(element, is_root, snapshot, env, paths, &focus_set);
        // 保留浮层放置阶段注入的 `data-side` / `data-align`，防止非拓扑增量刷新先清空再回填，
        // 导致 `apply_pre_layout_motion` 看到假状态跳变而误触 CSS 过渡。
        if let Some(feedback) = self.overlay_feedback.get(&element.key()) {
            fresh
                .attrs
                .entry("data-side".to_owned())
                .or_insert_with(|| feedback.side.clone());
            fresh
                .attrs
                .entry("data-align".to_owned())
                .or_insert_with(|| feedback.align.clone());
        }
        if let Some(existing) = self.tree.node(node_id) {
            fresh.container_type = existing.container_type;
            fresh.container_names.clone_from(&existing.container_names);
            fresh.container_size = existing.container_size;
        }
        fn attr_val<'a>(facts: &'a NodeFacts, key: &str) -> Option<&'a str> {
            facts
                .attrs
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(key))
                .map(|(_, v)| v.as_str())
        }
        let inherited_tree_attr_changed = self.tree.node(node_id).is_some_and(|existing| {
            existing.direction != fresh.direction
                || attr_val(existing, "dir") != attr_val(&fresh, "dir")
                || attr_val(existing, "lang") != attr_val(&fresh, "lang")
                || attr_val(existing, "contenteditable") != attr_val(&fresh, "contenteditable")
        });
        let facts_changed = if self.tree.node(node_id) == Some(&fresh) {
            false
        } else {
            Arc::make_mut(&mut self.tree).update_node_facts_in_place(
                node_id,
                fresh,
                cascade_env,
                dirty,
            )
        };
        if facts_changed {
            self.push_structural_dependents(node_id, dirty);
            if inherited_tree_attr_changed {
                self.enqueue_subtree(node_id, dirty);
            }
        }
        let new_own_mask = element.style_set().pseudo_element_mask();
        self.node_own_pseudo_mask[node_id.index()] = new_own_mask;
        self.node_pseudo_mask[node_id.index()] = combine_pseudo_mask(
            combine_pseudo_mask(new_own_mask, &self.node_ancestor_comps[node_id.index()]),
            &self.node_ancestor_utils[node_id.index()],
        );
        let new_own_desc_comps = element.style_set().descendant_component_sheets();
        let desc_comps_changed = self.node_own_desc_comps[node_id.index()] != new_own_desc_comps;
        if desc_comps_changed {
            self.node_own_desc_comps[node_id.index()] = new_own_desc_comps;
        }
        let new_own_desc = element.style_set().descendant_utility_sheets();
        let desc_utils_changed = self.node_own_desc_utils[node_id.index()] != new_own_desc;
        if desc_utils_changed {
            self.node_own_desc_utils[node_id.index()] = new_own_desc;
        }
        self.viewport_index.unregister_node_sheets(node_id);
        self.viewport_index.register_node_sheets(
            node_id,
            element.style_set(),
            &self.node_own_desc_comps[node_id.index()],
            &self.node_own_desc_utils[node_id.index()],
        );
        if desc_comps_changed || desc_utils_changed {
            self.keyframe_cache.borrow_mut().clear();
            let mut stack: Vec<CascadeNodeId> = self.tree.children(node_id).to_vec();
            while let Some(child_id) = stack.pop() {
                let parent_id = self
                    .tree
                    .parent(child_id)
                    .expect("descendant always has a parent");
                if desc_comps_changed {
                    self.node_ancestor_comps[child_id.index()] = merge_sheet_refs(
                        &self.node_ancestor_comps[parent_id.index()],
                        &self.node_own_desc_comps[parent_id.index()],
                    );
                }
                if desc_utils_changed {
                    self.node_ancestor_utils[child_id.index()] = merge_sheet_refs(
                        &self.node_ancestor_utils[parent_id.index()],
                        &self.node_own_desc_utils[parent_id.index()],
                    );
                }
                self.node_pseudo_mask[child_id.index()] = combine_pseudo_mask(
                    combine_pseudo_mask(
                        self.node_own_pseudo_mask[child_id.index()],
                        &self.node_ancestor_comps[child_id.index()],
                    ),
                    &self.node_ancestor_utils[child_id.index()],
                );
                dirty.insert(child_id);
                stack.extend_from_slice(self.tree.children(child_id));
            }
        }
        let idx = node_id.index();
        let (new_deps, effective_cq) = Self::effective_deps_and_cq(
            element,
            &self.node_ancestor_comps[idx],
            &self.node_ancestor_utils[idx],
            &self.tree,
            node_id,
        );
        self.update_node_dep_flags(idx, element, &new_deps, effective_cq);
        let deps_changed = match self.tree.node_relation_deps(node_id) {
            Some(old) => *old != new_deps,
            None => !new_deps.all_relation_compounds().is_empty(),
        };
        deps_changed || desc_comps_changed || desc_utils_changed
    }

    pub(super) fn effective_deps_and_cq(
        element: &SnapshotElement,
        ancestor_comps: &[SheetRef],
        ancestor_utils: &[SheetRef],
        tree: &ElementTree,
        nid: CascadeNodeId,
    ) -> (RelationDeps, bool) {
        match element
            .style_set()
            .try_effective_deps_for_tree_node_with_ancestors(
                ancestor_comps,
                ancestor_utils,
                tree,
                nid,
            ) {
            Ok(deps) => {
                let cq = deps.has_container_queries;
                (deps, cq)
            }
            Err(_) => (RelationDeps::default(), true),
        }
    }

    pub(super) fn update_node_dep_flags(
        &mut self,
        idx: usize,
        element: &SnapshotElement,
        deps: &RelationDeps,
        effective_cq: bool,
    ) {
        let has_cq = effective_cq || element.style_set().has_container_queries();
        let has_pres = self_states_has_presence(deps.self_states);
        if self.node_has_container_queries[idx] != has_cq {
            if has_cq {
                self.container_query_count += 1;
            } else {
                self.container_query_count = self.container_query_count.saturating_sub(1);
            }
            self.node_has_container_queries[idx] = has_cq;
        }
        self.node_effective_has_cq[idx] = effective_cq;
        if self.node_has_presence[idx] != has_pres {
            if has_pres {
                self.presence_node_count += 1;
            } else {
                self.presence_node_count = self.presence_node_count.saturating_sub(1);
            }
            self.node_has_presence[idx] = has_pres;
        }
        if self.node_has_complex_has[idx] != deps.has_complex_has_selectors {
            if deps.has_complex_has_selectors {
                self.complex_has_count += 1;
            } else {
                self.complex_has_count = self.complex_has_count.saturating_sub(1);
            }
            self.node_has_complex_has[idx] = deps.has_complex_has_selectors;
        }
        if self.node_has_sibling_pos[idx] != deps.has_sibling_position_selectors {
            if deps.has_sibling_position_selectors {
                self.sibling_pos_count += 1;
            } else {
                self.sibling_pos_count = self.sibling_pos_count.saturating_sub(1);
            }
            self.node_has_sibling_pos[idx] = deps.has_sibling_position_selectors;
        }
        if self.node_has_sibling_rel[idx] != deps.has_sibling_relation_selectors {
            if deps.has_sibling_relation_selectors {
                self.sibling_rel_count += 1;
            } else {
                self.sibling_rel_count = self.sibling_rel_count.saturating_sub(1);
            }
            self.node_has_sibling_rel[idx] = deps.has_sibling_relation_selectors;
        }
        self.node_self_states[idx] = deps.self_states;
        self.node_has_structural[idx] = deps.has_structural_selectors;
        self.node_has_adjacent_sib_bits[idx] = deps.has_adjacent_sibling_bits();
        self.node_has_general_sib_bits[idx] = deps.has_general_sibling_bits();
    }

    /// 当非拓扑增量变更修改了某个节点的动态 `class` 关系订阅时，原位重建树级关系位集索引。
    pub(super) fn rebuild_relation_facts(
        &mut self,
        snapshot: &PresentationSnapshot,
        cascade_env: &Environment,
    ) {
        if !self.is_active() {
            return;
        }
        let len = self.tree.len();
        let mut node_deps = vec![RelationDeps::default(); len];
        for element in snapshot.elements() {
            if let Some(&nid) = self.key_to_node.get(&element.key()) {
                let idx = nid.index();
                let (deps, effective_cq) = Self::effective_deps_and_cq(
                    element,
                    &self.node_ancestor_comps[idx],
                    &self.node_ancestor_utils[idx],
                    &self.tree,
                    nid,
                );
                self.update_node_dep_flags(idx, element, &deps, effective_cq);
                node_deps[idx] = deps;
            }
        }
        Arc::make_mut(&mut self.tree).init_relation_facts(node_deps, cascade_env);
    }

    /// 将 `@container` 第一次布局测量到的内容盒尺寸回写到对应容器节点的 [`NodeFacts`]，
    /// 并返回是否至少有一个节点的 `container_size` 发生了变化。
    pub(super) fn apply_container_measures(
        &mut self,
        measures: &HashMap<NodeId, ContainerMeasure>,
    ) -> bool {
        if !self.is_active() {
            return false;
        }
        let mut updates: Vec<(CascadeNodeId, Option<(FixedPx, FixedPx)>)> = Vec::new();
        for (&elem_id, &node_id) in &self.id_to_node {
            let next_size = measures.get(&elem_id).map(|m| {
                (
                    FixedPx::from_f64_px(f64::from(m.width)),
                    FixedPx::from_f64_px(f64::from(m.height)),
                )
            });
            if self
                .tree
                .node(node_id)
                .is_some_and(|f| f.container_size != next_size)
            {
                updates.push((node_id, next_size));
            }
        }
        if updates.is_empty() {
            return false;
        }
        let tree = Arc::make_mut(&mut self.tree);
        for (node_id, size) in updates {
            tree.set_container_size(node_id, size);
        }
        true
    }

    /// 将 `root` 的全部后代节点加入脏工作集（用于容器元数据或可继承树属性变化）。
    pub(super) fn enqueue_subtree(&self, root: CascadeNodeId, dirty: &mut BTreeSet<CascadeNodeId>) {
        let mut stack: Vec<CascadeNodeId> = self.tree.children(root).to_vec();
        while let Some(child) = stack.pop() {
            dirty.insert(child);
            stack.extend_from_slice(self.tree.children(child));
        }
    }

    /// 清除全部容器节点上缓存的测量尺寸（用于条件循环报错或增量视口变更后重置两阶段基线）。
    pub(super) fn clear_container_measures(&mut self) {
        if !self.is_active() {
            return;
        }
        let to_clear: Vec<CascadeNodeId> = self
            .id_to_node
            .values()
            .copied()
            .filter(|&node_id| {
                self.tree
                    .node(node_id)
                    .is_some_and(|f| f.container_size.is_some())
            })
            .collect();
        if !to_clear.is_empty() {
            let tree = Arc::make_mut(&mut self.tree);
            for node_id in to_clear {
                tree.set_container_size(node_id, None);
            }
        }
    }

    /// 将全部静态主体可能命中 `@container` 查询的节点（及其子树）与读取过 `cq*` 单位的节点加入脏集，
    /// 配合 `clear_container_measures` 确保增量视口重排 Phase 1 从 `container_size == None` 起步，
    /// 与全量构建两阶段严格一致，同时不唤醒同一组件 `css!` 中与 `@container` 规则无关的兄弟节点。
    pub(super) fn enqueue_container_query_nodes(&self, dirty: &mut BTreeSet<CascadeNodeId>) {
        if !self.is_active() {
            return;
        }
        self.viewport_index.enqueue_container_unit_nodes(dirty);
        if !self.has_any_container_queries() {
            return;
        }
        for &nid in self.id_to_node.values() {
            if self
                .node_effective_has_cq
                .get(nid.index())
                .copied()
                .unwrap_or(false)
            {
                dirty.insert(nid);
                self.enqueue_subtree(nid, dirty);
            }
        }
    }
}

/// 使用保留缓存的 `Arc<ThemeVars>` 构造级联求值 [`Environment`]（悬停/交互刷新零主题表分配）。
pub(super) fn build_cascade_environment_with_theme_vars(
    snapshot: &PresentationSnapshot,
    viewport: Viewport,
    env: &SceneEnv,
    theme_vars: Arc<ThemeVars>,
    registered_fonts: Option<Arc<[String]>>,
) -> Environment {
    let dark = snapshot.appearance() == Appearance::Dark || env.theme().mode() == ThemeMode::Dark;
    let color_scheme = if dark {
        ColorSchemePref::Dark
    } else {
        ColorSchemePref::Light
    };
    // 将宿主主题前景色经独立 `default_root_color` 同步至根默认 `color`，避免篡改 `system_colors`
    // 从而破坏逐元素 `color-scheme: light | dark` 系统色板切换。
    let default_root_color = env
        .theme()
        .color(ColorToken::Foreground)
        .ok()
        .map(ColorRgba);
    let direction = match env.direction() {
        Direction::Ltr => CascadeDirection::Ltr,
        Direction::Rtl => CascadeDirection::Rtl,
    };
    let reduced_motion = if env.reduced_motion() {
        ReducedMotionPref::Reduce
    } else {
        ReducedMotionPref::NoPreference
    };
    let contrast = if env.high_contrast() {
        ContrastPref::More
    } else {
        ContrastPref::NoPreference
    };
    let forced_colors = if env.forced_colors() {
        ForcedColorsPref::Active
    } else {
        ForcedColorsPref::None
    };
    let system_colors = env
        .system_colors()
        .unwrap_or_else(SystemColorPalette::light);
    let text_scale = FixedFactor::from_f64(f64::from(env.text_scale_percent()) / 100.0);
    Environment {
        viewport_width: FixedPx::from_f64_px(f64::from(viewport.width())),
        viewport_height: FixedPx::from_f64_px(f64::from(viewport.height())),
        device_pixel_ratio: FixedFactor::from_f64(f64::from(viewport.scale())),
        text_scale,
        direction,
        color_scheme,
        reduced_motion,
        contrast,
        forced_colors,
        system_colors,
        default_root_color,
        theme_vars,
        capability: CapabilityMatrix::CURRENT,
        registered_fonts,
        ..Environment::default()
    }
}

fn self_states_has_presence(st: PseudoStateFlags) -> bool {
    st.contains(PseudoStateFlags::STARTING_STYLE)
        || st.contains(PseudoStateFlags::PRESENCE_STARTING_STYLE)
        || st.contains(PseudoStateFlags::PRESENCE_ENTERING)
        || st.contains(PseudoStateFlags::PRESENCE_ENDING_STYLE)
        || st.contains(PseudoStateFlags::PRESENCE_EXITING)
}

fn combine_pseudo_mask(
    own_mask: PseudoElementMask,
    ancestor_utils: &[SheetRef],
) -> PseudoElementMask {
    let mut mask = own_mask;
    for sheet in ancestor_utils {
        match sheet.sheet().try_compiled_ref() {
            Ok(Some(compiled)) => mask = mask.union(compiled.descendant_pseudo_element_mask()),
            Ok(None) => {}
            Err(_) => return PseudoElementMask::ALL,
        }
    }
    mask
}

fn merge_sheet_refs(a: &[SheetRef], b: &[SheetRef]) -> Vec<SheetRef> {
    if a.is_empty() && b.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(a.len() + b.len());
    out.extend_from_slice(a);
    for &sheet in b {
        if !out.contains(&sheet) {
            out.push(sheet);
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn insert_subtree<'a>(
    element: &'a SnapshotElement,
    parent: Option<CascadeNodeId>,
    snapshot: &PresentationSnapshot,
    env: &SceneEnv,
    paths: &InteractionPaths,
    focus_ancestors: &HashSet<NodeId>,
    tree: &mut ElementTree,
    key_to_node: &mut HashMap<PresentationKey, CascadeNodeId>,
    id_to_node: &mut HashMap<NodeId, CascadeNodeId>,
    node_to_key: &mut Vec<PresentationKey>,
    node_to_id: &mut Vec<NodeId>,
    elements_by_node: &mut Vec<&'a SnapshotElement>,
) -> CascadeNodeId {
    let facts = build_node_facts(
        element,
        parent.is_none(),
        snapshot,
        env,
        paths,
        focus_ancestors,
    );
    let node_id = tree
        .add_node(parent, facts)
        .expect("parent cascade node was inserted before its children");
    debug_assert_eq!(node_id.index(), node_to_key.len());
    key_to_node.insert(element.key(), node_id);
    id_to_node.insert(element.id(), node_id);
    node_to_key.push(element.key());
    node_to_id.push(element.id());
    elements_by_node.push(element);
    for child in element.children() {
        if let SnapshotNode::Element(child_el) = child {
            insert_subtree(
                child_el,
                Some(node_id),
                snapshot,
                env,
                paths,
                focus_ancestors,
                tree,
                key_to_node,
                id_to_node,
                node_to_key,
                node_to_id,
                elements_by_node,
            );
        }
    }
    node_id
}

fn build_node_facts(
    element: &SnapshotElement,
    is_root: bool,
    snapshot: &PresentationSnapshot,
    env: &SceneEnv,
    paths: &InteractionPaths,
    focus_ancestors: &HashSet<NodeId>,
) -> NodeFacts {
    let id = element
        .attr("id")
        .and_then(SnapshotAttr::as_text)
        .map(str::to_owned);
    let mut classes = Vec::new();
    element.style_set().with_parts(|parts| {
        for sheet in parts
            .base()
            .iter()
            .chain(parts.components())
            .chain(parts.utilities())
        {
            if let Some(tokens) = sheet.sheet().tokens() {
                for &tok in tokens {
                    if !classes.iter().any(|existing: &String| existing == tok) {
                        classes.push(tok.to_owned());
                    }
                }
            }
        }
    });
    let mut attrs = BTreeMap::new();
    for attr in element.attrs() {
        match attr.value() {
            SnapshotValue::StaticText(s) => {
                attrs.insert(attr.name().to_ascii_lowercase(), (*s).to_owned());
            }
            SnapshotValue::SharedText(s) => {
                attrs.insert(attr.name().to_ascii_lowercase(), s.to_string());
            }
            SnapshotValue::Bool(true) => {
                attrs.insert(attr.name().to_ascii_lowercase(), String::new());
            }
            SnapshotValue::Bool(false) | SnapshotValue::Icon(_) | SnapshotValue::Image(_) => {}
        }
    }
    project_semantics_attrs(element, &mut attrs);
    if env.drag_over() == Some(element.id()) {
        attrs.entry(String::from("data-drag-over")).or_default();
    }
    let has_text_content = element.children().any(|c| match c {
        SnapshotNode::Text(t) => !t.text().is_empty(),
        SnapshotNode::Element(_) => false,
    });
    let states = compute_pseudo_states(element, is_root, snapshot, env, paths, focus_ancestors);
    NodeFacts {
        tag: element.tag().to_ascii_lowercase(),
        id,
        classes,
        attrs,
        states,
        direction: None,
        container_type: ContainerTypeFact::Normal,
        container_names: Vec::new(),
        container_size: None,
        container_font_size: None,
        container_line_height: None,
        has_text_content,
    }
}

/// 将类型化无障碍语义投影为对应标准属性，使 `[aria-*]`、`[role="..."]` 与 `[data-state="..."]` 选择器可直接命中。
fn project_semantics_attrs(element: &SnapshotElement, attrs: &mut BTreeMap<String, String>) {
    element.for_each_projected_css_attr(|name, value| {
        attrs
            .entry(name.to_owned())
            .or_insert_with(|| value.to_owned());
    });
}

fn compute_pseudo_states(
    element: &SnapshotElement,
    is_root: bool,
    snapshot: &PresentationSnapshot,
    env: &SceneEnv,
    paths: &InteractionPaths,
    focus_ancestors: &HashSet<NodeId>,
) -> PseudoStateFlags {
    let mut flags = PseudoStateFlags::EMPTY;
    let id = element.id();
    let sem = element.semantics();
    let vocab_intrinsic = VocabIntrinsic::from_name(element.tag()).ok();
    let role = sem.role();
    if is_root {
        flags = flags.union(PseudoStateFlags::ROOT);
    }
    if hovered_path_contains(env, paths, id) {
        flags = flags.union(PseudoStateFlags::HOVER);
    }
    if press_path_contains(env, paths, id) {
        flags = flags.union(PseudoStateFlags::ACTIVE);
    }
    if snapshot.focus() == Some(id) {
        flags = flags.union(PseudoStateFlags::FOCUS);
        if env.focus_visible() {
            flags = flags.union(PseudoStateFlags::FOCUS_VISIBLE);
        }
    }
    if focus_ancestors.contains(&id) {
        flags = flags.union(PseudoStateFlags::FOCUS_WITHIN);
    }
    let is_disableable =
        vocab_intrinsic.is_some_and(|i| Cursor::is_control(i, role)) || element.disabled();
    if element.disabled() {
        flags = flags.union(PseudoStateFlags::DISABLED);
    } else if is_disableable {
        flags = flags.union(PseudoStateFlags::ENABLED);
    }
    if sem.state(SnapshotState::Checked) == Some(true)
        || element.attr("checked").and_then(SnapshotAttr::as_bool) == Some(true)
    {
        flags = flags.union(PseudoStateFlags::CHECKED);
    }
    if sem.state(SnapshotState::Indeterminate) == Some(true) {
        flags = flags.union(PseudoStateFlags::INDETERMINATE);
    }
    if sem.state(SnapshotState::Expanded) == Some(true)
        || element.attr("open").and_then(SnapshotAttr::as_bool) == Some(true)
    {
        flags = flags.union(PseudoStateFlags::OPEN);
    }
    let is_editable = matches!(vocab_intrinsic, Some(VocabIntrinsic::TextInput))
        || matches!(role, Some(Role::SearchBox | Role::Combobox));
    let is_read_write = !element.disabled()
        && match sem.state(SnapshotState::ReadOnly) {
            Some(true) => false,
            Some(false) => true,
            None => is_editable,
        };
    if is_read_write {
        flags = flags.union(PseudoStateFlags::READ_WRITE);
    } else {
        flags = flags.union(PseudoStateFlags::READ_ONLY);
    }
    let is_form_field = matches!(
        vocab_intrinsic,
        Some(VocabIntrinsic::TextInput | VocabIntrinsic::Checkbox)
    ) || matches!(
        role,
        Some(
            Role::SearchBox
                | Role::Combobox
                | Role::Checkbox
                | Role::Radio
                | Role::Switch
                | Role::Slider
        )
    );
    match sem.state(SnapshotState::Required) {
        Some(true) if is_form_field => flags = flags.union(PseudoStateFlags::REQUIRED),
        Some(false) | None if is_form_field => flags = flags.union(PseudoStateFlags::OPTIONAL),
        _ => {}
    }
    match sem.state(SnapshotState::Invalid) {
        Some(true) if is_form_field => flags = flags.union(PseudoStateFlags::INVALID),
        Some(false) | None if is_form_field => flags = flags.union(PseudoStateFlags::VALID),
        _ => {}
    }
    let is_range_field = matches!(vocab_intrinsic, Some(VocabIntrinsic::TextInput))
        || matches!(role, Some(Role::Slider));
    if is_range_field
        && let Some(range) = sem.value_range()
        && (range.min().is_some() || range.max().is_some())
        && let Some(val) = element
            .text_value()
            .and_then(|s| s.trim().parse::<f64>().ok())
            .filter(|v| v.is_finite())
    {
        let out = range.min().is_some_and(|lo| val < lo) || range.max().is_some_and(|hi| val > hi);
        if out {
            flags = flags.union(PseudoStateFlags::OUT_OF_RANGE);
        } else {
            flags = flags.union(PseudoStateFlags::IN_RANGE);
        }
    }
    if Intrinsic::from_tag(element.tag()) == Some(Intrinsic::TextInput)
        && element.text_value().is_none_or(str::is_empty)
    {
        flags = flags.union(PseudoStateFlags::PLACEHOLDER_SHOWN);
    }
    let is_empty = !element.children().any(|child| match child {
        SnapshotNode::Element(_) => true,
        SnapshotNode::Text(text) => !text.text().is_empty(),
    });
    if is_empty {
        flags = flags.union(PseudoStateFlags::EMPTY_STATE);
    }
    flags
}

fn collect_focus_ancestors(
    snapshot: &PresentationSnapshot,
    paths: &InteractionPaths,
) -> HashSet<NodeId> {
    let mut set = HashSet::new();
    let Some(target) = snapshot.focus() else {
        return set;
    };
    if paths.focused() == Some(target) {
        for &id in paths.focus_path() {
            set.insert(id);
        }
        return set;
    }
    fn walk(node: &SnapshotNode, target: NodeId, path: &mut Vec<NodeId>) -> bool {
        let SnapshotNode::Element(el) = node else {
            return false;
        };
        path.push(el.id());
        if el.id() == target || el.children().any(|child| walk(child, target, path)) {
            return true;
        }
        path.pop();
        false
    }
    let mut path = Vec::new();
    if snapshot.roots().iter().any(|r| walk(r, target, &mut path)) {
        for id in path {
            set.insert(id);
        }
    }
    set
}

fn effective_hover_members(env: &SceneEnv, paths: &InteractionPaths) -> Vec<NodeId> {
    if paths.hover_path().is_empty() {
        env.hovered().into_iter().collect()
    } else {
        paths.hover_path().to_vec()
    }
}

fn effective_press_members(env: &SceneEnv, paths: &InteractionPaths) -> Vec<NodeId> {
    if paths.press_path().is_empty() {
        env.pressed().into_iter().collect()
    } else {
        paths.press_path().to_vec()
    }
}

fn collect_focus_members_in_tree(
    snapshot: &PresentationSnapshot,
    paths: &InteractionPaths,
    tree: &ElementTree,
    id_to_node: &HashMap<NodeId, CascadeNodeId>,
    node_to_id: &[NodeId],
) -> Vec<NodeId> {
    let Some(target) = snapshot.focus() else {
        return Vec::new();
    };
    if paths.focused() == Some(target) {
        return paths.focus_path().to_vec();
    }
    let mut out = Vec::new();
    let mut cur = id_to_node.get(&target).copied();
    while let Some(nid) = cur {
        if let Some(&id) = node_to_id.get(nid.index()) {
            out.push(id);
        }
        cur = tree.parent(nid);
    }
    out
}

fn push_symmetric_diff(old: &[NodeId], new: &[NodeId], out: &mut Vec<NodeId>) {
    for &id in old {
        if !new.contains(&id) {
            out.push(id);
        }
    }
    for &id in new {
        if !old.contains(&id) {
            out.push(id);
        }
    }
}

#[cfg(test)]
#[path = "cascade_tree_tests.rs"]
mod tests;
