//! 从已提交快照与场景构建平台中立辅助功能树。

use std::collections::{HashMap, HashSet};

use zenui_presentation::{
    NodeId, PresentationSnapshot, SnapshotActions, SnapshotAttr, SnapshotElement, SnapshotLive,
    SnapshotNode, SnapshotSemantics, SnapshotState,
};
use zenui_style::vocabulary::Role;

use crate::layout::geometry::{Rect, Viewport};
use crate::scene::{DecorationKind, Scene};

use super::structure::{band_parents, derive_structure};
use super::{
    AccessibilitySnapshot, AccessibleNode, ControlType, LiveRegion, ScrollGeometry, TextGeometry,
    masked_value, range_value_of, role_control_type,
};

/// 从快照与场景派生一棵只读的中立树。
pub fn build(
    snapshot: &PresentationSnapshot,
    scene: &Scene,
    title: &str,
    window_enabled: bool,
) -> AccessibilitySnapshot {
    let viewport = scene.viewport();
    // 关系目标的名称与描述在同一棵已提交快照里解析一次：`labelled-by` 的
    // 名称与 `described-by` 的 HelpText 都读取目标节点，而不是字符串 id 或
    // 结构位置。目标还必须出现在已提交场景里：关闭的 overlay 子树不在场景
    // 中，它的文本不能经关系读取暴露给辅助技术。
    let in_scene_visibility: HashMap<NodeId, bool> = scene
        .elements()
        .iter()
        .map(|element| (element.id(), element.resolved_style().is_css_visible()))
        .collect();
    // 先按需收集被 `labelled-by` / `described-by` / `error-message` 引用的目标 ID：
    // 绝大多数界面零关系引用时完全跳过 `collect_name_sources`，避免对整棵树做 O(N×depth) 文本拼接。
    let mut referenced_targets = HashSet::new();
    for node in snapshot.roots() {
        collect_referenced_relation_targets(node, &in_scene_visibility, &mut referenced_targets);
    }
    let mut name_sources = HashMap::with_capacity(referenced_targets.len());
    if !referenced_targets.is_empty() {
        for node in snapshot.roots() {
            collect_name_sources(
                node,
                &in_scene_visibility,
                &referenced_targets,
                &mut name_sources,
            );
        }
    }
    let mut builder = TreeBuilder {
        nodes: Vec::new(),
        by_node: HashMap::new(),
        scene,
        window_enabled,
        focus: snapshot.focus(),
        viewport,
        in_scene_visibility: &in_scene_visibility,
        name_sources: &name_sources,
    };
    builder.nodes.push(AccessibleNode {
        node_id: None,
        control_type: ControlType::Window,
        role: None,
        modal: None,
        live: None,
        live_text: String::new(),
        tag: "ZenUIHostWindow",
        name: title.to_owned(),
        automation_id: String::new(),
        access_key: None,
        enabled: window_enabled,
        aria_disabled: false,
        focusable: false,
        focused: false,
        active_descendant: None,
        offscreen: false,
        toggle_state: None,
        indeterminate: None,
        selected: None,
        expanded: None,
        multi_selectable: None,
        required: false,
        invalid: None,
        help_text: None,
        value_text: None,
        has_popup: None,
        current: None,
        range: None,
        selection_container: false,
        level: None,
        position_in_set: None,
        size_of_set: None,
        orientation: None,
        sort_direction: None,
        column_index: None,
        column_count: None,
        grid: None,
        grid_item: None,
        table: None,
        table_item: None,
        actions: SnapshotActions::default(),
        value: None,
        composing: false,
        password: false,
        read_only: false,
        text: None,
        scroll: scroll_geometry(scene, None),
        rect: Rect::new(0.0, 0.0, viewport.width(), viewport.height()),
        parent: None,
        children: Vec::new(),
    });
    for node in snapshot.roots() {
        if let SnapshotNode::Element(element) = node {
            builder.push_element(element, 0);
        }
    }
    // 选择容器由已提交子节点派生：直接子节点声明 `selected` 才让容器暴露
    // Selection。它在子节点全部生成后计算一次，不引入第二份状态。窗口根
    // （下标 0）不是内容容器，不参与选择。
    let containers: Vec<bool> = builder
        .nodes
        .iter()
        .enumerate()
        .map(|(index, node)| {
            index > 0
                && node
                    .children
                    .iter()
                    .any(|child| builder.nodes[*child].selected.is_some())
        })
        .collect();
    for (node, container) in builder.nodes.iter_mut().zip(containers) {
        node.selection_container = container;
    }
    // 结构语义在全部节点生成后按已提交形状派生一次：树层级、集合位置与
    // 表格行列/表头。行带只扩展行数的逻辑范围，虚拟窗口外的行没有节点，
    // 因此这里不保存第二份行状态。
    //
    // 行带顶端是 `role=spacer` 的元素，树构建会跳过它；把行带挂到它的
    // 父节点上，派生扫描在遍历该父节点的子节点时应用已声明的起始行与总行数。
    derive_structure(&mut builder.nodes, &band_parents(snapshot));
    AccessibilitySnapshot {
        nodes: builder.nodes,
        by_node: builder.by_node,
        viewport,
    }
}

struct TreeBuilder<'a> {
    nodes: Vec<AccessibleNode>,
    by_node: HashMap<NodeId, usize>,
    scene: &'a Scene,
    window_enabled: bool,
    focus: Option<NodeId>,
    viewport: Viewport,
    /// 场景元素是否按 CSS `visibility` 可见（缺席表示 `display: none` 或关闭 overlay）。
    in_scene_visibility: &'a HashMap<NodeId, bool>,
    /// 已提交节点的名称文本：`labelled-by` 与 `described-by` 的解析来源。
    name_sources: &'a HashMap<NodeId, String>,
}

impl TreeBuilder<'_> {
    fn push_element(&mut self, element: &SnapshotElement, parent: usize) {
        // `aria-hidden="true"` 与 `inert` 隐藏整个子树，不向辅助技术暴露节点。
        if element.inert() || element.semantics().state(SnapshotState::AriaHidden) == Some(true) {
            return;
        }
        if element.tag() == "view" && element.semantics().role() == Some(Role::Spacer) {
            self.push_children(element, parent);
            return;
        }
        // 装饰图标与图像不产生可访问节点：没有名称、替代文本、动作或显式
        // 角色的内容叶只是视觉细节。`label` 或 `alt` 把叶提升为 Image，
        // 动作或显式角色同样保留节点。
        if is_decorative_content(element) {
            return;
        }
        let id = element.id();
        let Some(scene_element) = self.scene.node(id) else {
            self.push_children(element, parent);
            return;
        };
        if !scene_element.resolved_style().is_css_visible() {
            // `visibility: hidden | collapse` 省略本节点，但仍递归后代，
            // 使声明 `visibility: visible` 的后代正常进入辅助功能树。
            self.push_children(element, parent);
            return;
        }
        let text_input = element.tag() == "text-input";
        let control_type = control_type(element);
        let rect = scene_element.uia_bounds();
        // 密码模式对辅助功能发布逐字符掩码：偏移长度与值一致，
        // ValuePattern/TextPattern 与 UIA 客户端都拿不到明文。
        let value = if text_input {
            let value = element.text_value().unwrap_or_default();
            Some(if element.password() {
                masked_value(value)
            } else {
                value.to_owned()
            })
        } else if element.semantics().role() == Some(Role::Combobox) {
            // 组合框的 Value 是已提交选择的显示文本；它与 Selection 的
            // 选项集合分开，客户端可以只读取摘要而不展开列表。
            element
                .attr("value")
                .and_then(SnapshotAttr::as_text)
                .map(str::to_owned)
        } else {
            None
        };
        let composing = element
            .edit()
            .is_some_and(|edit| edit.composition().is_some());
        let text = text_input.then(|| {
            let edit = element.edit();
            let composition = edit.and_then(|edit| edit.composition());
            TextGeometry {
                caret: composition
                    .map_or_else(|| edit.map_or(0, |edit| edit.caret()), |(_, end)| end),
                selection: if composition.is_some() {
                    None
                } else {
                    edit.and_then(|edit| edit.selection())
                },
                caret_rect: self.scene.caret(id),
                selection_rects: self
                    .scene
                    .decorations()
                    .iter()
                    .filter(|decoration| {
                        decoration.node() == id && decoration.kind() == DecorationKind::Selection
                    })
                    .map(|decoration| decoration.rect())
                    .collect(),
            }
        });
        let semantics = element.semantics();
        let role = semantics.role();
        let live = effective_live_region(&semantics);
        let live_text = if live.is_some() {
            live_text(element, self.in_scene_visibility)
        } else {
            String::new()
        };
        let aria_disabled = element.aria_disabled();
        let index = self.nodes.len();
        self.nodes.push(AccessibleNode {
            node_id: Some(id),
            control_type,
            role,
            modal: semantics.state(SnapshotState::Modal),
            live,
            live_text,
            tag: element.tag(),
            name: accessible_name(element, self.name_sources, self.in_scene_visibility),
            automation_id: element
                .attr("id")
                .and_then(SnapshotAttr::as_text)
                .unwrap_or_default()
                .to_owned(),
            access_key: element.access_key(),
            enabled: !element.disabled() && !aria_disabled && self.window_enabled,
            aria_disabled,
            // `aria-disabled` 遵循 WAI-ARIA `focusableWhenDisabled`：节点逻辑禁用但仍可接收键盘焦点。
            focusable: semantics.focusable() && !element.disabled() && self.window_enabled,
            focused: self.focus == Some(id),
            active_descendant: semantics.relations().and_then(|r| r.active_descendant()),
            offscreen: self.offscreen(rect),
            toggle_state: element.toggle_state(),
            indeterminate: semantics.state(SnapshotState::Indeterminate),
            selected: semantics.state(SnapshotState::Selected),
            expanded: semantics.state(SnapshotState::Expanded),
            multi_selectable: semantics.state(SnapshotState::MultiSelectable),
            required: semantics.state(SnapshotState::Required) == Some(true),
            invalid: semantics.state(SnapshotState::Invalid),
            help_text: described_help(element, self.name_sources),
            value_text: semantics.value_text().map(str::to_owned),
            has_popup: semantics.has_popup().map(str::to_owned),
            current: semantics.current().map(str::to_owned),
            range: range_value_of(element),
            selection_container: false,
            level: semantics.level(),
            position_in_set: semantics
                .pos_in_set()
                .and_then(|pos| i32::try_from(pos).ok()),
            size_of_set: semantics.set_size(),
            orientation: semantics.orientation(),
            sort_direction: semantics.sort_direction(),
            column_index: semantics.column_index(),
            column_count: semantics.column_count(),
            grid: None,
            grid_item: None,
            table: None,
            table_item: None,
            actions: semantics.actions(),
            value,
            composing,
            password: text_input && element.password(),
            read_only: element.read_only(),
            text,
            scroll: scroll_geometry(self.scene, Some(id)),
            rect,
            parent: Some(parent),
            children: Vec::new(),
        });
        self.nodes[parent].children.push(index);
        self.by_node.insert(id, index);
        self.push_children(element, index);
    }

    fn push_children(&mut self, element: &SnapshotElement, parent: usize) {
        for child in element.children() {
            if let SnapshotNode::Element(child) = child {
                self.push_element(child, parent);
            }
        }
    }

    fn offscreen(&self, rect: Rect) -> bool {
        rect.width <= 0.0
            || rect.height <= 0.0
            || rect.x >= self.viewport.width()
            || rect.x + rect.width <= 0.0
            || rect.y >= self.viewport.height()
            || rect.y + rect.height <= 0.0
    }
}

/// 纯装饰内容叶是否应跳过：没有动作、没有非空名称或替代文本，也没有除
/// 展示之外的显式角色。`alt=""` 与 `role="presentation"` 是显式装饰标记。
pub(crate) fn is_decorative_content(element: &SnapshotElement) -> bool {
    matches!(element.tag(), "icon" | "image")
        && element.semantics().actions().is_empty()
        && element.label().is_none_or(|label| label.trim().is_empty())
        && element
            .attr("alt")
            .and_then(SnapshotAttr::as_text)
            .is_none_or(|alt| alt.trim().is_empty())
        && matches!(
            element.semantics().role(),
            None | Some(Role::Presentation | Role::None)
        )
}

/// 场景中某容器的滚动几何；容器不存在或两轴都不可滚动时为 `None`。
fn scroll_geometry(scene: &Scene, node: Option<NodeId>) -> Option<ScrollGeometry> {
    let container = scene.scroll_container(node)?;
    let geometry = ScrollGeometry::from_container(container);
    geometry.is_scrollable().then_some(geometry)
}

/// 已提交节点的名称文本：先 `label`，再子树文本。
///
/// 关系目标（`labelled-by`/`described-by`）指向的是元素而不是文本；
/// 目标自身的 `label` 与内容共同构成它提供给其他节点的文本。
pub(super) fn relation_text(
    element: &SnapshotElement,
    visibility: &HashMap<NodeId, bool>,
) -> Option<String> {
    if let Some(label) = element.label() {
        let label = label.trim();
        if !label.is_empty() {
            return Some(label.to_owned());
        }
    }
    let text = live_text(element, visibility);
    (!text.trim().is_empty()).then(|| text.trim().to_owned())
}

fn collect_referenced_relation_targets(
    node: &SnapshotNode,
    visibility: &HashMap<NodeId, bool>,
    targets: &mut HashSet<NodeId>,
) {
    let SnapshotNode::Element(element) = node else {
        return;
    };
    if !visibility.contains_key(&element.id()) {
        return;
    }
    let semantics = element.semantics();
    if let Some(relations) = semantics.relations() {
        targets.extend(relations.labelled_by_all().iter().copied());
        targets.extend(relations.described_by_all().iter().copied());
        if let Some(err) = relations.error_message() {
            targets.insert(err);
        }
    }
    for child in element.children() {
        collect_referenced_relation_targets(child, visibility, targets);
    }
}

pub(super) fn collect_name_sources(
    node: &SnapshotNode,
    visibility: &HashMap<NodeId, bool>,
    targets: &HashSet<NodeId>,
    sources: &mut HashMap<NodeId, String>,
) {
    let SnapshotNode::Element(element) = node else {
        return;
    };
    let Some(&css_visible) = visibility.get(&element.id()) else {
        // 关闭的 overlay 或 `display: none` 子树整棵不在场景里，后代同样不可见。
        return;
    };
    if css_visible
        && targets.contains(&element.id())
        && let Some(text) = relation_text(element, visibility)
    {
        sources.insert(element.id(), text);
    }
    for child in element.children() {
        collect_name_sources(child, visibility, targets, sources);
    }
}

/// `described-by` 与（无效时的）`error-message` 目标的已解析文本拼接；全部缺失或为空时为 `None`。
pub(super) fn described_help(
    element: &SnapshotElement,
    sources: &HashMap<NodeId, String>,
) -> Option<String> {
    let semantics = element.semantics();
    let relations = semantics.relations()?;
    let mut parts: Vec<&str> = Vec::new();
    for target in relations.described_by_all() {
        if let Some(text) = sources
            .get(target)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
        {
            parts.push(text);
        }
    }
    if semantics.state(SnapshotState::Invalid) == Some(true)
        && let Some(err_target) = relations.error_message()
        && !relations.described_by_all().contains(&err_target)
        && let Some(text) = sources
            .get(&err_target)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
    {
        parts.push(text);
    }
    (!parts.is_empty()).then(|| parts.join(" "))
}

/// 元素的辅助技术名称。
///
/// 顺序：自身 `label` → `labelled-by` 全部有序目标的已提交文本拼接 → 实时区域内容 →
/// 直接文本子节点 → `alt`。关系目标优先于控件内容，因为字段控件的内容
/// 通常是值而不是名称。
pub(super) fn accessible_name(
    element: &SnapshotElement,
    sources: &HashMap<NodeId, String>,
    visibility: &HashMap<NodeId, bool>,
) -> String {
    if let Some(label) = element.label() {
        let label = label.trim();
        if !label.is_empty() {
            return label.to_owned();
        }
    }
    let semantics = element.semantics();
    if let Some(relations) = semantics.relations() {
        let joined: Vec<&str> = relations
            .labelled_by_all()
            .iter()
            .filter_map(|target| {
                sources
                    .get(target)
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
            })
            .collect();
        if !joined.is_empty() {
            return joined.join(" ");
        }
    }
    // 实时区域的名称来自其内容：`status`/`alert` 或显式 `aria-live` 通常只包含文本子节点，
    // 名称是读屏收到 LiveRegionChanged 后朗读的主要属性。
    if effective_live_region(&semantics).is_some() {
        let text = live_text(element, visibility);
        if !text.is_empty() {
            return text;
        }
    }
    let text = element.text();
    let text = text.trim();
    if !text.is_empty() {
        return text.to_owned();
    }
    // 图像的 Name 优先来自 `label`，其次是替代文本 `alt`；两者都不存在时
    // 节点通常已被装饰规则跳过。
    element
        .attr("alt")
        .and_then(SnapshotAttr::as_text)
        .map(str::trim)
        .unwrap_or_default()
        .to_owned()
}

/// 语义与角色派生的最终实时区域优先级（显式 `aria-live` 优先于角色默认值）。
fn effective_live_region(semantics: &SnapshotSemantics) -> Option<LiveRegion> {
    if let Some(explicit) = semantics.live() {
        return match explicit {
            SnapshotLive::Off => None,
            SnapshotLive::Polite => Some(LiveRegion::Polite),
            SnapshotLive::Assertive => Some(LiveRegion::Assertive),
        };
    }
    live_region(semantics.role())
}

/// 角色派生的实时区域优先级；没有实时语义的角色不产生 LiveSetting。
pub(super) fn live_region(role: Option<Role>) -> Option<LiveRegion> {
    match role {
        Some(Role::Status) => Some(LiveRegion::Polite),
        Some(Role::Alert) => Some(LiveRegion::Assertive),
        _ => None,
    }
}

/// 实时区域的播报文本：子树全部可见文本按出现顺序以空格连接，空时回退到 label。
///
/// 读屏播报的是内容而不是名称；容器带 `label` 且没有文本内容时，label 是
/// 唯一可播报的文本。
pub(super) fn live_text(element: &SnapshotElement, visibility: &HashMap<NodeId, bool>) -> String {
    let mut segments = Vec::new();
    collect_live_text(element, true, visibility, &mut segments);
    if segments.is_empty() {
        return element
            .label()
            .map(str::trim)
            .unwrap_or_default()
            .to_owned();
    }
    segments.join(" ")
}

fn collect_live_text(
    element: &SnapshotElement,
    self_visible: bool,
    visibility: &HashMap<NodeId, bool>,
    segments: &mut Vec<String>,
) {
    for child in element.children() {
        match child {
            SnapshotNode::Text(text) if self_visible => {
                let trimmed = text.text().trim();
                if !trimmed.is_empty() {
                    segments.push(trimmed.to_owned());
                }
            }
            SnapshotNode::Text(_) => {}
            SnapshotNode::Element(child) => {
                if let Some(&child_visible) = visibility.get(&child.id()) {
                    collect_live_text(child, child_visible, visibility, segments);
                }
            }
        }
    }
}

/// 元素的控制类型：显式类型化角色优先，intrinsic 标签提供默认值。
pub(super) fn control_type(element: &SnapshotElement) -> ControlType {
    element
        .semantics()
        .role()
        .map_or_else(|| intrinsic_control_type(element.tag()), role_control_type)
}

/// 没有角色时，intrinsic 标签的控制类型；容器类 intrinsic 归入分组。
fn intrinsic_control_type(tag: &str) -> ControlType {
    match tag {
        "button" => ControlType::Button,
        "checkbox" => ControlType::CheckBox,
        "text-input" => ControlType::Edit,
        "icon" | "image" => ControlType::Image,
        "text" => ControlType::Text,
        "form" | "view" | "overlay" => ControlType::Group,
        _ => ControlType::Custom,
    }
}
