//! 保留式级联元素树（[`RetainedCascadeTree`]）与环境桥。
//!
//! 长期随 `RetainedLayout` 持有 [`ElementTree`]：快照拓扑未变时，悬停/按下/焦点与
//! `@container` 尺寸测量均通过 `ElementTree::node_mut` 就地更新受影响节点事实，
//! 不重建整棵树；快照拓扑变化时整体重建以保持 `TreeIndex` 一致。
//! 当整份快照没有任何元素携带已编译级联表或动态 `InlineDecl` 时，快速路径跳过
//! 全部级联树构建，确保纯旧路径零开销且黄金基线零漂移。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use zenui_presentation::{
    Appearance, NodeId, PresentationKey, PresentationSnapshot, SnapshotAttr, SnapshotElement,
    SnapshotNode, SnapshotOrientation, SnapshotSortDirection, SnapshotState, SnapshotValue,
};
use zenui_style::cascade::{
    CapabilityMatrix, CascadeDirection, ColorSchemePref, ComputedStyle, ContainerTypeFact,
    ContainerTypeVal, ContrastPref, ElementTree, Environment, Facts, FixedFactor, FixedPx,
    ForcedColorsPref, NodeFacts, NodeId as CascadeNodeId, PseudoStateFlags, ReducedMotionPref,
    SystemColorPalette,
};
use zenui_style::vocabulary::{Intrinsic as VocabIntrinsic, Role};
use zenui_style::{Cursor, Direction};

use crate::layout::geometry::Viewport;

use super::conditions::ContainerMeasure;
use super::interaction::{InteractionPaths, SceneEnv, hovered_path_contains, press_path_contains};
use super::style::Intrinsic;

/// 保留在 `RetainedLayout` 中的级联元素树与键映射。
pub(super) struct RetainedCascadeTree {
    tree: Arc<ElementTree>,
    key_to_node: HashMap<PresentationKey, CascadeNodeId>,
    id_to_node: HashMap<NodeId, CascadeNodeId>,
    /// 当前快照是否存在至少一个走新级联引擎的元素。
    any_cascade: bool,
    /// 已解析的级联计算样式缓存（按 `PresentationKey` 索引），供父子继承与增量刷新读取。
    computed: HashMap<PresentationKey, Arc<ComputedStyle>>,
}

impl RetainedCascadeTree {
    /// 空的占位级联树（用于纯旧路径快照，零节点分配）。
    pub(super) fn empty() -> Self {
        Self {
            tree: Arc::new(ElementTree::new()),
            key_to_node: HashMap::new(),
            id_to_node: HashMap::new(),
            any_cascade: false,
            computed: HashMap::new(),
        }
    }

    /// 检查快照是否包含至少一个需要新级联引擎的元素。
    pub(super) fn snapshot_uses_cascade(snapshot: &PresentationSnapshot) -> bool {
        snapshot.elements().any(element_uses_cascade)
    }

    /// 从完整快照构建保留级联树；纯旧路径快照直接返回零开销空树。
    pub(super) fn build(
        snapshot: &PresentationSnapshot,
        env: &SceneEnv,
        paths: &InteractionPaths,
    ) -> Self {
        if !Self::snapshot_uses_cascade(snapshot) {
            return Self::empty();
        }
        let focus_ancestors = collect_focus_ancestors(snapshot, paths);
        let mut tree = ElementTree::new();
        let mut key_to_node = HashMap::new();
        let mut id_to_node = HashMap::new();
        for root in snapshot.roots() {
            if let SnapshotNode::Element(element) = root {
                insert_subtree(
                    element,
                    None,
                    snapshot,
                    env,
                    paths,
                    &focus_ancestors,
                    &mut tree,
                    &mut key_to_node,
                    &mut id_to_node,
                );
            }
        }
        Self {
            tree: Arc::new(tree),
            key_to_node,
            id_to_node,
            any_cascade: true,
            computed: HashMap::new(),
        }
    }

    /// 本树是否启用了新级联引擎。
    pub(super) const fn is_active(&self) -> bool {
        self.any_cascade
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

    /// 读取父节点的已缓存计算样式（供子元素构造 `Inherited::from_parent`）。
    pub(super) fn computed(&self, key: PresentationKey) -> Option<&ComputedStyle> {
        self.computed.get(&key).map(Arc::as_ref)
    }

    /// 写入某元素的已缓存计算样式，并在容器类型或名称变化时同步回 `NodeFacts`。
    ///
    /// - 旧 `class="container"` / `class="container-size"` 已通过 `LegacyCoexistence::container_type`
    ///   进入单源级联决胜，`style.props.container_type` 即最终生效容器类型；
    /// - 字体与行高度量经 `Inherited` 无损向下传播，不回写 `NodeFacts`，避免跨帧陈旧值与定点量化漂移。
    pub(super) fn set_computed(&mut self, key: PresentationKey, style: ComputedStyle) {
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
        if let Some(&node_id) = self.key_to_node.get(&key) {
            let needs_update = self.tree.node(node_id).is_some_and(|f| {
                f.container_type != container_type || f.container_names != container_names
            });
            if needs_update && let Some(facts) = Arc::make_mut(&mut self.tree).node_mut(node_id) {
                facts.container_type = container_type;
                facts.container_names = container_names;
            }
        }
        self.computed.insert(key, Arc::new(style));
    }

    /// 全树自顶向下重解析前仅清空样式缓存：不预改写 `ElementTree`，确保不变容器链复用既有 `TreeIndex`。
    pub(super) fn prepare_top_down_refresh(&mut self) {
        if !self.any_cascade {
            return;
        }
        self.computed.clear();
    }

    /// 按当前快照与交互环境就地同步全部元素的伪类状态（零拓扑重建）。
    pub(super) fn sync_interaction_states(
        &mut self,
        snapshot: &PresentationSnapshot,
        env: &SceneEnv,
        paths: &InteractionPaths,
    ) {
        if !self.any_cascade {
            return;
        }
        let focus_ancestors = collect_focus_ancestors(snapshot, paths);
        let mut updates: Vec<(CascadeNodeId, PseudoStateFlags)> = Vec::new();
        for element in snapshot.elements() {
            let Some(&node_id) = self.key_to_node.get(&element.key()) else {
                continue;
            };
            let is_root = self.tree.parent(node_id).is_none();
            let states =
                compute_pseudo_states(element, is_root, snapshot, env, paths, &focus_ancestors);
            if self.tree.node(node_id).is_some_and(|f| f.states != states) {
                updates.push((node_id, states));
            }
        }
        if !updates.is_empty() {
            let tree = Arc::make_mut(&mut self.tree);
            for (node_id, states) in updates {
                if let Some(facts) = tree.node_mut(node_id) {
                    facts.states = states;
                }
            }
        }
    }

    /// 就地更新单个变化元素的属性、class 列表与状态（无拓扑增删时复用整棵树）。
    pub(super) fn sync_element_facts(
        &mut self,
        element: &SnapshotElement,
        snapshot: &PresentationSnapshot,
        env: &SceneEnv,
        paths: &InteractionPaths,
    ) {
        if !self.any_cascade {
            return;
        }
        let Some(&node_id) = self.key_to_node.get(&element.key()) else {
            return;
        };
        let is_root = self.tree.parent(node_id).is_none();
        let focus_ancestors = collect_focus_ancestors(snapshot, paths);
        let fresh = build_node_facts(element, is_root, snapshot, env, paths, &focus_ancestors);
        let existing_container = self.tree.node(node_id).map(|f| {
            (
                f.container_type,
                f.container_names.clone(),
                f.container_size,
            )
        });
        if let Some(facts) = Arc::make_mut(&mut self.tree).node_mut(node_id) {
            *facts = fresh;
            if let Some((ctype, names, size)) = existing_container {
                facts.container_type = ctype;
                facts.container_names = names;
                facts.container_size = size;
            }
        }
    }

    /// 将 `@container` 第一次布局测量到的内容盒尺寸回写到对应容器节点的 [`NodeFacts`]，
    /// 并返回是否至少有一个节点的 `container_size` 发生了变化。
    pub(super) fn apply_container_measures(
        &mut self,
        measures: &HashMap<NodeId, ContainerMeasure>,
    ) -> bool {
        if !self.any_cascade {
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
            if let Some(facts) = tree.node_mut(node_id) {
                facts.container_size = size;
            }
        }
        true
    }

    /// 清除全部容器节点上缓存的测量尺寸（用于条件循环报错后强制下次重算）。
    pub(super) fn clear_container_measures(&mut self) {
        if !self.any_cascade {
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
                if let Some(facts) = tree.node_mut(node_id) {
                    facts.container_size = None;
                }
            }
        }
    }
}

/// 单个元素自身是否携带已编译级联表或动态 `InlineDecl`。
pub(super) fn element_uses_cascade(element: &SnapshotElement) -> bool {
    element.style_set().has_compiled_cascade() || !element.inline_decls().is_empty()
}

/// 从 `PresentationSnapshot`、`Viewport` 与 `SceneEnv` 构造级联求值 [`Environment`]。
pub(super) fn build_cascade_environment(
    snapshot: &PresentationSnapshot,
    viewport: Viewport,
    env: &SceneEnv,
) -> Environment {
    let dark = snapshot.appearance() == Appearance::Dark;
    let color_scheme = if dark {
        ColorSchemePref::Dark
    } else {
        ColorSchemePref::Light
    };
    let system_colors = if dark {
        SystemColorPalette::dark()
    } else {
        SystemColorPalette::light()
    };
    let direction = match env.direction() {
        Direction::Ltr => CascadeDirection::Ltr,
        Direction::Rtl => CascadeDirection::Rtl,
    };
    let reduced_motion = if env.reduced_motion() {
        ReducedMotionPref::Reduce
    } else {
        ReducedMotionPref::NoPreference
    };
    // 系统高对比度在 ZenUI 中由 `env.theme()`（高对比度调色板）映射到主题变量，
    // 明确不改写作者字面色，因此仅映射为 `prefers-contrast: more`，不激活 `forced-colors` 覆写。
    let contrast = if env.high_contrast() {
        ContrastPref::More
    } else {
        ContrastPref::NoPreference
    };
    let forced_colors = ForcedColorsPref::None;
    let text_scale = FixedFactor::from_f64(f64::from(env.text_scale_percent()) / 100.0);
    let theme_vars = Arc::new(env.theme().to_cascade_theme_vars());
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
        theme_vars,
        capability: CapabilityMatrix::CURRENT,
        ..Environment::default()
    }
}

#[allow(clippy::too_many_arguments)]
fn insert_subtree(
    element: &SnapshotElement,
    parent: Option<CascadeNodeId>,
    snapshot: &PresentationSnapshot,
    env: &SceneEnv,
    paths: &InteractionPaths,
    focus_ancestors: &HashSet<NodeId>,
    tree: &mut ElementTree,
    key_to_node: &mut HashMap<PresentationKey, CascadeNodeId>,
    id_to_node: &mut HashMap<NodeId, CascadeNodeId>,
) {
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
    key_to_node.insert(element.key(), node_id);
    id_to_node.insert(element.id(), node_id);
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
            );
        }
    }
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
            SnapshotValue::Text(s) => {
                attrs.insert(attr.name().to_ascii_lowercase(), s.to_owned());
            }
            SnapshotValue::Bool(true) => {
                attrs.insert(attr.name().to_ascii_lowercase(), String::new());
            }
            SnapshotValue::Bool(false) => {}
        }
    }
    project_semantics_attrs(element, &mut attrs);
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

/// 将类型化无障碍语义投影为对应标准属性，使 `[aria-*]` 与 `[role="..."]` 选择器可直接命中。
fn project_semantics_attrs(element: &SnapshotElement, attrs: &mut BTreeMap<String, String>) {
    let sem = element.semantics();
    if let Some(role) = sem.role() {
        attrs
            .entry("role".to_owned())
            .or_insert_with(|| role.name().to_owned());
    }
    let bool_state = |state: SnapshotState, name: &str, attrs: &mut BTreeMap<String, String>| {
        if let Some(v) = sem.state(state) {
            attrs
                .entry(name.to_owned())
                .or_insert_with(|| if v { "true" } else { "false" }.to_owned());
        }
    };
    bool_state(SnapshotState::Expanded, "aria-expanded", attrs);
    bool_state(SnapshotState::Selected, "aria-selected", attrs);
    bool_state(SnapshotState::Pressed, "aria-pressed", attrs);
    bool_state(SnapshotState::Invalid, "aria-invalid", attrs);
    bool_state(SnapshotState::ReadOnly, "aria-readonly", attrs);
    bool_state(SnapshotState::Required, "aria-required", attrs);
    bool_state(SnapshotState::Modal, "aria-modal", attrs);
    if sem.state(SnapshotState::Indeterminate) == Some(true) {
        attrs
            .entry("aria-checked".to_owned())
            .or_insert_with(|| "mixed".to_owned());
    } else if let Some(checked) = sem.state(SnapshotState::Checked) {
        attrs
            .entry("aria-checked".to_owned())
            .or_insert_with(|| if checked { "true" } else { "false" }.to_owned());
    }
    if element.disabled() {
        attrs
            .entry("aria-disabled".to_owned())
            .or_insert_with(|| "true".to_owned());
    }
    if let Some(orient) = sem.orientation() {
        let val = match orient {
            SnapshotOrientation::Horizontal => "horizontal",
            SnapshotOrientation::Vertical => "vertical",
        };
        attrs
            .entry("aria-orientation".to_owned())
            .or_insert_with(|| val.to_owned());
    }
    if let Some(sort) = sem.sort_direction() {
        let val = match sort {
            SnapshotSortDirection::Ascending => "ascending",
            SnapshotSortDirection::Descending => "descending",
        };
        attrs
            .entry("aria-sort".to_owned())
            .or_insert_with(|| val.to_owned());
    }
    // 语义状态同时投影为 `data-state` 属性事实（显式 `data:state` 优先不被覆盖），
    // 使 `[data-state="open"]` 与 Tailwind `data-[state=open]:` 变体直接匹配类型化语义。
    let projected_state = if let Some(expanded) = sem.state(SnapshotState::Expanded) {
        Some(if expanded { "open" } else { "closed" })
    } else if sem.state(SnapshotState::Indeterminate) == Some(true) {
        Some("indeterminate")
    } else if let Some(checked) = sem.state(SnapshotState::Checked) {
        Some(if checked { "checked" } else { "unchecked" })
    } else if let Some(pressed) = sem.state(SnapshotState::Pressed) {
        Some(if pressed { "on" } else { "off" })
    } else if let Some(selected) = sem.state(SnapshotState::Selected) {
        Some(if selected { "active" } else { "inactive" })
    } else {
        None
    };
    if let Some(state_str) = projected_state {
        attrs
            .entry("data-state".to_owned())
            .or_insert_with(|| state_str.to_owned());
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{Scene, SceneCache};
    use zenui_presentation::{NodeRef, PresentationDelta, SnapshotSemantics};
    use zenui_style::StyleList;
    use zenui_style::cascade::{CompiledSheet, Compose, ComposeInput, InlineDecl, Sheet, SheetRef};

    #[test]
    fn unchanged_container_chain_retained_refresh_never_mutates_element_tree_or_rebuilds_index() {
        let nid = |slot: u32| NodeId::mint(1, NodeRef::new(slot, 1).expect("nonzero gen"));
        let leaf_sheet = CompiledSheet::parse_css(
            "@container (min-width: 1px) { view[data-leaf] { opacity: 0.5; } }",
            CapabilityMatrix::CURRENT,
        )
        .expect("leaf cq");
        let mut compose = ComposeInput::new();
        compose.push_scope(SheetRef::new(
            Sheet::try_intern_compiled(leaf_sheet).expect("intern"),
        ));
        let leaf_ss = Compose::run(compose).expect("compose");

        let build_chain = |rev: u64, appearance: Appearance| {
            let mut node = SnapshotNode::Element(
                SnapshotElement::new(
                    nid(33),
                    "view",
                    vec![SnapshotAttr::new(
                        "data-leaf",
                        SnapshotValue::Text(String::new()),
                    )],
                    StyleList::default(),
                    None,
                    SnapshotSemantics::default(),
                    Vec::new(),
                )
                .with_style_set(leaf_ss)
                .with_inline_decls(
                    InlineDecl::parse_css("width: 1px; height: 1px", CapabilityMatrix::CURRENT)
                        .expect("leaf size"),
                ),
            );
            for slot in (1..=32u32).rev() {
                node = SnapshotNode::Element(
                    SnapshotElement::new(
                        nid(slot),
                        "view",
                        Vec::new(),
                        StyleList::default(),
                        None,
                        SnapshotSemantics::default(),
                        vec![node],
                    )
                    .with_inline_decls(
                        InlineDecl::parse_css(
                            "container-type: inline-size; width: 100px; height: 10px",
                            CapabilityMatrix::CURRENT,
                        )
                        .expect("container decl"),
                    ),
                );
            }
            PresentationSnapshot::new(vec![node], None, appearance, Vec::new(), rev)
        };

        let mut cache = SceneCache::new();
        let env = SceneEnv::default();
        let viewport = Viewport::new(200.0, 200.0, 1.0).expect("viewport");
        let snap1 = build_chain(1, Appearance::Light);
        let scene1 = Scene::build_cached(
            &snap1,
            viewport,
            &env,
            &InteractionPaths::default(),
            &mut cache,
        )
        .expect("frame 1");
        assert_eq!(
            scene1.node(nid(33)).unwrap().resolved_style().opacity(),
            0.5
        );

        // 额外持有一份 `Arc<ElementTree>`：若 Frame 2 增量刷新对 32 个不变容器中的任何一个调用 `node_mut`，
        // `Arc::make_mut` 都会分配新树并导致 `Arc::ptr_eq` 失败（同时避免 O(N²) `TreeIndex` 重建）。
        let tree_before = cache.cascade_tree_arc().expect("active cascade tree");
        let snap2 = build_chain(2, Appearance::Dark);
        let delta = PresentationDelta::between(&snap1, &snap2).expect("appearance delta");
        let scene2 = Scene::build_cached_with_delta(
            &snap2,
            Some(&delta),
            viewport,
            &env,
            &InteractionPaths::default(),
            &mut cache,
        )
        .expect("frame 2");
        assert_eq!(scene2.layout_stats().full_rebuilds(), 0);
        assert_eq!(
            scene2.node(nid(33)).unwrap().resolved_style().opacity(),
            0.5
        );
        let tree_after = cache.cascade_tree_arc().expect("active cascade tree");
        assert!(
            Arc::ptr_eq(&tree_before, &tree_after),
            "appearance-only retained refresh over unchanged containers must not mutate ElementTree or rebuild TreeIndex"
        );
    }
}
