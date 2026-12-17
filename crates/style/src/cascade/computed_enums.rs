//! [`super::computed::ComputedStyle`] 与 [`super::computed::Inherited`] 使用的枚举与轻量值类型。
//!
//! 所有枚举提供显式 `as_css_str` 方法（禁止依赖 `Debug` 拼装 CSS 关键字），
//! 且严格满足 `Copy + Eq + Hash`。

use super::types::{ColorRgba, FixedFactor, FixedPercent, FixedPx, LengthPercentage};

/// `display` 计算值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DisplayVal {
    /// `block`（CSS 默认块级元素，如 `div` / `view`）。
    #[default]
    Block,
    /// `inline`
    Inline,
    /// `inline-block`
    InlineBlock,
    /// `flow-root`
    FlowRoot,
    /// `flex`
    Flex,
    /// `inline-flex`
    InlineFlex,
    /// `grid`
    Grid,
    /// `inline-grid`
    InlineGrid,
    /// `contents`
    Contents,
    /// `table`
    Table,
    /// `inline-table`
    InlineTable,
    /// `table-row`
    TableRow,
    /// `table-cell`
    TableCell,
    /// `table-row-group`
    TableRowGroup,
    /// `table-header-group`
    TableHeaderGroup,
    /// `table-footer-group`
    TableFooterGroup,
    /// `table-column`
    TableColumn,
    /// `table-column-group`
    TableColumnGroup,
    /// `table-caption`
    TableCaption,
    /// `list-item`
    ListItem,
    /// `none`
    None,
}

impl DisplayVal {
    /// 返回标准 CSS 关键字文本。
    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::Block => "block",
            Self::Inline => "inline",
            Self::InlineBlock => "inline-block",
            Self::FlowRoot => "flow-root",
            Self::Flex => "flex",
            Self::InlineFlex => "inline-flex",
            Self::Grid => "grid",
            Self::InlineGrid => "inline-grid",
            Self::Contents => "contents",
            Self::Table => "table",
            Self::InlineTable => "inline-table",
            Self::TableRow => "table-row",
            Self::TableCell => "table-cell",
            Self::TableRowGroup => "table-row-group",
            Self::TableHeaderGroup => "table-header-group",
            Self::TableFooterGroup => "table-footer-group",
            Self::TableColumn => "table-column",
            Self::TableColumnGroup => "table-column-group",
            Self::TableCaption => "table-caption",
            Self::ListItem => "list-item",
            Self::None => "none",
        }
    }
}

/// `position` 计算值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PositionVal {
    /// `static`
    #[default]
    Static,
    /// `relative`
    Relative,
    /// `absolute`
    Absolute,
    /// `fixed`
    Fixed,
    /// `sticky`
    Sticky,
}

impl PositionVal {
    /// 返回标准 CSS 关键字文本。
    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::Static => "static",
            Self::Relative => "relative",
            Self::Absolute => "absolute",
            Self::Fixed => "fixed",
            Self::Sticky => "sticky",
        }
    }
}

/// `box-sizing` 计算值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BoxSizingVal {
    /// `content-box`（CSS 规范初始值）。
    #[default]
    ContentBox,
    /// `border-box`（Tailwind preflight 基底）。
    BorderBox,
}

impl BoxSizingVal {
    /// 返回标准 CSS 关键字文本。
    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::ContentBox => "content-box",
            Self::BorderBox => "border-box",
        }
    }
}

/// `visibility` 计算值（继承属性）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum VisibilityVal {
    /// `visible`
    #[default]
    Visible,
    /// `hidden`
    Hidden,
    /// `collapse`
    Collapse,
}

impl VisibilityVal {
    /// 返回标准 CSS 关键字文本。
    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::Visible => "visible",
            Self::Hidden => "hidden",
            Self::Collapse => "collapse",
        }
    }
}

/// `isolation` 计算值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum IsolationVal {
    /// `auto`
    #[default]
    Auto,
    /// `isolate`
    Isolate,
}

impl IsolationVal {
    /// 返回标准 CSS 关键字文本。
    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Isolate => "isolate",
        }
    }
}

/// `float` 计算值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FloatVal {
    /// `none`
    #[default]
    None,
    /// `left`
    Left,
    /// `right`
    Right,
    /// `inline-start`
    InlineStart,
    /// `inline-end`
    InlineEnd,
}

impl FloatVal {
    /// 返回标准 CSS 关键字文本。
    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Left => "left",
            Self::Right => "right",
            Self::InlineStart => "inline-start",
            Self::InlineEnd => "inline-end",
        }
    }
}

/// `clear` 计算值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ClearVal {
    /// `none`
    #[default]
    None,
    /// `left`
    Left,
    /// `right`
    Right,
    /// `both`
    Both,
    /// `inline-start`
    InlineStart,
    /// `inline-end`
    InlineEnd,
}

impl ClearVal {
    /// 返回标准 CSS 关键字文本。
    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Left => "left",
            Self::Right => "right",
            Self::Both => "both",
            Self::InlineStart => "inline-start",
            Self::InlineEnd => "inline-end",
        }
    }
}

/// `overflow-x` / `overflow-y` 计算值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum OverflowVal {
    /// `visible`
    #[default]
    Visible,
    /// `hidden`
    Hidden,
    /// `clip`
    Clip,
    /// `scroll`
    Scroll,
    /// `auto`
    Auto,
}

impl OverflowVal {
    /// 返回标准 CSS 关键字文本。
    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::Visible => "visible",
            Self::Hidden => "hidden",
            Self::Clip => "clip",
            Self::Scroll => "scroll",
            Self::Auto => "auto",
        }
    }
}

/// `overscroll-behavior-x` / `overscroll-behavior-y` 计算值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum OverscrollVal {
    /// `auto`
    #[default]
    Auto,
    /// `contain`
    Contain,
    /// `none`
    None,
}

impl OverscrollVal {
    /// 返回标准 CSS 关键字文本。
    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Contain => "contain",
            Self::None => "none",
        }
    }
}

/// `flex-direction` 计算值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FlexDirectionVal {
    /// `row`
    #[default]
    Row,
    /// `row-reverse`
    RowReverse,
    /// `column`
    Column,
    /// `column-reverse`
    ColumnReverse,
}

impl FlexDirectionVal {
    /// 返回标准 CSS 关键字文本。
    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::Row => "row",
            Self::RowReverse => "row-reverse",
            Self::Column => "column",
            Self::ColumnReverse => "column-reverse",
        }
    }
}

/// `flex-wrap` 计算值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FlexWrapVal {
    /// `nowrap`
    #[default]
    Nowrap,
    /// `wrap`
    Wrap,
    /// `wrap-reverse`
    WrapReverse,
}

impl FlexWrapVal {
    /// 返回标准 CSS 关键字文本。
    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::Nowrap => "nowrap",
            Self::Wrap => "wrap",
            Self::WrapReverse => "wrap-reverse",
        }
    }
}

/// 弹性/网格对齐取值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum AlignVal {
    /// `normal`
    #[default]
    Normal,
    /// `auto`
    Auto,
    /// `stretch`
    Stretch,
    /// `center`
    Center,
    /// `start`
    Start,
    /// `end`
    End,
    /// `self-start`
    SelfStart,
    /// `self-end`
    SelfEnd,
    /// `flex-start`
    FlexStart,
    /// `flex-end`
    FlexEnd,
    /// `left`
    Left,
    /// `right`
    Right,
    /// `baseline`
    Baseline,
    /// `first baseline`
    FirstBaseline,
    /// `last baseline`
    LastBaseline,
    /// `space-between`
    SpaceBetween,
    /// `space-around`
    SpaceAround,
    /// `space-evenly`
    SpaceEvenly,
}

impl AlignVal {
    /// 返回标准 CSS 关键字文本。
    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Auto => "auto",
            Self::Stretch => "stretch",
            Self::Center => "center",
            Self::Start => "start",
            Self::End => "end",
            Self::SelfStart => "self-start",
            Self::SelfEnd => "self-end",
            Self::FlexStart => "flow-start",
            Self::FlexEnd => "flow-end",
            Self::Left => "left",
            Self::Right => "right",
            Self::Baseline => "baseline",
            Self::FirstBaseline => "baseline",
            Self::LastBaseline => "last baseline",
            Self::SpaceBetween => "space-between",
            Self::SpaceAround => "space-around",
            Self::SpaceEvenly => "space-evenly",
        }
    }
}

/// `grid-auto-flow` 计算值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GridAutoFlowVal {
    /// `row`
    #[default]
    Row,
    /// `column`
    Column,
    /// `row dense`
    RowDense,
    /// `column dense`
    ColumnDense,
}

impl GridAutoFlowVal {
    /// 返回标准 CSS 关键字文本。
    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::Row => "row",
            Self::Column => "column",
            Self::RowDense => "dense",
            Self::ColumnDense => "column dense",
        }
    }
}

/// `z-index` 计算值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ZIndexVal {
    /// `auto`
    #[default]
    Auto,
    /// 具体整数层级。
    Integer(i32),
}

/// `aspect-ratio` 计算值（`numerator / denominator` 的定点比率）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum AspectRatioVal {
    /// `auto`
    #[default]
    Auto,
    /// 显式宽高比（分子与分母均以 `FixedFactor` 定点表示）。
    Ratio(FixedFactor, FixedFactor),
    /// `auto <ratio>`（兼具固有宽高比回退与显式首选宽高比）。
    AutoRatio(FixedFactor, FixedFactor),
}

/// `border-style` / `outline-style` 计算值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BorderStyleVal {
    /// `none`
    #[default]
    None,
    /// `hidden`
    Hidden,
    /// `solid`
    Solid,
    /// `dashed`
    Dashed,
    /// `dotted`
    Dotted,
    /// `double`
    Double,
    /// `groove`
    Groove,
    /// `ridge`
    Ridge,
    /// `inset`
    Inset,
    /// `outset`
    Outset,
    /// `auto`（仅 `outline-style`）
    Auto,
}

impl BorderStyleVal {
    /// 边框样式为 `none` 或 `hidden` 时，边框宽度计算/使用值归零。
    pub const fn suppresses_border_width(self) -> bool {
        matches!(self, Self::None | Self::Hidden)
    }

    /// 返回标准 CSS 关键字文本。
    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Hidden => "hidden",
            Self::Solid => "solid",
            Self::Dashed => "dashed",
            Self::Dotted => "dotted",
            Self::Double => "double",
            Self::Groove => "groove",
            Self::Ridge => "ridge",
            Self::Inset => "inset",
            Self::Outset => "outset",
            Self::Auto => "auto",
        }
    }
}

/// `font-style` 计算值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FontStyleVal {
    /// `normal`
    #[default]
    Normal,
    /// `italic`
    Italic,
    /// `oblique`
    Oblique,
}

impl FontStyleVal {
    /// 返回标准 CSS 关键字文本。
    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Italic => "italic",
            Self::Oblique => "oblique",
        }
    }
}

/// `line-height` 计算值（无单位倍数按倍数继承，绝对长度按长度继承）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ComputedLineHeight {
    /// `normal`
    #[default]
    Normal,
    /// 无单位行高倍数（继承该倍数而非像素值）。
    Number(FixedFactor),
    /// 绝对定点像素行高（继承该像素值）。
    Px(FixedPx),
}

/// `letter-spacing` / `word-spacing` 计算值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SpacingVal {
    /// `normal`
    #[default]
    Normal,
    /// 绝对定点像素间距。
    Px(FixedPx),
    /// 百分比间距。
    Percent(FixedPercent),
    /// 混合长度百分比或延迟数学间距表达式。
    Calc(LengthPercentage),
}

/// `text-align` 计算值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextAlignVal {
    /// `start`
    #[default]
    Start,
    /// `end`
    End,
    /// `left`
    Left,
    /// `right`
    Right,
    /// `center`
    Center,
    /// `justify`
    Justify,
}

impl TextAlignVal {
    /// 返回标准 CSS 关键字文本。
    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::End => "end",
            Self::Left => "left",
            Self::Right => "right",
            Self::Center => "center",
            Self::Justify => "justify",
        }
    }
}

/// `text-transform` 计算值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextTransformVal {
    /// `none`
    #[default]
    None,
    /// `uppercase`
    Uppercase,
    /// `lowercase`
    Lowercase,
    /// `capitalize`
    Capitalize,
}

impl TextTransformVal {
    /// 返回标准 CSS 关键字文本。
    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Uppercase => "uppercase",
            Self::Lowercase => "lowercase",
            Self::Capitalize => "capitalize",
        }
    }
}

/// `text-overflow` 计算值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextOverflowVal {
    /// `clip`
    #[default]
    Clip,
    /// `ellipsis`
    Ellipsis,
}

impl TextOverflowVal {
    /// 返回标准 CSS 关键字文本。
    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::Clip => "clip",
            Self::Ellipsis => "ellipsis",
        }
    }
}

/// `text-decoration-line` 位标志。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct TextDecorationLineFlags(u8);

impl TextDecorationLineFlags {
    /// `none`
    pub const NONE: Self = Self(0);
    /// `underline`
    pub const UNDERLINE: Self = Self(1 << 0);
    /// `overline`
    pub const OVERLINE: Self = Self(1 << 1);
    /// `line-through`
    pub const LINE_THROUGH: Self = Self(1 << 2);

    /// 按位合并。
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// 是否包含指定装饰线。
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }
}

/// `text-decoration-style` 计算值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextDecorationStyleVal {
    /// `solid`
    #[default]
    Solid,
    /// `double`
    Double,
    /// `dotted`
    Dotted,
    /// `dashed`
    Dashed,
    /// `wavy`
    Wavy,
}

impl TextDecorationStyleVal {
    /// 返回标准 CSS 关键字文本。
    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::Solid => "solid",
            Self::Double => "double",
            Self::Dotted => "dotted",
            Self::Dashed => "dashed",
            Self::Wavy => "wavy",
        }
    }
}

/// `text-wrap-mode` 计算值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextWrapModeVal {
    /// `wrap`
    #[default]
    Wrap,
    /// `nowrap`
    Nowrap,
}

impl TextWrapModeVal {
    /// 返回标准 CSS 关键字文本。
    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::Wrap => "wrap",
            Self::Nowrap => "nowrap",
        }
    }
}

/// `text-wrap-style` 计算值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextWrapStyleVal {
    /// `auto`
    #[default]
    Auto,
    /// `balance`
    Balance,
    /// `pretty`
    Pretty,
    /// `stable`
    Stable,
}

impl TextWrapStyleVal {
    /// 返回标准 CSS 关键字文本。
    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Balance => "balance",
            Self::Pretty => "pretty",
            Self::Stable => "stable",
        }
    }
}

/// `white-space-collapse` 计算值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum WhiteSpaceCollapseVal {
    /// `collapse`
    #[default]
    Collapse,
    /// `preserve`
    Preserve,
    /// `preserve-breaks`
    PreserveBreaks,
    /// `preserve-spaces`
    PreserveSpaces,
    /// `break-spaces`
    BreakSpaces,
}

impl WhiteSpaceCollapseVal {
    /// 返回标准 CSS 关键字文本。
    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::Collapse => "collapse",
            Self::Preserve => "preserve",
            Self::PreserveBreaks => "preserve-breaks",
            Self::PreserveSpaces => "preserve-spaces",
            Self::BreakSpaces => "break-spaces",
        }
    }
}

/// `word-break` 计算值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum WordBreakVal {
    /// `normal`
    #[default]
    Normal,
    /// `break-all`
    BreakAll,
    /// `keep-all`
    KeepAll,
    /// `auto-phrase`
    AutoPhrase,
}

impl WordBreakVal {
    /// 返回标准 CSS 关键字文本。
    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::BreakAll => "break-all",
            Self::KeepAll => "keep-all",
            Self::AutoPhrase => "auto-phrase",
        }
    }
}

/// `overflow-wrap` 计算值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum OverflowWrapVal {
    /// `normal`
    #[default]
    Normal,
    /// `break-word`
    BreakWord,
    /// `anywhere`
    Anywhere,
}

impl OverflowWrapVal {
    /// 返回标准 CSS 关键字文本。
    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::BreakWord => "break-word",
            Self::Anywhere => "anywhere",
        }
    }
}

/// `hyphens` 计算值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum HyphensVal {
    /// `manual`
    #[default]
    Manual,
    /// `none`
    None,
    /// `auto`
    Auto,
}

impl HyphensVal {
    /// 返回标准 CSS 关键字文本。
    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::None => "none",
            Self::Auto => "auto",
        }
    }
}

/// `tab-size` 计算值。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TabSizeVal {
    /// 空格倍数（CSS 初始值 8；S03 文本整形支持后由 preflight 覆写为 4）。
    Number(FixedFactor),
    /// 定点像素宽度。
    Px(FixedPx),
}

impl Default for TabSizeVal {
    fn default() -> Self {
        Self::Number(FixedFactor::from_f64(8.0))
    }
}

/// `font-variant-numeric` 位标志。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct FontVariantNumericFlags(u8);

impl FontVariantNumericFlags {
    /// `normal`
    pub const NORMAL: Self = Self(0);
    /// `ordinal`
    pub const ORDINAL: Self = Self(1 << 0);
    /// `slashed-zero`
    pub const SLASHED_ZERO: Self = Self(1 << 1);
    /// `lining-nums`
    pub const LINING_NUMS: Self = Self(1 << 2);
    /// `oldstyle-nums`
    pub const OLDSTYLE_NUMS: Self = Self(1 << 3);
    /// `proportional-nums`
    pub const PROPORTIONAL_NUMS: Self = Self(1 << 4);
    /// `tabular-nums`
    pub const TABULAR_NUMS: Self = Self(1 << 5);
    /// `diagonal-fractions`
    pub const DIAGONAL_FRACTIONS: Self = Self(1 << 6);
    /// `stacked-fractions`
    pub const STACKED_FRACTIONS: Self = Self(1 << 7);

    /// 按位合并。
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// 是否包含指定标志。
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }
}

/// `-webkit-font-smoothing` 计算值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FontSmoothingVal {
    /// `auto`
    #[default]
    Auto,
    /// `antialiased`
    Antialiased,
    /// `none`
    None,
}

impl FontSmoothingVal {
    /// 返回标准 CSS 关键字文本。
    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Antialiased => "antialiased",
            Self::None => "none",
        }
    }
}

/// `cursor` 计算值（继承属性，涵盖完整 CSS UI 4 关键字词汇）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CursorVal {
    /// `auto`
    #[default]
    Auto,
    /// `default`
    Default,
    /// `none`
    None,
    /// `context-menu`
    ContextMenu,
    /// `help`
    Help,
    /// `pointer`
    Pointer,
    /// `progress`
    Progress,
    /// `wait`
    Wait,
    /// `cell`
    Cell,
    /// `crosshair`
    Crosshair,
    /// `text`
    Text,
    /// `vertical-text`
    VerticalText,
    /// `alias`
    Alias,
    /// `copy`
    Copy,
    /// `move`
    Move,
    /// `no-drop`
    NoDrop,
    /// `not-allowed`
    NotAllowed,
    /// `grab`
    Grab,
    /// `grabbing`
    Grabbing,
    /// `all-scroll`
    AllScroll,
    /// `col-resize`
    ColResize,
    /// `row-resize`
    RowResize,
    /// `n-resize`
    NResize,
    /// `e-resize`
    EResize,
    /// `s-resize`
    SResize,
    /// `w-resize`
    WResize,
    /// `ne-resize`
    NeResize,
    /// `nw-resize`
    NwResize,
    /// `se-resize`
    SeResize,
    /// `sw-resize`
    SwResize,
    /// `ew-resize`
    EwResize,
    /// `ns-resize`
    NsResize,
    /// `nesw-resize`
    NeswResize,
    /// `nwse-resize`
    NwseResize,
    /// `zoom-in`
    ZoomIn,
    /// `zoom-out`
    ZoomOut,
}

impl CursorVal {
    /// 返回标准 CSS 关键字文本。
    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Default => "default",
            Self::None => "none",
            Self::ContextMenu => "context-menu",
            Self::Help => "help",
            Self::Pointer => "pointer",
            Self::Progress => "progress",
            Self::Wait => "wait",
            Self::Cell => "cell",
            Self::Crosshair => "crosshair",
            Self::Text => "text",
            Self::VerticalText => "vertical-text",
            Self::Alias => "alias",
            Self::Copy => "copy",
            Self::Move => "move",
            Self::NoDrop => "no-drop",
            Self::NotAllowed => "not-allowed",
            Self::Grab => "grab",
            Self::Grabbing => "grabbing",
            Self::AllScroll => "all-scroll",
            Self::ColResize => "col-resize",
            Self::RowResize => "row-resize",
            Self::NResize => "n-resize",
            Self::EResize => "e-resize",
            Self::SResize => "s-resize",
            Self::WResize => "w-resize",
            Self::NeResize => "ne-resize",
            Self::NwResize => "nw-resize",
            Self::SeResize => "se-resize",
            Self::SwResize => "sw-resize",
            Self::EwResize => "ew-resize",
            Self::NsResize => "ns-resize",
            Self::NeswResize => "nesw-resize",
            Self::NwseResize => "nwse-resize",
            Self::ZoomIn => "zoom-in",
            Self::ZoomOut => "zoom-out",
        }
    }
}

/// `pointer-events` 计算值（继承属性）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PointerEventsVal {
    /// `auto`
    #[default]
    Auto,
    /// `none`
    None,
}

impl PointerEventsVal {
    /// 返回标准 CSS 关键字文本。
    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::None => "none",
        }
    }
}

/// `user-select` 计算值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum UserSelectVal {
    /// `auto`
    #[default]
    Auto,
    /// `none`
    None,
    /// `text`
    Text,
    /// `all`
    All,
}

impl UserSelectVal {
    /// 返回标准 CSS 关键字文本。
    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::None => "none",
            Self::Text => "text",
            Self::All => "all",
        }
    }
}

/// `resize` 计算值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ResizeVal {
    /// `none`
    #[default]
    None,
    /// `both`
    Both,
    /// `horizontal`
    Horizontal,
    /// `vertical`
    Vertical,
}

impl ResizeVal {
    /// 返回标准 CSS 关键字文本。
    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Both => "both",
            Self::Horizontal => "horizontal",
            Self::Vertical => "vertical",
        }
    }
}

/// `mix-blend-mode` / `background-blend-mode` 计算值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BlendModeVal {
    /// `normal`
    #[default]
    Normal,
    /// `multiply`
    Multiply,
    /// `screen`
    Screen,
    /// `overlay`
    Overlay,
    /// `darken`
    Darken,
    /// `lighten`
    Lighten,
    /// `color-dodge`
    ColorDodge,
    /// `color-burn`
    ColorBurn,
    /// `hard-light`
    HardLight,
    /// `soft-light`
    SoftLight,
    /// `difference`
    Difference,
    /// `exclusion`
    Exclusion,
    /// `hue`
    Hue,
    /// `saturation`
    Saturation,
    /// `color`
    Color,
    /// `luminosity`
    Luminosity,
    /// `plus-darker`
    PlusDarker,
    /// `plus-lighter`
    PlusLighter,
}

impl BlendModeVal {
    /// 从标准 CSS 混合模式关键字解析（`allow_plus_lighter` 仅在 `mix-blend-mode` 下放行 `plus-lighter`）。
    pub(crate) fn from_css(s: &str, allow_plus_lighter: bool) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "normal" => Some(Self::Normal),
            "multiply" => Some(Self::Multiply),
            "screen" => Some(Self::Screen),
            "overlay" => Some(Self::Overlay),
            "darken" => Some(Self::Darken),
            "lighten" => Some(Self::Lighten),
            "color-dodge" => Some(Self::ColorDodge),
            "color-burn" => Some(Self::ColorBurn),
            "hard-light" => Some(Self::HardLight),
            "soft-light" => Some(Self::SoftLight),
            "difference" => Some(Self::Difference),
            "exclusion" => Some(Self::Exclusion),
            "hue" => Some(Self::Hue),
            "saturation" => Some(Self::Saturation),
            "color" => Some(Self::Color),
            "luminosity" => Some(Self::Luminosity),
            "plus-lighter" if allow_plus_lighter => Some(Self::PlusLighter),
            _ => None,
        }
    }

    /// 返回标准 CSS 关键字文本。
    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Multiply => "multiply",
            Self::Screen => "screen",
            Self::Overlay => "overlay",
            Self::Darken => "darken",
            Self::Lighten => "lighten",
            Self::ColorDodge => "color-dodge",
            Self::ColorBurn => "color-burn",
            Self::HardLight => "hard-light",
            Self::SoftLight => "soft-light",
            Self::Difference => "difference",
            Self::Exclusion => "exclusion",
            Self::Hue => "hue",
            Self::Saturation => "saturation",
            Self::Color => "color",
            Self::Luminosity => "luminosity",
            Self::PlusDarker => "plus-darker",
            Self::PlusLighter => "plus-lighter",
        }
    }
}

/// `background-repeat` 计算值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BackgroundRepeatVal {
    /// `repeat`
    #[default]
    Repeat,
    /// `no-repeat`
    NoRepeat,
    /// `repeat-x`
    RepeatX,
    /// `repeat-y`
    RepeatY,
    /// `round`
    Round,
    /// `space`
    Space,
}

impl BackgroundRepeatVal {
    /// 返回标准 CSS 关键字文本。
    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::Repeat => "repeat",
            Self::NoRepeat => "no-repeat",
            Self::RepeatX => "repeat-x",
            Self::RepeatY => "repeat-y",
            Self::Round => "round",
            Self::Space => "space",
        }
    }
}

/// `background-origin` / `background-clip` 盒范围。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BackgroundBoxVal {
    /// `border-box`
    BorderBox,
    /// `padding-box`
    #[default]
    PaddingBox,
    /// `content-box`
    ContentBox,
    /// `text`（仅 `background-clip`）
    Text,
    /// `border-area`（仅 `background-clip`）
    BorderArea,
    /// `border-area text`（仅 `background-clip`）
    BorderAreaText,
}

impl BackgroundBoxVal {
    /// 返回标准 CSS 关键字文本。
    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::BorderBox => "border-box",
            Self::PaddingBox => "padding-box",
            Self::ContentBox => "content-box",
            Self::Text => "text",
            Self::BorderArea => "border-area",
            Self::BorderAreaText => "border-area text",
        }
    }
}

/// `background-attachment` 计算值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BackgroundAttachmentVal {
    /// `scroll`
    #[default]
    Scroll,
    /// `fixed`
    Fixed,
    /// `local`
    Local,
}

impl BackgroundAttachmentVal {
    /// 返回标准 CSS 关键字文本。
    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::Scroll => "scroll",
            Self::Fixed => "fixed",
            Self::Local => "local",
        }
    }
}

/// `list-style-position` 计算值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ListStylePositionVal {
    /// `outside`
    #[default]
    Outside,
    /// `inside`
    Inside,
}

impl ListStylePositionVal {
    /// 返回标准 CSS 关键字文本。
    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::Outside => "outside",
            Self::Inside => "inside",
        }
    }
}

/// `image-rendering` 计算值（继承属性）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ImageRenderingVal {
    /// `auto`
    #[default]
    Auto,
    /// `crisp-edges`
    CrispEdges,
    /// `pixelated`
    Pixelated,
}

impl ImageRenderingVal {
    /// 返回标准 CSS 关键字文本。
    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::CrispEdges => "crisp-edges",
            Self::Pixelated => "pixelated",
        }
    }
}

/// `scrollbar-width` 计算值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ScrollbarWidthVal {
    /// `auto`
    #[default]
    Auto,
    /// `thin`
    Thin,
    /// `none`
    None,
}

impl ScrollbarWidthVal {
    /// 返回标准 CSS 关键字文本。
    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Thin => "thin",
            Self::None => "none",
        }
    }
}

/// `object-fit` 计算值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ObjectFitVal {
    /// `fill`
    #[default]
    Fill,
    /// `contain`
    Contain,
    /// `cover`
    Cover,
    /// `none`
    None,
    /// `scale-down`
    ScaleDown,
}

impl ObjectFitVal {
    /// 返回标准 CSS 关键字文本。
    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::Fill => "fill",
            Self::Contain => "contain",
            Self::Cover => "cover",
            Self::None => "none",
            Self::ScaleDown => "scale-down",
        }
    }
}

/// `container-type` 计算值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ContainerTypeVal {
    /// `normal`
    #[default]
    Normal,
    /// `size`
    Size,
    /// `inline-size`
    InlineSize,
}

impl ContainerTypeVal {
    /// 返回标准 CSS 关键字文本。
    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Size => "size",
            Self::InlineSize => "inline-size",
        }
    }
}

/// 单层 `box-shadow` 计算值（全部定点与 RGBA8）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BoxShadowLayer {
    /// 是否内阴影（`inset`）。
    pub inset: bool,
    /// 水平偏移。
    pub offset_x: FixedPx,
    /// 垂直偏移。
    pub offset_y: FixedPx,
    /// 模糊半径。
    pub blur_radius: FixedPx,
    /// 扩散半径。
    pub spread_radius: FixedPx,
    /// 阴影颜色（RGBA8）。
    pub color: ColorRgba,
}

/// 单层 `text-shadow` 计算值。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TextShadowLayer {
    /// 水平偏移。
    pub offset_x: FixedPx,
    /// 垂直偏移。
    pub offset_y: FixedPx,
    /// 模糊半径。
    pub blur_radius: FixedPx,
    /// 阴影颜色（RGBA8）。
    pub color: ColorRgba,
}

/// `font-variant-caps` 计算值。
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FontVariantCapsVal {
    /// `normal`
    #[default]
    Normal,
    /// `small-caps`
    SmallCaps,
    /// `all-small-caps`
    AllSmallCaps,
    /// `petite-caps`
    PetiteCaps,
    /// `all-petite-caps`
    AllPetiteCaps,
    /// `unicase`
    Unicase,
    /// `titling-caps`
    TitlingCaps,
}

impl FontVariantCapsVal {
    /// 从 ASCII 大小写无关的 CSS 关键字解析。
    pub(crate) fn from_css(kw: &str) -> Option<Self> {
        match kw.to_ascii_lowercase().as_str() {
            "normal" => Some(Self::Normal),
            "small-caps" => Some(Self::SmallCaps),
            "all-small-caps" => Some(Self::AllSmallCaps),
            "petite-caps" => Some(Self::PetiteCaps),
            "all-petite-caps" => Some(Self::AllPetiteCaps),
            "unicase" => Some(Self::Unicase),
            "titling-caps" => Some(Self::TitlingCaps),
            _ => None,
        }
    }

    /// 规范 CSS 关键字串。
    pub(crate) const fn as_css_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::SmallCaps => "small-caps",
            Self::AllSmallCaps => "all-small-caps",
            Self::PetiteCaps => "petite-caps",
            Self::AllPetiteCaps => "all-petite-caps",
            Self::Unicase => "unicase",
            Self::TitlingCaps => "titling-caps",
        }
    }
}

/// 自定义属性在计算值阶段的状态：区分合法值（含合法空串）与 guaranteed-invalid。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum CustomPropValue {
    /// 合法自定义属性值（`""` / `" "` 为合法空值，不会触发 `var(--x, fallback)` 回退）。
    Valid(String),
    /// Guaranteed-invalid（未声明、循环引用、`@property` 无初始值或类型校验失败；
    /// 触发 `var(--x, fallback)` 回退，无回退时使消费属性 IACVT）。
    GuaranteedInvalid,
}

impl CustomPropValue {
    /// 若为合法值则返回其字符串切片。
    pub fn as_valid(&self) -> Option<&str> {
        match self {
            Self::Valid(s) => Some(s.as_str()),
            Self::GuaranteedInvalid => None,
        }
    }
}
