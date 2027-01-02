//! 数据与语义属性键登记。

use super::{UnknownName, VocabularyEntry, VocabularyKind};

/// 元素的数据与语义属性键。
///
/// [`AttrKey::is_data`] 的键留在呈现快照的属性列表里：`value`、`checked`、
/// `disabled`、`id`、`type`、`name`、`alt`、`handle`、编辑器配置键（`multiline`、
/// `rows`、`placeholder`、`password`、`max-length`）、`tab-index`、
/// `access-key`、动效/命中键 `slide-from` 与 `hit-transparent`，以及 overlay
/// 数据键（`open`、`side`、`align`、`offset`、`align-offset`、`collision`、
/// `collision-padding`、`arrow-padding`、`anchor-x`、`anchor-y`、`frame`）。其余键是语义属性，只经类型化值进入
/// `SnapshotSemantics`；`label` 与 `pressed` 继续接受旧名 `aria:label`、
/// `aria:pressed`，但旧名只影响宏输入，不改变快照的属性列表。
///
/// 场景的 class 条件读取 `highlighted`、`indeterminate`、`selected`、
/// `expanded`、`read-only` 与 `invalid` 投影出的类型化状态；其余语义键
/// 投影为类型化语义，class 条件当前不读取它们。`multi-selectable` 与
/// `value-step` 只供辅助功能的选择与范围派生使用。
///
/// `class`、`style:*`、组件 props 与 `on:*` 事件不属于属性键：class 有独立的 token
/// 词表，`style:*` 由宏按属性名类型检查，事件由 [`EventKey`](super::EventKey) 登记。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AttrKey {
    /// 控件的值；`text-input` 以已提交编辑文本使用该键，`combobox` 以显示
    /// 文本投影为 UIA ValuePattern。
    Value,
    /// 勾选状态；`checkbox` 当前使用该键。
    Checked,
    /// 禁用状态；禁用输入、焦点与事件派发。
    Disabled,
    /// 通用惰性子树标记；命中、焦点、键盘遍历与无障碍树整体忽略本子树。
    Inert,
    /// 持久浮层标记（如 Toast）；即使存在模态层也保持可点击交互。
    Persistent,
    /// 封闭语义角色；宏只接受登记过的字面量或类型化 `Role` 读源。
    Role,
    /// 呈现用标识；节点身份仍由运行时分配。
    Id,
    /// 元素书写方向（`ltr` / `rtl` / `auto`），驱动 CSS Selectors 4 `:dir(...)`、
    /// Tailwind `rtl:`/`ltr:` 变体与级联方向提示。
    Dir,
    /// 控件类型提示；按钮的 `submit` 当前参与表单提交。
    Type,
    /// intrinsic 的内容名称；`icon` 用它选择内建或注册图标，`image` 用它
    /// 选择已注册图像。
    ///
    /// 只有 `name` 是这个键的规范拼写；它不承担辅助技术名称，后者是
    /// [`AttrKey::Label`] 的 `label`。
    Name,
    /// 编译期矢量图标句柄；`icon` 元素用它直接绑定零链接开销的 `IconGlyph`。
    Glyph,
    /// 方向性图标自动镜像开关；`mirror={false}` 显式关闭 `:dir(rtl)` 自动翻转。
    Mirror,
    /// 图像的替代文本；辅助技术名称的第二来源（`label` 优先）。
    ///
    /// 空字符串表示装饰性图像；没有名称、动作与显式角色的 `image` 不进入
    /// 辅助功能树。`alt` 与 `name` 是不同来源：`name` 选择图像内容。
    Alt,
    /// 图像内容身份数值；十进制文本，取自解码资产 Copy handle 的 `id`。
    ///
    /// 与 [`AttrKey::Name`] 二选一：`name` 按注册表名称选择内容，`handle` 按
    /// 解码资产的内容身份选择。`handle` 只是一份 Copy 身份，不携带像素、
    /// 平台句柄或文件路径，因此可以安全进入呈现快照。
    Handle,
    /// 多行编辑器模式；`text-input` 在多行模式下允许换行并拥有内部滚动。
    Multiline,
    /// 多行编辑器的可见行数；只影响默认高度，显式高度声明优先。
    Rows,
    /// 占位文本；编辑器值为空时显示，不属于已提交值。
    Placeholder,
    /// 密码模式；显示与辅助功能文本按字符掩码，值本身仍是明文。
    Password,
    /// 单次编辑允许的最大字符数；不限制程序化整体替换与历史恢复。
    MaxLength,
    /// 显式 Tab 顺序与跳过：文本整数按数值排在自然顺序之前，负值或
    /// `false` 跳过 Tab 遍历（仍可程序化聚焦）。
    TabIndex,
    /// Alt 助记符：单个字符的 access key。
    ///
    /// 值经 [`access_key_character`] 规范化；只有单个非空白字符才产生
    /// access key。它不是标签文本的解析结果：可见文本里没有下划线或
    /// `&` 前缀，助记符只来自这个显式属性。
    AccessKey,
    /// 辅助技术名称；旧名 `aria:label` 仍被接受。
    Label,
    /// 按下的语义状态；旧名 `aria:pressed` 仍被接受。
    Pressed,
    /// 高亮状态；列表、菜单的键盘选中项或指针高亮项。
    Highlighted,
    /// 部分选中状态；复选框的第三态。
    Indeterminate,
    /// 选中状态；用于列表项、标签等复合控件。
    Selected,
    /// 选择容器是否支持多选；只影响容器的 UIA Selection 能力。
    MultiSelectable,
    /// 展开状态；用于树项、菜单与折叠区域。
    Expanded,
    /// 只读状态；值可读取但不可编辑。
    ReadOnly,
    /// 输入无效；具体错误文本由其他名称来源表达。
    Invalid,
    /// 必填状态。
    Required,
    /// WAI-ARIA 语义禁用（`aria-disabled` / `aria:disabled`）：保留聚焦、键盘导航与悬停，
    /// 由组件逻辑屏蔽激活（支持 `focusableWhenDisabled`）。
    AriaDisabled,
    /// 从辅助功能树隐藏本元素及其子树（`aria-hidden` / `aria:hidden`），不影响视觉呈现。
    AriaHidden,
    /// 区域正在更新/加载（`aria-busy` / `aria:busy`）。
    Busy,
    /// 实时区域是否整体原子播报（`aria-atomic` / `aria:atomic`）。
    Atomic,
    /// 关联弹层类型（`aria-haspopup` / `aria:haspopup`：`true`/`menu`/`listbox`/`tree`/`grid`/`dialog`）。
    HasPopup,
    /// 当前导航/步骤指示（`aria-current` / `aria:current`：`page`/`step`/`location`/`date`/`time`/`true`/`false`）。
    Current,
    /// 实时区域播报策略（`aria-live` / `aria:live`：`off`/`polite`/`assertive`）。
    Live,
    /// 自动完成模式（`aria-autocomplete` / `aria:autocomplete`：`inline`/`list`/`both`/`none`）。
    AutoComplete,
    /// 人类可读的数值文本（`aria-valuetext` / `aria:valuetext`）。
    ValueText,
    /// 显式 1-based 集合位置（`aria-posinset` / `aria:posinset`）。
    PosInSet,
    /// 显式集合总数（`aria-setsize` / `aria:setsize`，`-1` 表示未知）。
    SetSize,
    /// 值范围下界。
    ValueMin,
    /// 值范围上界。
    ValueMax,
    /// 值范围的步长；用于 UIA RangeValue 的小/大增量与写入取整。
    ValueStep,
    /// 层级；标题与树项的深度。
    Level,
    /// 方向；水平或垂直。
    Orientation,
    /// 名称来源关系；指向提供名称的一个或多个元素。
    LabelledBy,
    /// 描述来源关系；指向提供详细描述的一个或多个元素。
    DescribedBy,
    /// 错误信息关系；指向错误提示元素（`aria-errormessage` / `aria:errormessage`）。
    ErrorMessage,
    /// 控制关系；指向该控件操作的一个或多个元素。
    Controls,
    /// 拥有关系；指向逻辑子元素（`aria-owns` / `aria:owns`）。
    Owns,
    /// 活动后代关系；焦点留在控件上时，由它指向当前活动项。
    ActiveDescendant,
    /// 锚点关系；指向 overlay 或 popup 的定位元素。
    Anchor,
    /// 模态焦点作用域：`dialog`/`alertdialog` 上的 `modal={true}` 打开一个
    /// 模态 scope，背景子树进入 inert。
    Modal,
    /// overlay 是否打开；关闭时子树不进入场景。
    Open,
    /// overlay 放置边；物理边 `top`/`bottom`/`left`/`right` 或逻辑边
    /// `start`/`end`/`inline-start`/`inline-end`。
    Side,
    /// overlay 交叉轴对齐；`start`、`center` 或 `end`。
    Align,
    /// overlay 与锚点之间的主轴间距（逻辑点）。
    Offset,
    /// overlay 沿交叉轴对齐的额外偏移（逻辑点，默认 0）。
    AlignOffset,
    /// 空间不足时的碰撞策略；`flip`、`clamp` 或 `none`。
    Collision,
    /// overlay 与视口边缘之间的碰撞留白（逻辑点，非负，默认 8）。
    CollisionPadding,
    /// 箭头基部中心距 overlay 两端的安全留白（逻辑点，非负，默认 0）。
    ArrowPadding,
    /// 虚拟锚点的窗口逻辑 x 坐标。
    AnchorX,
    /// 虚拟锚点的窗口逻辑 y 坐标。
    AnchorY,
    /// overlay 的放置框架；当前只有 `window`，让它铺满窗口客户区。
    ///
    /// 窗口框架用于模态层：子树按视口尺寸布局，内容自行居中或贴边；
    /// 它与锚点放置互斥，服务 dialog、sheet 一类窗口级浮层。
    Frame,
    /// 进出场滑动方向：`start`、`end`、`left`、`right`、`top` 或 `bottom`。
    ///
    /// 只改变所属 overlay 进入/退出时的绘制平移：元素沿声明边从自身尺寸的
    /// 位移滑入或滑出，稳定几何、命中与辅助功能边界不变。`start`/`end`
    /// 按环境方向解析。没有 overlay 动画时是静默无操作。
    SlideFrom,
    /// 元素自身矩形是否不参与指针命中；子元素仍然命中。
    ///
    /// 非模态浮层用它让面板之外的页面继续接收指针输入，边缘面板的逻辑
    /// 间隔也用它让背板或 dismiss 层接收外点。它只影响指针命中与光标，
    /// 不改变绘制、层叠或辅助功能边界。
    HitTransparent,
    /// 锚定 overlay 的锚点事实 opt-out；当前唯一值是 `none`。
    ///
    /// 锚定 overlay 默认必须在 overlay 根声明 `anchorvisibility` 与
    /// `anchorlost` 事实槽，漏接是挂载错误。确实不跟随锚点的装饰性浮层用
    /// `anchor-facts="none"` 显式关闭这项校验；它不是“没有锚点关系”的
    /// 替代，锚点关系仍由 `anchor` 声明。
    AnchorFacts,
    /// 单元格在表格视觉顺序中的零基列号；窗口化或重排后的列直接声明
    /// 真实列位置，未声明时结构派生按已挂载单元格从左到右计数。
    ColumnIndex,
    /// 表格声明的总列数；窗口化只挂载部分列时，UIA Grid/Table 的列数用它
    /// 覆盖已挂载单元格的最大列号。
    ColumnCount,
    /// 列头的排序方向；`ascending` 或 `descending`，缺失表示未排序。
    Sort,
}

/// 当前属性键登记表；顺序即迭代顺序。
pub const ATTR_KEYS: &[VocabularyEntry<AttrKey>] = &[
    VocabularyEntry::new(AttrKey::Value, "value"),
    VocabularyEntry::with_aliases(AttrKey::Checked, "checked", &["aria:checked"]),
    VocabularyEntry::new(AttrKey::Disabled, "disabled"),
    VocabularyEntry::new(AttrKey::Inert, "inert"),
    VocabularyEntry::new(AttrKey::Persistent, "persistent"),
    VocabularyEntry::new(AttrKey::Role, "role"),
    VocabularyEntry::new(AttrKey::Id, "id"),
    VocabularyEntry::new(AttrKey::Dir, "dir"),
    VocabularyEntry::new(AttrKey::Type, "type"),
    VocabularyEntry::new(AttrKey::Name, "name"),
    VocabularyEntry::new(AttrKey::Glyph, "glyph"),
    VocabularyEntry::new(AttrKey::Mirror, "mirror"),
    VocabularyEntry::new(AttrKey::Alt, "alt"),
    VocabularyEntry::new(AttrKey::Handle, "handle"),
    VocabularyEntry::new(AttrKey::Multiline, "multiline"),
    VocabularyEntry::new(AttrKey::Rows, "rows"),
    VocabularyEntry::new(AttrKey::Placeholder, "placeholder"),
    VocabularyEntry::new(AttrKey::Password, "password"),
    VocabularyEntry::new(AttrKey::MaxLength, "max-length"),
    VocabularyEntry::new(AttrKey::TabIndex, "tab-index"),
    VocabularyEntry::new(AttrKey::AccessKey, "access-key"),
    VocabularyEntry::with_aliases(AttrKey::Label, "label", &["aria:label"]),
    VocabularyEntry::with_aliases(AttrKey::Pressed, "pressed", &["aria:pressed"]),
    VocabularyEntry::new(AttrKey::Highlighted, "highlighted"),
    VocabularyEntry::new(AttrKey::Indeterminate, "indeterminate"),
    VocabularyEntry::with_aliases(AttrKey::Selected, "selected", &["aria:selected"]),
    VocabularyEntry::with_aliases(
        AttrKey::MultiSelectable,
        "multi-selectable",
        &["aria:multiselectable"],
    ),
    VocabularyEntry::with_aliases(AttrKey::Expanded, "expanded", &["aria:expanded"]),
    VocabularyEntry::with_aliases(AttrKey::ReadOnly, "read-only", &["aria:readonly"]),
    VocabularyEntry::with_aliases(AttrKey::Invalid, "invalid", &["aria:invalid"]),
    VocabularyEntry::with_aliases(AttrKey::Required, "required", &["aria:required"]),
    VocabularyEntry::with_aliases(AttrKey::AriaDisabled, "aria-disabled", &["aria:disabled"]),
    VocabularyEntry::with_aliases(AttrKey::AriaHidden, "aria-hidden", &["aria:hidden"]),
    VocabularyEntry::with_aliases(AttrKey::Busy, "busy", &["aria-busy", "aria:busy"]),
    VocabularyEntry::with_aliases(AttrKey::Atomic, "atomic", &["aria-atomic", "aria:atomic"]),
    VocabularyEntry::with_aliases(
        AttrKey::HasPopup,
        "has-popup",
        &["aria-haspopup", "aria:haspopup"],
    ),
    VocabularyEntry::with_aliases(
        AttrKey::Current,
        "current",
        &["aria-current", "aria:current"],
    ),
    VocabularyEntry::with_aliases(AttrKey::Live, "live", &["aria-live", "aria:live"]),
    VocabularyEntry::with_aliases(
        AttrKey::AutoComplete,
        "auto-complete",
        &["aria-autocomplete", "aria:autocomplete"],
    ),
    VocabularyEntry::with_aliases(
        AttrKey::ValueText,
        "value-text",
        &["aria-valuetext", "aria:valuetext"],
    ),
    VocabularyEntry::with_aliases(
        AttrKey::PosInSet,
        "pos-in-set",
        &["aria-posinset", "aria:posinset"],
    ),
    VocabularyEntry::with_aliases(
        AttrKey::SetSize,
        "set-size",
        &["aria-setsize", "aria:setsize"],
    ),
    VocabularyEntry::with_aliases(AttrKey::ValueMin, "value-min", &["aria:valuemin"]),
    VocabularyEntry::with_aliases(AttrKey::ValueMax, "value-max", &["aria:valuemax"]),
    VocabularyEntry::new(AttrKey::ValueStep, "value-step"),
    VocabularyEntry::with_aliases(AttrKey::Level, "level", &["aria:level"]),
    VocabularyEntry::with_aliases(AttrKey::Orientation, "orientation", &["aria:orientation"]),
    VocabularyEntry::with_aliases(AttrKey::LabelledBy, "labelled-by", &["aria:labelledby"]),
    VocabularyEntry::with_aliases(AttrKey::DescribedBy, "described-by", &["aria:describedby"]),
    VocabularyEntry::with_aliases(
        AttrKey::ErrorMessage,
        "error-message",
        &["aria-errormessage", "aria:errormessage"],
    ),
    VocabularyEntry::with_aliases(AttrKey::Controls, "controls", &["aria:controls"]),
    VocabularyEntry::with_aliases(AttrKey::Owns, "owns", &["aria-owns", "aria:owns"]),
    VocabularyEntry::with_aliases(
        AttrKey::ActiveDescendant,
        "active-descendant",
        &["aria:activedescendant"],
    ),
    VocabularyEntry::new(AttrKey::Anchor, "anchor"),
    VocabularyEntry::with_aliases(AttrKey::Modal, "modal", &["aria:modal"]),
    VocabularyEntry::with_aliases(AttrKey::ColumnIndex, "column-index", &["aria:colindex"]),
    VocabularyEntry::with_aliases(AttrKey::ColumnCount, "column-count", &["aria:colcount"]),
    VocabularyEntry::with_aliases(AttrKey::Sort, "sort", &["aria:sort"]),
    VocabularyEntry::new(AttrKey::Open, "open"),
    VocabularyEntry::new(AttrKey::Side, "side"),
    VocabularyEntry::new(AttrKey::Align, "align"),
    VocabularyEntry::new(AttrKey::Offset, "offset"),
    VocabularyEntry::new(AttrKey::AlignOffset, "align-offset"),
    VocabularyEntry::new(AttrKey::Collision, "collision"),
    VocabularyEntry::new(AttrKey::CollisionPadding, "collision-padding"),
    VocabularyEntry::new(AttrKey::ArrowPadding, "arrow-padding"),
    VocabularyEntry::new(AttrKey::AnchorX, "anchor-x"),
    VocabularyEntry::new(AttrKey::AnchorY, "anchor-y"),
    VocabularyEntry::new(AttrKey::Frame, "frame"),
    VocabularyEntry::new(AttrKey::SlideFrom, "slide-from"),
    VocabularyEntry::new(AttrKey::HitTransparent, "hit-transparent"),
    VocabularyEntry::new(AttrKey::AnchorFacts, "anchor-facts"),
];

impl AttrKey {
    /// 按 canonical 名称或旧名称查找属性键。
    ///
    /// # Errors
    ///
    /// 名称未登记时返回 [`UnknownName`]，其
    /// [`kind`](UnknownName::kind) 是 [`VocabularyKind::Attribute`]。
    pub fn from_name(name: &str) -> Result<Self, UnknownName> {
        super::lookup(ATTR_KEYS, VocabularyKind::Attribute, name)
    }

    /// 数据属性：通用数据键、`name`、`alt`、动效/命中键与 overlay 数据键。
    ///
    /// 数据属性按源码拼写留在呈现快照的属性列表里，由运行时与渲染器读取。
    /// overlay 数据键（含 `frame`）只由 `overlay` intrinsic 消费，场景拒绝
    /// 其他元素上的这些属性；`slide-from` 与 `hit-transparent` 可用于任意
    /// 元素。
    pub const fn is_data(self) -> bool {
        matches!(
            self,
            Self::Value
                | Self::Checked
                | Self::Disabled
                | Self::Inert
                | Self::Persistent
                | Self::Id
                | Self::Dir
                | Self::Type
                | Self::Name
                | Self::Glyph
                | Self::Mirror
                | Self::Alt
                | Self::Handle
                | Self::Multiline
                | Self::Rows
                | Self::Placeholder
                | Self::Password
                | Self::MaxLength
                | Self::TabIndex
                | Self::AccessKey
                | Self::Open
                | Self::Side
                | Self::Align
                | Self::Offset
                | Self::AlignOffset
                | Self::Collision
                | Self::CollisionPadding
                | Self::ArrowPadding
                | Self::AnchorX
                | Self::AnchorY
                | Self::Frame
                | Self::SlideFrom
                | Self::HitTransparent
                | Self::AnchorFacts
        )
    }

    /// 语义属性：角色、名称、状态、方向、层级、值范围、关系与模态声明。
    ///
    /// 语义属性在视图计划里使用独立的类型化值形状，只投影进
    /// `SnapshotSemantics`；呈现快照的属性列表不发布它们。
    pub const fn is_semantic(self) -> bool {
        !self.is_data()
    }

    /// 这个属性键的登记项。
    ///
    /// 每个 variant 在 [`ATTR_KEYS`] 中恰有一条登记；缺登记是 crate 内部错误，
    /// 由本模块的单元测试覆盖。
    pub fn descriptor(self) -> &'static VocabularyEntry<Self> {
        super::descriptor(ATTR_KEYS, self)
    }

    /// canonical 属性名。
    pub fn name(self) -> &'static str {
        self.descriptor().name()
    }

    /// 仍被接受的旧属性名。
    pub fn aliases(self) -> &'static [&'static str] {
        self.descriptor().aliases()
    }
}

/// 规范化 `access-key` 文本：忽略前后空白，只接受单个字符。
///
/// 空串、纯空白与多字符文本都不产生 access key；这是声明、快照、渲染与
/// UIA 共用的唯一解析规则。字符本身保留声明的大小写，匹配时再用
/// [`access_key_matches`] 比较。
pub fn access_key_character(value: &str) -> Option<char> {
    let mut characters = value.trim().chars();
    let key = characters.next()?;
    characters.next().is_none().then_some(key)
}

/// 声明的 access key 是否命中一次按下的字符。
///
/// ASCII 字母不区分大小写；其它字符按精确相等匹配，不做 locale 折叠。
pub fn access_key_matches(declared: char, pressed: char) -> bool {
    declared.eq_ignore_ascii_case(&pressed)
}

/// 模态覆盖层的隔离模式（`modal` 属性的唯一规范解析模型）。
///
/// 宏展开、呈现快照与运行时焦点/命中作用域共享 [`ModalMode::parse_attr`]，
/// 确保跨层对 `"true"`、`"full"`、`"trap-focus"`、`"pointer"`、`"false"`、`"none"`
/// 的大小写与别名解析完全一致。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ModalMode {
    /// 非模态：不隔离背景焦点或指针。
    None,
    /// 完整模态：限制焦点遍历并屏蔽背景指针与无障碍树交互。
    Full,
    /// 仅限制键盘焦点循环，不阻止背景指针点击。
    TrapFocus,
    /// 仅屏蔽背景指针/滚轮交互（outside-click dismissal），不限制键盘焦点环绕。
    Pointer,
}

impl ModalMode {
    /// 解析 `modal="..."` 属性文本（忽略前后空白，ASCII 大小写不敏感）。
    ///
    /// 接受 `"true"` / `"full"`（[`Self::Full`]）、`"trap-focus"`（[`Self::TrapFocus`]）、
    /// `"pointer"`（[`Self::Pointer`]）、`"false"` / `"none"`（[`Self::None`]）；
    /// 其他值返回 `None`。
    pub fn parse_attr(value: &str) -> Option<Self> {
        let trimmed = value.trim();
        if trimmed.eq_ignore_ascii_case("true") || trimmed.eq_ignore_ascii_case("full") {
            Some(Self::Full)
        } else if trimmed.eq_ignore_ascii_case("trap-focus") {
            Some(Self::TrapFocus)
        } else if trimmed.eq_ignore_ascii_case("pointer") {
            Some(Self::Pointer)
        } else if trimmed.eq_ignore_ascii_case("false") || trimmed.eq_ignore_ascii_case("none") {
            Some(Self::None)
        } else {
            None
        }
    }

    /// 对应的规范属性名。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Full => "full",
            Self::TrapFocus => "trap-focus",
            Self::Pointer => "pointer",
        }
    }
}
