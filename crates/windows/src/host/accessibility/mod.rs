//! 辅助技术接入（UI Automation）。
//!
//! 每个目录窗口在每次已提交的场景发布时生成一棵只读的 [`AccessibilityTree`]。
//! 树从 presentation snapshot 与同一份 `Scene` 派生：角色、名称、AutomationId
//! 与状态来自快照，边界来自场景已经平移过的逻辑几何。它是派生的发布物，
//! 不是第二棵保留树，也不新增 Node ID。
//!
//! provider 持有窗口发布单元的弱引用，并在每次查询时解析当前发布，因此缓存的
//! 旧 provider 能看到滚动后的边界；已卸载的 Node ID 返回
//! `UIA_E_ELEMENTNOTAVAILABLE`。隐藏窗口与关闭中的窗口不发布树。
//!
//! 写操作只经排队通道：Invoke、Toggle、Value、SetSelection、SetFocus、
//! SelectItem、ExpandCollapse、SetRangeValue 与 Scroll 在 provider 线程上
//! 检查当前树与启用状态后把 `ProviderAction` 入队并唤醒窗口；UI 线程再按
//! 最新快照或当前场景重验。前七者走 Runtime 命令路径（选择与展开派发
//! `change`，范围写入派发 `input`），Scroll 只改宿主呈现偏移，不进入
//! Runtime。provider 线程从不直接修改 Runtime；`UIA_ACTION` 消息只负责
//! 唤醒，具体动作以队列顺序为准。
//!
//! 相邻两次发布还会按 runtime ID 比较：聚焦、启用、开关状态、值、选择、
//! 展开、范围与子节点的增删/重排各产生一条事件。事件在发布线程上、发布锁
//! 释放后投递；后台窗口的焦点变化不投递聚焦事件，指针 hover/press 等呈现
//! 瞬态不改变树，因此不产生事件。

mod bridge;
mod events;
mod grid;
mod overlays;
mod patterns;
mod provider;
mod scroll;
mod text;
mod tree;

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Accessibility::{IRawElementProviderSimple, ToggleState};
use zenui_presentation::{
    NodeId, PresentationSnapshot, SnapshotAction, SnapshotActions, SnapshotOrientation,
    SnapshotState,
};
use zenui_render::accessibility;
pub use zenui_render::accessibility::{
    ControlType, GridInfo, GridItemInfo, LiveRegion, RangeValue, ScrollGeometry, TableInfo,
    TableItemInfo, TextGeometry,
};
use zenui_render::{Rect, Scene};
use zenui_runtime::ActivationId;
use zenui_style::vocabulary::Role;

use self::bridge::post_uia_action;
pub(in crate::host) use self::bridge::{commit_scene, flush_deferred_accessibility};
use self::provider::{
    ProviderKey, ZenProvider, available_node, bool_variant, bstr_variant, client_origin,
    element_not_available, f64_variant, i32_variant, invalid_operation, node_enabled,
    not_supported, physical_rect, resolve_node, toggle_state_value, window_enabled,
};
pub(crate) use self::provider::{
    expand_collapse_state, fragment_root, live_setting_value, window_is_foreground,
};
pub(crate) use self::tree::build_tree;

/// 一个已提交窗口的只读辅助功能树。
///
/// 树在每次场景发布时整体替换；同一棵树内部不可变。Node ID 来自 presentation
/// snapshot，`runtime_id` 在多次发布之间保持稳定，直到对应节点卸载。
#[derive(Debug)]
pub struct AccessibilityTree {
    nodes: Vec<AccessibleNode>,
    by_node: HashMap<NodeId, usize>,
    scale: f32,
}

/// 树中一个可访问节点。
///
/// 根节点的 `node_id` 与 `runtime_id` 为 `None`；其余节点对应一个已提交元素。
/// 没有 Node ID 的裸文本不产生节点，只并入最近元素的名称。
#[derive(Debug)]
pub struct AccessibleNode {
    node_id: Option<NodeId>,
    runtime_id: Option<i32>,
    control_type: ControlType,
    role: Option<Role>,
    modal: Option<bool>,
    live: Option<LiveRegion>,
    live_text: String,
    tag: &'static str,
    name: String,
    automation_id: String,
    access_key: Option<char>,
    enabled: bool,
    aria_disabled: bool,
    focusable: bool,
    focused: bool,
    active_descendant: Option<NodeId>,
    offscreen: bool,
    toggle_state: Option<bool>,
    indeterminate: Option<bool>,
    selected: Option<bool>,
    expanded: Option<bool>,
    multi_selectable: Option<bool>,
    required: bool,
    invalid: Option<bool>,
    help_text: Option<String>,
    range: Option<RangeValue>,
    selection_container: bool,
    level: Option<u8>,
    position_in_set: Option<i32>,
    size_of_set: Option<i32>,
    orientation: Option<SnapshotOrientation>,
    sort_direction: Option<zenui_presentation::SnapshotSortDirection>,
    column_index: Option<u32>,
    column_count: Option<u32>,
    grid: Option<GridInfo>,
    grid_item: Option<GridItemInfo>,
    table: Option<TableInfo>,
    table_item: Option<TableItemInfo>,
    actions: SnapshotActions,
    value: Option<String>,
    composing: bool,
    password: bool,
    read_only: bool,
    text: Option<TextGeometry>,
    scroll: Option<ScrollGeometry>,
    rect: Rect,
    parent: Option<usize>,
    children: Vec<usize>,
}

/// 物理像素屏幕矩形；成员为 UIA `double` 语义。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PhysicalRect {
    /// 左边。
    pub left: f64,
    /// 上边。
    pub top: f64,
    /// 宽度。
    pub width: f64,
    /// 高度。
    pub height: f64,
}

impl AccessibilityTree {
    /// 根节点。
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

    /// 按前序（先序）遍历所有节点。
    pub fn iter(&self) -> impl Iterator<Item = &AccessibleNode> {
        self.nodes.iter()
    }

    /// 按前序返回某节点的子节点。
    ///
    /// # Panics
    ///
    /// `node` 必须来自本树。跨树的节点带有另一棵树的索引，无法解析。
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

    /// 发布时的 Window scale。
    pub const fn scale(&self) -> f32 {
        self.scale
    }

    /// 发布时窗口根的滚动几何；根不可滚动时为 `None`。
    #[cfg(test)]
    pub(crate) fn scroll_geometry(&self) -> Option<&ScrollGeometry> {
        self.root().scroll.as_ref()
    }

    /// 容器拥有的选择项下标，按前序。
    ///
    /// 选择项是后代中声明 `selected` 的节点；嵌套选择容器拥有自己的项，
    /// 外层不再重复收集。声明 `selected` 的容器本身仍可以是外层容器的一项，
    /// 但它的内部项只归它自己。带 `selected` 单元格的表格因此收集行下的
    /// 单元格，而按行选择的表格内容视图只收集行。
    pub(crate) fn selection_item_indices(&self, container: usize) -> Vec<usize> {
        fn collect(tree: &AccessibilityTree, index: usize, items: &mut Vec<usize>) {
            let Some(node) = tree.nodes.get(index) else {
                return;
            };
            for child in &node.children {
                let Some(child_node) = tree.nodes.get(*child) else {
                    continue;
                };
                if child_node.selected().is_some() {
                    items.push(*child);
                }
                if !child_node.is_selection_container() {
                    collect(tree, *child, items);
                }
            }
        }
        if !self
            .nodes
            .get(container)
            .is_some_and(AccessibleNode::is_selection_container)
        {
            return Vec::new();
        }
        let mut items = Vec::new();
        collect(self, container, &mut items);
        items
    }

    /// 容器拥有的选择项 Node ID，按前序；未知容器为空。
    pub(crate) fn selection_item_ids(&self, container: NodeId) -> Vec<NodeId> {
        let Some(index) = self.by_node.get(&container).copied() else {
            return Vec::new();
        };
        self.selection_item_indices(index)
            .into_iter()
            .filter_map(|index| self.nodes[index].node_id())
            .collect()
    }

    /// 指定节点祖先链中最近的可滚动容器（含窗口根）。
    pub(crate) fn scroll_ancestor(&self, index: usize) -> Option<usize> {
        let mut current = self.parent_index(index);
        while let Some(parent) = current {
            if self
                .node_at(parent)
                .is_some_and(AccessibleNode::is_scroll_container)
            {
                return Some(parent);
            }
            current = self.parent_index(parent);
        }
        None
    }

    /// 节点已平移的逻辑矩形；`node` 应来自本树。
    pub const fn logical_rect(&self, node: &AccessibleNode) -> Rect {
        node.rect
    }

    /// topmost 模态作用域根的下标；没有活动的模态对话框时为 `None`。
    ///
    /// 模态根必须同时声明 `dialog`/`alertdialog` 角色与 `modal={true}`，
    /// 与运行时焦点作用域读取同一份已提交语义；前序最后的根是 topmost。
    pub(crate) fn topmost_modal_root(&self) -> Option<usize> {
        self.nodes
            .iter()
            .rposition(|node| node.is_dialog() && node.modal() == Some(true))
    }

    /// `index` 是否等于 `ancestor` 或位于它的子树里。
    pub(crate) fn is_in_subtree(&self, index: usize, ancestor: usize) -> bool {
        let mut current = Some(index);
        while let Some(index) = current {
            if index == ancestor {
                return true;
            }
            current = self.parent_index(index);
        }
        false
    }

    /// 节点在屏幕坐标中的物理边界；`node` 应来自本树。
    pub fn bounds(&self, node: &AccessibleNode, origin: (i32, i32)) -> PhysicalRect {
        physical_rect(node.rect, origin, self.scale)
    }

    /// 根窗口在屏幕坐标中的物理边界。
    pub fn root_bounds(&self, origin: (i32, i32)) -> PhysicalRect {
        physical_rect(self.root().rect, origin, self.scale)
    }

    fn index_of(&self, id: NodeId) -> Option<usize> {
        self.by_node.get(&id).copied()
    }

    fn node_at(&self, index: usize) -> Option<&AccessibleNode> {
        self.nodes.get(index)
    }

    fn parent_index(&self, index: usize) -> Option<usize> {
        self.nodes.get(index).and_then(|node| node.parent)
    }

    fn child_indices(&self, index: usize) -> Option<&[usize]> {
        self.nodes.get(index).map(|node| node.children.as_slice())
    }

    fn focused_index(&self) -> Option<usize> {
        self.nodes
            .iter()
            .position(|node| node.focused && node.node_id.is_some())
    }

    /// 供 UIA `GetFocus`、`HasKeyboardFocus` 与焦点事件规划读取的有效焦点节点：
    /// 若真实聚焦节点通过 `aria-activedescendant` 指向树内已挂载后代，则投射该活动后代。
    pub(crate) fn effective_focused_index(&self) -> Option<usize> {
        let focused = self.focused_index()?;
        if let Some(ad_id) = self.nodes[focused].active_descendant
            && let Some(&ad_index) = self.by_node.get(&ad_id)
        {
            return Some(ad_index);
        }
        Some(focused)
    }

    /// 表格中指定零基行列的已挂载单元格。
    ///
    /// 虚拟窗口外的行没有节点，返回 `None`；调用方按元素不可用报告，
    /// 不伪造未挂载的 provider。
    fn cell_at(&self, table: NodeId, row: i32, column: i32) -> Option<&AccessibleNode> {
        self.nodes.iter().find(|node| {
            node.grid_item.is_some_and(|item| {
                item.grid() == table && item.row() == row && item.column() == column
            })
        })
    }
}

impl AccessibleNode {
    /// 对应的 Node ID；根节点为 `None`。
    pub const fn node_id(&self) -> Option<NodeId> {
        self.node_id
    }

    /// provider 本地运行时 ID；根节点为 `None`。
    pub const fn runtime_id(&self) -> Option<i32> {
        self.runtime_id
    }

    /// UIA 控制类型。
    pub const fn control_type(&self) -> ControlType {
        self.control_type
    }

    /// 已提交的类型化语义角色；根节点与没有角色的元素为 `None`。
    pub const fn role(&self) -> Option<Role> {
        self.role
    }

    /// 类型化 `modal` 状态；只有显式声明时有值。
    pub const fn modal(&self) -> Option<bool> {
        self.modal
    }

    /// 实时区域播报优先级；`status` 与 `alert` 角色派生。
    pub const fn live_region(&self) -> Option<LiveRegion> {
        self.live
    }

    /// 实时区域的播报文本；不是实时区域时为 `None`。
    pub fn live_text(&self) -> Option<&str> {
        self.live.map(|_| self.live_text.as_str())
    }

    /// 节点是否是窗口内对话框（`dialog` 或 `alertdialog`）。
    pub(crate) fn is_dialog(&self) -> bool {
        matches!(self.role, Some(Role::Dialog | Role::AlertDialog))
    }

    /// intrinsic 标签；根节点为宿主窗口类名。
    pub const fn tag(&self) -> &'static str {
        self.tag
    }

    /// UIA 名称：优先类型化 `label` 语义，否则直接可见文本。
    pub fn name(&self) -> &str {
        &self.name
    }

    /// `id` 属性映射的 AutomationId。
    pub fn automation_id(&self) -> &str {
        &self.automation_id
    }

    /// 已提交的 access key 字符；UIA AccessKey/AcceleratorKey 的文本来源。
    pub const fn access_key(&self) -> Option<char> {
        self.access_key
    }

    /// 元素与窗口都启用时为真。
    pub const fn enabled(&self) -> bool {
        self.enabled
    }

    /// 固有可聚焦且在发布时启用；不考虑原生窗口的后续启用变化。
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

    /// `checked` 数据属性或类型化按下状态的布尔值；没有该状态时为 `None`。
    pub const fn toggle_state(&self) -> Option<bool> {
        self.toggle_state
    }

    /// 类型化 `indeterminate` 状态；UIA ToggleState 的第三态来源。
    pub const fn indeterminate(&self) -> Option<bool> {
        self.indeterminate
    }

    /// 三态 UIA ToggleState；没有 `checked`/`pressed` 状态时为 `None`。
    pub(crate) fn uia_toggle_state(&self) -> Option<ToggleState> {
        let checked = self.toggle_state?;
        Some(toggle_state_value(checked, self.indeterminate))
    }

    /// 类型化 `selected` 状态；声明了该状态的节点是 SelectionItem。
    pub const fn selected(&self) -> Option<bool> {
        self.selected
    }

    /// 类型化 `expanded` 状态；声明了该状态的节点暴露 ExpandCollapse。
    pub const fn expanded(&self) -> Option<bool> {
        self.expanded
    }

    /// 容器的类型化 `multi-selectable` 状态。
    pub const fn multi_selectable(&self) -> Option<bool> {
        self.multi_selectable
    }

    /// 容器的类型化 `required` 状态；Selection 的 IsSelectionRequired。
    pub const fn required(&self) -> bool {
        self.required
    }

    /// 字段的类型化 `invalid` 状态；UIA IsDataValidForForm 取反发布。
    pub const fn invalid(&self) -> Option<bool> {
        self.invalid
    }

    /// `described-by` 目标提供的文本；UIA HelpText。
    pub fn help_text(&self) -> Option<&str> {
        self.help_text.as_deref()
    }

    /// 已提交的数值范围；存在时暴露 RangeValue。
    pub const fn range_value(&self) -> Option<RangeValue> {
        self.range
    }

    /// 节点是否是选择容器：至少一个直接子节点声明了 `selected` 状态。
    pub const fn is_selection_container(&self) -> bool {
        self.selection_container
    }

    /// 节点是否暴露 SelectionItem。
    pub const fn is_selection_item(&self) -> bool {
        self.selected.is_some()
    }

    /// 节点是否暴露 ExpandCollapse。
    pub const fn is_expandable(&self) -> bool {
        self.expanded.is_some()
    }

    /// 节点是否暴露 RangeValue。
    pub const fn is_range_value(&self) -> bool {
        self.range.is_some()
    }

    /// 显式或结构派生的层级。
    pub const fn level(&self) -> Option<u8> {
        self.level
    }

    /// 在同类兄弟集合中的一基位置。
    pub const fn position_in_set(&self) -> Option<i32> {
        self.position_in_set
    }

    /// 同类兄弟集合的大小。
    pub const fn size_of_set(&self) -> Option<i32> {
        self.size_of_set
    }

    /// 已提交的方向语义。
    pub const fn orientation(&self) -> Option<SnapshotOrientation> {
        self.orientation
    }

    /// 列头的已提交排序方向；`None` 表示未排序。
    pub const fn sort_direction(&self) -> Option<zenui_presentation::SnapshotSortDirection> {
        self.sort_direction
    }

    /// 单元格声明的逻辑列号；未声明时为 `None`。
    pub const fn column_index(&self) -> Option<u32> {
        self.column_index
    }

    /// 表格声明的总列数；未声明时为 `None`。
    pub const fn column_count(&self) -> Option<u32> {
        self.column_count
    }

    /// 网格/表格容器的行列结构。
    pub const fn grid(&self) -> Option<GridInfo> {
        self.grid
    }

    /// 单元格在网格中的位置。
    pub const fn grid_item(&self) -> Option<GridItemInfo> {
        self.grid_item
    }

    /// 表格容器的结构与表头。
    pub fn table(&self) -> Option<&TableInfo> {
        self.table.as_ref()
    }

    /// 单元格作为表格项的位置与关联表头。
    pub fn table_item(&self) -> Option<&TableItemInfo> {
        self.table_item.as_ref()
    }

    /// 快照声明的用户动作；provider 据此决定 pattern 是否存在。
    pub const fn has_action(&self, action: SnapshotAction) -> bool {
        self.actions.contains(action)
    }

    /// 文本输入已提交的值；其它节点为 `None`。
    pub fn value(&self) -> Option<&str> {
        self.value.as_deref()
    }

    /// 文本输入当前是否处于 IME 组合中。
    pub const fn composing(&self) -> bool {
        self.composing
    }

    /// 密码模式；`value()` 已是逐字符掩码。
    pub const fn is_password(&self) -> bool {
        self.password
    }

    /// 类型化只读语义；编辑器值不可写，选择控件拒绝选择写动作。
    pub const fn is_read_only(&self) -> bool {
        self.read_only
    }

    /// 文本输入的选区与场景几何；只有 `text-input` 节点有值。
    ///
    /// 这是 UIA `TextPattern` 读取的同一份几何：caret、selection 与
    /// selection 矩形都来自已提交场景，宿主与测试不保留第二份位置。
    pub const fn text_geometry(&self) -> Option<&TextGeometry> {
        self.text.as_ref()
    }

    /// 该节点作为滚动容器的二维几何；不可滚动时为 `None`。
    pub(crate) const fn scroll_geometry(&self) -> Option<ScrollGeometry> {
        self.scroll
    }

    /// 该节点是否暴露 UIA `ScrollPattern`。
    pub(crate) fn is_scroll_container(&self) -> bool {
        self.scroll.is_some_and(|scroll| scroll.is_scrollable())
    }
}

/// 每个窗口的 provider 本地运行时 ID 分配器；Node ID 卸载后可回收表项。
pub(crate) struct AccessibilityIds {
    next: i32,
    by_node: HashMap<NodeId, i32>,
}

impl AccessibilityIds {
    pub(crate) fn new() -> Self {
        Self {
            next: 1,
            by_node: HashMap::new(),
        }
    }

    fn id_for(&mut self, node: NodeId) -> i32 {
        if let Some(id) = self.by_node.get(&node) {
            return *id;
        }
        let id = self.next;
        self.next = self.next.saturating_add(1).max(1);
        self.by_node.insert(node, id);
        id
    }

    fn retain(&mut self, live: &HashMap<NodeId, usize>) {
        self.by_node.retain(|node, _| live.contains_key(node));
    }
}

/// SelectionItem 的写入方向。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SelectionOperation {
    /// 选中目标，并让容器按单/多选规则处理其余项。
    Select,
    /// 在保留现有选择的前提下加入目标。
    Add,
    /// 从当前选择中移除目标。
    Remove,
}

impl SelectionOperation {
    /// 目标项应被报告/派发的布尔状态。
    pub(crate) const fn desired(self) -> bool {
        !matches!(self, Self::Remove)
    }

    /// 方法是否要求容器声明 `multi-selectable`。
    pub(crate) const fn needs_multiple(self) -> bool {
        !matches!(self, Self::Select)
    }
}

/// provider 线程构造的 typed UIA 命令；目标 NodeId 携带 runtime 身份。
pub(crate) enum UiAction {
    Invoke {
        node: NodeId,
    },
    Toggle {
        node: NodeId,
    },
    ReplaceValue {
        node: NodeId,
        text: String,
    },
    SetSelection {
        node: NodeId,
        anchor: usize,
        focus: usize,
    },
    SetFocus {
        node: NodeId,
    },
    SelectItem {
        node: NodeId,
        /// provider 解析出的直接选择容器；UI 线程重验其多选声明。
        container: Option<NodeId>,
        operation: SelectionOperation,
    },
    ExpandCollapse {
        node: NodeId,
        expanded: bool,
    },
    SetRangeValue {
        node: NodeId,
        value: f64,
    },
}

impl UiAction {
    pub(crate) const fn node(&self) -> NodeId {
        match self {
            Self::Invoke { node }
            | Self::Toggle { node }
            | Self::ReplaceValue { node, .. }
            | Self::SetSelection { node, .. }
            | Self::SetFocus { node }
            | Self::SelectItem { node, .. }
            | Self::ExpandCollapse { node, .. }
            | Self::SetRangeValue { node, .. } => *node,
        }
    }
}

/// 一个轴上的 UIA 滚动步长。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ScrollStep {
    /// 一行；布尔值表示正向（下/右）。
    Line(bool),
    /// 一页；布尔值表示正向（下/右）。
    Page(bool),
}

/// UIA 滚动动作；每个轴独立，`Percent` 以 0..=100 表达目标。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ScrollCommand {
    /// 水平与垂直方向的步长滚动。
    Steps {
        horizontal: Option<ScrollStep>,
        vertical: Option<ScrollStep>,
    },
    /// 水平/垂直百分比；`None` 表示该轴不动。
    Percent {
        horizontal: Option<f64>,
        vertical: Option<f64>,
    },
}

/// provider 注入 runtime 与窗口令牌后的 Node 请求。
///
/// 只含 POD；队列不保存 `WindowCtx`，UI 线程按 identity 重验并解析窗口。
pub(crate) struct UiActionRequest {
    pub(crate) runtime: u32,
    pub(crate) activation: ActivationId,
    pub(crate) action: UiAction,
}

/// Scroll 请求的目标容器来自 provider 创建时注入的键（`None` 是窗口根）；
/// 身份仍只能来自窗口令牌。
pub(crate) struct ScrollRequest {
    pub(crate) runtime: u32,
    pub(crate) activation: ActivationId,
    pub(crate) target: Option<NodeId>,
    pub(crate) command: ScrollCommand,
}

/// ScrollItem 请求：把元素滚进最近的可滚动祖先。
pub(crate) struct ScrollItemRequest {
    pub(crate) runtime: u32,
    pub(crate) activation: ActivationId,
    pub(crate) node: NodeId,
}

/// provider 线程 → UI 线程的同一个 per-window FIFO；Node 与 Scroll 共享
/// 顺序、上限与清空规则。
pub(crate) enum ProviderAction {
    Node(UiActionRequest),
    Scroll(ScrollRequest),
    ScrollItem(ScrollItemRequest),
}

/// 单个窗口最多保留的待执行动作数。
///
/// provider 线程可能比 UI 线程快得多；达到上限后拒绝新动作，已排队的动作仍按序执行。
pub(crate) const MAX_PENDING_ACTIONS: usize = 1024;

/// 一个窗口的可访问性发布单元；provider 通过弱引用解析当前发布。
pub(crate) struct WindowAccessibility {
    hwnd: WindowHandle,
    /// 创建窗口时注入的 runtime 身份；provider 用它构造动作请求。
    runtime: u32,
    /// runtime 全局唯一的窗口令牌；旧 activation 的动作在此失配。
    activation: ActivationId,
    published: RwLock<Option<Arc<AccessibilityTree>>>,
    /// 最后一次发布对应的快照 revision；UIA 不维护 `applied_revision`，
    /// 因为 delta 不服务无障碍树。
    last_published_revision: AtomicU64,
    /// 最后一次发布对应的 `Scene::a11y_generation`（0 表示已清空或未带增量代际）。
    published_generation: AtomicU64,
    actions: Mutex<VecDeque<ProviderAction>>,
}

impl WindowAccessibility {
    pub(crate) fn new(hwnd: HWND, runtime: u32, activation: ActivationId) -> Self {
        Self {
            hwnd: WindowHandle(hwnd),
            runtime,
            activation,
            published: RwLock::new(None),
            last_published_revision: AtomicU64::new(0),
            published_generation: AtomicU64::new(0),
            actions: Mutex::new(VecDeque::new()),
        }
    }

    /// 本窗口注入的 `(runtime, activation)`；provider 与宿主的重验共用。
    pub(crate) const fn identity(&self) -> (u32, ActivationId) {
        (self.runtime, self.activation)
    }

    /// 整体替换发布树（附带场景无障碍投影代际），并按与上一棵树的差异投递 UIA 事件。
    ///
    /// 差异在发布锁释放后规划与投递：UIA 可能在事件回调中同步查询 provider，
    /// 持锁投递会与属性读取互相等待。关闭事件在替换之前按旧树投递，让
    /// 对话框/菜单/提示的目标 provider 仍能解析；其余事件在替换之后按新树
    /// 投递。首次发布没有上一棵树，不产生事件。代际非零时宿主可在后续同代际帧中
    /// 安全跳过重建与发布。
    pub(crate) fn publish_with_generation(
        self: &Arc<Self>,
        tree: AccessibilityTree,
        revision: u64,
        generation: u64,
    ) {
        self.last_published_revision
            .store(revision, Ordering::Relaxed);
        self.published_generation
            .store(generation, Ordering::Relaxed);
        let next = Arc::new(tree);
        let previous = self
            .published
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let plan = events::plan(
            previous.as_deref(),
            &next,
            window_is_foreground(self.hwnd()),
        );
        if let Some(previous) = previous.as_deref() {
            events::raise_closed(self, previous, &plan);
        }
        {
            let mut slot = self
                .published
                .write()
                .unwrap_or_else(PoisonError::into_inner);
            slot.replace(Arc::clone(&next));
        }
        events::raise(self, &next, &plan);
    }

    pub(crate) fn clear(&self) {
        let mut slot = self
            .published
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        *slot = None;
        self.last_published_revision.store(0, Ordering::Relaxed);
        self.published_generation.store(0, Ordering::Relaxed);
        self.actions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }

    /// 当前发布槽持有的无障碍代际；已清空或未带代际时返回 `None`。
    pub(crate) fn published_generation(&self) -> Option<u64> {
        match self.published_generation.load(Ordering::Relaxed) {
            0 => None,
            generation => Some(generation),
        }
    }

    /// 最后一次发布对应的快照 revision；从未发布或已清空时为 `None`。
    #[cfg(test)]
    pub(crate) fn last_published_revision(&self) -> Option<u64> {
        match self.last_published_revision.load(Ordering::Relaxed) {
            0 => None,
            revision => Some(revision),
        }
    }

    pub(crate) fn tree(&self) -> Option<Arc<AccessibilityTree>> {
        self.published
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// 记录一次 provider 动作并唤醒 UI 线程；调用可能来自任意 COM 线程。
    ///
    /// 队列满或投递失败时返回 false，且不留下动作；调用方据此向 UIA 报告
    /// 元素暂不可用。持锁调用 `PostMessageW` 只排队，不会回调本进程。
    pub(crate) fn enqueue(&self, action: ProviderAction) -> bool {
        let mut actions = self.actions.lock().unwrap_or_else(PoisonError::into_inner);
        if actions.len() >= MAX_PENDING_ACTIONS {
            return false;
        }
        actions.push_back(action);
        if post_uia_action(self.hwnd()) {
            return true;
        }
        actions.pop_back();
        false
    }

    /// 排入一个 Node 动作；身份取自窗口创建时的注入值。
    pub(crate) fn enqueue_node(&self, action: UiAction) -> bool {
        self.enqueue(ProviderAction::Node(UiActionRequest {
            runtime: self.runtime,
            activation: self.activation,
            action,
        }))
    }

    /// 排入一个 Scroll 动作；它与 Node 共用同一队列与上限。
    pub(crate) fn enqueue_scroll(&self, target: Option<NodeId>, command: ScrollCommand) -> bool {
        self.enqueue(ProviderAction::Scroll(ScrollRequest {
            runtime: self.runtime,
            activation: self.activation,
            target,
            command,
        }))
    }

    /// 排入一个 ScrollItem 动作；与其它动作共用同一队列与上限。
    pub(crate) fn enqueue_scroll_item(&self, node: NodeId) -> bool {
        self.enqueue(ProviderAction::ScrollItem(ScrollItemRequest {
            runtime: self.runtime,
            activation: self.activation,
            node,
        }))
    }

    /// 按入队顺序取走动作；宿主在 UI 线程上调用。
    #[cfg(test)]
    pub(crate) fn take_actions(&self) -> Vec<ProviderAction> {
        self.actions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .drain(..)
            .collect()
    }

    /// 取走队首动作；宿主逐条执行，让每条动作成为独立 turn。
    pub(crate) fn take_next_action(&self) -> Option<ProviderAction> {
        self.actions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop_front()
    }

    fn hwnd(&self) -> HWND {
        self.hwnd.0
    }
}

/// `HWND` 的 `Send + Sync` 包装。
///
/// 句柄值只用于线程安全的 Win32 查询（`ClientToScreen`、`IsWindowEnabled`、
/// `UiaHostProviderFromHwnd`），从不跨线程解引用。窗口销毁后这些查询只会失败。
#[derive(Clone, Copy)]
struct WindowHandle(HWND);

// 安全：如上，句柄值只作为不透明参数传给线程安全的 Win32 函数。
unsafe impl Send for WindowHandle {}
// 安全：同上。
unsafe impl Sync for WindowHandle {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn providers_and_publications_are_send_and_sync() {
        // COM 接口句柄本身在 windows-rs 中不是 Sync；可跨线程共享的是
        // provider 持有的不可变状态，它只通过 Weak 解析当前发布。
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<ZenProvider>();
        assert_send_sync::<WindowAccessibility>();
        assert_send_sync::<AccessibilityTree>();
    }

    fn assert_close(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 1e-9,
            "expected {expected}, got {actual}"
        );
    }

    #[test]
    fn scroll_geometry_reports_view_size_and_percent() {
        let geometry = ScrollGeometry::new(100.0, 400.0, 50, 200);
        assert_eq!(geometry.max_offset(), 200);
        assert!(geometry.vertically_scrollable());
        assert_close(geometry.vertical_view_size(), 25.0);
        assert_eq!(geometry.vertical_scroll_percent(), Some(25.0));
    }

    #[test]
    fn scroll_geometry_has_no_percent_without_scrollable_content() {
        let geometry = ScrollGeometry::new(200.0, 100.0, 0, 0);
        assert!(!geometry.vertically_scrollable());
        assert_close(geometry.vertical_view_size(), 100.0);
        assert_eq!(geometry.vertical_scroll_percent(), None);
    }

    #[test]
    fn scroll_geometry_clamps_percentages_to_the_applied_range() {
        assert_eq!(
            ScrollGeometry::new(100.0, 400.0, -20, 200).vertical_scroll_percent(),
            Some(0.0)
        );
        assert_eq!(
            ScrollGeometry::new(100.0, 400.0, 250, 200).vertical_scroll_percent(),
            Some(100.0)
        );
        assert_close(
            ScrollGeometry::new(0.0, 0.0, 0, 0).vertical_view_size(),
            100.0,
        );
    }
}
