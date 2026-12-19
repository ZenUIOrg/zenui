//! 计算样式（[`ComputedStyle`]）与继承输入（[`Inherited`]）。
//!
//! 全部数值均采用定点整数或 RGBA8 字节存储，满足确定性 `PartialEq + Eq` 契约，
//! 不包含浮点字段。[`Inherited`] 严格限定于遵循 CSS 继承语义的属性与可继承自定义
//! 属性，确保后续按节点剪枝继承失效时不会出现误标脏。

use std::collections::BTreeMap;
use std::sync::Arc;

use super::color_spaces::ExactColor;
pub(crate) use super::computed_ancestors::{
    AncestorChain, ContainerFontMetrics, ContainerStyleSnapshot, PropagationCarrier,
    ResolvedContainerEntry,
};
pub use super::computed_bg::{
    BackgroundImageLayer, BackgroundLayers, BackgroundRepeatAxis, BackgroundRepeatLayer,
    BackgroundSizeLayer, GradientColorInterpolation, GradientColorSpace, GradientHueDirection,
    GradientStopColor, GradientStopItem, GradientStopPos, LinearGradientDirection, RadialExtent,
    RadialShape, RadialSize,
};
pub use super::computed_enums::*;
pub(crate) use super::computed_extras::{CssomExtras, ParentSlotMeta, PropagationState};
pub use super::computed_typed::{
    BuiltinAnimationVal, ContentVal, GridLineNameList, GridLineNames, GridLinePlacement,
    GridRepeatCount, GridTemplateAreaRect, GridTemplateAreasVal, GridTrackBreadth, GridTrackEntry,
    GridTrackSize, ObjectPositionVal, Transform2dOp, TransformBoxVal, TransitionEasing,
    TransitionPropertyMask, WebkitBoxOrientVal,
};
use super::facts::Environment;
use super::property::{CustomPropId, StandardProperty};
use super::resolve_current_color::{CompiledCurrentColorExpr, CurrentColorTemplate};
use super::types::{
    BorderRadii, BoxEdges, CascadeDirection, ColorRgba, FixedDeg, FixedFactor, FixedMs,
    FixedPercent, FixedPx, FontFamilyId, ForcedColorAdjust, GapVal, LengthPercentage,
    LengthPercentageOrAuto, MathF64, SizeValue, TextDecorationThicknessVal,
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

/// 变换、滤镜、混合、裁剪与过渡/动画稀疏效果块。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Effects {
    /// `transform`
    pub transform: Option<Arc<str>>,
    /// 2D `transform` 的类型化操作列表（保持声明顺序，供渲染器直接求值）。
    pub transform_ops: Option<Arc<[Transform2dOp]>>,
    /// `transform-origin`
    pub transform_origin: Option<(LengthPercentage, LengthPercentage)>,
    /// `transform-box`（CSS 初始值 `view-box`）
    pub transform_box: TransformBoxVal,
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
    /// S01 绘制过渡目标位掩码（默认 [`TransitionPropertyMask::ALL`]）。
    pub transition_property_mask: TransitionPropertyMask,
    /// `transition-duration`
    pub transition_duration: FixedMs,
    /// `transition-timing-function`
    pub transition_timing_function: Option<Arc<str>>,
    /// 类型化三次贝塞尔缓动控制点（`None` 表示默认 `ease`）。
    pub transition_easing: Option<TransitionEasing>,
    /// `transition-delay`
    pub transition_delay: FixedMs,
    /// `animation-name`
    pub animation_name: Option<Arc<str>>,
    /// S01 内置循环动画类型（`None` / `Spin` / `Pulse`）。
    pub builtin_animation: BuiltinAnimationVal,
    /// `animation-duration`
    pub animation_duration: FixedMs,
    /// `animation-timing-function`
    pub animation_timing_function: Option<Arc<str>>,
    /// 类型化动画缓动控制点（`None` 表示默认 `ease`）。
    pub animation_easing: Option<TransitionEasing>,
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
    /// `container-name`
    pub container_name: Option<Arc<str>>,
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
            content_val: ContentVal::Normal,
            forced_color_adjust: ForcedColorAdjust::Auto,
            color_scheme: None,
            image_rendering: ImageRenderingVal::Auto,
            scrollbar_color: None,
            scrollbar_width: ScrollbarWidthVal::Auto,
            container_type: ContainerTypeVal::Normal,
            container_name: None,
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

/// `justify-items: legacy <left|center|right>` 的内部可继承对齐状态（不破坏公开 [`AlignVal`] 枚举）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum LegacyJustifyItems {
    Left,
    Center,
    Right,
}

impl LegacyJustifyItems {
    pub(crate) const fn to_align_val(self) -> AlignVal {
        match self {
            Self::Left => AlignVal::Left,
            Self::Center => AlignVal::Center,
            Self::Right => AlignVal::Right,
        }
    }

    pub(crate) const fn as_css_str(self) -> &'static str {
        match self {
            Self::Left => "legacy left",
            Self::Center => "legacy center",
            Self::Right => "legacy right",
        }
    }
}

/// 6 个初始计算值为 `currentColor` 的非继承颜色属性位掩码（零堆分配）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct InitialCurrentColorMask(u8);

impl Default for InitialCurrentColorMask {
    fn default() -> Self {
        Self(0b0011_1111)
    }
}

impl InitialCurrentColorMask {
    const fn bit(prop: StandardProperty) -> Option<u8> {
        match prop {
            StandardProperty::BorderTopColor => Some(1 << 0),
            StandardProperty::BorderRightColor => Some(1 << 1),
            StandardProperty::BorderBottomColor => Some(1 << 2),
            StandardProperty::BorderLeftColor => Some(1 << 3),
            StandardProperty::OutlineColor => Some(1 << 4),
            StandardProperty::TextDecorationColor => Some(1 << 5),
            _ => None,
        }
    }

    pub(crate) const fn contains(self, prop: StandardProperty) -> bool {
        match Self::bit(prop) {
            Some(b) => (self.0 & b) != 0,
            None => false,
        }
    }

    pub(crate) fn insert(&mut self, prop: StandardProperty) {
        if let Some(b) = Self::bit(prop) {
            self.0 |= b;
        }
    }

    pub(crate) fn remove(&mut self, prop: StandardProperty) {
        if let Some(b) = Self::bit(prop) {
            self.0 &= !b;
        }
    }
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
        if expr.as_str() == "currentcolor" && InitialCurrentColorMask::bit(prop).is_some() {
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

    pub(crate) fn clear_current_color_expr(&mut self, prop: StandardProperty) {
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
    /// `user-select`
    pub user_select: UserSelectVal,
    /// 沿树继承的自定义属性（未注册 `--*` 与 `inherits: true` 的 `@property`）。
    pub custom_props: Option<Arc<CustomProps>>,
    /// 父级非 sRGB `color` 的规范 CSS 文本（用于子元素全精度继承 `currentColor`）。
    pub(crate) color_css: Option<Arc<str>>,
    /// 父级 `color` 若为系统色，沿继承链保留系统色语义。
    pub(crate) color_system: Option<CascadeSystemColor>,
    /// 父级 `color` 的无损全精度快照（供 `currentColor` 与相对色无损继承）。
    pub(crate) color_exact: Option<ExactColor>,
    /// 沿树继承且在 `text_scale != 1.0` 下需供 `font-size` 消费的预去缩放自定义属性映射。
    pub(crate) font_size_custom_unscaled: Option<Arc<BTreeMap<CustomPropId, String>>>,
    /// 从 `:root` 传播下来的无损根元素计算字号像素值（供后代 `rem`/`rex`/`rch`/`rcap`/`ric` 使用）。
    pub(crate) root_font_size_px: Option<MathF64>,
    /// 从 `:root` 传播下来的无损根元素计算行高像素值（供后代 `rlh` 使用）。
    pub(crate) root_line_height_px: Option<MathF64>,
    /// 父级在 `forced-colors: active` 下被覆盖前的未强制计算 `color`（供 `forced-color-adjust: none` 继承）。
    pub(crate) unforced_color: Option<UnforcedColorSnapshot>,
    /// 父级非整数 `font-weight` 精确值（沿继承链传播供 `bolder`/`lighter` 边界判定）。
    pub(crate) font_weight_exact: Option<MathF64>,
    /// 父级超出定点范围的 `line-height` 精确值（沿继承链同步传播）。
    pub(crate) line_height_exact: Option<LineHeightExact>,
    /// 父级继承属性对应的稀疏规范文本覆盖（仅含 `StandardProperty::is_inherited()` 属性）。
    pub(crate) inherited_text_overrides: Option<Arc<BTreeMap<StandardProperty, Arc<str>>>>,
    /// 父级可继承非 `color` 颜色属性（`fill`/`stroke`/`caret-color`/`accent-color`）保留的系统色身份。
    pub(crate) inherited_system_colors: Option<Arc<BTreeMap<StandardProperty, CascadeSystemColor>>>,
    /// 父级可继承属性保留的符号 `currentColor` 表达式模板（仅含 `StandardProperty::is_inherited()` 属性）。
    pub(crate) inherited_current_color_exprs:
        Option<Arc<BTreeMap<StandardProperty, CurrentColorTemplate>>>,
    /// 祖先容器（含自身为容器的父级）的字体度量链（从最近祖先向外迭代，供 `@container` 内 `em`/`lh` 求值）。
    pub(crate) container_fonts: AncestorChain<ContainerFontMetrics>,
    /// 直接父级作为尺寸容器或隐式样式容器时的实际无损 `(font_size, line_height_px)` 覆盖
    /// （仅当 `NodeFacts` 显式覆盖或并存隔离导致父级实际渲染度量不同于继承度量时为 `Some`）。
    pub(crate) direct_parent_container_metrics: Option<(FixedPx, MathF64)>,
    /// 直接父级全部已注册 `@property` 槽位（含 `inherits: false`，供未具名 `@container style(...)` 与显式 `inherit` 直接查询父级）。
    pub(crate) parent_slots: Option<Arc<RegisteredProps>>,
    /// 直接父级已注册 `@property` 槽位的伴随元信息（预去缩放字号、`attr()` 污点、缺失主题根因；无条目时为 `None`）。
    pub(crate) parent_slot_meta: Option<Arc<ParentSlotMeta>>,
    /// 直接父级的自定义属性父值（即祖父级，供 `@container style(--x: inherit)` 查询直接父级）。
    pub(crate) parent_parent_custom_props: Option<Arc<CustomProps>>,
    /// 直接父级的已注册槽位父值（即祖父级，供非继承属性 `style(--x: inherit)`）。
    pub(crate) parent_parent_slots: Option<Arc<RegisteredProps>>,
    /// 直接父级是否拥有真实父元素（`:root` 的子节点为 `false`，孙节点及以上为 `true`）。
    pub(crate) parent_has_grandparent: bool,
    /// 祖先容器（含 `container-type: normal` 的具名容器）样式查询快照链（从最近祖先向外迭代）。
    pub(crate) ancestor_style_containers: AncestorChain<ContainerStyleSnapshot>,
    /// 沿继承链传播的已解析容器祖先链（从最近祖先向外迭代，统一尺寸/具名容器查询与 CSS 显式重置优先级）。
    pub(crate) resolved_containers: AncestorChain<ResolvedContainerEntry>,
    /// 直接父级自身是否为 `resolved_containers` 栈顶条目（供判定 `matched_is_parent`）。
    pub(crate) parent_is_resolved_container: bool,
    /// 直接父级在所属 `ElementTree` 中的节点标识（仅用于连续树身份校验，不参与 [`Inherited`] 结构 `Eq`）。
    pub(crate) resolved_parent_node_id: PropagationCarrier<Option<super::facts::NodeId>>,
    /// 本条连续已解析祖先链在所属 `ElementTree` 中的最高已解析节点标识（不参与 [`Inherited`] 结构 `Eq`）。
    pub(crate) resolved_ancestor_root: PropagationCarrier<Option<super::facts::NodeId>>,
    /// 所属 `ElementTree` 快照的单调唯一实例标识（仅用于连续树身份校验，不参与 [`Inherited`] 结构 `Eq`）。
    pub(crate) resolved_tree_id: PropagationCarrier<Option<u64>>,
    /// 直接父级自身的外层内联尺寸容器基数（供独立节点未具名 `@container style(...)` 求值 `cq*`）。
    pub(crate) parent_outer_cq_w: Option<FixedPx>,
    /// 直接父级自身的外层块轴尺寸容器基数。
    pub(crate) parent_outer_cq_h: Option<FixedPx>,
    /// 最近祖先内联尺寸容器宽度（供独立 `Inherited::from_parent` 链路计算 `cqw`/`cqi`）。
    pub(crate) nearest_inline_cq_w: Option<FixedPx>,
    /// 最近祖先块轴尺寸容器高度（供独立 `Inherited::from_parent` 链路计算 `cqh`/`cqb`）。
    pub(crate) nearest_block_cq_h: Option<FixedPx>,
    /// 直接父级属性快照（`Arc::clone` 零拷贝，供未具名 `@container style(... attr(...))` 读取容器属性）。
    pub(crate) parent_attrs: Option<Arc<BTreeMap<String, String>>>,
    /// 沿树继承且携带 `attr()` 污点的自定义属性集合（仅含未注册 `--*` 与 `inherits: true` 的 `@property`）。
    pub(crate) attr_tainted_custom: Option<Arc<std::collections::BTreeSet<CustomPropId>>>,
    /// 沿树继承的缺失主题令牌根因映射（仅含未注册 `--*` 与 `inherits: true` 的 `@property`）。
    pub(crate) missing_theme_causes: Option<Arc<BTreeMap<CustomPropId, String>>>,
    /// 父级 `justify-items` 若为 `legacy <left|center|right>`，沿继承链传播给后代的 `legacy` / 初始值。
    pub(crate) legacy_justify_items: Option<LegacyJustifyItems>,
    /// 区分真实父元素投影（`Inherited::from_parent`，`true`）与默认根主题继承基线（`Inherited::root`，`false`）。
    pub(crate) from_parent: bool,
    /// 从祖先链继承下来的已写入继承标准属性掩码（供 S01 渲染桥辨别作者/继承声明与默认初值）。
    pub(crate) written_inherited: WrittenProperties,
}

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
            user_select: props.user_select,
            custom_props: None,
            color_css: None,
            color_system: None,
            color_exact: None,
            font_size_custom_unscaled: None,
            root_font_size_px: None,
            root_line_height_px: None,
            unforced_color: None,
            font_weight_exact: None,
            line_height_exact: None,
            inherited_text_overrides: None,
            inherited_system_colors: None,
            inherited_current_color_exprs: None,
            container_fonts: AncestorChain::default(),
            direct_parent_container_metrics: None,
            parent_slots: None,
            parent_slot_meta: None,
            parent_parent_custom_props: None,
            parent_parent_slots: None,
            parent_has_grandparent: false,
            ancestor_style_containers: AncestorChain::default(),
            resolved_containers: AncestorChain::default(),
            parent_is_resolved_container: false,
            resolved_parent_node_id: PropagationCarrier(None),
            resolved_ancestor_root: PropagationCarrier(None),
            resolved_tree_id: PropagationCarrier(None),
            parent_outer_cq_w: None,
            parent_outer_cq_h: None,
            nearest_inline_cq_w: None,
            nearest_block_cq_h: None,
            parent_attrs: None,
            attr_tainted_custom: None,
            missing_theme_causes: None,
            legacy_justify_items: None,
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
        let font_size_custom_unscaled = p_cssom
            .and_then(|c| c.font_size_custom_unscaled.as_ref())
            .and_then(|map| {
                let cp = custom_props.as_ref()?;
                if map.keys().all(|id| cp.values.contains_key(id)) {
                    return (!map.is_empty()).then(|| Arc::clone(map));
                }
                let kept: BTreeMap<CustomPropId, String> = map
                    .iter()
                    .filter(|(id, _)| cp.values.contains_key(id))
                    .map(|(&id, v)| (id, v.clone()))
                    .collect();
                (!kept.is_empty()).then(|| Arc::new(kept))
            });
        let inherited_text_overrides = p_cssom
            .and_then(|c| c.computed_text_overrides.as_ref())
            .and_then(|map| {
                if map.keys().all(|prop| prop.is_inherited()) {
                    return (!map.is_empty()).then(|| Arc::clone(map));
                }
                let kept: BTreeMap<StandardProperty, Arc<str>> = map
                    .iter()
                    .filter(|(prop, _)| prop.is_inherited())
                    .map(|(&prop, v)| (prop, Arc::clone(v)))
                    .collect();
                (!kept.is_empty()).then(|| Arc::new(kept))
            });
        let inherited_system_colors = p_cssom
            .and_then(|c| c.system_color_props.as_ref())
            .and_then(|map| {
                if map.keys().all(|prop| prop.is_inherited()) {
                    return (!map.is_empty()).then(|| Arc::clone(map));
                }
                let kept: BTreeMap<StandardProperty, CascadeSystemColor> = map
                    .iter()
                    .filter(|(prop, _)| prop.is_inherited())
                    .map(|(&prop, &v)| (prop, v))
                    .collect();
                (!kept.is_empty()).then(|| Arc::new(kept))
            });
        let inherited_current_color_exprs = p_cssom
            .and_then(|c| c.current_color_exprs.as_ref())
            .and_then(|map| {
                if map.keys().all(|prop| prop.is_inherited()) {
                    return (!map.is_empty()).then(|| Arc::clone(map));
                }
                let kept: BTreeMap<StandardProperty, CurrentColorTemplate> = map
                    .iter()
                    .filter(|(prop, _)| prop.is_inherited())
                    .map(|(&prop, v)| (prop, v.clone()))
                    .collect();
                (!kept.is_empty()).then(|| Arc::new(kept))
            });
        let container_type_explicit = p_prop.is_some_and(|p| p.container_type_explicit);
        let container_name_explicit = p_prop.is_some_and(|p| p.container_name_explicit);
        let facts_container_type =
            p_prop.map_or(ContainerTypeVal::Normal, |p| p.facts_container_type);
        let facts_container_names = p_prop.and_then(|p| p.facts_container_names.as_ref());
        let outer_cq_w = p_prop.and_then(|p| p.outer_cq_w);
        let outer_cq_h = p_prop.and_then(|p| p.outer_cq_h);
        let facts_container_size = p_prop.and_then(|p| p.facts_container_size);
        let facts_container_font = p_prop.and_then(|p| p.facts_container_font);
        let eff_container_type =
            if container_type_explicit || parent.props.container_type != ContainerTypeVal::Normal {
                parent.props.container_type
            } else {
                facts_container_type
            };
        let eff_container_names = if container_name_explicit {
            parent.props.container_name.clone()
        } else {
            parent
                .props
                .container_name
                .clone()
                .or_else(|| facts_container_names.cloned())
        };
        let line_height_exact = p_cssom.and_then(|c| c.line_height_exact);
        let parent_lh_px = parent.resolved_line_height_px();
        let facts_font_metrics = facts_container_font.map(|(fs, lh_opt)| {
            let lh_px = lh_opt.map_or(fs.to_f64_px() * 1.2, FixedPx::to_f64_px);
            (fs, MathF64::from_f64(lh_px))
        });
        let primary_font_metrics = p_prop.and_then(|p| p.primary_font_metrics);
        let (entry_font_size, entry_line_height_px) = facts_font_metrics
            .or(primary_font_metrics)
            .unwrap_or((parent.text.font_size, MathF64::from_f64(parent_lh_px)));
        let base_container_fonts = p_prop
            .map(|p| p.ancestor_container_fonts.clone())
            .unwrap_or_default();
        let container_fonts = if eff_container_type != ContainerTypeVal::Normal {
            base_container_fonts.push(ContainerFontMetrics {
                container_type: eff_container_type,
                names: eff_container_names.clone(),
                font_size: entry_font_size,
                line_height_px: entry_line_height_px,
            })
        } else {
            base_container_fonts
        };
        let parent_is_resolved_container =
            eff_container_type != ContainerTypeVal::Normal || eff_container_names.is_some();
        let is_current_profile = p_prop.is_some_and(|p| p.is_current_profile);
        let direct_parent_container_metrics = if !is_current_profile || parent_is_resolved_container
        {
            facts_font_metrics.or(primary_font_metrics)
        } else {
            None
        };
        let base_resolved_containers = p_prop
            .map(|p| p.ancestor_resolved_containers.clone())
            .unwrap_or_default();
        let resolved_containers = if parent_is_resolved_container {
            base_resolved_containers.push(ResolvedContainerEntry {
                container_type: eff_container_type,
                names: eff_container_names.clone(),
                size: facts_container_size,
                font_size: entry_font_size,
                line_height_px: entry_line_height_px,
                outer_cq_w,
                outer_cq_h,
            })
        } else {
            base_resolved_containers
        };
        let base_style_containers = p_prop
            .map(|p| p.ancestor_style_containers.clone())
            .unwrap_or_default();
        let ancestor_style_containers = if parent_is_resolved_container && !is_current_profile {
            base_style_containers.push(ContainerStyleSnapshot {
                container_type: eff_container_type,
                names: eff_container_names,
                custom_props: custom_props.clone(),
                slots: parent.slots.clone(),
                parent_custom_props: p_prop.and_then(|p| p.parent_custom_props_snapshot.clone()),
                parent_slots: p_prop.and_then(|p| p.parent_slots_snapshot.clone()),
                has_parent: p_prop.is_some_and(|p| p.has_parent),
                font_size: entry_font_size,
                line_height_px: entry_line_height_px,
                color: parent.text.color,
                color_css: p_cssom.and_then(|c| c.color_css.clone()),
                color_system: p_cssom.and_then(|c| c.color_system),
                color_exact: p_cssom.and_then(|c| c.color_exact),
                color_scheme: parent.props.color_scheme.clone(),
                outer_cq_w,
                outer_cq_h,
                attrs: p_prop.and_then(|p| p.container_attrs.clone()),
            })
        } else {
            base_style_containers
        };
        let nearest_inline_cq_w = if matches!(
            eff_container_type,
            ContainerTypeVal::InlineSize | ContainerTypeVal::Size
        ) {
            facts_container_size.map(|(w, _)| w)
        } else {
            outer_cq_w
        };
        let nearest_block_cq_h = if eff_container_type == ContainerTypeVal::Size {
            facts_container_size.map(|(_, h)| h)
        } else {
            outer_cq_h
        };
        let attr_tainted_custom = p_cssom
            .and_then(|c| c.attr_tainted_custom.as_ref())
            .and_then(|set| {
                let cp = custom_props.as_ref()?;
                if set.iter().all(|id| cp.values.contains_key(id)) {
                    return (!set.is_empty()).then(|| Arc::clone(set));
                }
                let kept: std::collections::BTreeSet<CustomPropId> = set
                    .iter()
                    .copied()
                    .filter(|id| cp.values.contains_key(id))
                    .collect();
                (!kept.is_empty()).then(|| Arc::new(kept))
            });
        let missing_theme_causes = p_cssom
            .and_then(|c| c.missing_theme_causes.as_ref())
            .and_then(|map| {
                let cp = custom_props.as_ref()?;
                if map.keys().all(|id| cp.values.contains_key(id)) {
                    return (!map.is_empty()).then(|| Arc::clone(map));
                }
                let kept: BTreeMap<CustomPropId, String> = map
                    .iter()
                    .filter(|(id, _)| cp.values.contains_key(id))
                    .map(|(&id, cause)| (id, cause.clone()))
                    .collect();
                (!kept.is_empty()).then(|| Arc::new(kept))
            });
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
            user_select: parent.props.user_select,
            custom_props,
            color_css: p_cssom.and_then(|c| c.color_css.clone()),
            color_system: p_cssom.and_then(|c| c.color_system),
            color_exact: p_cssom.and_then(|c| c.color_exact),
            font_size_custom_unscaled,
            root_font_size_px: p_prop.and_then(|p| p.root_font_size_px),
            root_line_height_px: p_prop.and_then(|p| p.root_line_height_px),
            unforced_color: p_cssom.and_then(|c| c.unforced_color.clone()),
            font_weight_exact: p_cssom.and_then(|c| c.font_weight_exact),
            line_height_exact,
            inherited_text_overrides,
            inherited_system_colors,
            inherited_current_color_exprs,
            container_fonts,
            direct_parent_container_metrics,
            parent_slots: parent.slots.clone(),
            parent_slot_meta: parent
                .slots
                .as_deref()
                .and_then(|s| p_cssom.and_then(|c| ParentSlotMeta::from_parent(s, c))),
            parent_parent_custom_props: p_prop.and_then(|p| p.parent_custom_props_snapshot.clone()),
            parent_parent_slots: p_prop.and_then(|p| p.parent_slots_snapshot.clone()),
            parent_has_grandparent: p_prop.is_some_and(|p| p.has_parent),
            ancestor_style_containers,
            resolved_containers,
            parent_is_resolved_container,
            resolved_parent_node_id: PropagationCarrier(p_prop.and_then(|p| p.resolved_node_id)),
            resolved_ancestor_root: PropagationCarrier(
                p_prop.and_then(|p| p.resolved_ancestor_root),
            ),
            resolved_tree_id: PropagationCarrier(p_prop.and_then(|p| p.resolved_tree_id)),
            parent_outer_cq_w: outer_cq_w,
            parent_outer_cq_h: outer_cq_h,
            nearest_inline_cq_w,
            nearest_block_cq_h,
            parent_attrs: p_prop.and_then(|p| p.container_attrs.clone()),
            attr_tainted_custom,
            missing_theme_causes,
            legacy_justify_items: p_cssom.and_then(|c| c.legacy_justify_items),
            from_parent: true,
            written_inherited: parent.written_inherited(),
        }
    }
}
