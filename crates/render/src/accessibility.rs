//! 平台中立的辅助功能树。
//!
//! 树从已提交快照与同一份场景派生：角色、名称、AutomationId、启用/可聚焦/
//! 焦点/离屏、toggle、动作、值、组合状态及文本几何。它不分配 UIA provider
//! id，也不接触 COM；Windows 宿主在它之上附加 provider 身份与物理坐标。

use std::collections::HashMap;

use zenui_presentation::{
    NodeId, SnapshotAction, SnapshotActions, SnapshotElement, SnapshotOrientation,
    SnapshotSortDirection, SnapshotState,
};
use zenui_style::vocabulary::Role;

use crate::layout::geometry::{Rect, Viewport};

mod builder;
mod structure;
#[cfg(test)]
mod tests;

pub use self::builder::build;
pub(crate) use self::builder::is_decorative_content;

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
