//! 计算样式（[`ComputedStyle`]）与继承输入（[`Inherited`]）。
//!
//! 全部数值均采用定点整数或 RGBA8 字节存储，满足确定性 `PartialEq + Eq` 契约，
//! 不包含浮点字段。[`Inherited`] 严格限定于遵循 CSS 继承语义的属性与可继承自定义
//! 属性，确保后续按节点剪枝继承失效时不会出现误标脏。

use std::collections::BTreeMap;
use std::sync::Arc;

use super::facts::Environment;
use super::property::CustomPropId;
use super::types::{
    BorderRadii, BoxEdges, CascadeDirection, ColorRgba, FixedDeg, FixedFactor, FixedMs,
    FixedPercent, FixedPx, FontFamilyId, ForcedColorAdjust, LengthPercentage,
    LengthPercentageOrAuto, SizeValue,
};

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
    /// `list-item`
    ListItem,
    /// `none`
    None,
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

/// `box-sizing` 计算值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BoxSizingVal {
    /// `content-box`（CSS 规范初始值）。
    #[default]
    ContentBox,
    /// `border-box`（Tailwind preflight 基底）。
    BorderBox,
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

/// `isolation` 计算值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum IsolationVal {
    /// `auto`
    #[default]
    Auto,
    /// `isolate`
    Isolate,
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
    /// `flex-start`
    FlexStart,
    /// `flex-end`
    FlexEnd,
    /// `baseline`
    Baseline,
    /// `space-between`
    SpaceBetween,
    /// `space-around`
    SpaceAround,
    /// `space-evenly`
    SpaceEvenly,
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
}

impl BorderStyleVal {
    /// 边框样式为 `none` 或 `hidden` 时，边框宽度计算/使用值归零。
    pub const fn suppresses_border_width(self) -> bool {
        matches!(self, Self::None | Self::Hidden)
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

/// `text-overflow` 计算值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextOverflowVal {
    /// `clip`
    #[default]
    Clip,
    /// `ellipsis`
    Ellipsis,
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

/// `text-wrap-mode` 计算值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextWrapModeVal {
    /// `wrap`
    #[default]
    Wrap,
    /// `nowrap`
    Nowrap,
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

/// `tab-size` 计算值。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TabSizeVal {
    /// 空格倍数（CSS 初始值 8，preflight 覆盖为 4）。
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

/// `cursor` 计算值（继承属性）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CursorVal {
    /// `auto`
    #[default]
    Auto,
    /// `default`
    Default,
    /// `pointer`
    Pointer,
    /// `text`
    Text,
    /// `not-allowed`
    NotAllowed,
    /// `wait`
    Wait,
    /// `move`
    Move,
    /// `grab`
    Grab,
    /// `grabbing`
    Grabbing,
    /// `crosshair`
    Crosshair,
    /// `help`
    Help,
    /// `none`
    None,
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

/// `list-style-position` 计算值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ListStylePositionVal {
    /// `outside`
    #[default]
    Outside,
    /// `inside`
    Inside,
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

/// 布局计算样式（全部 `Copy + Eq + Hash` 定点字段，供布局引擎按值差分）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LayoutStyle {
    /// `display`
    pub display: DisplayVal,
    /// `position`
    pub position: PositionVal,
    /// `box-sizing`
    pub box_sizing: BoxSizingVal,
    /// `visibility`
    pub visibility: VisibilityVal,
    /// `isolation`
    pub isolation: IsolationVal,
    /// `z-index`
    pub z_index: ZIndexVal,
    /// `order`
    pub order: i32,
    /// `float`
    pub float: FloatVal,
    /// `clear`
    pub clear: ClearVal,
    /// `top` / `right` / `bottom` / `left`
    pub insets: BoxEdges<LengthPercentageOrAuto>,
    /// `width`
    pub width: SizeValue,
    /// `height`
    pub height: SizeValue,
    /// `min-width`
    pub min_width: SizeValue,
    /// `max-width`
    pub max_width: SizeValue,
    /// `min-height`
    pub min_height: SizeValue,
    /// `max-height`
    pub max_height: SizeValue,
    /// `aspect-ratio`
    pub aspect_ratio: AspectRatioVal,
    /// `margin-{top,right,bottom,left}`
    pub margin: BoxEdges<LengthPercentageOrAuto>,
    /// `padding-{top,right,bottom,left}`
    pub padding: BoxEdges<LengthPercentage>,
    /// `border-{top,right,bottom,left}-width`（已按 `border-style` 归零）
    pub border_width: BoxEdges<FixedPx>,
    /// `overflow-x`
    pub overflow_x: OverflowVal,
    /// `overflow-y`
    pub overflow_y: OverflowVal,
    /// `overscroll-behavior-x`
    pub overscroll_x: OverscrollVal,
    /// `overscroll-behavior-y`
    pub overscroll_y: OverscrollVal,
    /// `flex-direction`
    pub flex_direction: FlexDirectionVal,
    /// `flex-wrap`
    pub flex_wrap: FlexWrapVal,
    /// `flex-grow`
    pub flex_grow: FixedFactor,
    /// `flex-shrink`
    pub flex_shrink: FixedFactor,
    /// `flex-basis`
    pub flex_basis: SizeValue,
    /// `align-content`
    pub align_content: AlignVal,
    /// `align-items`
    pub align_items: AlignVal,
    /// `align-self`
    pub align_self: AlignVal,
    /// `justify-content`
    pub justify_content: AlignVal,
    /// `justify-items`
    pub justify_items: AlignVal,
    /// `justify-self`
    pub justify_self: AlignVal,
    /// `row-gap`
    pub row_gap: LengthPercentage,
    /// `column-gap`
    pub column_gap: LengthPercentage,
    /// `grid-auto-flow`
    pub grid_auto_flow: GridAutoFlowVal,
}

impl Default for LayoutStyle {
    fn default() -> Self {
        Self {
            display: DisplayVal::Block,
            position: PositionVal::Static,
            box_sizing: BoxSizingVal::ContentBox,
            visibility: VisibilityVal::Visible,
            isolation: IsolationVal::Auto,
            z_index: ZIndexVal::Auto,
            order: 0,
            float: FloatVal::None,
            clear: ClearVal::None,
            insets: BoxEdges::all(LengthPercentageOrAuto::Auto),
            width: SizeValue::Auto,
            height: SizeValue::Auto,
            min_width: SizeValue::Auto,
            max_width: SizeValue::None,
            min_height: SizeValue::Auto,
            max_height: SizeValue::None,
            aspect_ratio: AspectRatioVal::Auto,
            margin: BoxEdges::all(LengthPercentageOrAuto::Value(LengthPercentage::Px(
                FixedPx::ZERO,
            ))),
            padding: BoxEdges::all(LengthPercentage::Px(FixedPx::ZERO)),
            border_width: BoxEdges::all(FixedPx::ZERO),
            overflow_x: OverflowVal::Visible,
            overflow_y: OverflowVal::Visible,
            overscroll_x: OverscrollVal::Auto,
            overscroll_y: OverscrollVal::Auto,
            flex_direction: FlexDirectionVal::Row,
            flex_wrap: FlexWrapVal::Nowrap,
            flex_grow: FixedFactor::ZERO,
            flex_shrink: FixedFactor::ONE,
            flex_basis: SizeValue::Auto,
            align_content: AlignVal::Normal,
            align_items: AlignVal::Normal,
            align_self: AlignVal::Auto,
            justify_content: AlignVal::Normal,
            justify_items: AlignVal::Normal,
            justify_self: AlignVal::Auto,
            row_gap: LengthPercentage::Px(FixedPx::ZERO),
            column_gap: LengthPercentage::Px(FixedPx::ZERO),
            grid_auto_flow: GridAutoFlowVal::Row,
        }
    }
}

/// 文本与排版计算样式（全 `Copy + Eq + Hash`，字体族经 [`FontFamilyId`] 驻留）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TextStyle {
    /// `color`（RGBA8）
    pub color: ColorRgba,
    /// `font-family`
    pub font_family: FontFamilyId,
    /// `font-size`（定点像素）
    pub font_size: FixedPx,
    /// `font-weight`（100..=900）
    pub font_weight: u16,
    /// `font-style`
    pub font_style: FontStyleVal,
    /// `font-stretch`
    pub font_stretch: FixedPercent,
    /// `font-variant-numeric`
    pub font_variant_numeric: FontVariantNumericFlags,
    /// `line-height`
    pub line_height: ComputedLineHeight,
    /// `letter-spacing`
    pub letter_spacing: SpacingVal,
    /// `word-spacing`
    pub word_spacing: SpacingVal,
    /// `text-align`
    pub text_align: TextAlignVal,
    /// `text-indent`
    pub text_indent: LengthPercentage,
    /// `text-transform`
    pub text_transform: TextTransformVal,
    /// `text-overflow`
    pub text_overflow: TextOverflowVal,
    /// `text-decoration-line`
    pub text_decoration_line: TextDecorationLineFlags,
    /// `text-decoration-color`（RGBA8，已代入 `currentColor`）
    pub text_decoration_color: ColorRgba,
    /// `text-decoration-style`
    pub text_decoration_style: TextDecorationStyleVal,
    /// `text-decoration-thickness`
    pub text_decoration_thickness: LengthPercentageOrAuto,
    /// `text-underline-offset`
    pub text_underline_offset: LengthPercentageOrAuto,
    /// `text-wrap-mode`
    pub text_wrap_mode: TextWrapModeVal,
    /// `text-wrap-style`
    pub text_wrap_style: TextWrapStyleVal,
    /// `white-space-collapse`
    pub white_space_collapse: WhiteSpaceCollapseVal,
    /// `word-break`
    pub word_break: WordBreakVal,
    /// `overflow-wrap`
    pub overflow_wrap: OverflowWrapVal,
    /// `hyphens`
    pub hyphens: HyphensVal,
    /// `tab-size`
    pub tab_size: TabSizeVal,
    /// `-webkit-font-smoothing`
    pub font_smoothing: FontSmoothingVal,
    /// `-webkit-line-clamp`（0 表示 `none`）
    pub line_clamp: u16,
}

impl Default for TextStyle {
    fn default() -> Self {
        Self {
            color: ColorRgba::BLACK,
            font_family: FontFamilyId::DEFAULT_SANS,
            font_size: FixedPx::from_px_i32(16),
            font_weight: 400,
            font_style: FontStyleVal::Normal,
            font_stretch: FixedPercent::HUNDRED,
            font_variant_numeric: FontVariantNumericFlags::NORMAL,
            line_height: ComputedLineHeight::Normal,
            letter_spacing: SpacingVal::Normal,
            word_spacing: SpacingVal::Normal,
            text_align: TextAlignVal::Start,
            text_indent: LengthPercentage::Px(FixedPx::ZERO),
            text_transform: TextTransformVal::None,
            text_overflow: TextOverflowVal::Clip,
            text_decoration_line: TextDecorationLineFlags::NONE,
            text_decoration_color: ColorRgba::BLACK,
            text_decoration_style: TextDecorationStyleVal::Solid,
            text_decoration_thickness: LengthPercentageOrAuto::Auto,
            text_underline_offset: LengthPercentageOrAuto::Auto,
            text_wrap_mode: TextWrapModeVal::Wrap,
            text_wrap_style: TextWrapStyleVal::Auto,
            white_space_collapse: WhiteSpaceCollapseVal::Collapse,
            word_break: WordBreakVal::Normal,
            overflow_wrap: OverflowWrapVal::Normal,
            hyphens: HyphensVal::Manual,
            tab_size: TabSizeVal::default(),
            font_smoothing: FontSmoothingVal::Auto,
            line_clamp: 0,
        }
    }
}

/// 绘制计算样式（背景、逐边边框色/样式、圆角、轮廓、阴影、不透明度与矢量描边）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaintStyle {
    /// `background-color`（RGBA8）
    pub background_color: ColorRgba,
    /// `background-image`
    pub background_image: Option<Arc<str>>,
    /// `background-size`
    pub background_size: Option<Arc<str>>,
    /// `background-position-x`
    pub background_position_x: LengthPercentage,
    /// `background-position-y`
    pub background_position_y: LengthPercentage,
    /// `background-repeat`
    pub background_repeat: BackgroundRepeatVal,
    /// `background-origin`
    pub background_origin: BackgroundBoxVal,
    /// `background-clip`
    pub background_clip: BackgroundBoxVal,
    /// `background-attachment`
    pub background_attachment: BackgroundAttachmentVal,
    /// `background-blend-mode`
    pub background_blend_mode: BlendModeVal,
    /// `border-{top,right,bottom,left}-color`（RGBA8，已代入 `currentColor`）
    pub border_color: BoxEdges<ColorRgba>,
    /// `border-{top,right,bottom,left}-style`
    pub border_style: BoxEdges<BorderStyleVal>,
    /// 四角圆角半径。
    pub border_radius: BorderRadii,
    /// `outline-color`（RGBA8）
    pub outline_color: ColorRgba,
    /// `outline-style`
    pub outline_style: BorderStyleVal,
    /// `outline-width`（CSS 初始值 `medium` = 3px）
    pub outline_width: FixedPx,
    /// `outline-offset`
    pub outline_offset: FixedPx,
    /// `box-shadow` 列表。
    pub box_shadow: Option<Arc<[BoxShadowLayer]>>,
    /// `text-shadow` 列表（继承属性）。
    pub text_shadow: Option<Arc<[TextShadowLayer]>>,
    /// `opacity`（`0.0..=1.0` 定点因子）
    pub opacity: FixedFactor,
    /// `accent-color`（`None` 表示 `auto`）
    pub accent_color: Option<ColorRgba>,
    /// `caret-color`（`None` 表示 `auto`）
    pub caret_color: Option<ColorRgba>,
    /// `fill`（`None` 表示 `none`）
    pub fill: Option<ColorRgba>,
    /// `stroke`（`None` 表示 `none`）
    pub stroke: Option<ColorRgba>,
    /// `stroke-width`
    pub stroke_width: LengthPercentage,
}

impl Default for PaintStyle {
    fn default() -> Self {
        Self {
            background_color: ColorRgba::TRANSPARENT,
            background_image: None,
            background_size: None,
            background_position_x: LengthPercentage::Px(FixedPx::ZERO),
            background_position_y: LengthPercentage::Px(FixedPx::ZERO),
            background_repeat: BackgroundRepeatVal::Repeat,
            background_origin: BackgroundBoxVal::PaddingBox,
            background_clip: BackgroundBoxVal::BorderBox,
            background_attachment: BackgroundAttachmentVal::Scroll,
            background_blend_mode: BlendModeVal::Normal,
            border_color: BoxEdges::all(ColorRgba::BLACK),
            border_style: BoxEdges::all(BorderStyleVal::None),
            border_radius: BorderRadii::default(),
            outline_color: ColorRgba::BLACK,
            outline_style: BorderStyleVal::None,
            outline_width: FixedPx::from_px_i32(3),
            outline_offset: FixedPx::ZERO,
            box_shadow: None,
            text_shadow: None,
            opacity: FixedFactor::ONE,
            accent_color: None,
            caret_color: None,
            fill: Some(ColorRgba::BLACK),
            stroke: None,
            stroke_width: LengthPercentage::Px(FixedPx::from_px_i32(1)),
        }
    }
}

/// 稀疏网格轨道/定位定义（仅声明了网格模板或跨轨道定位的元素分配）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GridTracks {
    /// `grid-template-columns`
    pub template_columns: Option<Arc<str>>,
    /// `grid-template-rows`
    pub template_rows: Option<Arc<str>>,
    /// `grid-auto-columns`
    pub auto_columns: Option<Arc<str>>,
    /// `grid-auto-rows`
    pub auto_rows: Option<Arc<str>>,
    /// `grid-column-start`
    pub column_start: Option<Arc<str>>,
    /// `grid-column-end`
    pub column_end: Option<Arc<str>>,
    /// `grid-row-start`
    pub row_start: Option<Arc<str>>,
    /// `grid-row-end`
    pub row_end: Option<Arc<str>>,
}

/// 变换、滤镜、混合、裁剪与过渡/动画稀疏效果块。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Effects {
    /// `transform`
    pub transform: Option<Arc<str>>,
    /// `transform-origin`
    pub transform_origin: Option<(LengthPercentage, LengthPercentage)>,
    /// `translate`（独立个体变换）
    pub translate: Option<(LengthPercentage, LengthPercentage)>,
    /// `scale`（独立个体缩放）
    pub scale: Option<(FixedFactor, FixedFactor)>,
    /// `rotate`（独立个体旋转）
    pub rotate: Option<FixedDeg>,
    /// `filter`
    pub filter: Option<Arc<str>>,
    /// `backdrop-filter`
    pub backdrop_filter: Option<Arc<str>>,
    /// `mix-blend-mode`
    pub mix_blend_mode: BlendModeVal,
    /// `clip-path`
    pub clip_path: Option<Arc<str>>,
    /// `will-change`
    pub will_change: Option<Arc<str>>,
    /// `transition-property`
    pub transition_property: Option<Arc<str>>,
    /// `transition-duration`
    pub transition_duration: FixedMs,
    /// `transition-timing-function`
    pub transition_timing_function: Option<Arc<str>>,
    /// `transition-delay`
    pub transition_delay: FixedMs,
    /// `animation-name`
    pub animation_name: Option<Arc<str>>,
    /// `animation-duration`
    pub animation_duration: FixedMs,
    /// `animation-timing-function`
    pub animation_timing_function: Option<Arc<str>>,
    /// `animation-delay`
    pub animation_delay: FixedMs,
    /// `animation-iteration-count`
    pub animation_iteration_count: Option<Arc<str>>,
    /// `animation-direction`
    pub animation_direction: Option<Arc<str>>,
    /// `animation-fill-mode`
    pub animation_fill_mode: Option<Arc<str>>,
    /// `animation-play-state`
    pub animation_play_state: Option<Arc<str>>,
}

/// 已通过 `@property` 注册的自定义属性槽位表（确定性 `BTreeMap`）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RegisteredProps {
    /// 按驻留句柄有序存储的已注册属性值。
    pub values: BTreeMap<CustomPropId, CustomPropValue>,
}

/// 未注册自定义属性表（确定性 `BTreeMap`，沿继承链传播）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CustomProps {
    /// 按驻留句柄有序存储的自定义属性值。
    pub values: BTreeMap<CustomPropId, CustomPropValue>,
}

/// 交互、滚动、内容与高对比度节点属性。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodeProps {
    /// `direction`（继承）
    pub direction: CascadeDirection,
    /// `cursor`（继承）
    pub cursor: CursorVal,
    /// `pointer-events`（继承）
    pub pointer_events: PointerEventsVal,
    /// `user-select`
    pub user_select: UserSelectVal,
    /// `touch-action`
    pub touch_action: Option<Arc<str>>,
    /// `resize`
    pub resize: ResizeVal,
    /// `scroll-margin-{top,right,bottom,left}`
    pub scroll_margin: BoxEdges<FixedPx>,
    /// `scroll-padding-{top,right,bottom,left}`
    pub scroll_padding: BoxEdges<LengthPercentageOrAuto>,
    /// `scroll-snap-type`
    pub scroll_snap_type: Option<Arc<str>>,
    /// `scroll-snap-align`
    pub scroll_snap_align: Option<Arc<str>>,
    /// `list-style-type`（继承）
    pub list_style_type: Option<Arc<str>>,
    /// `list-style-position`（继承）
    pub list_style_position: ListStylePositionVal,
    /// `content`（供伪元素使用）
    pub content: Option<Arc<str>>,
    /// `forced-color-adjust`（继承）
    pub forced_color_adjust: ForcedColorAdjust,
    /// `color-scheme`（继承）
    pub color_scheme: Option<Arc<str>>,
    /// `image-rendering`（继承）
    pub image_rendering: ImageRenderingVal,
    /// `scrollbar-color`（继承）
    pub scrollbar_color: Option<(ColorRgba, ColorRgba)>,
    /// `font-feature-settings`（继承）
    pub font_feature_settings: Option<Arc<str>>,
    /// `font-variation-settings`（继承）
    pub font_variation_settings: Option<Arc<str>>,
}

impl Default for NodeProps {
    fn default() -> Self {
        Self {
            direction: CascadeDirection::Ltr,
            cursor: CursorVal::Auto,
            pointer_events: PointerEventsVal::Auto,
            user_select: UserSelectVal::Auto,
            touch_action: None,
            resize: ResizeVal::None,
            scroll_margin: BoxEdges::all(FixedPx::ZERO),
            scroll_padding: BoxEdges::all(LengthPercentageOrAuto::Auto),
            scroll_snap_type: None,
            scroll_snap_align: None,
            list_style_type: None,
            list_style_position: ListStylePositionVal::Outside,
            content: None,
            forced_color_adjust: ForcedColorAdjust::Auto,
            color_scheme: None,
            image_rendering: ImageRenderingVal::Auto,
            scrollbar_color: None,
            font_feature_settings: None,
            font_variation_settings: None,
        }
    }
}

/// 计算样式：resolve 与 animate 阶段的定点、`Eq` 输出。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ComputedStyle {
    /// 布局计算字段（全 `Copy`，供布局引擎按值差分）。
    pub layout: LayoutStyle,
    /// 稀疏网格轨道/定位字段。
    pub grid: Option<Arc<GridTracks>>,
    /// 文本与排版计算字段（全 `Copy`）。
    pub text: TextStyle,
    /// 绘制计算字段。
    pub paint: PaintStyle,
    /// 变换、滤镜、混合与动效稀疏块。
    pub effects: Option<Arc<Effects>>,
    /// 已通过 `@property` 注册的自定义属性槽位。
    pub slots: Option<Arc<RegisteredProps>>,
    /// 未注册的用户自定义属性（继承链上的覆盖）。
    pub custom: Option<Arc<CustomProps>>,
    /// 交互、滚动与高对比度节点属性。
    pub props: NodeProps,
    /// 供显式 `inherit` 与 `@property` 传播的可继承已注册属性缓存。
    pub(crate) inherited_registered: Option<Arc<BTreeMap<CustomPropId, CustomPropValue>>>,
    /// 非 sRGB `color`（如 `oklch(...)` / `oklab(...)`）的规范 CSS 文本，确保子元素继承
    /// `currentColor` 时保持 CSS Color 4 全精度（纯字符串，满足 `Eq` 且无浮点漂移）。
    pub(crate) color_css: Option<Arc<str>>,
}

impl ComputedStyle {
    /// 构造带 CSS 规范初始值的计算样式。
    pub fn initial() -> Self {
        Self::default()
    }
}

/// resolve 阶段读取的继承输入（严格仅包含 CSS 继承属性与可继承自定义属性，`Eq` 支持继承边剪枝）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Inherited {
    /// `color`（RGBA8）
    pub color: ColorRgba,
    /// `direction`
    pub direction: CascadeDirection,
    /// `font-family`
    pub font_family: FontFamilyId,
    /// `font-size`（定点像素）
    pub font_size: FixedPx,
    /// `font-weight`
    pub font_weight: u16,
    /// `font-style`
    pub font_style: FontStyleVal,
    /// `font-stretch`
    pub font_stretch: FixedPercent,
    /// `font-variant-numeric`
    pub font_variant_numeric: FontVariantNumericFlags,
    /// `font-feature-settings`
    pub font_feature_settings: Option<Arc<str>>,
    /// `font-variation-settings`
    pub font_variation_settings: Option<Arc<str>>,
    /// `line-height`
    pub line_height: ComputedLineHeight,
    /// `letter-spacing`
    pub letter_spacing: SpacingVal,
    /// `word-spacing`
    pub word_spacing: SpacingVal,
    /// `text-align`
    pub text_align: TextAlignVal,
    /// `text-indent`
    pub text_indent: LengthPercentage,
    /// `text-transform`
    pub text_transform: TextTransformVal,
    /// `text-shadow`
    pub text_shadow: Option<Arc<[TextShadowLayer]>>,
    /// `text-wrap-mode`
    pub text_wrap_mode: TextWrapModeVal,
    /// `text-wrap-style`
    pub text_wrap_style: TextWrapStyleVal,
    /// `white-space-collapse`
    pub white_space_collapse: WhiteSpaceCollapseVal,
    /// `word-break`
    pub word_break: WordBreakVal,
    /// `overflow-wrap`
    pub overflow_wrap: OverflowWrapVal,
    /// `hyphens`
    pub hyphens: HyphensVal,
    /// `tab-size`
    pub tab_size: TabSizeVal,
    /// `-webkit-font-smoothing`
    pub font_smoothing: FontSmoothingVal,
    /// `text-underline-offset`
    pub text_underline_offset: LengthPercentageOrAuto,
    /// `visibility`
    pub visibility: VisibilityVal,
    /// `cursor`
    pub cursor: CursorVal,
    /// `pointer-events`
    pub pointer_events: PointerEventsVal,
    /// `forced-color-adjust`
    pub forced_color_adjust: ForcedColorAdjust,
    /// `color-scheme`
    pub color_scheme: Option<Arc<str>>,
    /// `accent-color`
    pub accent_color: Option<ColorRgba>,
    /// `caret-color`
    pub caret_color: Option<ColorRgba>,
    /// `fill`
    pub fill: Option<ColorRgba>,
    /// `stroke`
    pub stroke: Option<ColorRgba>,
    /// `stroke-width`
    pub stroke_width: LengthPercentage,
    /// `image-rendering`
    pub image_rendering: ImageRenderingVal,
    /// `scrollbar-color`
    pub scrollbar_color: Option<(ColorRgba, ColorRgba)>,
    /// `list-style-type`
    pub list_style_type: Option<Arc<str>>,
    /// `list-style-position`
    pub list_style_position: ListStylePositionVal,
    /// 沿树继承的自定义属性（未注册 `--*` 与 `inherits: true` 的 `@property`）。
    pub custom_props: Option<Arc<CustomProps>>,
    /// 父级非 sRGB `color` 的规范 CSS 文本（用于子元素全精度继承 `currentColor`）。
    pub(crate) color_css: Option<Arc<str>>,
}

impl Default for Inherited {
    fn default() -> Self {
        Self::root(&Environment::default())
    }
}

impl Inherited {
    /// 构造根节点的初始继承输入（字号取环境缩放后的根字号，方向取环境方向）。
    pub fn root(env: &Environment) -> Self {
        let text = TextStyle::default();
        let paint = PaintStyle::default();
        let props = NodeProps::default();
        Self {
            color: text.color,
            direction: env.direction,
            font_family: text.font_family,
            font_size: env.scaled_root_font_size(),
            font_weight: text.font_weight,
            font_style: text.font_style,
            font_stretch: text.font_stretch,
            font_variant_numeric: text.font_variant_numeric,
            font_feature_settings: props.font_feature_settings,
            font_variation_settings: props.font_variation_settings,
            line_height: text.line_height,
            letter_spacing: text.letter_spacing,
            word_spacing: text.word_spacing,
            text_align: text.text_align,
            text_indent: text.text_indent,
            text_transform: text.text_transform,
            text_shadow: paint.text_shadow,
            text_wrap_mode: text.text_wrap_mode,
            text_wrap_style: text.text_wrap_style,
            white_space_collapse: text.white_space_collapse,
            word_break: text.word_break,
            overflow_wrap: text.overflow_wrap,
            hyphens: text.hyphens,
            tab_size: text.tab_size,
            font_smoothing: text.font_smoothing,
            text_underline_offset: text.text_underline_offset,
            visibility: VisibilityVal::Visible,
            cursor: props.cursor,
            pointer_events: props.pointer_events,
            forced_color_adjust: props.forced_color_adjust,
            color_scheme: props.color_scheme,
            accent_color: paint.accent_color,
            caret_color: paint.caret_color,
            fill: paint.fill,
            stroke: paint.stroke,
            stroke_width: paint.stroke_width,
            image_rendering: props.image_rendering,
            scrollbar_color: props.scrollbar_color,
            list_style_type: props.list_style_type,
            list_style_position: props.list_style_position,
            custom_props: None,
            color_css: None,
        }
    }

    /// 从父节点的 [`ComputedStyle`] 投影出子节点的继承输入。
    pub fn from_parent(parent: &ComputedStyle) -> Self {
        let mut merged_custom: BTreeMap<CustomPropId, CustomPropValue> = BTreeMap::new();
        if let Some(ref c) = parent.custom {
            for (&k, v) in &c.values {
                merged_custom.insert(k, v.clone());
            }
        }
        if let Some(ref reg) = parent.inherited_registered {
            for (&k, v) in reg.as_ref() {
                merged_custom.insert(k, v.clone());
            }
        }
        let custom_props = if merged_custom.is_empty() {
            None
        } else {
            Some(Arc::new(CustomProps {
                values: merged_custom,
            }))
        };
        Self {
            color: parent.text.color,
            direction: parent.props.direction,
            font_family: parent.text.font_family,
            font_size: parent.text.font_size,
            font_weight: parent.text.font_weight,
            font_style: parent.text.font_style,
            font_stretch: parent.text.font_stretch,
            font_variant_numeric: parent.text.font_variant_numeric,
            font_feature_settings: parent.props.font_feature_settings.clone(),
            font_variation_settings: parent.props.font_variation_settings.clone(),
            line_height: parent.text.line_height,
            letter_spacing: parent.text.letter_spacing,
            word_spacing: parent.text.word_spacing,
            text_align: parent.text.text_align,
            text_indent: parent.text.text_indent,
            text_transform: parent.text.text_transform,
            text_shadow: parent.paint.text_shadow.clone(),
            text_wrap_mode: parent.text.text_wrap_mode,
            text_wrap_style: parent.text.text_wrap_style,
            white_space_collapse: parent.text.white_space_collapse,
            word_break: parent.text.word_break,
            overflow_wrap: parent.text.overflow_wrap,
            hyphens: parent.text.hyphens,
            tab_size: parent.text.tab_size,
            font_smoothing: parent.text.font_smoothing,
            text_underline_offset: parent.text.text_underline_offset,
            visibility: parent.layout.visibility,
            cursor: parent.props.cursor,
            pointer_events: parent.props.pointer_events,
            forced_color_adjust: parent.props.forced_color_adjust,
            color_scheme: parent.props.color_scheme.clone(),
            accent_color: parent.paint.accent_color,
            caret_color: parent.paint.caret_color,
            fill: parent.paint.fill,
            stroke: parent.paint.stroke,
            stroke_width: parent.paint.stroke_width,
            image_rendering: parent.props.image_rendering,
            scrollbar_color: parent.props.scrollbar_color,
            list_style_type: parent.props.list_style_type.clone(),
            list_style_position: parent.props.list_style_position,
            custom_props,
            color_css: parent.color_css.clone(),
        }
    }
}
