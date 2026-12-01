//! 平台中立的辅助功能树。
//!
//! 树从已提交快照与同一份场景派生：角色、名称、AutomationId、启用/可聚焦/
//! 焦点/离屏、toggle、动作、值、组合状态及文本几何。它不分配 UIA provider
//! id，也不接触 COM；Windows 宿主在它之上附加 provider 身份与物理坐标。

use std::collections::HashMap;

use zenui_presentation::{
    NodeId, PresentationSnapshot, SnapshotAction, SnapshotActions, SnapshotAttr, SnapshotElement,
    SnapshotNode,
};
use zenui_style::vocabulary::Role;

use crate::layout::geometry::{Rect, Viewport};
use crate::scene::{DecorationKind, Scene};

/// UIA 控制类型中本框架使用的最小子集。
///
/// Windows 宿主把每个 variant 一对一映射到同名的 `UIA_*ControlTypeId`；
/// [`ControlType::Custom`] 是 UIA 没有专用类型的已知角色（例如表格单元格）的
/// 显式归属。角色到控制类型的映射对 [`Role`] 穷举，见 [`role_control_type`]。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlType {
    /// 窗口根。
    Window,
    /// 分组容器。
    Group,
    /// 工具栏。
    ToolBar,
    /// 列表容器。
    List,
    /// 列表项。
    ListItem,
    /// 只读文本。
    Text,
    /// 按钮；UIA 没有开关类型，开关角色也映射到这里。
    Button,
    /// 复选框。
    CheckBox,
    /// 文本输入。
    Edit,
    /// 没有专用 UIA 类型的标签或单元格。
    Custom,
    /// 单选按钮。
    RadioButton,
    /// 文本输入与弹出列表的组合控件。
    ComboBox,
    /// 标签条容器。
    Tab,
    /// 标签条中的一个标签。
    TabItem,
    /// 对话框、警报区、标签页内容或可滚动视口。
    Pane,
    /// 提示气泡。
    ToolTip,
    /// 任务进度。
    ProgressBar,
    /// 范围取值滑块。
    Slider,
    /// 树形容器。
    Tree,
    /// 树中的一项。
    TreeItem,
    /// 表格容器。
    Table,
    /// 表格或网格中的一行。
    DataItem,
    /// 导航链接。
    Hyperlink,
    /// 菜单容器。
    Menu,
    /// 菜单中的一项。
    MenuItem,
    /// 分隔条。
    Separator,
    /// 状态栏。
    StatusBar,
    /// 图像。
    Image,
}

/// 语义角色对应的 UIA 控制类型。
///
/// 映射对 [`Role`] 穷举：新增角色会让本函数编译失败，直到给出映射。UIA 没有
/// 开关、标题与对话框的专用类型：`switch` 归入
/// [`ControlType::Button`]，`heading` 归入 [`ControlType::Text`]，对话框、
/// 警报区、标签页内容与滚动视口归入 [`ControlType::Pane`]。`row` 与 `cell`
/// 都使用 [`ControlType::DataItem`]，UIA 的该类型明确覆盖表格行与单元格。
/// `spacer` 在树构建时被跳过，不会产生节点；它的映射只为穷举完整。
pub fn role_control_type(role: Role) -> ControlType {
    match role {
        Role::Presentation => ControlType::Group,
        Role::Button => ControlType::Button,
        Role::Checkbox => ControlType::CheckBox,
        Role::Radio => ControlType::RadioButton,
        Role::Switch => ControlType::Button,
        Role::Combobox => ControlType::ComboBox,
        Role::List => ControlType::List,
        Role::ListItem => ControlType::ListItem,
        Role::TabList => ControlType::Tab,
        Role::Tab => ControlType::TabItem,
        Role::TabPanel => ControlType::Pane,
        Role::Dialog => ControlType::Pane,
        Role::AlertDialog => ControlType::Pane,
        Role::Tooltip => ControlType::ToolTip,
        Role::ProgressBar => ControlType::ProgressBar,
        Role::Slider => ControlType::Slider,
        Role::Separator => ControlType::Separator,
        Role::Group => ControlType::Group,
        Role::Toolbar => ControlType::ToolBar,
        Role::Text => ControlType::Text,
        Role::Heading => ControlType::Text,
        Role::Status => ControlType::StatusBar,
        Role::Alert => ControlType::Pane,
        Role::Tree => ControlType::Tree,
        Role::TreeItem => ControlType::TreeItem,
        Role::Table => ControlType::Table,
        Role::Row => ControlType::DataItem,
        Role::Cell => ControlType::DataItem,
        Role::ScrollView => ControlType::Pane,
        Role::Image => ControlType::Image,
        Role::Link => ControlType::Hyperlink,
        Role::Menu => ControlType::Menu,
        Role::MenuItem => ControlType::MenuItem,
        Role::Main => ControlType::Group,
        Role::Spacer => ControlType::Custom,
    }
}

/// 元素的类型化角色；旧属性快照的兼容读取集中在这里。
///
/// 运行时快照在构建时已经把登记的 `role` 属性投影成类型化角色。手工构造的
/// 快照可能只带旧字符串属性：类型化角色缺失时按同一张 [`Role`] 登记表解析，
/// 未登记名称不产生角色。类型化角色存在时旧属性不参与，场景与辅助功能树因此
/// 读同一个来源。
pub(crate) fn semantic_role(element: &SnapshotElement) -> Option<Role> {
    element.semantics().role().or_else(|| {
        element
            .attr("role")
            .and_then(SnapshotAttr::as_text)
            .and_then(|name| Role::from_name(name).ok())
    })
}

/// 一个窗口的只读辅助功能树。
#[derive(Debug)]
pub struct AccessibilitySnapshot {
    nodes: Vec<AccessibleNode>,
    by_node: HashMap<NodeId, usize>,
    viewport: Viewport,
    content_height: f32,
    scroll: i32,
    max_scroll: i32,
}

/// 树中一个可访问节点；根节点没有 `NodeId`。
#[derive(Debug)]
pub struct AccessibleNode {
    node_id: Option<NodeId>,
    control_type: ControlType,
    tag: &'static str,
    name: String,
    automation_id: String,
    enabled: bool,
    focusable: bool,
    focused: bool,
    offscreen: bool,
    toggle_state: Option<bool>,
    actions: SnapshotActions,
    value: Option<String>,
    composing: bool,
    text: Option<TextGeometry>,
    rect: Rect,
    parent: Option<usize>,
    children: Vec<usize>,
}

/// 文本输入的选区与字符几何。
#[derive(Clone, Debug, PartialEq)]
pub struct TextGeometry {
    caret: usize,
    selection: Option<(usize, usize)>,
    caret_rect: Option<Rect>,
    selection_rects: Vec<Rect>,
}

impl TextGeometry {
    /// 已提交值中的 caret 字符偏移。
    pub const fn caret(&self) -> usize {
        self.caret
    }

    /// 归一化 selection；组合中为空。
    pub const fn selection(&self) -> Option<(usize, usize)> {
        self.selection
    }

    /// caret 的逻辑矩形。
    pub const fn caret_rect(&self) -> Option<Rect> {
        self.caret_rect
    }

    /// selection 的逻辑矩形，按字符顺序。
    pub fn selection_rects(&self) -> &[Rect] {
        &self.selection_rects
    }
}

/// 发布树的垂直滚动几何。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollGeometry {
    viewport_height: f32,
    content_height: f32,
    offset: i32,
    max_offset: i32,
}

impl ScrollGeometry {
    /// 当前发布场景的滚动度量。
    pub const fn new(
        viewport_height: f32,
        content_height: f32,
        offset: i32,
        max_offset: i32,
    ) -> Self {
        Self {
            viewport_height,
            content_height,
            offset,
            max_offset,
        }
    }

    /// 最大垂直偏移。
    pub const fn max_offset(&self) -> i32 {
        self.max_offset
    }

    /// 内容是否可垂直滚动。
    pub const fn vertically_scrollable(&self) -> bool {
        self.max_offset > 0
    }

    /// 视口占内容高度的百分比。
    pub fn vertical_view_size(&self) -> f64 {
        if self.content_height <= 0.0 {
            return 100.0;
        }
        (f64::from(self.viewport_height) / f64::from(self.content_height) * 100.0).clamp(0.0, 100.0)
    }

    /// 已应用偏移占最大偏移的百分比；不可滚动时为 `None`。
    pub fn vertical_scroll_percent(&self) -> Option<f64> {
        (self.max_offset > 0).then(|| {
            (f64::from(self.offset) / f64::from(self.max_offset) * 100.0).clamp(0.0, 100.0)
        })
    }
}

impl AccessibilitySnapshot {
    /// 根窗口节点。
    pub fn root(&self) -> &AccessibleNode {
        &self.nodes[0]
    }

    /// 按 Node ID 查找节点。
    pub fn node(&self, id: NodeId) -> Option<&AccessibleNode> {
        self.by_node.get(&id).map(|index| &self.nodes[*index])
    }

    /// 节点数量，包含根。
    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    /// 按前序（先序）遍历全部节点。
    pub fn iter(&self) -> impl Iterator<Item = &AccessibleNode> {
        self.nodes.iter()
    }

    /// 某节点的子节点；`node` 必须来自本树。
    pub fn children<'a>(
        &'a self,
        node: &'a AccessibleNode,
    ) -> impl Iterator<Item = &'a AccessibleNode> {
        node.children.iter().map(|index| &self.nodes[*index])
    }

    /// 按名称查找节点；测试与验收使用。
    pub fn find_name(&self, name: &str) -> Option<&AccessibleNode> {
        self.nodes.iter().find(|node| node.name == name)
    }

    /// 发布时的视口。
    pub const fn viewport(&self) -> Viewport {
        self.viewport
    }

    /// 发布时的垂直滚动几何。
    pub const fn scroll_geometry(&self) -> ScrollGeometry {
        ScrollGeometry::new(
            self.viewport.height(),
            self.content_height,
            self.scroll,
            self.max_scroll,
        )
    }
}

impl AccessibleNode {
    /// 对应的 Node ID；根节点为 `None`。
    pub const fn node_id(&self) -> Option<NodeId> {
        self.node_id
    }

    /// UIA 控制类型。
    pub const fn control_type(&self) -> ControlType {
        self.control_type
    }

    /// intrinsic 标签；根节点是宿主窗口类名。
    pub const fn tag(&self) -> &'static str {
        self.tag
    }

    /// UIA 名称：优先 trim 后的 `aria:label`，否则 trim 后的可见文本。
    pub fn name(&self) -> &str {
        &self.name
    }

    /// `id` 属性映射的 AutomationId。
    pub fn automation_id(&self) -> &str {
        &self.automation_id
    }

    /// 元素与窗口都启用时为真。
    pub const fn enabled(&self) -> bool {
        self.enabled
    }

    /// 固有可聚焦且发布时启用。
    pub const fn focusable(&self) -> bool {
        self.focusable
    }

    /// 发布时快照焦点是否在该节点。
    pub const fn focused(&self) -> bool {
        self.focused
    }

    /// 节点是否不与发布时的视口相交。
    pub const fn offscreen(&self) -> bool {
        self.offscreen
    }

    /// `checked` 或 `aria:pressed` 的状态。
    pub const fn toggle_state(&self) -> Option<bool> {
        self.toggle_state
    }

    /// 快照声明的用户动作。
    pub const fn actions(&self) -> SnapshotActions {
        self.actions
    }

    /// 指定动作是否有已挂载处理器。
    pub const fn has_action(&self, action: SnapshotAction) -> bool {
        self.actions.contains(action)
    }

    /// 文本输入已提交值；其他节点为 `None`。
    pub fn value(&self) -> Option<&str> {
        self.value.as_deref()
    }

    /// 文本输入是否处于 IME 组合中。
    pub const fn composing(&self) -> bool {
        self.composing
    }

    /// 文本输入的字符几何；只有 `text-input` 有值。
    pub const fn text_geometry(&self) -> Option<&TextGeometry> {
        self.text.as_ref()
    }

    /// 节点已平移的逻辑矩形。
    pub const fn rect(&self) -> Rect {
        self.rect
    }

    /// 父节点下标；根为 `None`。
    pub const fn parent_index(&self) -> Option<usize> {
        self.parent
    }

    /// 子节点下标，按呈现顺序。
    pub fn child_indices(&self) -> &[usize] {
        &self.children
    }
}

/// 从快照与场景派生一棵只读的中立树。
pub fn build(
    snapshot: &PresentationSnapshot,
    scene: &Scene,
    title: &str,
    window_enabled: bool,
) -> AccessibilitySnapshot {
    let viewport = scene.viewport();
    let mut builder = TreeBuilder {
        nodes: Vec::new(),
        by_node: HashMap::new(),
        scene,
        window_enabled,
        focus: snapshot.focus(),
        viewport,
    };
    builder.nodes.push(AccessibleNode {
        node_id: None,
        control_type: ControlType::Window,
        tag: "ZenUIHostWindow",
        name: title.to_owned(),
        automation_id: String::new(),
        enabled: window_enabled,
        focusable: false,
        focused: false,
        offscreen: false,
        toggle_state: None,
        actions: SnapshotActions::default(),
        value: None,
        composing: false,
        text: None,
        rect: Rect::new(0.0, 0.0, viewport.width(), viewport.height()),
        parent: None,
        children: Vec::new(),
    });
    for node in snapshot.roots() {
        if let SnapshotNode::Element(element) = node {
            builder.push_element(element, 0);
        }
    }
    AccessibilitySnapshot {
        nodes: builder.nodes,
        by_node: builder.by_node,
        viewport,
        content_height: scene.content_extent().height,
        scroll: scene.scroll_offset(),
        max_scroll: scene.max_scroll_offset(),
    }
}

struct TreeBuilder<'a> {
    nodes: Vec<AccessibleNode>,
    by_node: HashMap<NodeId, usize>,
    scene: &'a Scene,
    window_enabled: bool,
    focus: Option<NodeId>,
    viewport: Viewport,
}

impl TreeBuilder<'_> {
    fn push_element(&mut self, element: &SnapshotElement, parent: usize) {
        if element.tag() == "view" && semantic_role(element) == Some(Role::Spacer) {
            self.push_children(element, parent);
            return;
        }
        let id = element.id();
        let Some(scene_element) = self.scene.node(id) else {
            self.push_children(element, parent);
            return;
        };
        let text_input = element.tag() == "text-input";
        let control_type = control_type(element);
        let rect = scene_element.rect();
        let value = text_input.then(|| element.text_value().unwrap_or_default().to_owned());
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
        let index = self.nodes.len();
        self.nodes.push(AccessibleNode {
            node_id: Some(id),
            control_type,
            tag: element.tag(),
            name: accessible_name(element),
            automation_id: element
                .attr("id")
                .and_then(SnapshotAttr::as_text)
                .unwrap_or_default()
                .to_owned(),
            enabled: !element.disabled() && self.window_enabled,
            focusable: element.semantics().focusable()
                && !element.disabled()
                && self.window_enabled,
            focused: self.focus == Some(id),
            offscreen: self.offscreen(rect),
            toggle_state: element.toggle_state(),
            actions: element.semantics().actions(),
            value,
            composing,
            text,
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

fn accessible_name(element: &SnapshotElement) -> String {
    if let Some(label) = element.label() {
        let label = label.trim();
        if !label.is_empty() {
            return label.to_owned();
        }
    }
    element.text().trim().to_owned()
}

/// 元素的控制类型：显式角色优先，intrinsic 标签提供默认值。
fn control_type(element: &SnapshotElement) -> ControlType {
    semantic_role(element).map_or_else(|| intrinsic_control_type(element.tag()), role_control_type)
}

/// 没有角色时，intrinsic 标签的控制类型；六个 intrinsic 保持既有映射。
fn intrinsic_control_type(tag: &str) -> ControlType {
    match tag {
        "button" => ControlType::Button,
        "checkbox" => ControlType::CheckBox,
        "text-input" => ControlType::Edit,
        "text" => ControlType::Text,
        "form" | "view" => ControlType::Group,
        _ => ControlType::Custom,
    }
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;

    use zenui_presentation::{
        NodeId, NodeRef, SnapshotAttr, SnapshotElement, SnapshotSemantics, SnapshotValue,
    };
    use zenui_style::vocabulary::{AttrKey, ROLES, Role};

    use super::{ControlType, control_type, role_control_type};

    fn element(
        tag: &'static str,
        attrs: Vec<SnapshotAttr>,
        semantics: SnapshotSemantics,
    ) -> SnapshotElement {
        SnapshotElement::new(
            NodeId::mint(1, NodeRef::new(0, 1).expect("test node")),
            tag,
            attrs,
            Cow::Borrowed(&[]),
            None,
            semantics,
            Vec::new(),
        )
    }

    fn role_semantics(name: &str) -> SnapshotSemantics {
        let mut semantics = SnapshotSemantics::default();
        semantics.apply_attr(AttrKey::Role, &SnapshotValue::Text(name.to_owned()));
        semantics
    }

    fn legacy_role_attr(name: &str) -> SnapshotAttr {
        SnapshotAttr::new("role", SnapshotValue::Text(name.to_owned()))
    }

    /// 每个已登记角色恰好对应一个 ControlType；新增角色必须同时更新这张表。
    const ROLE_CONTROL_TYPES: &[(Role, ControlType)] = &[
        (Role::Presentation, ControlType::Group),
        (Role::Button, ControlType::Button),
        (Role::Checkbox, ControlType::CheckBox),
        (Role::Radio, ControlType::RadioButton),
        (Role::Switch, ControlType::Button),
        (Role::Combobox, ControlType::ComboBox),
        (Role::List, ControlType::List),
        (Role::ListItem, ControlType::ListItem),
        (Role::TabList, ControlType::Tab),
        (Role::Tab, ControlType::TabItem),
        (Role::TabPanel, ControlType::Pane),
        (Role::Dialog, ControlType::Pane),
        (Role::AlertDialog, ControlType::Pane),
        (Role::Tooltip, ControlType::ToolTip),
        (Role::ProgressBar, ControlType::ProgressBar),
        (Role::Slider, ControlType::Slider),
        (Role::Separator, ControlType::Separator),
        (Role::Group, ControlType::Group),
        (Role::Toolbar, ControlType::ToolBar),
        (Role::Text, ControlType::Text),
        (Role::Heading, ControlType::Text),
        (Role::Status, ControlType::StatusBar),
        (Role::Alert, ControlType::Pane),
        (Role::Tree, ControlType::Tree),
        (Role::TreeItem, ControlType::TreeItem),
        (Role::Table, ControlType::Table),
        (Role::Row, ControlType::DataItem),
        (Role::Cell, ControlType::DataItem),
        (Role::ScrollView, ControlType::Pane),
        (Role::Image, ControlType::Image),
        (Role::Link, ControlType::Hyperlink),
        (Role::Menu, ControlType::Menu),
        (Role::MenuItem, ControlType::MenuItem),
        (Role::Main, ControlType::Group),
        (Role::Spacer, ControlType::Custom),
    ];

    #[test]
    fn every_registered_role_has_exactly_one_control_type() {
        for entry in ROLES {
            let role = entry.value();
            let expected = ROLE_CONTROL_TYPES
                .iter()
                .find(|(candidate, _)| *candidate == role)
                .map(|(_, control)| *control)
                .unwrap_or_else(|| panic!("role `{}` has no expected ControlType", entry.name()));
            assert_eq!(role_control_type(role), expected, "role `{}`", entry.name());
        }
        assert_eq!(
            ROLE_CONTROL_TYPES.len(),
            ROLES.len(),
            "the expected table covers every registered role exactly once"
        );
    }

    #[test]
    fn intrinsic_tags_keep_their_control_types() {
        for (tag, expected) in [
            ("button", ControlType::Button),
            ("checkbox", ControlType::CheckBox),
            ("text-input", ControlType::Edit),
            ("text", ControlType::Text),
            ("form", ControlType::Group),
            ("view", ControlType::Group),
        ] {
            let element = element(tag, Vec::new(), SnapshotSemantics::default());
            assert_eq!(control_type(&element), expected, "tag `{tag}`");
        }
        let unknown = element("canvas", Vec::new(), SnapshotSemantics::default());
        assert_eq!(control_type(&unknown), ControlType::Custom);
    }

    #[test]
    fn an_explicit_typed_role_overrides_the_intrinsic_default() {
        let dialog = element("view", Vec::new(), role_semantics("dialog"));
        assert_eq!(control_type(&dialog), ControlType::Pane);
        let toolbar = element("view", Vec::new(), role_semantics("toolbar"));
        assert_eq!(control_type(&toolbar), ControlType::ToolBar);
        let heading = element("text", Vec::new(), role_semantics("heading"));
        assert_eq!(control_type(&heading), ControlType::Text);
    }

    #[test]
    fn hand_built_legacy_roles_use_the_same_registry() {
        let legacy_dialog = element(
            "view",
            vec![legacy_role_attr("dialog")],
            SnapshotSemantics::default(),
        );
        assert_eq!(control_type(&legacy_dialog), ControlType::Pane);
        let legacy_tree_item = element(
            "view",
            vec![legacy_role_attr("treeitem")],
            SnapshotSemantics::default(),
        );
        assert_eq!(control_type(&legacy_tree_item), ControlType::TreeItem);
    }

    #[test]
    fn unknown_legacy_roles_fall_back_to_the_intrinsic_default() {
        let unknown_view = element(
            "view",
            vec![legacy_role_attr("marquee")],
            SnapshotSemantics::default(),
        );
        assert_eq!(control_type(&unknown_view), ControlType::Group);
        let unknown_button = element(
            "button",
            vec![legacy_role_attr("marquee")],
            SnapshotSemantics::default(),
        );
        assert_eq!(control_type(&unknown_button), ControlType::Button);
    }

    #[test]
    fn typed_semantics_win_over_a_stale_legacy_attr() {
        let element = element(
            "view",
            vec![legacy_role_attr("tree")],
            role_semantics("dialog"),
        );
        assert_eq!(control_type(&element), ControlType::Pane);
    }

    #[test]
    fn spacer_roles_are_mapped_explicitly_even_though_the_tree_skips_them() {
        assert_eq!(role_control_type(Role::Spacer), ControlType::Custom);
        let spacer = element(
            "view",
            vec![legacy_role_attr("spacer")],
            SnapshotSemantics::default(),
        );
        assert_eq!(super::semantic_role(&spacer), Some(Role::Spacer));
    }
}
