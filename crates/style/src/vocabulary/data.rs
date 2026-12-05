//! `data-*` 属性键登记：部件写入、class 条件读取的封闭键集。

use super::{UnknownName, VocabularyEntry, VocabularyKind};

/// 元素的 `data-*` 属性键。
///
/// 部件用它们发布变体与结构信息（slot、variant、size、orientation…），class
/// 条件按 `data-[<键>=<值>]` 或 `data-<键>` 读取。已由类型化状态表达的状态
/// （open、checked、selected、disabled…）不在这里登记：条件直接读类型化状态，
/// 部件不需要再写一份属性。
///
/// canonical 名称是完整的属性名（`data-slot`），部件经
/// [`DataKey::name`] 写属性，class 解析器按同一名称查找。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DataKey {
    /// `data-slot`：部件在组件内的槽位名。
    Slot,
    /// `data-variant`：部件的视觉变体。
    Variant,
    /// `data-size`：部件的尺寸档位。
    Size,
    /// `data-inset`：菜单项等部件的缩进档位。
    Inset,
    /// `data-side`：浮层或气泡的贴边。
    Side,
    /// `data-orientation`：部件的主轴方向。
    Orientation,
    /// `data-horizontal`：部件声明为水平主轴。
    Horizontal,
    /// `data-vertical`：部件声明为垂直主轴。
    Vertical,
    /// `data-spacing`：部件之间的间距档位。
    Spacing,
    /// `data-status`：部件的状态标签。
    Status,
    /// `data-icon`：部件内图标的相对位置。
    Icon,
    /// `data-collapsible`：侧栏等容器的折叠模式。
    Collapsible,
    /// `data-align`：部件内容的对齐档位。
    Align,
    /// `data-align-trigger`：选择器触发器与列表的对齐关系。
    AlignTrigger,
    /// `data-active`：导航项等部件的当前项标记。
    Active,
    /// `data-chips`：组合框以标签形式显示已选项。
    Chips,
    /// `data-numbered`：列表项带序号。
    Numbered,
    /// `data-mobile`：部件处于窄视口布局。
    Mobile,
    /// `data-sidebar`：部件属于侧栏结构。
    Sidebar,
    /// `data-content`：字段等容器的内容区。
    Content,
    /// `data-direction`：滚动等部件的方向。
    Direction,
    /// `data-autoscrolling`：滚动容器正在自动跟随。
    Autoscrolling,
    /// `data-pending-scroll`：滚动容器有挂起的滚动。
    PendingScroll,
    /// `data-dragging`：部件正在拖拽中。
    Dragging,
    /// `data-snap-points`：抽屉声明的吸附点。
    SnapPoints,
    /// `data-swipe-axis`：抽屉的滑动轴。
    SwipeAxis,
    /// `data-swipe-direction`：抽屉当前的滑动方向。
    SwipeDirection,
    /// `data-swiping`：抽屉正在滑动。
    Swiping,
    /// `data-range-start`：范围选择的起点。
    RangeStart,
    /// `data-range-middle`：范围选择的中间项。
    RangeMiddle,
    /// `data-range-end`：范围选择的终点。
    RangeEnd,
    /// `data-selected-single`：单选模式下唯一选中的项。
    SelectedSingle,
    /// `data-today`：日历中的今天。
    Today,
    /// `data-outside`：日历中不属于当前月份的日期。
    Outside,
    /// `data-unavailable`：日历中不可选的日期。
    Unavailable,
    /// `data-front`：堆叠通知中最前的一条。
    Front,
    /// `data-nested-open`：浮层内还有打开的子层。
    NestedOpen,
    /// `data-starting-style`：部件处于进入动画的起始帧。
    StartingStyle,
    /// `data-ending-style`：部件处于退出动画的结束帧。
    EndingStyle,
    /// `data-entering`：部件正在进入。
    Entering,
    /// `data-exiting`：部件正在退出。
    Exiting,
}

/// 当前 data 键登记表；顺序即迭代顺序。
pub const DATA_KEYS: &[VocabularyEntry<DataKey>] = &[
    VocabularyEntry::new(DataKey::Slot, "data-slot"),
    VocabularyEntry::new(DataKey::Variant, "data-variant"),
    VocabularyEntry::new(DataKey::Size, "data-size"),
    VocabularyEntry::new(DataKey::Inset, "data-inset"),
    VocabularyEntry::new(DataKey::Side, "data-side"),
    VocabularyEntry::new(DataKey::Orientation, "data-orientation"),
    VocabularyEntry::new(DataKey::Horizontal, "data-horizontal"),
    VocabularyEntry::new(DataKey::Vertical, "data-vertical"),
    VocabularyEntry::new(DataKey::Spacing, "data-spacing"),
    VocabularyEntry::new(DataKey::Status, "data-status"),
    VocabularyEntry::new(DataKey::Icon, "data-icon"),
    VocabularyEntry::new(DataKey::Collapsible, "data-collapsible"),
    VocabularyEntry::new(DataKey::Align, "data-align"),
    VocabularyEntry::new(DataKey::AlignTrigger, "data-align-trigger"),
    VocabularyEntry::new(DataKey::Active, "data-active"),
    VocabularyEntry::new(DataKey::Chips, "data-chips"),
    VocabularyEntry::new(DataKey::Numbered, "data-numbered"),
    VocabularyEntry::new(DataKey::Mobile, "data-mobile"),
    VocabularyEntry::new(DataKey::Sidebar, "data-sidebar"),
    VocabularyEntry::new(DataKey::Content, "data-content"),
    VocabularyEntry::new(DataKey::Direction, "data-direction"),
    VocabularyEntry::new(DataKey::Autoscrolling, "data-autoscrolling"),
    VocabularyEntry::new(DataKey::PendingScroll, "data-pending-scroll"),
    VocabularyEntry::new(DataKey::Dragging, "data-dragging"),
    VocabularyEntry::new(DataKey::SnapPoints, "data-snap-points"),
    VocabularyEntry::new(DataKey::SwipeAxis, "data-swipe-axis"),
    VocabularyEntry::new(DataKey::SwipeDirection, "data-swipe-direction"),
    VocabularyEntry::new(DataKey::Swiping, "data-swiping"),
    VocabularyEntry::new(DataKey::RangeStart, "data-range-start"),
    VocabularyEntry::new(DataKey::RangeMiddle, "data-range-middle"),
    VocabularyEntry::new(DataKey::RangeEnd, "data-range-end"),
    VocabularyEntry::new(DataKey::SelectedSingle, "data-selected-single"),
    VocabularyEntry::new(DataKey::Today, "data-today"),
    VocabularyEntry::new(DataKey::Outside, "data-outside"),
    VocabularyEntry::new(DataKey::Unavailable, "data-unavailable"),
    VocabularyEntry::new(DataKey::Front, "data-front"),
    VocabularyEntry::new(DataKey::NestedOpen, "data-nested-open"),
    VocabularyEntry::new(DataKey::StartingStyle, "data-starting-style"),
    VocabularyEntry::new(DataKey::EndingStyle, "data-ending-style"),
    VocabularyEntry::new(DataKey::Entering, "data-entering"),
    VocabularyEntry::new(DataKey::Exiting, "data-exiting"),
];

impl DataKey {
    /// 按 canonical 属性名查找 data 键。
    ///
    /// # Errors
    ///
    /// 名称未登记时返回 [`UnknownName`]；查找区分大小写，不回退到默认键。
    pub fn from_name(name: &str) -> Result<Self, UnknownName> {
        super::lookup(DATA_KEYS, VocabularyKind::DataAttribute, name)
    }

    /// 这个键的登记项。
    ///
    /// 每个 variant 在 [`DATA_KEYS`] 中恰有一条登记；缺登记是 crate 内部错误，
    /// 由本模块的单元测试覆盖。
    pub fn descriptor(self) -> &'static VocabularyEntry<Self> {
        super::descriptor(DATA_KEYS, self)
    }

    /// canonical 属性名。
    pub fn name(self) -> &'static str {
        self.descriptor().name()
    }

    /// 全部登记项，按登记顺序。
    pub fn keys() -> impl Iterator<Item = &'static VocabularyEntry<Self>> {
        DATA_KEYS.iter()
    }
}
