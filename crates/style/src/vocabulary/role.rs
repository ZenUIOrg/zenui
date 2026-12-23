//! 语义角色登记。

use super::{UnknownName, VocabularyEntry, VocabularyKind};

/// 元素的语义角色。
///
/// 角色是封闭集合；未知角色由 [`Role::from_name`] 返回错误，不静默降级为通用分组。
/// 名称区分大小写；`image` 同时接受标准 WAI-ARIA 名称 `img`。每个角色都在渲染器
/// 无障碍树与 Windows UIA 映射中有穷举对应。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Role {
    /// 装饰性容器；辅助技术忽略该节点自身，或把语义让给子节点。
    Presentation,
    /// WAI-ARIA 1.2 装饰性同义角色（语义等价于 `presentation`）。
    None,
    /// 可点击的按钮。
    Button,
    /// 有勾选状态的复选控件。
    Checkbox,
    /// 一组互斥选项中的一个。
    Radio,
    /// 即时生效的开关。
    Switch,
    /// 一组互斥单选项的容器。
    RadioGroup,
    /// 文本输入与弹出列表的组合控件。
    Combobox,
    /// 可选列表框容器。
    Listbox,
    /// 列表框或组合框中的一个选项。
    Option,
    /// 列表容器。
    List,
    /// 列表中的一项。
    ListItem,
    /// 标签条的容器。
    TabList,
    /// 标签条中的一个标签。
    Tab,
    /// 与某个标签关联的内容面板。
    TabPanel,
    /// 对话框；模态与否由焦点作用域表达。
    Dialog,
    /// 需要用户立即确认的对话框。
    AlertDialog,
    /// 附加说明的提示。
    Tooltip,
    /// 任务进度的只读显示。
    ProgressBar,
    /// 已知范围内标量测量的只读显示；与任务进度语义不同，UIA 归入
    /// ProgressBar 控制类型并暴露只读 RangeValue。
    Meter,
    /// 在范围内取值的滑块。
    Slider,
    /// 步进数值输入控件。
    SpinButton,
    /// 分隔视觉或语义区域。
    Separator,
    /// 通用分组容器。
    Group,
    /// 一组操作控件的容器。
    Toolbar,
    /// 纯文本。
    Text,
    /// 可编辑文本输入框。
    TextBox,
    /// 键盘按键或快捷键组合的展示文本；UIA 归入 Text 控制类型。
    Kbd,
    /// 搜索输入；UIA 归入 Edit 控制类型，值由文本编辑器发布。
    SearchBox,
    /// 标题；层级由 `level` 属性表达。
    Heading,
    /// 可被辅助技术播报的状态区。
    Status,
    /// 需要立即播报的警报区。
    Alert,
    /// 树形结构容器。
    Tree,
    /// 树中的一项。
    TreeItem,
    /// 表格容器。
    Table,
    /// 交互式二维数据网格容器。
    Grid,
    /// 表格或网格中的一行。
    Row,
    /// 表格或网格中的一个单元格。
    Cell,
    /// 交互式网格中的一个单元格。
    GridCell,
    /// 表格中代表一行的表头单元格。
    RowHeader,
    /// 表格或网格中代表一列的表头单元格。
    ColumnHeader,
    /// 拥有独立滚动位置的视口。
    ScrollView,
    /// 图像；名称由 `label` 或 `alt` 属性提供，接受 `image` 与 `img`。
    Image,
    /// 导航链接。
    Link,
    /// 水平或持久菜单栏容器。
    MenuBar,
    /// 菜单容器。
    Menu,
    /// 菜单中的一项。
    MenuItem,
    /// 可勾选菜单项。
    MenuItemCheckbox,
    /// 互斥单选菜单项。
    MenuItemRadio,
    /// 导航地标容器。
    Navigation,
    /// 具名区域地标容器。
    Region,
    /// 主内容地标；当前渲染器用它调整顶层布局。
    Main,
    /// 纯布局占位；当前 UIA 树跳过它。
    Spacer,
}

/// 当前角色登记表；顺序即迭代顺序。
pub const ROLES: &[VocabularyEntry<Role>] = &[
    VocabularyEntry::new(Role::Presentation, "presentation"),
    VocabularyEntry::new(Role::None, "none"),
    VocabularyEntry::new(Role::Button, "button"),
    VocabularyEntry::new(Role::Checkbox, "checkbox"),
    VocabularyEntry::new(Role::Radio, "radio"),
    VocabularyEntry::new(Role::Switch, "switch"),
    VocabularyEntry::new(Role::RadioGroup, "radiogroup"),
    VocabularyEntry::new(Role::Combobox, "combobox"),
    VocabularyEntry::new(Role::Listbox, "listbox"),
    VocabularyEntry::new(Role::Option, "option"),
    VocabularyEntry::new(Role::List, "list"),
    VocabularyEntry::new(Role::ListItem, "listitem"),
    VocabularyEntry::new(Role::TabList, "tablist"),
    VocabularyEntry::new(Role::Tab, "tab"),
    VocabularyEntry::new(Role::TabPanel, "tabpanel"),
    VocabularyEntry::new(Role::Dialog, "dialog"),
    VocabularyEntry::new(Role::AlertDialog, "alertdialog"),
    VocabularyEntry::new(Role::Tooltip, "tooltip"),
    VocabularyEntry::new(Role::ProgressBar, "progressbar"),
    VocabularyEntry::new(Role::Meter, "meter"),
    VocabularyEntry::new(Role::Slider, "slider"),
    VocabularyEntry::new(Role::SpinButton, "spinbutton"),
    VocabularyEntry::new(Role::Separator, "separator"),
    VocabularyEntry::new(Role::Group, "group"),
    VocabularyEntry::new(Role::Toolbar, "toolbar"),
    VocabularyEntry::new(Role::Text, "text"),
    VocabularyEntry::new(Role::TextBox, "textbox"),
    VocabularyEntry::new(Role::Kbd, "kbd"),
    VocabularyEntry::new(Role::SearchBox, "searchbox"),
    VocabularyEntry::new(Role::Heading, "heading"),
    VocabularyEntry::new(Role::Status, "status"),
    VocabularyEntry::new(Role::Alert, "alert"),
    VocabularyEntry::new(Role::Tree, "tree"),
    VocabularyEntry::new(Role::TreeItem, "treeitem"),
    VocabularyEntry::new(Role::Table, "table"),
    VocabularyEntry::new(Role::Grid, "grid"),
    VocabularyEntry::new(Role::Row, "row"),
    VocabularyEntry::new(Role::Cell, "cell"),
    VocabularyEntry::new(Role::GridCell, "gridcell"),
    VocabularyEntry::new(Role::RowHeader, "rowheader"),
    VocabularyEntry::new(Role::ColumnHeader, "columnheader"),
    VocabularyEntry::new(Role::ScrollView, "scrollview"),
    VocabularyEntry::with_aliases(Role::Image, "image", &["img"]),
    VocabularyEntry::new(Role::Link, "link"),
    VocabularyEntry::new(Role::MenuBar, "menubar"),
    VocabularyEntry::new(Role::Menu, "menu"),
    VocabularyEntry::new(Role::MenuItem, "menuitem"),
    VocabularyEntry::new(Role::MenuItemCheckbox, "menuitemcheckbox"),
    VocabularyEntry::new(Role::MenuItemRadio, "menuitemradio"),
    VocabularyEntry::new(Role::Navigation, "navigation"),
    VocabularyEntry::new(Role::Region, "region"),
    VocabularyEntry::new(Role::Main, "main"),
    VocabularyEntry::new(Role::Spacer, "spacer"),
];

impl Role {
    /// 按 canonical 角色名查找。
    ///
    /// # Errors
    ///
    /// 名称未登记时返回 [`UnknownName`]，其
    /// [`kind`](UnknownName::kind) 是 [`VocabularyKind::Role`]。
    pub fn from_name(name: &str) -> Result<Self, UnknownName> {
        super::lookup(ROLES, VocabularyKind::Role, name)
    }

    /// 这个角色的登记项。
    ///
    /// 每个 variant 在 [`ROLES`] 中恰有一条登记；缺登记是 crate 内部错误，
    /// 由本模块的单元测试覆盖。
    pub fn descriptor(self) -> &'static VocabularyEntry<Self> {
        super::descriptor(ROLES, self)
    }

    /// canonical 角色名。
    pub fn name(self) -> &'static str {
        self.descriptor().name()
    }

    /// 仍被接受的旧角色名；目前为空。
    pub fn aliases(self) -> &'static [&'static str] {
        self.descriptor().aliases()
    }
}
