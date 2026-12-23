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
mod scroll;
mod text;
mod tree;

use std::collections::{HashMap, VecDeque};
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock, Weak};

use windows::Win32::Foundation::{
    E_INVALIDARG, E_OUTOFMEMORY, HWND, POINT, VARIANT_BOOL, VARIANT_FALSE, VARIANT_TRUE,
};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::Com::SAFEARRAY;
use windows::Win32::System::Ole::{SafeArrayCreateVector, SafeArrayDestroy, SafeArrayPutElement};
use windows::Win32::System::Variant::{
    InitVariantFromDoubleArray, VARENUM, VARIANT, VARIANT_0, VARIANT_0_0, VARIANT_0_0_0, VT_BOOL,
    VT_BSTR, VT_I4, VT_R8,
};
use windows::Win32::UI::Accessibility::{
    ExpandCollapseState_Collapsed, ExpandCollapseState_Expanded, IInvokeProvider,
    IInvokeProvider_Impl, IRawElementProviderFragment, IRawElementProviderFragment_Impl,
    IRawElementProviderFragmentRoot, IRawElementProviderFragmentRoot_Impl,
    IRawElementProviderSimple, IRawElementProviderSimple_Impl, IScrollItemProvider,
    IScrollItemProvider_Impl, IToggleProvider, IToggleProvider_Impl, IValueProvider,
    IValueProvider_Impl, NavigateDirection, NavigateDirection_FirstChild,
    NavigateDirection_LastChild, NavigateDirection_NextSibling, NavigateDirection_Parent,
    NavigateDirection_PreviousSibling, OrientationType_Horizontal, OrientationType_Vertical,
    ProviderOptions, ProviderOptions_ServerSideProvider, RowOrColumnMajor_RowMajor, ToggleState,
    ToggleState_Indeterminate, ToggleState_Off, ToggleState_On, UIA_AcceleratorKeyPropertyId,
    UIA_AccessKeyPropertyId, UIA_AutomationIdPropertyId, UIA_BoundingRectanglePropertyId,
    UIA_ButtonControlTypeId, UIA_CheckBoxControlTypeId, UIA_ClassNamePropertyId,
    UIA_ComboBoxControlTypeId, UIA_ControlTypePropertyId, UIA_CustomControlTypeId,
    UIA_DataGridControlTypeId, UIA_DataItemControlTypeId, UIA_DocumentControlTypeId,
    UIA_E_ELEMENTNOTAVAILABLE, UIA_E_INVALIDOPERATION, UIA_E_NOTSUPPORTED, UIA_EditControlTypeId,
    UIA_ExpandCollapseExpandCollapseStatePropertyId, UIA_ExpandCollapsePatternId,
    UIA_FrameworkIdPropertyId, UIA_GridColumnCountPropertyId, UIA_GridItemColumnPropertyId,
    UIA_GridItemColumnSpanPropertyId, UIA_GridItemPatternId, UIA_GridItemRowPropertyId,
    UIA_GridItemRowSpanPropertyId, UIA_GridPatternId, UIA_GridRowCountPropertyId,
    UIA_GroupControlTypeId, UIA_HasKeyboardFocusPropertyId, UIA_HeaderItemControlTypeId,
    UIA_HeadingLevelPropertyId, UIA_HelpTextPropertyId, UIA_HyperlinkControlTypeId,
    UIA_ImageControlTypeId, UIA_InvokePatternId, UIA_IsContentElementPropertyId,
    UIA_IsControlElementPropertyId, UIA_IsDataValidForFormPropertyId, UIA_IsDialogPropertyId,
    UIA_IsEnabledPropertyId, UIA_IsKeyboardFocusablePropertyId, UIA_IsOffscreenPropertyId,
    UIA_IsPasswordPropertyId, UIA_IsRequiredForFormPropertyId, UIA_ItemStatusPropertyId,
    UIA_LevelPropertyId, UIA_ListControlTypeId, UIA_ListItemControlTypeId,
    UIA_LiveSettingPropertyId, UIA_MenuBarControlTypeId, UIA_MenuControlTypeId,
    UIA_MenuItemControlTypeId, UIA_NamePropertyId, UIA_NativeWindowHandlePropertyId,
    UIA_OrientationPropertyId, UIA_PaneControlTypeId, UIA_PositionInSetPropertyId,
    UIA_ProcessIdPropertyId, UIA_ProgressBarControlTypeId, UIA_ProviderDescriptionPropertyId,
    UIA_RadioButtonControlTypeId, UIA_RangeValueIsReadOnlyPropertyId,
    UIA_RangeValueLargeChangePropertyId, UIA_RangeValueMaximumPropertyId,
    UIA_RangeValueMinimumPropertyId, UIA_RangeValuePatternId, UIA_RangeValueSmallChangePropertyId,
    UIA_RangeValueValuePropertyId, UIA_ScrollItemPatternId, UIA_ScrollPatternId,
    UIA_SelectionCanSelectMultiplePropertyId, UIA_SelectionIsSelectionRequiredPropertyId,
    UIA_SelectionItemIsSelectedPropertyId, UIA_SelectionItemPatternId, UIA_SelectionPatternId,
    UIA_SeparatorControlTypeId, UIA_SizeOfSetPropertyId, UIA_SliderControlTypeId,
    UIA_SpinnerControlTypeId, UIA_StatusBarControlTypeId, UIA_TabControlTypeId,
    UIA_TabItemControlTypeId, UIA_TableControlTypeId, UIA_TableItemPatternId, UIA_TablePatternId,
    UIA_TableRowOrColumnMajorPropertyId, UIA_TextControlTypeId, UIA_TextPatternId,
    UIA_TogglePatternId, UIA_ToggleToggleStatePropertyId, UIA_ToolBarControlTypeId,
    UIA_ToolTipControlTypeId, UIA_TreeControlTypeId, UIA_TreeItemControlTypeId, UIA_ValuePatternId,
    UIA_WindowControlTypeId, UIA_WindowIsModalPropertyId, UIA_WindowIsTopmostPropertyId,
    UIA_WindowPatternId, UiaAppendRuntimeId, UiaHostProviderFromHwnd, UiaRect,
};
use windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
use windows::core::{BOOL, BSTR, Error, HRESULT, PCWSTR, Result as WinResult, implement};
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

pub(in crate::host) use self::bridge::commit_scene;
use self::bridge::post_uia_action;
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

/// 构造某个窗口的 fragment root provider。
pub(crate) fn fragment_root(window: &Arc<WindowAccessibility>) -> IRawElementProviderSimple {
    ZenProvider {
        window: Arc::downgrade(window),
        key: ProviderKey::Window,
    }
    .into()
}

/// 在 provider 调用线程上解析当前发布中的节点；元素 provider 与模式 provider 共用。
fn resolve_node(
    window: &Weak<WindowAccessibility>,
    node: NodeId,
) -> WinResult<(Arc<WindowAccessibility>, Arc<AccessibilityTree>, usize)> {
    let window = window.upgrade().ok_or_else(element_not_available)?;
    let tree = window.tree().ok_or_else(element_not_available)?;
    let index = tree.index_of(node).ok_or_else(element_not_available)?;
    Ok((window, tree, index))
}

/// 发布时的启用状态与当前原生窗口启用状态都为真。
fn node_enabled(window: &WindowAccessibility, node: &AccessibleNode) -> bool {
    node.enabled && window_enabled(window.hwnd())
}

/// 解析当前发布中仍启用的节点；写 pattern 共用的身份、发布与启用检查。
///
/// 禁用目标按 UIA 契约报告元素不可用；只读查询不要使用这个入口，它们仍需
/// 能读取禁用元素的名称、状态与边界。
fn available_node(
    window: &Weak<WindowAccessibility>,
    node: NodeId,
) -> WinResult<(Arc<WindowAccessibility>, Arc<AccessibilityTree>, usize)> {
    let (window, tree, index) = resolve_node(window, node)?;
    let published = tree.node_at(index).ok_or_else(element_not_available)?;
    if !node_enabled(&window, published) {
        return Err(element_not_available());
    }
    Ok((window, tree, index))
}

fn window_enabled(hwnd: HWND) -> bool {
    // 安全：句柄只用于线程安全的启用状态查询；销毁后返回 false。
    unsafe { IsWindowEnabled(hwnd) }.as_bool()
}

/// Invoke 模式：只把动作入队，由 UI 线程重验后执行。
#[implement(IInvokeProvider)]
struct InvokePattern {
    window: Weak<WindowAccessibility>,
    node: NodeId,
}

impl IInvokeProvider_Impl for InvokePattern_Impl {
    fn Invoke(&self) -> WinResult<()> {
        let (window, tree, index) = available_node(&self.window, self.node)?;
        let node = tree.node_at(index).ok_or_else(element_not_available)?;
        if !node.has_action(SnapshotAction::Click) {
            return Err(not_supported());
        }
        if !window.enqueue_node(UiAction::Invoke { node: self.node }) {
            return Err(element_not_available());
        }
        Ok(())
    }
}

/// 三态开关状态：部分选中优先于勾选值。
fn toggle_state_value(checked: bool, indeterminate: Option<bool>) -> ToggleState {
    if indeterminate == Some(true) {
        ToggleState_Indeterminate
    } else if checked {
        ToggleState_On
    } else {
        ToggleState_Off
    }
}

/// Toggle 模式：状态来自发布树，切换动作由 UI 线程读取最新状态后执行。
#[implement(IToggleProvider)]
struct TogglePattern {
    window: Weak<WindowAccessibility>,
    node: NodeId,
}

impl IToggleProvider_Impl for TogglePattern_Impl {
    fn Toggle(&self) -> WinResult<()> {
        let (window, tree, index) = available_node(&self.window, self.node)?;
        let node = tree.node_at(index).ok_or_else(element_not_available)?;
        if !node.has_action(SnapshotAction::Change) || node.toggle_state().is_none() {
            return Err(not_supported());
        }
        if node.is_read_only() {
            return Err(not_supported());
        }
        if !window.enqueue_node(UiAction::Toggle { node: self.node }) {
            return Err(element_not_available());
        }
        Ok(())
    }

    #[allow(non_snake_case)]
    fn ToggleState(&self) -> WinResult<ToggleState> {
        let (_, tree, index) = resolve_node(&self.window, self.node)?;
        let node = tree.node_at(index).ok_or_else(element_not_available)?;
        node.uia_toggle_state().ok_or_else(not_supported)
    }
}

/// ScrollItem 模式：把元素滚进最近的可滚动祖先。
///
/// provider 线程只校验树身份并排队；UI 线程按最新场景计算每个祖先容器
/// 的目标偏移。没有可滚动祖先或元素已卸载时返回不可用，不静默成功。
#[implement(IScrollItemProvider)]
struct ScrollItemPattern {
    window: Weak<WindowAccessibility>,
    node: NodeId,
}

impl IScrollItemProvider_Impl for ScrollItemPattern_Impl {
    fn ScrollIntoView(&self) -> WinResult<()> {
        let (window, tree) = resolve_scroll_item(&self.window, self.node)?;
        if !window_enabled(window.hwnd()) || !tree.root().enabled() {
            return Err(element_not_available());
        }
        if !window.enqueue_scroll_item(self.node) {
            return Err(element_not_available());
        }
        Ok(())
    }
}

/// ScrollItem 的前置检查：节点仍可用、祖先链里有可滚动容器。
fn resolve_scroll_item(
    window: &Weak<WindowAccessibility>,
    node: NodeId,
) -> WinResult<(Arc<WindowAccessibility>, Arc<AccessibilityTree>)> {
    let (window, tree, index) = available_node(window, node)?;
    let _ = tree.node_at(index).ok_or_else(element_not_available)?;
    if tree.scroll_ancestor(index).is_none() {
        return Err(not_supported());
    }
    Ok((window, tree))
}

/// Value 模式：返回值立即读取，写入排入队列。
#[implement(IValueProvider)]
struct ValuePattern {
    window: Weak<WindowAccessibility>,
    node: NodeId,
}

impl IValueProvider_Impl for ValuePattern_Impl {
    fn SetValue(&self, val: &PCWSTR) -> WinResult<()> {
        let (window, tree, index) = available_node(&self.window, self.node)?;
        let node = tree.node_at(index).ok_or_else(element_not_available)?;
        // 安全：val 由 UIA 传入，按契约是以 NUL 结尾的有效宽字符串。
        let value = unsafe { val.to_string() }.map_err(|_| Error::from_hresult(E_INVALIDARG))?;
        if node.has_action(SnapshotAction::Input)
            && !node.composing
            && !node.is_read_only()
            && window.enqueue_node(UiAction::ReplaceValue {
                node: self.node,
                text: value,
            })
        {
            return Ok(());
        }
        Err(element_not_available())
    }

    fn Value(&self) -> WinResult<BSTR> {
        let (_, tree, index) = resolve_node(&self.window, self.node)?;
        let node = tree.node_at(index).ok_or_else(element_not_available)?;
        let value = node.value().ok_or_else(not_supported)?;
        Ok(BSTR::from(value))
    }

    #[allow(non_snake_case)]
    fn IsReadOnly(&self) -> WinResult<BOOL> {
        let (window, tree, index) = resolve_node(&self.window, self.node)?;
        let node = tree.node_at(index).ok_or_else(element_not_available)?;
        let writable = node_enabled(&window, node)
            && node.has_action(SnapshotAction::Input)
            && !node.composing
            && !node.is_read_only();
        Ok(BOOL::from(!writable))
    }
}

#[derive(Clone, Copy)]
enum ProviderKey {
    Window,
    Node(NodeId),
}

#[implement(
    IRawElementProviderSimple,
    IRawElementProviderFragment,
    IRawElementProviderFragmentRoot
)]
struct ZenProvider {
    window: Weak<WindowAccessibility>,
    key: ProviderKey,
}

impl ZenProvider {
    fn resolve(&self) -> WinResult<(Arc<WindowAccessibility>, Arc<AccessibilityTree>, usize)> {
        match self.key {
            ProviderKey::Window => {
                let window = self.window.upgrade().ok_or_else(element_not_available)?;
                let tree = window.tree().ok_or_else(element_not_available)?;
                Ok((window, tree, 0))
            }
            ProviderKey::Node(node) => resolve_node(&self.window, node),
        }
    }

    fn provider_for(
        &self,
        tree: &AccessibilityTree,
        index: usize,
    ) -> WinResult<IRawElementProviderFragment> {
        let key = if index == 0 {
            ProviderKey::Window
        } else {
            let node = tree
                .node_at(index)
                .and_then(AccessibleNode::node_id)
                .ok_or_else(element_not_available)?;
            ProviderKey::Node(node)
        };
        Ok(ZenProvider {
            window: self.window.clone(),
            key,
        }
        .into())
    }

    fn root_provider(&self) -> WinResult<IRawElementProviderFragmentRoot> {
        Ok(ZenProvider {
            window: self.window.clone(),
            key: ProviderKey::Window,
        }
        .into())
    }

    fn live_enabled(&self, window: &WindowAccessibility) -> bool {
        window_enabled(window.hwnd())
    }

    fn window_bounds(
        &self,
        window: &WindowAccessibility,
        tree: &AccessibilityTree,
        node: &AccessibleNode,
    ) -> PhysicalRect {
        tree.bounds(node, client_origin(window.hwnd()))
    }
}

impl IRawElementProviderSimple_Impl for ZenProvider_Impl {
    #[allow(non_snake_case)]
    fn ProviderOptions(&self) -> WinResult<ProviderOptions> {
        Ok(ProviderOptions_ServerSideProvider)
    }

    #[allow(non_snake_case)]
    fn GetPatternProvider(
        &self,
        patternid: windows::Win32::UI::Accessibility::UIA_PATTERN_ID,
    ) -> WinResult<windows::core::IUnknown> {
        let (_, tree, index) = self.resolve()?;
        let node = tree.node_at(index).ok_or_else(element_not_available)?;
        if patternid == UIA_ScrollPatternId {
            // 只有内容真的溢出的容器才暴露 ScrollPattern；窗口根与任意滚动
            // 容器共用同一个 provider，目标身份来自 provider 创建时的键。
            if !node.is_scroll_container() {
                return Err(Error::empty());
            }
            let target = node.node_id();
            return Ok(scroll::provider(self.window.clone(), target).into());
        }
        if patternid == UIA_ScrollItemPatternId {
            // ScrollItem 让容器内元素把自己滚进最近的可滚动祖先；窗口根与
            // 没有可滚动祖先的节点不暴露。写动作由 UI 线程按最新场景重验。
            let id = node.node_id().ok_or_else(element_not_available)?;
            if tree.scroll_ancestor(index).is_none() {
                return Err(Error::empty());
            }
            return Ok(ScrollItemPattern {
                window: self.window.clone(),
                node: id,
            }
            .into());
        }
        if patternid == UIA_WindowPatternId && node.is_dialog() {
            // 窗口内对话框没有独立 HWND，控制类型保持 Pane；WindowPattern
            // 只报告已提交的模态/置顶状态，Close 与视觉状态没有契约。
            let id = node.node_id().ok_or_else(element_not_available)?;
            return Ok(overlays::window_provider(self.window.clone(), id).into());
        }
        if patternid == UIA_InvokePatternId && node.has_action(SnapshotAction::Click) {
            let id = node.node_id().ok_or_else(element_not_available)?;
            return Ok(InvokePattern {
                window: self.window.clone(),
                node: id,
            }
            .into());
        }
        if patternid == UIA_TogglePatternId
            && node.has_action(SnapshotAction::Change)
            && node.toggle_state().is_some()
        {
            let id = node.node_id().ok_or_else(element_not_available)?;
            return Ok(TogglePattern {
                window: self.window.clone(),
                node: id,
            }
            .into());
        }
        if patternid == UIA_ValuePatternId && node.value().is_some() {
            let id = node.node_id().ok_or_else(element_not_available)?;
            return Ok(ValuePattern {
                window: self.window.clone(),
                node: id,
            }
            .into());
        }
        if patternid == UIA_SelectionItemPatternId && node.is_selection_item() {
            let id = node.node_id().ok_or_else(element_not_available)?;
            return Ok(patterns::selection_item_provider(self.window.clone(), id).into());
        }
        if patternid == UIA_SelectionPatternId && node.is_selection_container() {
            let id = node.node_id().ok_or_else(element_not_available)?;
            return Ok(patterns::selection_provider(self.window.clone(), id).into());
        }
        if patternid == UIA_ExpandCollapsePatternId && node.is_expandable() {
            let id = node.node_id().ok_or_else(element_not_available)?;
            return Ok(patterns::expand_collapse_provider(self.window.clone(), id).into());
        }
        if patternid == UIA_RangeValuePatternId && node.is_range_value() {
            let id = node.node_id().ok_or_else(element_not_available)?;
            return Ok(patterns::range_value_provider(self.window.clone(), id).into());
        }
        if patternid == UIA_GridPatternId && node.grid().is_some() {
            let id = node.node_id().ok_or_else(element_not_available)?;
            return Ok(grid::grid_provider(self.window.clone(), id).into());
        }
        if patternid == UIA_GridItemPatternId && node.grid_item().is_some() {
            let id = node.node_id().ok_or_else(element_not_available)?;
            return Ok(grid::grid_item_provider(self.window.clone(), id).into());
        }
        if patternid == UIA_TablePatternId && node.table().is_some() {
            let id = node.node_id().ok_or_else(element_not_available)?;
            return Ok(grid::table_provider(self.window.clone(), id).into());
        }
        if patternid == UIA_TableItemPatternId && node.table_item().is_some() {
            let id = node.node_id().ok_or_else(element_not_available)?;
            return Ok(grid::table_item_provider(self.window.clone(), id).into());
        }
        if patternid == UIA_TextPatternId
            && node.control_type() == ControlType::Edit
            && node.value().is_some()
        {
            let id = node.node_id().ok_or_else(element_not_available)?;
            return Ok(text::provider(self.window.clone(), id).into());
        }
        Err(Error::empty())
    }

    #[allow(non_snake_case)]
    fn GetPropertyValue(
        &self,
        propertyid: windows::Win32::UI::Accessibility::UIA_PROPERTY_ID,
    ) -> WinResult<VARIANT> {
        let (window, tree, index) = self.resolve()?;
        let node = tree.node_at(index).ok_or_else(element_not_available)?;
        let enabled = node.enabled && self.live_enabled(&window);
        if propertyid == UIA_NamePropertyId {
            return Ok(bstr_variant(&node.name));
        }
        // 描述来自 `described-by` 目标的已提交文本；没有描述关系时属性为空。
        if propertyid == UIA_HelpTextPropertyId {
            return Ok(bstr_variant(node.help_text().unwrap_or_default()));
        }
        // UIA 没有独立的 SortDirection 属性；排序列头按平台惯例把方向写进
        // ItemStatus，读屏与 Inspect 读取同一份已提交语义。
        if propertyid == UIA_ItemStatusPropertyId {
            return Ok(bstr_variant(node.sort_direction().map_or(
                "",
                |direction| match direction {
                    zenui_presentation::SnapshotSortDirection::Ascending => "Ascending",
                    zenui_presentation::SnapshotSortDirection::Descending => "Descending",
                },
            )));
        }
        // 助记符是静态元数据：禁用节点仍报告声明的键，只是不会被激活；
        // 隐藏窗口没有发布树，关闭的 overlay 子树不在树里。
        if propertyid == UIA_AccessKeyPropertyId || propertyid == UIA_AcceleratorKeyPropertyId {
            return Ok(bstr_variant(
                node.access_key
                    .map_or_else(String::new, access_key_text)
                    .as_str(),
            ));
        }
        if propertyid == UIA_AutomationIdPropertyId {
            return Ok(bstr_variant(&node.automation_id));
        }
        if propertyid == UIA_ControlTypePropertyId {
            return Ok(i32_variant(uia_id(node.control_type)));
        }
        if propertyid == UIA_ClassNamePropertyId {
            return Ok(bstr_variant(node.tag));
        }
        if propertyid == UIA_FrameworkIdPropertyId {
            return Ok(bstr_variant("ZenUI"));
        }
        if propertyid == UIA_ProviderDescriptionPropertyId {
            return Ok(bstr_variant("ZenUI accessibility provider"));
        }
        if propertyid == UIA_ProcessIdPropertyId {
            return Ok(i32_variant(std::process::id() as i32));
        }
        if propertyid == UIA_IsEnabledPropertyId {
            return Ok(bool_variant(enabled));
        }
        if propertyid == UIA_IsKeyboardFocusablePropertyId {
            return Ok(bool_variant(
                node.focusable && (enabled || (self.live_enabled(&window) && node.aria_disabled)),
            ));
        }
        if propertyid == UIA_HasKeyboardFocusPropertyId {
            let effective_focus = tree.effective_focused_index() == Some(index);
            return Ok(bool_variant(
                effective_focus
                    && (enabled || (self.live_enabled(&window) && node.aria_disabled))
                    && window_is_foreground(window.hwnd()),
            ));
        }
        if propertyid == UIA_IsOffscreenPropertyId {
            return Ok(bool_variant(node.offscreen));
        }
        if propertyid == UIA_IsPasswordPropertyId {
            return Ok(bool_variant(node.is_password()));
        }
        if propertyid == UIA_IsControlElementPropertyId
            || propertyid == UIA_IsContentElementPropertyId
        {
            return Ok(bool_variant(true));
        }
        if propertyid == UIA_IsDialogPropertyId {
            return Ok(bool_variant(node.is_dialog()));
        }
        // WindowPattern 的读取属性同时按元素属性发布：客户端无需取回 pattern
        // 就能读取这两个已提交语义；写方法仍只由 WindowPattern 提供。
        if propertyid == UIA_WindowIsModalPropertyId {
            return Ok(bool_variant(node.is_dialog() && node.modal() == Some(true)));
        }
        if propertyid == UIA_WindowIsTopmostPropertyId {
            return Ok(bool_variant(
                node.is_dialog() && tree.topmost_modal_root() == Some(index),
            ));
        }
        if propertyid == UIA_LiveSettingPropertyId
            && let Some(region) = node.live_region()
        {
            return Ok(i32_variant(live_setting_value(region)));
        }
        if propertyid == UIA_ToggleToggleStatePropertyId
            && let Some(state) = node.uia_toggle_state()
        {
            return Ok(i32_variant(state.0));
        }
        if propertyid == UIA_SelectionItemIsSelectedPropertyId
            && let Some(selected) = node.selected
        {
            return Ok(bool_variant(selected));
        }
        if node.is_selection_container() {
            if propertyid == UIA_SelectionCanSelectMultiplePropertyId {
                return Ok(bool_variant(node.multi_selectable == Some(true)));
            }
            if propertyid == UIA_SelectionIsSelectionRequiredPropertyId {
                return Ok(bool_variant(node.required));
            }
        }
        if propertyid == UIA_ExpandCollapseExpandCollapseStatePropertyId
            && let Some(expanded) = node.expanded
        {
            return Ok(i32_variant(expand_collapse_state(expanded).0));
        }
        if let Some(range) = node.range {
            if propertyid == UIA_RangeValueValuePropertyId {
                return Ok(f64_variant(range.value()));
            }
            if propertyid == UIA_RangeValueMinimumPropertyId {
                return Ok(f64_variant(range.min()));
            }
            if propertyid == UIA_RangeValueMaximumPropertyId {
                return Ok(f64_variant(range.max()));
            }
            if propertyid == UIA_RangeValueSmallChangePropertyId {
                return Ok(f64_variant(range.small_change()));
            }
            if propertyid == UIA_RangeValueLargeChangePropertyId {
                return Ok(f64_variant(range.large_change()));
            }
            if propertyid == UIA_RangeValueIsReadOnlyPropertyId {
                return Ok(bool_variant(range.read_only()));
            }
        }
        // Grid/Table 的分量与行列位置同时按元素属性发布：客户端无需取回
        // pattern 就能读取这些已提交结构；表头集合只在 pattern 方法里发布。
        if let Some(grid) = node.grid {
            if propertyid == UIA_GridRowCountPropertyId {
                return Ok(i32_variant(grid.row_count()));
            }
            if propertyid == UIA_GridColumnCountPropertyId {
                return Ok(i32_variant(grid.column_count()));
            }
        }
        if let Some(item) = node.grid_item {
            if propertyid == UIA_GridItemRowPropertyId {
                return Ok(i32_variant(item.row()));
            }
            if propertyid == UIA_GridItemColumnPropertyId {
                return Ok(i32_variant(item.column()));
            }
            if propertyid == UIA_GridItemRowSpanPropertyId {
                return Ok(i32_variant(item.row_span()));
            }
            if propertyid == UIA_GridItemColumnSpanPropertyId {
                return Ok(i32_variant(item.column_span()));
            }
        }
        if propertyid == UIA_TableRowOrColumnMajorPropertyId && node.table().is_some() {
            return Ok(i32_variant(RowOrColumnMajor_RowMajor.0));
        }
        if propertyid == UIA_LevelPropertyId
            && let Some(level) = node.level
        {
            return Ok(i32_variant(i32::from(level)));
        }
        // UIA 的 Level 是树项层级；标题层级是另一个属性，只发布在 heading 上。
        if propertyid == UIA_HeadingLevelPropertyId
            && node.role() == Some(Role::Heading)
            && let Some(level) = node.level
        {
            return Ok(i32_variant(i32::from(level)));
        }
        if propertyid == UIA_PositionInSetPropertyId
            && let Some(position) = node.position_in_set
        {
            return Ok(i32_variant(position));
        }
        if propertyid == UIA_SizeOfSetPropertyId
            && let Some(size) = node.size_of_set
        {
            return Ok(i32_variant(size));
        }
        if propertyid == UIA_OrientationPropertyId {
            return Ok(node
                .orientation
                .map_or_else(VARIANT::default, |orientation| {
                    let orientation = match orientation {
                        SnapshotOrientation::Horizontal => OrientationType_Horizontal,
                        SnapshotOrientation::Vertical => OrientationType_Vertical,
                    };
                    i32_variant(orientation.0)
                }));
        }
        if propertyid == UIA_IsRequiredForFormPropertyId {
            return Ok(bool_variant(node.required));
        }
        // UIA 的 IsDataValidForForm 是“有效”的正向属性；未声明 invalid 状态的
        // 节点保持有效默认值。
        if propertyid == UIA_IsDataValidForFormPropertyId {
            return Ok(bool_variant(node.invalid() != Some(true)));
        }
        if propertyid == UIA_BoundingRectanglePropertyId {
            let bounds = self.window_bounds(&window, &tree, node);
            // 安全：四个 f64 复制进 VARIANT 持有的 SAFEARRAY。
            return unsafe {
                InitVariantFromDoubleArray(&[bounds.left, bounds.top, bounds.width, bounds.height])
            };
        }
        if propertyid == UIA_NativeWindowHandlePropertyId && index == 0 {
            return Ok(i32_variant(window.hwnd().0 as isize as i32));
        }
        Ok(VARIANT::default())
    }

    #[allow(non_snake_case)]
    fn HostRawElementProvider(&self) -> WinResult<IRawElementProviderSimple> {
        let (window, _, index) = self.resolve()?;
        if index != 0 {
            return Err(Error::empty());
        }
        // 安全：句柄只用于查询宿主 provider；窗口销毁时返回错误。
        unsafe { UiaHostProviderFromHwnd(window.hwnd()) }
    }
}

impl IRawElementProviderFragment_Impl for ZenProvider_Impl {
    fn Navigate(&self, direction: NavigateDirection) -> WinResult<IRawElementProviderFragment> {
        let (_, tree, index) = self.resolve()?;
        let target = if direction == NavigateDirection_Parent {
            tree.parent_index(index)
        } else if direction == NavigateDirection_FirstChild {
            tree.child_indices(index)
                .and_then(|children| children.first().copied())
        } else if direction == NavigateDirection_LastChild {
            tree.child_indices(index)
                .and_then(|children| children.last().copied())
        } else if direction == NavigateDirection_NextSibling
            || direction == NavigateDirection_PreviousSibling
        {
            let parent = tree.parent_index(index).ok_or_else(Error::empty)?;
            let siblings = tree.child_indices(parent).ok_or_else(Error::empty)?;
            let position = siblings
                .iter()
                .position(|sibling| *sibling == index)
                .ok_or_else(Error::empty)?;
            if direction == NavigateDirection_NextSibling {
                siblings.get(position + 1).copied()
            } else {
                position
                    .checked_sub(1)
                    .and_then(|position| siblings.get(position).copied())
            }
        } else {
            None
        };
        match target {
            Some(target) => self.provider_for(&tree, target),
            None => Err(Error::empty()),
        }
    }

    fn GetRuntimeId(&self) -> WinResult<*mut SAFEARRAY> {
        let (_, tree, index) = self.resolve()?;
        if index == 0 {
            return Ok(std::ptr::null_mut());
        }
        let node = tree.node_at(index).ok_or_else(element_not_available)?;
        let runtime_id = node.runtime_id.ok_or_else(element_not_available)?;
        safe_array_i32(&[UiaAppendRuntimeId as i32, runtime_id])
    }

    fn BoundingRectangle(&self) -> WinResult<UiaRect> {
        let (window, tree, index) = self.resolve()?;
        let node = tree.node_at(index).ok_or_else(element_not_available)?;
        let bounds = self.window_bounds(&window, &tree, node);
        Ok(UiaRect {
            left: bounds.left,
            top: bounds.top,
            width: bounds.width,
            height: bounds.height,
        })
    }

    fn GetEmbeddedFragmentRoots(&self) -> WinResult<*mut SAFEARRAY> {
        let _ = self.resolve()?;
        Ok(std::ptr::null_mut())
    }

    fn SetFocus(&self) -> WinResult<()> {
        let (window, tree, index) = self.resolve()?;
        let node = tree.node_at(index).ok_or_else(element_not_available)?;
        if index == 0 {
            return Err(not_supported());
        }
        if !node_enabled(&window, node) && !(self.live_enabled(&window) && node.aria_disabled) {
            return Err(element_not_available());
        }
        if !node.focusable {
            return Err(not_supported());
        }
        let id = node.node_id().ok_or_else(element_not_available)?;
        // 前台检查留给 UI 线程：从 provider 调用到执行之间窗口可能已经切到前台。
        if !window.enqueue_node(UiAction::SetFocus { node: id }) {
            return Err(element_not_available());
        }
        Ok(())
    }

    fn FragmentRoot(&self) -> WinResult<IRawElementProviderFragmentRoot> {
        let _ = self.resolve()?;
        self.root_provider()
    }
}

impl IRawElementProviderFragmentRoot_Impl for ZenProvider_Impl {
    fn ElementProviderFromPoint(&self, x: f64, y: f64) -> WinResult<IRawElementProviderFragment> {
        let (window, tree, _) = self.resolve()?;
        let scale = f64::from(tree.scale());
        if scale <= 0.0 {
            return Err(Error::empty());
        }
        let origin = client_origin(window.hwnd());
        let local_x = (x - f64::from(origin.0)) / scale;
        let local_y = (y - f64::from(origin.1)) / scale;
        let viewport = tree.root().rect;
        if local_x < 0.0
            || local_y < 0.0
            || local_x >= f64::from(viewport.width)
            || local_y >= f64::from(viewport.height)
        {
            return Err(Error::empty());
        }
        for index in (1..tree.nodes.len()).rev() {
            let node = &tree.nodes[index];
            if node.offscreen {
                continue;
            }
            let rect = node.rect;
            if local_x >= f64::from(rect.x)
                && local_x < f64::from(rect.x + rect.width)
                && local_y >= f64::from(rect.y)
                && local_y < f64::from(rect.y + rect.height)
            {
                return self.provider_for(&tree, index);
            }
        }
        // 视口内没有子节点命中时，窗口根就是该点上的元素。
        self.provider_for(&tree, 0)
    }

    fn GetFocus(&self) -> WinResult<IRawElementProviderFragment> {
        let (window, tree, _) = self.resolve()?;
        if !self.live_enabled(&window) || !window_is_foreground(window.hwnd()) {
            return Err(Error::empty());
        }
        match tree.effective_focused_index() {
            Some(index) => self.provider_for(&tree, index),
            None => Err(Error::empty()),
        }
    }
}

fn uia_id(control: ControlType) -> i32 {
    let id = match control {
        ControlType::Window => UIA_WindowControlTypeId,
        ControlType::Group => UIA_GroupControlTypeId,
        ControlType::ToolBar => UIA_ToolBarControlTypeId,
        ControlType::List => UIA_ListControlTypeId,
        ControlType::ListItem => UIA_ListItemControlTypeId,
        ControlType::Text => UIA_TextControlTypeId,
        ControlType::Button => UIA_ButtonControlTypeId,
        ControlType::CheckBox => UIA_CheckBoxControlTypeId,
        ControlType::Edit => UIA_EditControlTypeId,
        ControlType::Custom => UIA_CustomControlTypeId,
        ControlType::RadioButton => UIA_RadioButtonControlTypeId,
        ControlType::ComboBox => UIA_ComboBoxControlTypeId,
        ControlType::Tab => UIA_TabControlTypeId,
        ControlType::TabItem => UIA_TabItemControlTypeId,
        ControlType::Pane => UIA_PaneControlTypeId,
        ControlType::ToolTip => UIA_ToolTipControlTypeId,
        ControlType::ProgressBar => UIA_ProgressBarControlTypeId,
        ControlType::Slider => UIA_SliderControlTypeId,
        ControlType::Tree => UIA_TreeControlTypeId,
        ControlType::TreeItem => UIA_TreeItemControlTypeId,
        ControlType::Table => UIA_TableControlTypeId,
        ControlType::DataItem => UIA_DataItemControlTypeId,
        ControlType::HeaderItem => UIA_HeaderItemControlTypeId,
        ControlType::Hyperlink => UIA_HyperlinkControlTypeId,
        ControlType::MenuBar => UIA_MenuBarControlTypeId,
        ControlType::Menu => UIA_MenuControlTypeId,
        ControlType::MenuItem => UIA_MenuItemControlTypeId,
        ControlType::DataGrid => UIA_DataGridControlTypeId,
        ControlType::Spinner => UIA_SpinnerControlTypeId,
        ControlType::Document => UIA_DocumentControlTypeId,
        ControlType::Separator => UIA_SeparatorControlTypeId,
        ControlType::StatusBar => UIA_StatusBarControlTypeId,
        ControlType::Image => UIA_ImageControlTypeId,
    };
    id.0
}

/// 已提交布尔展开状态到 UIA ExpandCollapseState 的映射。
///
/// 类型化语义只有展开/折叠两态；没有部分展开或叶子节点的独立声明。
pub(crate) fn expand_collapse_state(
    expanded: bool,
) -> windows::Win32::UI::Accessibility::ExpandCollapseState {
    if expanded {
        ExpandCollapseState_Expanded
    } else {
        ExpandCollapseState_Collapsed
    }
}

/// 实时区域优先级到 UIA LiveSetting 数值的映射。
///
/// UIA 的 LiveSetting 是 `Off = 0`、`Polite = 1`、`Assertive = 2`；本框架
/// 只为实际会播报的区域暴露该属性，因此 `Off` 不出现。
pub(crate) const fn live_setting_value(region: LiveRegion) -> i32 {
    match region {
        LiveRegion::Polite => 1,
        LiveRegion::Assertive => 2,
    }
}

fn element_not_available() -> Error {
    Error::from_hresult(HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32))
}

fn not_supported() -> Error {
    Error::from_hresult(HRESULT(UIA_E_NOTSUPPORTED as i32))
}

fn invalid_operation() -> Error {
    Error::from_hresult(HRESULT(UIA_E_INVALIDOPERATION as i32))
}

pub(crate) fn window_is_foreground(hwnd: HWND) -> bool {
    // 安全：只比较前台窗口句柄。
    unsafe { GetForegroundWindow() == hwnd }
}

fn client_origin(hwnd: HWND) -> (i32, i32) {
    let mut point = POINT { x: 0, y: 0 };
    // 安全：point 是本地输出缓冲；句柄只用于线程安全的坐标查询。
    if unsafe { ClientToScreen(hwnd, &mut point) }.as_bool() {
        (point.x, point.y)
    } else {
        (0, 0)
    }
}

fn physical_rect(rect: Rect, origin: (i32, i32), scale: f32) -> PhysicalRect {
    let scale = f64::from(scale);
    PhysicalRect {
        left: f64::from(origin.0) + f64::from(rect.x) * scale,
        top: f64::from(origin.1) + f64::from(rect.y) * scale,
        width: f64::from(rect.width) * scale,
        height: f64::from(rect.height) * scale,
    }
}

/// UIA 助记符文本：`Alt+` 加字符大写。
///
/// ZenUI 的 access key 没有独立于 Alt 的快捷键概念，AccessKey 与
/// AcceleratorKey 因此报告同一个组合。
fn access_key_text(character: char) -> String {
    let mut text = String::from("Alt+");
    text.extend(character.to_uppercase());
    text
}

fn bstr_variant(value: &str) -> VARIANT {
    scalar_variant(
        VT_BSTR,
        VARIANT_0_0_0 {
            bstrVal: ManuallyDrop::new(BSTR::from(value)),
        },
    )
}

fn bool_variant(value: bool) -> VARIANT {
    scalar_variant(
        VT_BOOL,
        VARIANT_0_0_0 {
            boolVal: VARIANT_BOOL(if value {
                VARIANT_TRUE.0
            } else {
                VARIANT_FALSE.0
            }),
        },
    )
}

fn i32_variant(value: i32) -> VARIANT {
    scalar_variant(VT_I4, VARIANT_0_0_0 { lVal: value })
}

fn f64_variant(value: f64) -> VARIANT {
    scalar_variant(VT_R8, VARIANT_0_0_0 { dblVal: value })
}

fn scalar_variant(vt: VARENUM, value: VARIANT_0_0_0) -> VARIANT {
    VARIANT {
        Anonymous: VARIANT_0 {
            Anonymous: ManuallyDrop::new(VARIANT_0_0 {
                vt,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: value,
            }),
        },
    }
}

fn safe_array_i32(values: &[i32]) -> WinResult<*mut SAFEARRAY> {
    // 安全：数组与索引都是本地值；创建的 SAFEARRAY 交给 UIA 持有。
    unsafe {
        let array = SafeArrayCreateVector(VT_I4, 0, values.len() as u32);
        if array.is_null() {
            return Err(Error::from_hresult(E_OUTOFMEMORY));
        }
        for (position, value) in values.iter().enumerate() {
            let index = position as i32;
            if let Err(error) = SafeArrayPutElement(array, &index, (value as *const i32).cast()) {
                let _ = SafeArrayDestroy(array);
                return Err(error);
            }
        }
        Ok(array)
    }
}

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

    #[test]
    fn every_control_type_maps_to_its_uia_control_type_id() {
        let mappings = [
            (ControlType::Window, UIA_WindowControlTypeId),
            (ControlType::Group, UIA_GroupControlTypeId),
            (ControlType::ToolBar, UIA_ToolBarControlTypeId),
            (ControlType::List, UIA_ListControlTypeId),
            (ControlType::ListItem, UIA_ListItemControlTypeId),
            (ControlType::Text, UIA_TextControlTypeId),
            (ControlType::Button, UIA_ButtonControlTypeId),
            (ControlType::CheckBox, UIA_CheckBoxControlTypeId),
            (ControlType::Edit, UIA_EditControlTypeId),
            (ControlType::Custom, UIA_CustomControlTypeId),
            (ControlType::RadioButton, UIA_RadioButtonControlTypeId),
            (ControlType::ComboBox, UIA_ComboBoxControlTypeId),
            (ControlType::Tab, UIA_TabControlTypeId),
            (ControlType::TabItem, UIA_TabItemControlTypeId),
            (ControlType::Pane, UIA_PaneControlTypeId),
            (ControlType::ToolTip, UIA_ToolTipControlTypeId),
            (ControlType::ProgressBar, UIA_ProgressBarControlTypeId),
            (ControlType::Slider, UIA_SliderControlTypeId),
            (ControlType::Tree, UIA_TreeControlTypeId),
            (ControlType::TreeItem, UIA_TreeItemControlTypeId),
            (ControlType::Table, UIA_TableControlTypeId),
            (ControlType::DataItem, UIA_DataItemControlTypeId),
            (ControlType::HeaderItem, UIA_HeaderItemControlTypeId),
            (ControlType::Hyperlink, UIA_HyperlinkControlTypeId),
            (ControlType::MenuBar, UIA_MenuBarControlTypeId),
            (ControlType::Menu, UIA_MenuControlTypeId),
            (ControlType::MenuItem, UIA_MenuItemControlTypeId),
            (ControlType::DataGrid, UIA_DataGridControlTypeId),
            (ControlType::Spinner, UIA_SpinnerControlTypeId),
            (ControlType::Document, UIA_DocumentControlTypeId),
            (ControlType::Separator, UIA_SeparatorControlTypeId),
            (ControlType::StatusBar, UIA_StatusBarControlTypeId),
            (ControlType::Image, UIA_ImageControlTypeId),
        ];
        assert_eq!(
            mappings.len(),
            33,
            "each ControlType has exactly one UIA id"
        );
        for (control, expected) in mappings {
            assert_eq!(uia_id(control), expected.0, "control {control:?}");
        }
    }
}
