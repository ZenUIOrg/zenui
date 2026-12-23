//! 平台中立的辅助功能树。
//!
//! 树从已提交快照与同一份场景派生：角色、名称、AutomationId、启用/可聚焦/
//! 焦点/离屏、toggle、动作、值、组合状态及文本几何。它不分配 UIA provider
//! id，也不接触 COM；Windows 宿主在它之上附加 provider 身份与物理坐标。

use std::collections::HashMap;

use zenui_presentation::{
    NodeId, PresentationSnapshot, SnapshotAction, SnapshotActions, SnapshotAttr, SnapshotElement,
    SnapshotLive, SnapshotNode, SnapshotOrientation, SnapshotSemantics, SnapshotSortDirection,
    SnapshotState,
};
use zenui_style::vocabulary::Role;

use crate::layout::geometry::{Rect, Viewport};
use crate::scene::{DecorationKind, Scene};

mod structure;

use self::structure::{band_parents, derive_structure};

/// 实时区域的播报优先级。
///
/// 由已提交角色派生：`status` 是礼貌播报，`alert` 是立即播报。当前词汇表没有
/// 独立的 `aria-live` 声明；组件用角色选择播报优先级，辅助技术通过 UIA
/// LiveSetting 属性读取同一份值。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiveRegion {
    /// 等待读屏空闲后播报。
    Polite,
    /// 立即打断并播报。
    Assertive,
}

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
    /// 表格的行头或列头单元格。
    HeaderItem,
    /// 导航链接。
    Hyperlink,
    /// 菜单栏容器。
    MenuBar,
    /// 菜单容器。
    Menu,
    /// 菜单中的一项。
    MenuItem,
    /// 交互式二维数据网格。
    DataGrid,
    /// 步进数值控件。
    Spinner,
    /// 文档容器。
    Document,
    /// 分隔条。
    Separator,
    /// 状态栏。
    StatusBar,
    /// 图像。
    Image,
}

/// 语义角色对应的 UIA 控制类型。
///
/// 映射对 [`Role`] 穷举：新增角色会让本函数编译失败，直到给出映射。
pub fn role_control_type(role: Role) -> ControlType {
    match role {
        Role::Presentation | Role::None => ControlType::Group,
        Role::Button => ControlType::Button,
        Role::Checkbox => ControlType::CheckBox,
        Role::Radio => ControlType::RadioButton,
        Role::Switch => ControlType::Button,
        Role::RadioGroup => ControlType::Group,
        Role::Combobox => ControlType::ComboBox,
        Role::Listbox | Role::List => ControlType::List,
        Role::Option | Role::ListItem => ControlType::ListItem,
        Role::TabList => ControlType::Tab,
        Role::Tab => ControlType::TabItem,
        Role::TabPanel => ControlType::Pane,
        Role::Dialog => ControlType::Pane,
        Role::AlertDialog => ControlType::Pane,
        Role::Tooltip => ControlType::ToolTip,
        Role::ProgressBar => ControlType::ProgressBar,
        Role::Meter => ControlType::ProgressBar,
        Role::Slider => ControlType::Slider,
        Role::SpinButton => ControlType::Spinner,
        Role::Separator => ControlType::Separator,
        Role::Group | Role::Navigation | Role::Region => ControlType::Group,
        Role::Toolbar => ControlType::ToolBar,
        Role::Text => ControlType::Text,
        Role::TextBox | Role::SearchBox => ControlType::Edit,
        Role::Kbd => ControlType::Text,
        Role::Heading => ControlType::Text,
        Role::Status => ControlType::StatusBar,
        Role::Alert => ControlType::Pane,
        Role::Tree => ControlType::Tree,
        Role::TreeItem => ControlType::TreeItem,
        Role::Table => ControlType::Table,
        Role::Grid => ControlType::DataGrid,
        Role::Row | Role::Cell | Role::GridCell => ControlType::DataItem,
        Role::RowHeader | Role::ColumnHeader => ControlType::HeaderItem,
        Role::ScrollView => ControlType::Pane,
        Role::Image => ControlType::Image,
        Role::Link => ControlType::Hyperlink,
        Role::MenuBar => ControlType::MenuBar,
        Role::Menu => ControlType::Menu,
        Role::MenuItem | Role::MenuItemCheckbox | Role::MenuItemRadio => ControlType::MenuItem,
        Role::Main => ControlType::Group,
        Role::Spacer => ControlType::Custom,
    }
}

/// 一个窗口的只读辅助功能树。
#[derive(Debug)]
pub struct AccessibilitySnapshot {
    nodes: Vec<AccessibleNode>,
    by_node: HashMap<NodeId, usize>,
    viewport: Viewport,
}

/// 树中一个可访问节点；根节点没有 `NodeId`。
#[derive(Debug)]
pub struct AccessibleNode {
    node_id: Option<NodeId>,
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
    value_text: Option<String>,
    has_popup: Option<String>,
    current: Option<String>,
    range: Option<RangeValue>,
    selection_container: bool,
    level: Option<u8>,
    position_in_set: Option<i32>,
    size_of_set: Option<i32>,
    orientation: Option<SnapshotOrientation>,
    sort_direction: Option<SnapshotSortDirection>,
    column_index: Option<u32>,
    column_count: Option<u32>,
    grid: Option<GridInfo>,
    grid_item: Option<GridItemInfo>,
    table: Option<TableInfo>,
    table_item: Option<TableItemInfo>,
    actions: SnapshotActions,
    value: Option<String>,
    composing: bool,
    /// 密码模式：值已逐字符掩码，`GetText`/ValuePattern 不暴露明文。
    password: bool,
    /// 类型化只读语义：编辑器值可读不可写，选择控件拒绝选择写动作。
    read_only: bool,
    text: Option<TextGeometry>,
    scroll: Option<ScrollGeometry>,
    rect: Rect,
    parent: Option<usize>,
    children: Vec<usize>,
}

/// RangeValue 的已提交数值、边界与步长。
///
/// 值来自快照 `value` 数据位，边界与步长来自类型化语义；它在发布时量化并
/// 夹取一次，之后不可变。UIA provider 与 UI 线程重验共用 [`RangeValue::snap`]。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RangeValue {
    value: f64,
    min: f64,
    max: f64,
    step: Option<f64>,
    read_only: bool,
}

impl RangeValue {
    /// 由数值、边界、步长与只读状态构造。
    ///
    /// 发布路径使用 [`range_value_of`]；本构造器供测试与下游检查器搭建
    /// 已知几何，不执行量化或校验。
    pub const fn new(value: f64, min: f64, max: f64, step: Option<f64>, read_only: bool) -> Self {
        Self {
            value,
            min,
            max,
            step,
            read_only,
        }
    }

    /// 已提交数值，已夹取到 `[min, max]`。
    pub const fn value(&self) -> f64 {
        self.value
    }

    /// 下界。
    pub const fn min(&self) -> f64 {
        self.min
    }

    /// 上界。
    pub const fn max(&self) -> f64 {
        self.max
    }

    /// 步长；没有声明或不是正数时为 `None`。
    pub const fn step(&self) -> Option<f64> {
        self.step
    }

    /// UIA SmallChange：没有步长时为 0，表示不支持小增量。
    pub const fn small_change(&self) -> f64 {
        match self.step {
            Some(step) => step,
            None => 0.0,
        }
    }

    /// UIA LargeChange；框架只有一个类型化步长，大小增量一致。
    pub const fn large_change(&self) -> f64 {
        self.small_change()
    }

    /// 值是否只读：只读语义或没有接受输入的动作。
    pub const fn read_only(&self) -> bool {
        self.read_only
    }

    /// 把输入量化到步长并夹取到区间；非有限值返回 `None`。
    ///
    /// 量化以 `min` 为原点、四舍五入到最近的步长倍数，再夹取。provider
    /// 排队前与 UI 线程重验时都调用本方法，保证两处结果一致。
    pub fn snap(&self, value: f64) -> Option<f64> {
        if !value.is_finite() {
            return None;
        }
        let snapped = match self.step {
            Some(step) => self.min + ((value - self.min) / step).round() * step,
            None => value,
        };
        Some(snapped.clamp(self.min, self.max))
    }
}

/// 从已提交元素派生 RangeValue；边界必须成对且非递减，数值必须可解析。
///
/// 这是 provider 发布与 UI 线程重验共用的唯一派生入口。
pub fn range_value_of(element: &SnapshotElement) -> Option<RangeValue> {
    // 文本输入拥有 Value/Text pattern 与整体替换语义；RangeValue 写入只
    // 派发 `on:input`，不能让同一元素出现两个互相竞争的值写入口。
    if element.tag() == "text-input" {
        return None;
    }
    let range = element.semantics().value_range()?;
    let min = range.min()?;
    let max = range.max()?;
    if !min.is_finite() || !max.is_finite() || min > max {
        return None;
    }
    let value = element.text_value()?.trim().parse::<f64>().ok()?;
    if !value.is_finite() {
        return None;
    }
    let step = range.step().filter(|step| step.is_finite() && *step > 0.0);
    let sem = element.semantics();
    let read_only =
        sem.state(SnapshotState::ReadOnly) == Some(true) || !sem.has_action(SnapshotAction::Input);
    Some(RangeValue {
        value: value.clamp(min, max),
        min,
        max,
        step,
        read_only,
    })
}

/// 网格或表格容器的已提交结构。
///
/// 行列计数在发布时从结构派生一次：`table` 子树里的 `row` 是行，
/// `cell`/`rowheader`/`columnheader` 是单元格。窗口化 `For` 的行带把行数
/// 扩展成声明的总行数，虚拟窗口外的行没有节点。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GridInfo {
    row_count: i32,
    column_count: i32,
}

impl GridInfo {
    /// 从行列计数构造；只供派生路径与测试使用。
    pub const fn new(row_count: i32, column_count: i32) -> Self {
        Self {
            row_count,
            column_count,
        }
    }

    /// 行数；窗口化表格是声明的总行数。
    pub const fn row_count(self) -> i32 {
        self.row_count
    }

    /// 列数；取已挂载行中最多的单元格数。
    pub const fn column_count(self) -> i32 {
        self.column_count
    }
}

/// 单元格在网格中的位置。
///
/// 跨度固定为 1：一份已提交单元格就是一个格子，布局跨 span 不进入 UIA。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GridItemInfo {
    row: i32,
    column: i32,
    grid: NodeId,
}

impl GridItemInfo {
    /// 从零基行列与所属容器构造。
    pub const fn new(row: i32, column: i32, grid: NodeId) -> Self {
        Self { row, column, grid }
    }

    /// 零基行号；窗口化行使用声明的逻辑行号。
    pub const fn row(self) -> i32 {
        self.row
    }

    /// 零基列号。
    pub const fn column(self) -> i32 {
        self.column
    }

    /// 行跨度；框架固定为 1。
    pub const fn row_span(self) -> i32 {
        1
    }

    /// 列跨度；框架固定为 1。
    pub const fn column_span(self) -> i32 {
        1
    }

    /// 所属网格容器。
    pub const fn grid(self) -> NodeId {
        self.grid
    }
}

/// 表格容器的已提交结构与表头。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableInfo {
    row_count: i32,
    column_count: i32,
    row_headers: Vec<NodeId>,
    column_headers: Vec<NodeId>,
}

impl TableInfo {
    /// 从计数与已提交表头构造。
    pub fn new(
        row_count: i32,
        column_count: i32,
        row_headers: Vec<NodeId>,
        column_headers: Vec<NodeId>,
    ) -> Self {
        Self {
            row_count,
            column_count,
            row_headers,
            column_headers,
        }
    }

    /// 行数；窗口化表格是声明的总行数。
    pub const fn row_count(&self) -> i32 {
        self.row_count
    }

    /// 列数。
    pub const fn column_count(&self) -> i32 {
        self.column_count
    }

    /// 行头单元格，按行优先顺序。
    pub fn row_headers(&self) -> &[NodeId] {
        &self.row_headers
    }

    /// 列头单元格，按行优先顺序。
    pub fn column_headers(&self) -> &[NodeId] {
        &self.column_headers
    }
}

/// 单元格作为表格项时的位置与关联表头。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableItemInfo {
    row: i32,
    column: i32,
    row_headers: Vec<NodeId>,
    column_headers: Vec<NodeId>,
    table: NodeId,
}

impl TableItemInfo {
    /// 从位置、关联表头与所属表格构造。
    pub fn new(
        row: i32,
        column: i32,
        row_headers: Vec<NodeId>,
        column_headers: Vec<NodeId>,
        table: NodeId,
    ) -> Self {
        Self {
            row,
            column,
            row_headers,
            column_headers,
            table,
        }
    }

    /// 零基行号。
    pub const fn row(&self) -> i32 {
        self.row
    }

    /// 零基列号。
    pub const fn column(&self) -> i32 {
        self.column
    }

    /// 同一行里的行头单元格。
    pub fn row_headers(&self) -> &[NodeId] {
        &self.row_headers
    }

    /// 同一列里的列头单元格。
    pub fn column_headers(&self) -> &[NodeId] {
        &self.column_headers
    }

    /// 所属表格容器。
    pub const fn table(&self) -> NodeId {
        self.table
    }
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

/// 一个滚动容器或窗口根的二维滚动几何。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollGeometry {
    viewport_width: f32,
    content_width: f32,
    offset_x: i32,
    max_x: i32,
    viewport_height: f32,
    content_height: f32,
    offset_y: i32,
    max_y: i32,
}

impl ScrollGeometry {
    /// 只有垂直轴的滚动几何；水平轴按不可滚动报告。
    pub const fn new(
        viewport_height: f32,
        content_height: f32,
        offset: i32,
        max_offset: i32,
    ) -> Self {
        Self {
            viewport_width: 0.0,
            content_width: 0.0,
            offset_x: 0,
            max_x: 0,
            viewport_height,
            content_height,
            offset_y: offset,
            max_y: max_offset,
        }
    }

    /// 从场景的容器度量构造；不可滚动的轴以零最大偏移报告。
    pub fn from_container(container: &crate::scene::ScrollContainer) -> Self {
        Self {
            viewport_width: container.padding_box().width,
            content_width: container.content_width(),
            offset_x: container.offset().x(),
            max_x: container.max_offset().x(),
            viewport_height: container.padding_box().height,
            content_height: container.content_height(),
            offset_y: container.offset().y(),
            max_y: container.max_offset().y(),
        }
    }

    /// 最大垂直偏移。
    pub const fn max_offset(&self) -> i32 {
        self.max_y
    }

    /// 最大水平偏移。
    pub const fn max_offset_x(&self) -> i32 {
        self.max_x
    }

    /// 已应用的垂直偏移。
    pub const fn offset(&self) -> i32 {
        self.offset_y
    }

    /// 已应用的水平偏移。
    pub const fn offset_x(&self) -> i32 {
        self.offset_x
    }

    /// 内容是否可垂直滚动。
    pub const fn vertically_scrollable(&self) -> bool {
        self.max_y > 0
    }

    /// 内容是否可水平滚动。
    pub const fn horizontally_scrollable(&self) -> bool {
        self.max_x > 0
    }

    /// 是否有任一轴可以滚动。
    pub const fn is_scrollable(&self) -> bool {
        self.max_y > 0 || self.max_x > 0
    }

    /// 视口占内容高度的百分比。
    pub fn vertical_view_size(&self) -> f64 {
        view_size(self.viewport_height, self.content_height)
    }

    /// 视口占内容宽度的百分比。
    pub fn horizontal_view_size(&self) -> f64 {
        view_size(self.viewport_width, self.content_width)
    }

    /// 已应用偏移占最大偏移的百分比；不可滚动时为 `None`。
    pub fn vertical_scroll_percent(&self) -> Option<f64> {
        scroll_percent(self.offset_y, self.max_y)
    }

    /// 水平偏移占最大偏移的百分比；不可滚动时为 `None`。
    pub fn horizontal_scroll_percent(&self) -> Option<f64> {
        scroll_percent(self.offset_x, self.max_x)
    }
}

/// 视口占内容范围的百分比，夹到 0–100。
fn view_size(viewport: f32, content: f32) -> f64 {
    if content <= 0.0 {
        return 100.0;
    }
    (f64::from(viewport) / f64::from(content) * 100.0).clamp(0.0, 100.0)
}

/// 密码模式的辅助功能文本：每个值字符一个掩码字形，字符数与值一致。
///
/// 换行保留为换行，多行密码文档仍有行结构；其余字符一律掩码。
fn masked_value(value: &str) -> String {
    value
        .chars()
        .map(|scalar| match scalar {
            '\n' | '\r' => scalar,
            _ => '\u{2022}',
        })
        .collect()
}

/// 偏移占最大偏移的百分比；不可滚动时为 `None`。
fn scroll_percent(offset: i32, max: i32) -> Option<f64> {
    (max > 0).then(|| (f64::from(offset) / f64::from(max) * 100.0).clamp(0.0, 100.0))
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

    /// 发布时窗口根的滚动几何；根不可滚动时为 `None`。
    ///
    /// 元素容器的几何在各自节点上；窗口根只在内容真的溢出时暴露。
    pub fn scroll_geometry(&self) -> Option<ScrollGeometry> {
        self.root().scroll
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

    /// 实时区域的播报文本：优先子树文本，空时回退到 `label`。
    ///
    /// 不是实时区域时为 `None`。
    pub fn live_text(&self) -> Option<&str> {
        self.live.map(|_| self.live_text.as_str())
    }

    /// intrinsic 标签；根节点是宿主窗口类名。
    pub const fn tag(&self) -> &'static str {
        self.tag
    }

    /// UIA 名称：优先 trim 后的类型化 `label` 语义，否则 trim 后的可见文本。
    pub fn name(&self) -> &str {
        &self.name
    }

    /// 元素是否仅声明 `aria-disabled="true"`（语义禁用但保留聚焦能力）。
    pub const fn aria_disabled(&self) -> bool {
        self.aria_disabled
    }

    /// 活动后代关系目标（`aria-activedescendant`）。
    pub const fn active_descendant(&self) -> Option<NodeId> {
        self.active_descendant
    }

    /// 人类可读数值文本（`aria-valuetext`）。
    pub fn value_text(&self) -> Option<&str> {
        self.value_text.as_deref()
    }

    /// 关联弹层类型（`aria-haspopup`）。
    pub fn has_popup(&self) -> Option<&str> {
        self.has_popup.as_deref()
    }

    /// 当前项指示（`aria-current`）。
    pub fn current(&self) -> Option<&str> {
        self.current.as_deref()
    }

    /// `id` 属性映射的 AutomationId。
    pub fn automation_id(&self) -> &str {
        &self.automation_id
    }

    /// 已提交 `access-key` 的单个字符；没有声明时为 `None`。
    ///
    /// 它不区分启用状态：禁用节点仍报告声明的助记符，只是不会被激活。
    /// 宿主把它映射为 UIA AccessKey/AcceleratorKey 文本。
    pub const fn access_key(&self) -> Option<char> {
        self.access_key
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

    /// `checked` 数据属性或类型化按下状态的切换值。
    pub const fn toggle_state(&self) -> Option<bool> {
        self.toggle_state
    }

    /// 类型化 `indeterminate` 状态；复用 UIA ToggleState 的第三态。
    pub const fn indeterminate(&self) -> Option<bool> {
        self.indeterminate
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

    /// 字段的类型化 `invalid` 状态；未声明时为 `None`。
    ///
    /// Windows 宿主把它按取反映射到 UIA IsDataValidForForm：`Some(false)` 是
    /// 有效，`Some(true)` 是无效，`None` 保持属性的有效默认值。
    pub const fn invalid(&self) -> Option<bool> {
        self.invalid
    }

    /// `described-by` 目标的名称文本；没有描述关系或目标为空时为 `None`。
    ///
    /// 描述目标是已提交节点：这里在树构建时解析其 `label` 或文本内容，
    /// 宿主把它发布为 UIA HelpText。错误文本不走这里，它由 `alert`/`status`
    /// 实时区域播报。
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

    /// 节点是否暴露 SelectionItem：自身声明了 `selected` 状态。
    pub const fn is_selection_item(&self) -> bool {
        self.selected.is_some()
    }

    /// 节点是否暴露 ExpandCollapse：自身声明了 `expanded` 状态。
    pub const fn is_expandable(&self) -> bool {
        self.expanded.is_some()
    }

    /// 节点是否暴露 RangeValue。
    pub const fn is_range_value(&self) -> bool {
        self.range.is_some()
    }

    /// 显式或结构派生的层级；树项的层级按树深度派生。
    pub const fn level(&self) -> Option<u8> {
        self.level
    }

    /// 在同类兄弟集合中的一基位置；列表项、树项与表格行有值。
    pub const fn position_in_set(&self) -> Option<i32> {
        self.position_in_set
    }

    /// 同类兄弟集合的大小；与 [`Self::position_in_set`] 成对。
    pub const fn size_of_set(&self) -> Option<i32> {
        self.size_of_set
    }

    /// 已提交的方向语义。
    pub const fn orientation(&self) -> Option<SnapshotOrientation> {
        self.orientation
    }

    /// 列头声明的排序方向；未声明或未排序时为 `None`。
    pub const fn sort_direction(&self) -> Option<SnapshotSortDirection> {
        self.sort_direction
    }

    /// 单元格声明的零基逻辑列号；未声明时为 `None`。
    pub const fn column_index(&self) -> Option<u32> {
        self.column_index
    }

    /// 表格声明的总列数；未声明时为 `None`。
    pub const fn column_count(&self) -> Option<u32> {
        self.column_count
    }

    /// 网格/表格容器的行列结构；普通节点为 `None`。
    pub const fn grid(&self) -> Option<GridInfo> {
        self.grid
    }

    /// 单元格在网格中的位置；只有表格结构里的单元格有值。
    pub const fn grid_item(&self) -> Option<GridItemInfo> {
        self.grid_item
    }

    /// 表格容器的结构与表头；只有 `table` 角色节点有值。
    pub fn table(&self) -> Option<&TableInfo> {
        self.table.as_ref()
    }

    /// 单元格作为表格项的位置与关联表头。
    pub fn table_item(&self) -> Option<&TableItemInfo> {
        self.table_item.as_ref()
    }

    /// 快照声明的用户动作。
    pub const fn actions(&self) -> SnapshotActions {
        self.actions
    }

    /// 指定动作是否有已挂载处理器。
    pub const fn has_action(&self, action: SnapshotAction) -> bool {
        self.actions.contains(action)
    }

    /// `ValuePattern` 的已提交值：文本输入是编辑值，组合框是 `value`
    /// 数据位；其他节点为 `None`。
    pub fn value(&self) -> Option<&str> {
        self.value.as_deref()
    }

    /// 文本输入是否处于 IME 组合中。
    pub const fn composing(&self) -> bool {
        self.composing
    }

    /// 文本输入是否处于密码模式。
    ///
    /// 密码节点的 `value()` 是逐字符掩码；客户端应据 UIA `IsPassword`
    /// 隐藏值，而不是把它当明文。
    pub const fn is_password(&self) -> bool {
        self.password
    }

    /// 文本输入是否只读；只读节点仍可选择与读取值。
    pub const fn is_read_only(&self) -> bool {
        self.read_only
    }

    /// 文本输入的字符几何；只有 `text-input` 有值。
    pub const fn text_geometry(&self) -> Option<&TextGeometry> {
        self.text.as_ref()
    }

    /// 该节点作为滚动容器时的二维几何；不可滚动时为 `None`。
    pub const fn scroll_geometry(&self) -> Option<ScrollGeometry> {
        self.scroll
    }

    /// 该节点是否暴露 UIA `ScrollPattern`。
    pub const fn is_scroll_container(&self) -> bool {
        match self.scroll {
            Some(scroll) => scroll.is_scrollable(),
            None => false,
        }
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
    // 关系目标的名称与描述在同一棵已提交快照里解析一次：`labelled-by` 的
    // 名称与 `described-by` 的 HelpText 都读取目标节点，而不是字符串 id 或
    // 结构位置。目标还必须出现在已提交场景里：关闭的 overlay 子树不在场景
    // 中，它的文本不能经关系读取暴露给辅助技术。
    let in_scene_visibility: HashMap<NodeId, bool> = scene
        .elements()
        .iter()
        .map(|element| (element.id(), element.resolved_style().is_css_visible()))
        .collect();
    let mut name_sources = HashMap::new();
    for node in snapshot.roots() {
        collect_name_sources(node, &in_scene_visibility, &mut name_sources);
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
fn is_decorative_content(element: &SnapshotElement) -> bool {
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
fn relation_text(element: &SnapshotElement, visibility: &HashMap<NodeId, bool>) -> Option<String> {
    if let Some(label) = element.label() {
        let label = label.trim();
        if !label.is_empty() {
            return Some(label.to_owned());
        }
    }
    let text = live_text(element, visibility);
    (!text.trim().is_empty()).then(|| text.trim().to_owned())
}

fn collect_name_sources(
    node: &SnapshotNode,
    visibility: &HashMap<NodeId, bool>,
    sources: &mut HashMap<NodeId, String>,
) {
    let SnapshotNode::Element(element) = node else {
        return;
    };
    let Some(&css_visible) = visibility.get(&element.id()) else {
        // 关闭的 overlay 或 `display: none` 子树整棵不在场景里，后代同样不可见。
        return;
    };
    if css_visible && let Some(text) = relation_text(element, visibility) {
        sources.insert(element.id(), text);
    }
    for child in element.children() {
        collect_name_sources(child, visibility, sources);
    }
}

/// `described-by` 与（无效时的）`error-message` 目标的已解析文本拼接；全部缺失或为空时为 `None`。
fn described_help(element: &SnapshotElement, sources: &HashMap<NodeId, String>) -> Option<String> {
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
fn accessible_name(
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
fn live_region(role: Option<Role>) -> Option<LiveRegion> {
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
fn live_text(element: &SnapshotElement, visibility: &HashMap<NodeId, bool>) -> String {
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
fn control_type(element: &SnapshotElement) -> ControlType {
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

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use zenui_presentation::{
        NodeId, NodeRef, PresentationKey, SnapshotAction, SnapshotActions, SnapshotAttr,
        SnapshotElement, SnapshotNode, SnapshotSemantics, SnapshotText, SnapshotValue,
    };
    use zenui_style::vocabulary::{AttrKey, ROLES, Role};

    use super::{
        ControlType, LiveRegion, RangeValue, accessible_name, collect_name_sources, control_type,
        described_help, live_region, live_text, range_value_of, relation_text, role_control_type,
    };

    fn no_sources() -> HashMap<NodeId, String> {
        HashMap::new()
    }

    fn relation_target() -> NodeId {
        NodeId::mint(1, NodeRef::new(0, 2).expect("relation target"))
    }

    fn element(
        tag: &'static str,
        attrs: Vec<SnapshotAttr>,
        semantics: SnapshotSemantics,
    ) -> SnapshotElement {
        SnapshotElement::new(
            NodeId::mint(1, NodeRef::new(0, 1).expect("test node")),
            tag,
            attrs,
            None,
            semantics,
            Vec::new(),
        )
    }

    fn role_semantics(role: Role) -> SnapshotSemantics {
        SnapshotSemantics::default().with_role(role)
    }

    /// 手工构造的快照里残留的原始 `role` 属性；它不是语义来源。
    fn stale_role_attr(name: &str) -> SnapshotAttr {
        SnapshotAttr::new("role", SnapshotValue::Text(name.to_owned()))
    }

    /// 每个已登记角色恰好对应一个 ControlType；新增角色必须同时更新这张表。
    const ROLE_CONTROL_TYPES: &[(Role, ControlType)] = &[
        (Role::Presentation, ControlType::Group),
        (Role::None, ControlType::Group),
        (Role::Button, ControlType::Button),
        (Role::Checkbox, ControlType::CheckBox),
        (Role::Radio, ControlType::RadioButton),
        (Role::Switch, ControlType::Button),
        (Role::RadioGroup, ControlType::Group),
        (Role::Combobox, ControlType::ComboBox),
        (Role::Listbox, ControlType::List),
        (Role::Option, ControlType::ListItem),
        (Role::List, ControlType::List),
        (Role::ListItem, ControlType::ListItem),
        (Role::TabList, ControlType::Tab),
        (Role::Tab, ControlType::TabItem),
        (Role::TabPanel, ControlType::Pane),
        (Role::Dialog, ControlType::Pane),
        (Role::AlertDialog, ControlType::Pane),
        (Role::Tooltip, ControlType::ToolTip),
        (Role::ProgressBar, ControlType::ProgressBar),
        (Role::Meter, ControlType::ProgressBar),
        (Role::Slider, ControlType::Slider),
        (Role::SpinButton, ControlType::Spinner),
        (Role::Separator, ControlType::Separator),
        (Role::Group, ControlType::Group),
        (Role::Toolbar, ControlType::ToolBar),
        (Role::Text, ControlType::Text),
        (Role::TextBox, ControlType::Edit),
        (Role::Kbd, ControlType::Text),
        (Role::SearchBox, ControlType::Edit),
        (Role::Heading, ControlType::Text),
        (Role::Status, ControlType::StatusBar),
        (Role::Alert, ControlType::Pane),
        (Role::Tree, ControlType::Tree),
        (Role::TreeItem, ControlType::TreeItem),
        (Role::Table, ControlType::Table),
        (Role::Grid, ControlType::DataGrid),
        (Role::Row, ControlType::DataItem),
        (Role::Cell, ControlType::DataItem),
        (Role::GridCell, ControlType::DataItem),
        (Role::RowHeader, ControlType::HeaderItem),
        (Role::ColumnHeader, ControlType::HeaderItem),
        (Role::ScrollView, ControlType::Pane),
        (Role::Image, ControlType::Image),
        (Role::Link, ControlType::Hyperlink),
        (Role::MenuBar, ControlType::MenuBar),
        (Role::Menu, ControlType::Menu),
        (Role::MenuItem, ControlType::MenuItem),
        (Role::MenuItemCheckbox, ControlType::MenuItem),
        (Role::MenuItemRadio, ControlType::MenuItem),
        (Role::Navigation, ControlType::Group),
        (Role::Region, ControlType::Group),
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
            ("icon", ControlType::Image),
            ("image", ControlType::Image),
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
        let dialog = element("view", Vec::new(), role_semantics(Role::Dialog));
        assert_eq!(control_type(&dialog), ControlType::Pane);
        let toolbar = element("view", Vec::new(), role_semantics(Role::Toolbar));
        assert_eq!(control_type(&toolbar), ControlType::ToolBar);
        let heading = element("text", Vec::new(), role_semantics(Role::Heading));
        assert_eq!(control_type(&heading), ControlType::Text);
    }

    #[test]
    fn hand_built_typed_roles_use_the_same_registry() {
        let dialog = element("view", Vec::new(), role_semantics(Role::Dialog));
        assert_eq!(control_type(&dialog), ControlType::Pane);
        let tree_item = element("view", Vec::new(), role_semantics(Role::TreeItem));
        assert_eq!(control_type(&tree_item), ControlType::TreeItem);
    }

    #[test]
    fn a_raw_role_attribute_is_not_a_role_source() {
        let stale_view = element(
            "view",
            vec![stale_role_attr("dialog")],
            SnapshotSemantics::default(),
        );
        assert_eq!(
            control_type(&stale_view),
            ControlType::Group,
            "the attribute list carries no role semantics"
        );
        let stale_button = element(
            "button",
            vec![stale_role_attr("marquee")],
            SnapshotSemantics::default(),
        );
        assert_eq!(control_type(&stale_button), ControlType::Button);
    }

    #[test]
    fn typed_semantics_ignore_a_stale_role_attr() {
        let element = element(
            "view",
            vec![stale_role_attr("tree")],
            role_semantics(Role::Dialog),
        );
        assert_eq!(control_type(&element), ControlType::Pane);
    }

    #[test]
    fn spacer_roles_are_mapped_explicitly_even_though_the_tree_skips_them() {
        assert_eq!(role_control_type(Role::Spacer), ControlType::Custom);
        let spacer = element("view", Vec::new(), role_semantics(Role::Spacer));
        assert_eq!(spacer.semantics().role(), Some(Role::Spacer));
    }

    fn ranged_semantics(actions: SnapshotActions) -> SnapshotSemantics {
        let mut semantics = SnapshotSemantics::new(false, actions);
        for (key, text) in [
            (AttrKey::ValueMin, "0"),
            (AttrKey::ValueMax, "10"),
            (AttrKey::ValueStep, "1"),
        ] {
            semantics.apply_attr(key, &SnapshotValue::Text(String::from(text)));
        }
        semantics
    }

    fn value_attr(text: &str) -> SnapshotAttr {
        SnapshotAttr::new("value", SnapshotValue::Text(String::from(text)))
    }

    #[test]
    fn range_value_requires_bounds_and_a_numeric_committed_value() {
        let mut actions = SnapshotActions::default();
        actions.insert(SnapshotAction::Input);
        let slider = element("view", vec![value_attr("5")], ranged_semantics(actions));
        let range = range_value_of(&slider).expect("a typed range");
        assert_eq!(range.value(), 5.0);
        assert_eq!(range.step(), Some(1.0));
        assert!(!range.read_only());

        let missing_max = {
            let mut semantics = SnapshotSemantics::new(false, SnapshotActions::default());
            semantics.apply_attr(AttrKey::ValueMin, &SnapshotValue::Text(String::from("0")));
            element("view", vec![value_attr("5")], semantics)
        };
        assert!(range_value_of(&missing_max).is_none());

        let non_numeric = element(
            "view",
            vec![value_attr("five")],
            ranged_semantics(SnapshotActions::default()),
        );
        assert!(range_value_of(&non_numeric).is_none());

        let text_input = element(
            "text-input",
            vec![value_attr("5")],
            ranged_semantics(SnapshotActions::default()),
        );
        assert!(
            range_value_of(&text_input).is_none(),
            "text inputs keep Value/TextPattern as their single value surface"
        );

        let no_input = element(
            "view",
            vec![value_attr("5")],
            ranged_semantics(SnapshotActions::default()),
        );
        assert!(
            range_value_of(&no_input).expect("read range").read_only(),
            "no input handler means a read-only range"
        );
    }

    #[test]
    fn range_values_snap_to_the_step_origin_and_clamp() {
        let range = RangeValue::new(2.0, -1.0, 9.0, Some(2.0), false);
        // 原点是 min=-1：-1 + 2n。
        assert_eq!(range.snap(-1.0), Some(-1.0));
        assert_eq!(range.snap(1.0), Some(1.0));
        assert_eq!(range.snap(2.0), Some(3.0));
        assert_eq!(range.snap(9.0), Some(9.0));
        assert_eq!(range.snap(100.0), Some(9.0));
        assert_eq!(range.snap(-100.0), Some(-1.0));
        assert_eq!(range.snap(f64::NAN), None);
        assert_eq!(range.snap(f64::INFINITY), None);

        let continuous = RangeValue::new(0.0, 0.0, 1.0, None, false);
        assert_eq!(continuous.snap(0.25), Some(0.25));
        assert_eq!(continuous.small_change(), 0.0);
    }

    fn text_node(slot: u32, text: &str) -> SnapshotNode {
        SnapshotNode::Text(SnapshotText::new(
            PresentationKey::from_node(NodeRef::new(slot, 1).expect("test text node")),
            text.to_owned(),
        ))
    }

    fn text_element(slot: u32, text: &str) -> SnapshotNode {
        SnapshotNode::Element(SnapshotElement::new(
            NodeId::mint(1, NodeRef::new(slot, 1).expect("test text element")),
            "text",
            Vec::new(),
            None,
            SnapshotSemantics::default(),
            vec![text_node(slot + 1, text)],
        ))
    }

    fn element_with_children(
        tag: &'static str,
        semantics: SnapshotSemantics,
        children: Vec<SnapshotNode>,
    ) -> SnapshotElement {
        SnapshotElement::new(
            NodeId::mint(1, NodeRef::new(0, 1).expect("test node")),
            tag,
            Vec::new(),
            None,
            semantics,
            children,
        )
    }

    #[test]
    fn live_regions_follow_status_and_alert_roles() {
        assert_eq!(live_region(Some(Role::Status)), Some(LiveRegion::Polite));
        assert_eq!(live_region(Some(Role::Alert)), Some(LiveRegion::Assertive));
        assert_eq!(live_region(Some(Role::Dialog)), None);
        assert_eq!(live_region(None), None);
    }

    fn all_visible(element: &SnapshotElement) -> HashMap<NodeId, bool> {
        fn collect(node: &SnapshotNode, out: &mut HashMap<NodeId, bool>) {
            if let SnapshotNode::Element(el) = node {
                out.insert(el.id(), true);
                for child in el.children() {
                    collect(child, out);
                }
            }
        }
        let mut out = HashMap::new();
        out.insert(element.id(), true);
        for child in element.children() {
            collect(child, &mut out);
        }
        out
    }

    #[test]
    fn a_live_region_reads_descendant_text_and_falls_back_to_the_label() {
        let status = element_with_children(
            "view",
            role_semantics(Role::Status),
            vec![text_node(10, " Saved "), text_node(11, "2 items")],
        );
        let vis = all_visible(&status);
        assert_eq!(live_text(&status, &vis), "Saved 2 items");
        assert_eq!(
            accessible_name(&status, &no_sources(), &vis),
            "Saved 2 items"
        );

        let nested = element_with_children(
            "view",
            role_semantics(Role::Status),
            vec![text_element(20, "Nested status")],
        );
        let vis = all_visible(&nested);
        assert_eq!(
            accessible_name(&nested, &no_sources(), &vis),
            "Nested status",
            "live regions read descendant text, not only direct text children"
        );
        assert_eq!(live_text(&nested, &vis), "Nested status");

        let plain = element_with_children(
            "view",
            SnapshotSemantics::default(),
            vec![text_element(30, "nested")],
        );
        let vis = all_visible(&plain);
        assert_eq!(
            accessible_name(&plain, &no_sources(), &vis),
            "",
            "other roles keep the direct-text name rule"
        );

        let labelled = element_with_children(
            "view",
            role_semantics(Role::Alert).with_label("Error"),
            Vec::new(),
        );
        let vis = all_visible(&labelled);
        assert_eq!(live_text(&labelled, &vis), "Error");
        assert_eq!(accessible_name(&labelled, &no_sources(), &vis), "Error");

        let labelled_with_text = element_with_children(
            "view",
            role_semantics(Role::Alert).with_label("Error"),
            vec![text_node(40, "Connection lost")],
        );
        let vis = all_visible(&labelled_with_text);
        assert_eq!(
            live_text(&labelled_with_text, &vis),
            "Connection lost",
            "the announcement text is the content, not the name"
        );
        assert_eq!(
            accessible_name(&labelled_with_text, &no_sources(), &vis),
            "Error"
        );
    }

    #[test]
    fn labelled_by_names_the_control_from_the_committed_target() {
        let target = relation_target();
        let mut semantics = SnapshotSemantics::default();
        semantics.apply_relation_node(AttrKey::LabelledBy, target);
        let control = element_with_children("text-input", semantics, vec![text_node(1, "value")]);
        let vis = all_visible(&control);
        let mut sources = HashMap::new();
        sources.insert(target, String::from("Email address"));
        assert_eq!(
            accessible_name(&control, &sources, &vis),
            "Email address",
            "the relation target names the control instead of its value text"
        );
        assert_eq!(
            accessible_name(&control, &no_sources(), &vis),
            "value",
            "an unresolved target falls back to the control's own text"
        );

        let mut labelled = SnapshotSemantics::default().with_label("Direct");
        labelled.apply_relation_node(AttrKey::LabelledBy, target);
        let direct = element_with_children("text-input", labelled, Vec::new());
        let vis = all_visible(&direct);
        assert_eq!(
            accessible_name(&direct, &sources, &vis),
            "Direct",
            "an own label wins over the relation"
        );
    }

    #[test]
    fn described_by_supplies_help_text_from_the_committed_target() {
        let target = relation_target();
        let mut semantics = SnapshotSemantics::default();
        semantics.apply_relation_node(AttrKey::DescribedBy, target);
        let control = element_with_children("text-input", semantics, Vec::new());
        let mut sources = HashMap::new();
        sources.insert(target, String::from("We never share it."));
        assert_eq!(
            described_help(&control, &sources).as_deref(),
            Some("We never share it.")
        );
        assert_eq!(
            described_help(&control, &no_sources()),
            None,
            "an unresolved description publishes no help text"
        );

        let undescribed =
            element_with_children("text-input", SnapshotSemantics::default(), Vec::new());
        assert_eq!(described_help(&undescribed, &sources), None);
    }

    #[test]
    fn name_sources_skip_nodes_that_are_not_in_the_committed_scene() {
        let element = element_with_children(
            "view",
            SnapshotSemantics::default().with_label("Hidden"),
            Vec::new(),
        );
        let id = element.id();
        let node = SnapshotNode::Element(element);
        let mut sources = HashMap::new();
        collect_name_sources(&node, &HashMap::new(), &mut sources);
        assert!(
            sources.is_empty(),
            "a closed overlay subtree supplies no name or description text"
        );

        let mut visible = HashMap::new();
        visible.insert(id, true);
        collect_name_sources(&node, &visible, &mut sources);
        assert_eq!(sources.get(&id).map(String::as_str), Some("Hidden"));
    }

    #[test]
    fn relation_text_prefers_the_target_label_then_its_content() {
        let vis = HashMap::new();
        let labelled = element_with_children(
            "view",
            SnapshotSemantics::default().with_label("Caption"),
            Vec::new(),
        );
        assert_eq!(relation_text(&labelled, &vis).as_deref(), Some("Caption"));

        let content_child = text_element(2, "More");
        let child_id = match &content_child {
            SnapshotNode::Element(el) => el.id(),
            _ => unreachable!(),
        };
        let mut child_vis = HashMap::new();
        child_vis.insert(child_id, true);
        let content = element_with_children(
            "view",
            SnapshotSemantics::default(),
            vec![text_node(1, " Help "), content_child],
        );
        assert_eq!(
            relation_text(&content, &child_vis).as_deref(),
            Some("Help More"),
            "target content is joined like a live region's text"
        );

        let empty = element_with_children("view", SnapshotSemantics::default(), Vec::new());
        assert_eq!(relation_text(&empty, &vis), None);
    }

    #[test]
    fn multi_target_relations_and_error_message_concatenate_names_and_descriptions() {
        let a = NodeId::mint(1, NodeRef::new(10, 1).expect("a"));
        let b = NodeId::mint(1, NodeRef::new(11, 1).expect("b"));
        let err = NodeId::mint(1, NodeRef::new(12, 1).expect("err"));
        let mut semantics = SnapshotSemantics::default()
            .with_state(zenui_presentation::SnapshotState::Invalid, true);
        semantics.apply_relation_nodes(AttrKey::LabelledBy, &[a, b]);
        semantics.apply_relation_nodes(AttrKey::DescribedBy, &[a]);
        semantics.apply_relation_node(AttrKey::ErrorMessage, err);
        let control = element_with_children("text-input", semantics, Vec::new());
        let mut sources = HashMap::new();
        sources.insert(a, String::from("Email"));
        sources.insert(b, String::from("required"));
        sources.insert(err, String::from("Invalid address"));
        assert_eq!(
            accessible_name(&control, &sources, &HashMap::new()),
            "Email required"
        );
        assert_eq!(
            described_help(&control, &sources).as_deref(),
            Some("Email Invalid address")
        );
    }
}
