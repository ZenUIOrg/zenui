//! 计算样式（[`ComputedStyle`]）与继承输入（[`Inherited`]）。
//!
//! 全部数值均采用定点整数或 RGBA8 字节存储，满足确定性 `PartialEq + Eq` 契约，
//! 不包含浮点字段。[`Inherited`] 严格限定于遵循 CSS 继承语义的属性与可继承自定义
//! 属性，确保后续按节点剪枝继承失效时不会出现误标脏。

use std::collections::BTreeMap;
use std::sync::Arc;

pub use super::clip_path_ir::*;
use super::color_spaces::ExactColor;
pub(crate) use super::computed_ancestors::{
    ContainerFontMetrics, PropagationCarrier, ResolvedContainerEntry,
};
pub use super::computed_bg::{
    BackgroundImageLayer, BackgroundLayers, BackgroundRepeatAxis, BackgroundRepeatLayer,
    BackgroundSizeLayer, GradientColorInterpolation, GradientColorSpace, GradientHueDirection,
    GradientStopColor, GradientStopItem, GradientStopPos, LinearGradientDirection, RadialExtent,
    RadialShape, RadialSize,
};
pub use super::computed_enums::*;
pub use super::computed_extras::Effects;
#[cfg(feature = "runtime-css")]
pub(crate) use super::computed_extras::ParentSlotMeta;
pub(crate) use super::computed_extras::{
    CssomExtras, InitialCurrentColorMask, LegacyJustifyItems, PropagationState,
};
pub use super::computed_mask::{
    MaskBoxVal, MaskClipVal, MaskCompositeVal, MaskLayers, MaskModeVal,
};
pub use super::computed_typed::{
    BuiltinAnimationVal, ContentVal, GridLineNameList, GridLineNames, GridLinePlacement,
    GridRepeatCount, GridTemplateAreaRect, GridTemplateAreasVal, GridTrackBreadth, GridTrackEntry,
    GridTrackSize, ObjectPositionVal, Transform2dOp, TransformBoxVal, TransitionEasing,
    TransitionPropertyMask, WebkitBoxOrientVal,
};
pub use super::containment_types::{ContainFlags, WillChangeFlags};
pub use super::corner_shape::{CornerShapeVal, CornerShapes};
use super::facts::Environment;
pub use super::filter_ir::{FilterOp, filter_ops_has_active};
use super::property::{CustomPropId, StandardProperty};
use super::resolve_current_color::{CompiledCurrentColorExpr, CurrentColorTemplate};
pub use super::scroll_types::{
    ScrollBehaviorVal, ScrollSnapAlignAxis, ScrollSnapAlignVal, ScrollSnapAxis, ScrollSnapStopVal,
    ScrollSnapStrictness, ScrollSnapTypeVal, ScrollbarGutterVal,
};
use super::types::{
    BorderRadii, BoxEdges, CascadeDirection, ColorRgba, FixedFactor, FixedPercent, FixedPx,
    FontFamilyId, ForcedColorAdjust, GapVal, LengthPercentage, LengthPercentageOrAuto, MathF64,
    SizeValue, TextDecorationThicknessVal,
};
use super::value::CascadeSystemColor;
use super::written::{CompactInheritedWritten, WrittenProperties};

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
    pub row_gap: GapVal,
    /// `column-gap`
    pub column_gap: GapVal,
    /// `grid-auto-flow`
    pub grid_auto_flow: GridAutoFlowVal,
}

impl Default for LayoutStyle {
    fn default() -> Self {
        Self {
            display: DisplayVal::Inline,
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
            row_gap: GapVal::Normal,
            column_gap: GapVal::Normal,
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
    /// `font-variant-caps`
    pub font_variant_caps: FontVariantCapsVal,
    /// `font-variant-numeric`
    pub font_variant_numeric: FontVariantNumericFlags,
    /// `font-feature-settings`（结构化驻留句柄，`NORMAL` 表示 `normal`）
    pub font_features: FontFeatureSettingsId,
    /// `font-variation-settings`（结构化驻留句柄，`NORMAL` 表示 `normal`）
    pub font_variations: FontVariationSettingsId,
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
    /// `text-indent` 修饰关键字标志（`hanging` / `each-line`）
    pub text_indent_flags: TextIndentFlags,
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
    pub text_decoration_thickness: TextDecorationThicknessVal,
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
            font_variant_caps: FontVariantCapsVal::Normal,
            font_variant_numeric: FontVariantNumericFlags::NORMAL,
            font_features: FontFeatureSettingsId::NORMAL,
            font_variations: FontVariationSettingsId::NORMAL,
            line_height: ComputedLineHeight::Normal,
            letter_spacing: SpacingVal::Normal,
            word_spacing: SpacingVal::Normal,
            text_align: TextAlignVal::Start,
            text_indent: LengthPercentage::Px(FixedPx::ZERO),
            text_indent_flags: TextIndentFlags::NONE,
            text_transform: TextTransformVal::None,
            text_overflow: TextOverflowVal::Clip,
            text_decoration_line: TextDecorationLineFlags::NONE,
            text_decoration_color: ColorRgba::BLACK,
            text_decoration_style: TextDecorationStyleVal::Solid,
            text_decoration_thickness: TextDecorationThicknessVal::Auto,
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
    /// 四角圆角半径（水平轴；等圆角时垂直轴与之相同）。
    pub border_radius: BorderRadii,
    /// 四角垂直圆角半径（仅存在椭圆角 `x / y` 或 `x y` 且任一角 `y != x` 时装箱分配）。
    pub(crate) border_radius_y: Option<Box<BorderRadii>>,
    /// 四角 `corner-shape`（仅存在非默认 `round` 时装箱分配，保持常态零堆分配与 `ComputedStyle <= 1024 B`）。
    pub(crate) corner_shapes: Option<Box<CornerShapes>>,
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
    /// `object-fit`
    pub object_fit: ObjectFitVal,
    /// `object-position`（`None` 表示默认 `50% 50%`）
    pub object_position: Option<Arc<str>>,
    /// `object-position` 的类型化二维偏移（默认 `50% 50%`，供渲染器直接读取，零字符串解析）。
    pub object_position_val: ObjectPositionVal,
    /// 稀疏多图层背景渲染规格（渐变图层、非默认 `background-size` 或多图层背景属性）。
    pub(crate) bg_layers: Option<Arc<BackgroundLayers>>,
}

impl Default for PaintStyle {
    fn default() -> Self {
        Self {
            background_color: ColorRgba::TRANSPARENT,
            background_image: None,
            background_size: None,
            background_position_x: LengthPercentage::Percent(FixedPercent::ZERO),
            background_position_y: LengthPercentage::Percent(FixedPercent::ZERO),
            background_repeat: BackgroundRepeatVal::Repeat,
            background_origin: BackgroundBoxVal::PaddingBox,
            background_clip: BackgroundBoxVal::BorderBox,
            background_attachment: BackgroundAttachmentVal::Scroll,
            background_blend_mode: BlendModeVal::Normal,
            border_color: BoxEdges::all(ColorRgba::BLACK),
            border_style: BoxEdges::all(BorderStyleVal::None),
            border_radius: BorderRadii::default(),
            border_radius_y: None,
            corner_shapes: None,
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
            object_fit: ObjectFitVal::Fill,
            object_position: None,
            object_position_val: ObjectPositionVal::CENTER,
            bg_layers: None,
        }
    }
}

/// 稀疏网格轨道/定位定义（仅声明了网格模板或跨轨道定位的元素分配）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GridTracks {
    /// `grid-template-columns`
    pub template_columns: Option<Arc<str>>,
    /// `grid-template-columns` 的类型化轨道列表（供渲染器零解析直接映射到 Taffy）。
    pub template_columns_typed: Option<Arc<[GridTrackEntry]>>,
    /// `grid-template-columns` 按线位置对齐的具名线集合（为空或严格等于 `entries.len() + 1`）。
    pub template_column_names_typed: Option<GridLineNameList>,
    /// `grid-template-rows`
    pub template_rows: Option<Arc<str>>,
    /// `grid-template-rows` 的类型化轨道列表（供渲染器零解析直接映射到 Taffy）。
    pub template_rows_typed: Option<Arc<[GridTrackEntry]>>,
    /// `grid-template-rows` 按线位置对齐的具名线集合（为空或严格等于 `entries.len() + 1`）。
    pub template_row_names_typed: Option<GridLineNameList>,
    /// `grid-template-areas`
    pub template_areas: Option<Arc<str>>,
    /// `grid-template-areas` 的类型化矩形模板（供渲染器零解析直接映射到 Taffy）。
    pub template_areas_typed: Option<Arc<GridTemplateAreasVal>>,
    /// `grid-auto-columns`
    pub auto_columns: Option<Arc<str>>,
    /// `grid-auto-columns` 的类型化轨道列表。
    pub auto_columns_typed: Option<Arc<[GridTrackSize]>>,
    /// `grid-auto-rows`
    pub auto_rows: Option<Arc<str>>,
    /// `grid-auto-rows` 的类型化轨道列表。
    pub auto_rows_typed: Option<Arc<[GridTrackSize]>>,
    /// `grid-column-start`
    pub column_start: Option<Arc<str>>,
    /// `grid-column-start` 的类型化网格线定位。
    pub column_start_typed: GridLinePlacement,
    /// `grid-column-end`
    pub column_end: Option<Arc<str>>,
    /// `grid-column-end` 的类型化网格线定位。
    pub column_end_typed: GridLinePlacement,
    /// `grid-row-start`
    pub row_start: Option<Arc<str>>,
    /// `grid-row-start` 的类型化网格线定位。
    pub row_start_typed: GridLinePlacement,
    /// `grid-row-end`
    pub row_end: Option<Arc<str>>,
    /// `grid-row-end` 的类型化网格线定位。
    pub row_end_typed: GridLinePlacement,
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
    pub scroll_snap_type: ScrollSnapTypeVal,
    /// `scroll-snap-align`
    pub scroll_snap_align: ScrollSnapAlignVal,
    /// `scroll-snap-stop`
    pub scroll_snap_stop: ScrollSnapStopVal,
    /// `scrollbar-gutter`
    pub scrollbar_gutter: ScrollbarGutterVal,
    /// `scroll-behavior`
    pub scroll_behavior: ScrollBehaviorVal,
    /// `list-style-type`（继承）
    pub list_style_type: Option<Arc<str>>,
    /// `list-style-position`（继承）
    pub list_style_position: ListStylePositionVal,
    /// `content`（供伪元素使用）
    pub content: Option<Arc<str>>,
    /// `content` 的类型化值（已解引号与转义，零渲染期字符串解析）
    pub content_val: ContentVal,
    /// `forced-color-adjust`（继承）
    pub forced_color_adjust: ForcedColorAdjust,
    /// `color-scheme`（继承）
    pub color_scheme: Option<Arc<str>>,
    /// `image-rendering`（继承）
    pub image_rendering: ImageRenderingVal,
    /// `scrollbar-color`（继承）
    pub scrollbar_color: Option<(ColorRgba, ColorRgba)>,
    /// `scrollbar-width`
    pub scrollbar_width: ScrollbarWidthVal,
    /// `container-type`
    pub container_type: ContainerTypeVal,
    /// `contain`（紧凑 1 字节位集，与 `container_type` 共用对齐填充字节，零尺寸增长）
    pub contain: ContainFlags,
    /// `container-name`
    pub container_name: Option<Arc<str>>,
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
            scroll_snap_type: ScrollSnapTypeVal::NONE,
            scroll_snap_align: ScrollSnapAlignVal::NONE,
            scroll_snap_stop: ScrollSnapStopVal::Normal,
            scrollbar_gutter: ScrollbarGutterVal::Auto,
            scroll_behavior: ScrollBehaviorVal::Auto,
            list_style_type: None,
            list_style_position: ListStylePositionVal::Outside,
            content: None,
            content_val: ContentVal::Normal,
            forced_color_adjust: ForcedColorAdjust::Auto,
            color_scheme: None,
            image_rendering: ImageRenderingVal::Auto,
            scrollbar_color: None,
            scrollbar_width: ScrollbarWidthVal::Auto,
            container_type: ContainerTypeVal::Normal,
            contain: ContainFlags::NONE,
            container_name: None,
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
    /// 稀疏 CSSOM 文本保真、非 sRGB 颜色与 Tier-B 精确回退装箱块（常态 `None`）。
    pub(crate) cssom: Option<Box<CssomExtras>>,
    /// 6 个初始计算值为 `currentColor` 的非继承颜色属性位掩码（零堆分配）。
    pub(crate) initial_current_color_mask: InitialCurrentColorMask,
    /// `display: -webkit-box` 标志（与 `initial_current_color_mask` 共用对齐填充字节，零尺寸增长）。
    pub display_webkit_box: bool,
    /// `-webkit-box-orient` 计算关键字（与 `initial_current_color_mask` 共用对齐填充字节）。
    pub webkit_box_orient: WebkitBoxOrientVal,
    /// 本节点及祖先已写入的继承标准属性 8 B 紧凑位掩码（内联零堆分配，不参与本元素 `Eq`）。
    pub(crate) written_inherited: PropagationCarrier<CompactInheritedWritten>,
    /// 仅供 `Inherited::from_parent` 沿树传播的容器/宿主/祖先元数据装箱块（不参与本元素 `Eq`）。
    pub(crate) propagation: PropagationCarrier<Option<Box<PropagationState>>>,
}

/// `forced-colors: active` 覆盖作者 `color` 前保留的无损未强制计算色快照。
pub(crate) type UnforcedColorSnapshot = (
    ColorRgba,
    Option<Arc<str>>,
    Option<CascadeSystemColor>,
    Option<ExactColor>,
);

/// 超出定点范围时保真的 `line-height` 内部精确表示（位级 `Eq + Hash`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum LineHeightExact {
    /// 无单位倍数（已夹紧至 `[0, f32::MAX]`）。
    Number(MathF64),
    /// 已乘本元素字号的百分比像素值（百分比夹紧至 `i32::MAX`）。
    Px(MathF64),
}

impl From<crate::ContainerType> for ContainerTypeVal {
    fn from(value: crate::ContainerType) -> Self {
        match value {
            crate::ContainerType::InlineSize => Self::InlineSize,
            crate::ContainerType::Size => Self::Size,
        }
    }
}

impl ComputedStyle {
    /// 构造带 CSS 规范初始值的计算样式。
    pub fn initial() -> Self {
        Self::default()
    }

    /// 返回本元素结合无损 `line_height_exact` 计算得到的实际行高像素值（单源口径，供 `lh` 与容器查询共用）。
    #[must_use]
    pub fn resolved_line_height_px(&self) -> f64 {
        super::calc_eval::computed_line_height_px(
            self.text.line_height,
            self.line_height_exact(),
            self.text.font_size.to_f64_px(),
        )
    }

    /// 返回指定边框边在 `border-style: none|hidden` 归零前的宽度（供子元素 `border-*-width: inherit` 读取）。
    pub(crate) fn unzeroed_border_width_side(&self, prop: StandardProperty) -> FixedPx {
        let raw_edges = self.border_width_unzeroed();
        let (suppressed, current, raw) = match prop {
            StandardProperty::BorderTopWidth => (
                self.paint.border_style.top.suppresses_border_width(),
                self.layout.border_width.top,
                raw_edges.map(|b| b.top),
            ),
            StandardProperty::BorderRightWidth => (
                self.paint.border_style.right.suppresses_border_width(),
                self.layout.border_width.right,
                raw_edges.map(|b| b.right),
            ),
            StandardProperty::BorderBottomWidth => (
                self.paint.border_style.bottom.suppresses_border_width(),
                self.layout.border_width.bottom,
                raw_edges.map(|b| b.bottom),
            ),
            StandardProperty::BorderLeftWidth => (
                self.paint.border_style.left.suppresses_border_width(),
                self.layout.border_width.left,
                raw_edges.map(|b| b.left),
            ),
            _ => return FixedPx::ZERO,
        };
        if suppressed {
            raw.unwrap_or(FixedPx::from_px_i32(3))
        } else {
            current
        }
    }

    pub(crate) fn set_text_override(&mut self, prop: StandardProperty, text: Arc<str>) {
        Arc::make_mut(
            self.cssom_mut()
                .computed_text_overrides
                .get_or_insert_with(|| Arc::new(BTreeMap::new())),
        )
        .insert(prop, text);
    }

    pub(crate) fn clear_text_override(&mut self, prop: StandardProperty) {
        if let Some(cssom) = self.cssom.as_deref_mut()
            && let Some(ref mut map) = cssom.computed_text_overrides
            && map.contains_key(&prop)
        {
            Arc::make_mut(map).remove(&prop);
            if map.is_empty() {
                cssom.computed_text_overrides = None;
            }
        }
    }

    #[cfg(any(test, feature = "cssom-trace"))]
    pub(crate) fn set_layer_inherit_seed(&mut self, prop: StandardProperty, seed: Arc<str>) {
        Arc::make_mut(
            self.cssom_mut()
                .layer_inherit_seeds
                .get_or_insert_with(|| Arc::new(BTreeMap::new())),
        )
        .insert(prop, seed);
    }

    pub(crate) fn clear_layer_inherit_seed(&mut self, prop: StandardProperty) {
        if let Some(cssom) = self.cssom.as_deref_mut()
            && let Some(ref mut map) = cssom.layer_inherit_seeds
            && map.contains_key(&prop)
        {
            Arc::make_mut(map).remove(&prop);
            if map.is_empty() {
                cssom.layer_inherit_seeds = None;
            }
        }
    }

    pub(crate) fn layer_inherit_seed(&self, prop: StandardProperty) -> Option<&Arc<str>> {
        self.cssom()
            .and_then(|c| c.layer_inherit_seeds.as_ref())
            .and_then(|m| m.get(&prop))
    }

    pub(crate) fn set_system_color_prop(
        &mut self,
        prop: StandardProperty,
        sys: CascadeSystemColor,
    ) {
        Arc::make_mut(
            self.cssom_mut()
                .system_color_props
                .get_or_insert_with(|| Arc::new(BTreeMap::new())),
        )
        .insert(prop, sys);
    }

    pub(crate) fn clear_system_color_prop(&mut self, prop: StandardProperty) {
        if let Some(cssom) = self.cssom.as_deref_mut()
            && let Some(ref mut map) = cssom.system_color_props
            && map.contains_key(&prop)
        {
            Arc::make_mut(map).remove(&prop);
            if map.is_empty() {
                cssom.system_color_props = None;
            }
        }
    }

    pub(crate) fn system_color_prop(&self, prop: StandardProperty) -> Option<CascadeSystemColor> {
        self.cssom()
            .and_then(|c| c.system_color_props.as_ref())
            .and_then(|m| m.get(&prop).copied())
    }

    pub(crate) fn set_current_color_expr(
        &mut self,
        prop: StandardProperty,
        expr: CurrentColorTemplate,
    ) {
        if expr.is_direct_current_color() && InitialCurrentColorMask::bit(prop).is_some() {
            self.initial_current_color_mask.insert(prop);
            self.remove_current_color_map_entry(prop);
            return;
        }
        self.initial_current_color_mask.remove(prop);
        Arc::make_mut(
            self.cssom_mut()
                .current_color_exprs
                .get_or_insert_with(|| Arc::new(BTreeMap::new())),
        )
        .insert(prop, expr);
    }

    /// 清除指定属性上的符号化 `currentColor` 绑定，表示该属性已持有具体颜色值。
    pub fn clear_current_color_expr(&mut self, prop: StandardProperty) {
        self.initial_current_color_mask.remove(prop);
        self.remove_current_color_map_entry(prop);
    }

    pub(crate) fn reset_current_color_to_initial(&mut self, prop: StandardProperty) {
        if InitialCurrentColorMask::bit(prop).is_some() {
            self.initial_current_color_mask.insert(prop);
            self.remove_current_color_map_entry(prop);
        } else {
            self.clear_current_color_expr(prop);
        }
    }

    fn remove_current_color_map_entry(&mut self, prop: StandardProperty) {
        if let Some(cssom) = self.cssom.as_deref_mut()
            && let Some(ref mut map) = cssom.current_color_exprs
            && map.contains_key(&prop)
        {
            Arc::make_mut(map).remove(&prop);
            if map.is_empty() {
                cssom.current_color_exprs = None;
            }
        }
    }

    pub(crate) fn current_color_template(
        &self,
        prop: StandardProperty,
    ) -> Option<&CurrentColorTemplate> {
        self.cssom()
            .and_then(|c| c.current_color_exprs.as_ref())
            .and_then(|m| m.get(&prop))
    }

    pub(crate) fn current_color_template_owned(
        &self,
        prop: StandardProperty,
    ) -> Option<CurrentColorTemplate> {
        if let Some(t) = self.current_color_template(prop) {
            return Some(t.clone());
        }
        if self.initial_current_color_mask.contains(prop) {
            return Some(CurrentColorTemplate::CompiledColor(
                CompiledCurrentColorExpr::direct_current_color(),
            ));
        }
        None
    }

    /// 返回单色属性 `prop` 保存的预编译 `currentColor` 表达式（绘制路径可零解析动态求值）。
    #[must_use]
    pub fn compiled_current_color_expr(
        &self,
        prop: StandardProperty,
    ) -> Option<CompiledCurrentColorExpr> {
        self.current_color_template_owned(prop)
            .and_then(CurrentColorTemplate::into_compiled_color)
    }

    /// 返回 `prop` 保存的符号 `currentColor` 模板串（若不依赖 `currentColor` 则返回 `None`）。
    #[must_use]
    pub fn current_color_expr(&self, prop: StandardProperty) -> Option<&str> {
        if let Some(expr) = self.current_color_template(prop) {
            return Some(expr.as_str());
        }
        if self.initial_current_color_mask.contains(prop) {
            return Some("currentcolor");
        }
        None
    }

    /// 返回 `prop` 的计算值是否为直接符号 `currentColor`（不含 `color-mix()` 等复合表达式）。
    #[must_use]
    pub fn is_direct_current_color(&self, prop: StandardProperty) -> bool {
        self.current_color_template(prop).map_or_else(
            || self.initial_current_color_mask.contains(prop),
            CurrentColorTemplate::is_direct_current_color,
        )
    }

    /// 返回 `prop` 的计算值是否包含符号 `currentColor` 引用（含省略阴影色与 `color-mix()`）。
    #[must_use]
    pub fn has_current_color_expr(&self, prop: StandardProperty) -> bool {
        self.current_color_template(prop).is_some()
            || self.initial_current_color_mask.contains(prop)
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
    /// `font-style: oblique <angle>` 显式倾角（百分之一度，0 表示未指定角度）
    pub font_oblique_angle_cdeg: i16,
    /// `font-stretch`
    pub font_stretch: FixedPercent,
    /// `font-variant-caps`
    pub font_variant_caps: FontVariantCapsVal,
    /// `font-variant-numeric`
    pub font_variant_numeric: FontVariantNumericFlags,
    /// `font-feature-settings`（结构化驻留句柄）
    pub font_features: FontFeatureSettingsId,
    /// `font-variation-settings`（结构化驻留句柄）
    pub font_variations: FontVariationSettingsId,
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
    /// `text-indent` 修饰关键字标志（`hanging` / `each-line`）
    pub text_indent_flags: TextIndentFlags,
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
    /// `user-select`
    pub user_select: UserSelectVal,
    /// 沿树继承的自定义属性（未注册 `--*` 与 `inherits: true` 的 `@property`）。
    pub custom_props: Option<Arc<CustomProps>>,
    /// 从 `:root` 传播下来的无损根元素计算字号像素值（供后代 `rem`/`rex`/`rch`/`rcap`/`ric` 使用）。
    pub(crate) root_font_size_px: Option<MathF64>,
    /// 从 `:root` 传播下来的无损根元素计算行高像素值（供后代 `rlh` 使用）。
    pub(crate) root_line_height_px: Option<MathF64>,
    /// 直接父级全部已注册 `@property` 槽位（含 `inherits: false`，供未具名 `@container style(...)` 与显式 `inherit` 直接查询父级）。
    pub(crate) parent_slots: Option<Arc<RegisteredProps>>,
    /// 直接父级是否拥有真实父元素（`:root` 的子节点为 `false`，孙节点及以上为 `true`）。
    pub(crate) parent_has_grandparent: bool,
    /// 直接父级在所属 `ElementTree` 中的节点标识（仅用于连续树身份校验，不参与 [`Inherited`] 结构 `Eq`）。
    pub(crate) resolved_parent_node_id: PropagationCarrier<Option<super::facts::NodeId>>,
    /// 本条连续已解析祖先链在所属 `ElementTree` 中的最高已解析节点标识（不参与 [`Inherited`] 结构 `Eq`）。
    pub(crate) resolved_ancestor_root: PropagationCarrier<Option<super::facts::NodeId>>,
    /// 所属 `ElementTree` 快照的单调唯一实例标识（仅用于连续树身份校验，不参与 [`Inherited`] 结构 `Eq`）。
    pub(crate) resolved_tree_id: PropagationCarrier<Option<u64>>,
    /// 稀疏继承扩展块（容器查询、精确颜色/字体回溯、`attr()` 污点等；常规元素保持 `None`）。
    pub(crate) rare: Option<Arc<super::computed_extras::InheritedRare>>,
    /// 祖先链已覆写的内置主题变量 192-bit 位集（1:1 精确追踪全部 145 个内置主题变量，`Copy + Eq`）。
    pub(crate) overridden_theme_vars: super::theme_palette::ThemeVarMask,
    /// 来源纯主题快表缓存单调标识（仅用于 O(1) 缓存校验，不参与 [`Inherited`] 结构 `Eq`）。
    pub(crate) inherited_theme_id: PropagationCarrier<u64>,
    /// 区分真实父元素投影（`Inherited::from_parent`，`true`）与默认根主题继承基线（`Inherited::root`，`false`）。
    pub(crate) from_parent: bool,
    /// 从祖先链继承下来的已写入继承标准属性掩码（供 S01 渲染桥辨别作者/继承声明与默认初值）。
    pub(crate) written_inherited: WrittenProperties,
}

const _: () = assert!(std::mem::size_of::<Inherited>() <= 416);

impl Default for Inherited {
    fn default() -> Self {
        Self::root(&Environment::default())
    }
}

impl Inherited {
    /// 读取从祖先链继承下来的已写入继承标准属性掩码。
    pub const fn written_inherited(&self) -> WrittenProperties {
        self.written_inherited
    }

    #[inline]
    pub(crate) fn rare(&self) -> Option<&super::computed_extras::InheritedRare> {
        self.rare.as_deref()
    }

    #[inline]
    pub(crate) fn color_css(&self) -> Option<&Arc<str>> {
        self.rare().and_then(|r| r.color_css.as_ref())
    }

    #[inline]
    pub(crate) fn color_system(&self) -> Option<CascadeSystemColor> {
        self.rare().and_then(|r| r.color_system)
    }

    #[inline]
    pub(crate) fn color_exact(&self) -> Option<ExactColor> {
        self.rare().and_then(|r| r.color_exact)
    }

    #[inline]
    pub(crate) fn unforced_color(&self) -> Option<&UnforcedColorSnapshot> {
        self.rare().and_then(|r| r.unforced_color.as_ref())
    }

    #[inline]
    pub(crate) fn font_weight_exact(&self) -> Option<MathF64> {
        self.rare().and_then(|r| r.font_weight_exact)
    }

    #[inline]
    pub(crate) fn line_height_exact(&self) -> Option<LineHeightExact> {
        self.rare().and_then(|r| r.line_height_exact)
    }

    #[inline]
    pub(crate) fn legacy_justify_items(&self) -> Option<LegacyJustifyItems> {
        self.rare().and_then(|r| r.legacy_justify_items)
    }

    #[cfg(feature = "runtime-css")]
    #[inline]
    pub(crate) fn font_size_custom_unscaled(&self) -> Option<&Arc<BTreeMap<CustomPropId, String>>> {
        self.rare()
            .and_then(|r| r.font_size_custom_unscaled.as_ref())
    }

    #[inline]
    pub(crate) fn attr_tainted_custom(
        &self,
    ) -> Option<&Arc<std::collections::BTreeSet<CustomPropId>>> {
        self.rare().and_then(|r| r.attr_tainted_custom.as_ref())
    }

    #[inline]
    pub(crate) fn missing_theme_causes(&self) -> Option<&Arc<BTreeMap<CustomPropId, String>>> {
        self.rare().and_then(|r| r.missing_theme_causes.as_ref())
    }

    #[inline]
    pub(crate) fn inherited_text_overrides(
        &self,
    ) -> Option<&Arc<BTreeMap<StandardProperty, Arc<str>>>> {
        self.rare()
            .and_then(|r| r.inherited_text_overrides.as_ref())
    }

    #[inline]
    pub(crate) fn inherited_system_colors(
        &self,
    ) -> Option<&Arc<BTreeMap<StandardProperty, CascadeSystemColor>>> {
        self.rare().and_then(|r| r.inherited_system_colors.as_ref())
    }

    #[inline]
    pub(crate) fn inherited_current_color_exprs(
        &self,
    ) -> Option<&Arc<BTreeMap<StandardProperty, CurrentColorTemplate>>> {
        self.rare()
            .and_then(|r| r.inherited_current_color_exprs.as_ref())
    }

    #[cfg(feature = "runtime-css")]
    #[inline]
    pub(crate) fn parent_slot_meta(&self) -> Option<&Arc<ParentSlotMeta>> {
        self.rare().and_then(|r| r.parent_slot_meta.as_ref())
    }

    #[cfg(any(not(feature = "runtime-css"), test))]
    #[inline]
    pub(crate) fn static_custom_ast(
        &self,
    ) -> Option<&Arc<BTreeMap<CustomPropId, zenui_css_ir::value::CssValue>>> {
        self.rare().and_then(|r| r.static_custom_ast.0.as_ref())
    }

    #[inline]
    pub(crate) fn has_container_chains(&self) -> bool {
        self.rare().is_some_and(|r| {
            !r.resolved_containers.is_empty()
                || !r.container_fonts.is_empty()
                || !r.ancestor_style_containers.is_empty()
        })
    }

    /// 构造默认根主题基线的继承输入：字号取环境缩放后的根字号、方向取环境方向，
    /// 解析非根独立节点时代表自默认 `@layer theme { :root { … } }` 继承；解析 `:root` 自身时代表无父级。
    pub fn root(env: &Environment) -> Self {
        let text = TextStyle::default();
        let paint = PaintStyle::default();
        let props = NodeProps::default();
        Self {
            color: env.default_root_color.unwrap_or(text.color),
            direction: env.direction,
            font_family: text.font_family,
            font_size: env.scaled_root_font_size(),
            font_weight: text.font_weight,
            font_style: text.font_style,
            font_oblique_angle_cdeg: 0,
            font_stretch: text.font_stretch,
            font_variant_caps: text.font_variant_caps,
            font_variant_numeric: text.font_variant_numeric,
            font_features: text.font_features,
            font_variations: text.font_variations,
            line_height: text.line_height,
            letter_spacing: text.letter_spacing,
            word_spacing: text.word_spacing,
            text_align: text.text_align,
            text_indent: text.text_indent,
            text_indent_flags: text.text_indent_flags,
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
            user_select: props.user_select,
            custom_props: None,
            root_font_size_px: None,
            root_line_height_px: None,
            parent_slots: None,
            parent_has_grandparent: false,
            resolved_parent_node_id: PropagationCarrier(None),
            resolved_ancestor_root: PropagationCarrier(None),
            resolved_tree_id: PropagationCarrier(None),
            rare: None,
            overridden_theme_vars: super::theme_palette::ThemeVarMask::EMPTY,
            inherited_theme_id: PropagationCarrier(0),
            from_parent: false,
            written_inherited: WrittenProperties::EMPTY,
        }
    }

    /// 从父节点的 [`ComputedStyle`] 投影出子节点的继承输入。
    pub fn from_parent(parent: &ComputedStyle) -> Self {
        let p_cssom = parent.cssom();
        let p_prop = parent.prop_state();
        let inherited_registered = p_cssom.and_then(|c| c.inherited_registered.as_ref());
        let custom_props = match (&parent.custom, inherited_registered) {
            (None, None) => None,
            (Some(c), None) if c.values.is_empty() => None,
            (Some(c), None) => Some(Arc::clone(c)),
            (custom, Some(reg)) => {
                let mut merged: BTreeMap<CustomPropId, CustomPropValue> = custom
                    .as_ref()
                    .map(|c| c.values.clone())
                    .unwrap_or_default();
                for (&k, v) in reg.as_ref() {
                    merged.insert(k, v.clone());
                }
                (!merged.is_empty()).then(|| Arc::new(CustomProps { values: merged }))
            }
        };
        let rare = if p_cssom.is_none()
            && p_prop.is_none()
            && parent.props.container_type == ContainerTypeVal::Normal
            && parent.props.container_name.is_none()
        {
            None
        } else {
            super::computed_extras::InheritedRare::from_parent(
                parent,
                p_cssom,
                p_prop,
                custom_props.as_ref(),
            )
        };
        Self {
            color: parent.text.color,
            direction: parent.props.direction,
            font_family: parent.text.font_family,
            font_size: parent.text.font_size,
            font_weight: parent.text.font_weight,
            font_style: parent.text.font_style,
            font_oblique_angle_cdeg: parent.font_oblique_angle_cdeg(),
            font_stretch: parent.text.font_stretch,
            font_variant_caps: parent.text.font_variant_caps,
            font_variant_numeric: parent.text.font_variant_numeric,
            font_features: parent.text.font_features,
            font_variations: parent.text.font_variations,
            line_height: parent.text.line_height,
            letter_spacing: parent.text.letter_spacing,
            word_spacing: parent.text.word_spacing,
            text_align: parent.text.text_align,
            text_indent: parent.text.text_indent,
            text_indent_flags: parent.text.text_indent_flags,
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
            user_select: parent.props.user_select,
            custom_props,
            root_font_size_px: p_prop.and_then(|p| p.root_font_size_px),
            root_line_height_px: p_prop.and_then(|p| p.root_line_height_px),
            parent_slots: parent.slots.clone(),
            parent_has_grandparent: p_prop.is_some_and(|p| p.has_parent),
            resolved_parent_node_id: PropagationCarrier(p_prop.and_then(|p| p.resolved_node_id)),
            resolved_ancestor_root: PropagationCarrier(
                p_prop.and_then(|p| p.resolved_ancestor_root),
            ),
            resolved_tree_id: PropagationCarrier(p_prop.and_then(|p| p.resolved_tree_id)),
            rare,
            overridden_theme_vars: p_prop.map_or(super::theme_palette::ThemeVarMask::EMPTY, |p| {
                p.overridden_theme_vars
            }),
            inherited_theme_id: PropagationCarrier(p_prop.map_or(0, |p| p.theme_cache_id)),
            from_parent: true,
            written_inherited: parent.written_inherited(),
        }
    }

    /// 基于当前帧动画态父级 [`ComputedStyle`] 与差异掩码构造供内联伪元素实时重算的继承块。
    ///
    /// 合并已动画的继承属性至 `written_inherited`，并清掉与动画属性冲突的静态目标态高精度
    /// CSSOM 缓存，确保 `::placeholder` / `::selection` 读取到实时插值结果而非目标态残留。
    #[must_use]
    pub fn from_animated_parent(parent: &ComputedStyle, diff_written: WrittenProperties) -> Self {
        let mut inherited = Self::from_parent(parent);
        inherited.written_inherited = inherited
            .written_inherited
            .union(diff_written.inherited_only());
        if let Some(rare_arc) = inherited.rare.as_mut() {
            let needs_mut = (diff_written.contains(StandardProperty::Color)
                && (rare_arc.color_exact.is_some()
                    || rare_arc.color_css.is_some()
                    || rare_arc.color_system.is_some()
                    || rare_arc.unforced_color.is_some()))
                || (diff_written.contains(StandardProperty::FontWeight)
                    && rare_arc.font_weight_exact.is_some())
                || (diff_written.contains(StandardProperty::LineHeight)
                    && rare_arc.line_height_exact.is_some())
                || rare_arc
                    .inherited_text_overrides
                    .as_ref()
                    .is_some_and(|m| m.keys().any(|&p| diff_written.contains(p)))
                || rare_arc
                    .inherited_system_colors
                    .as_ref()
                    .is_some_and(|m| m.keys().any(|&p| diff_written.contains(p)));
            if needs_mut {
                let rare = Arc::make_mut(rare_arc);
                if diff_written.contains(StandardProperty::Color) {
                    rare.color_exact = None;
                    rare.color_css = None;
                    rare.color_system = None;
                    rare.unforced_color = None;
                }
                if diff_written.contains(StandardProperty::FontWeight) {
                    rare.font_weight_exact = None;
                }
                if diff_written.contains(StandardProperty::LineHeight) {
                    rare.line_height_exact = None;
                }
                if let Some(map) = rare.inherited_text_overrides.as_ref()
                    && map.keys().any(|&p| diff_written.contains(p))
                {
                    let kept: BTreeMap<StandardProperty, Arc<str>> = map
                        .iter()
                        .filter(|&(&p, _)| !diff_written.contains(p))
                        .map(|(&p, v)| (p, Arc::clone(v)))
                        .collect();
                    rare.inherited_text_overrides = (!kept.is_empty()).then(|| Arc::new(kept));
                }
                if let Some(map) = rare.inherited_system_colors.as_ref()
                    && map.keys().any(|&p| diff_written.contains(p))
                {
                    let kept: BTreeMap<StandardProperty, CascadeSystemColor> = map
                        .iter()
                        .filter(|&(&p, _)| !diff_written.contains(p))
                        .map(|(&p, &v)| (p, v))
                        .collect();
                    rare.inherited_system_colors = (!kept.is_empty()).then(|| Arc::new(kept));
                }
                if rare.is_empty() {
                    inherited.rare = None;
                }
            }
        }
        inherited
    }
}
