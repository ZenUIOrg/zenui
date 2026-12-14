//! 计算样式（[`ComputedStyle`]）与继承输入（[`Inherited`]）。
//!
//! 全部数值均采用定点整数或 RGBA8 字节存储，满足确定性 `PartialEq + Eq` 契约，
//! 不包含浮点字段。[`Inherited`] 严格限定于遵循 CSS 继承语义的属性与可继承自定义
//! 属性，确保后续按节点剪枝继承失效时不会出现误标脏。

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use super::color_spaces::ExactColor;
pub use super::computed_enums::*;
use super::facts::Environment;
use super::property::{CustomPropId, StandardProperty};
use super::types::{
    BorderRadii, BoxEdges, CascadeDirection, ColorRgba, FixedDeg, FixedFactor, FixedMs,
    FixedPercent, FixedPx, FontFamilyId, ForcedColorAdjust, GapVal, LengthPercentage,
    LengthPercentageOrAuto, MathF64, SizeValue,
};
use super::value::CascadeSystemColor;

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
    /// 四角圆角半径（水平轴；等圆角时垂直轴与之相同）。
    pub border_radius: BorderRadii,
    /// 四角垂直圆角半径（仅存在椭圆角 `x / y` 或 `x y` 且任一角 `y != x` 时分配）。
    pub(crate) border_radius_y: Option<BorderRadii>,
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
    /// `grid-template-areas`
    pub template_areas: Option<Arc<str>>,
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
    /// 供显式 `inherit` 与 `@property` 传播的可继承已注册属性缓存。
    pub(crate) inherited_registered: Option<Arc<BTreeMap<CustomPropId, CustomPropValue>>>,
    /// 非 sRGB `color`（如 `oklch(...)` / `oklab(...)`）的规范 CSS 文本，确保子元素继承
    /// `currentColor` 时保持 CSS Color 4 全精度（纯字符串，满足 `Eq` 且无浮点漂移）。
    pub(crate) color_css: Option<Arc<str>>,
    /// 若 `color` 为 CSS Color 4 系统色，则保留系统色语义以在 `forced-colors` 下正确继承与配对。
    pub(crate) color_system: Option<CascadeSystemColor>,
    /// `color` 的无损全精度快照（供 `currentColor` 与相对色继承，避免经显示字符串回解析失真）。
    pub(crate) color_exact: Option<ExactColor>,
    /// 当 `text_scale != 1.0` 时，为需要避免与 `font-size` 绝对单位二次缩放的自定义属性保存
    /// 预除回 `text_scale` 的精确字体轨道串，确保混合 `calc(1rem + 1px)` 及多跳链代数无损。
    pub(crate) font_size_custom_unscaled: Option<Arc<BTreeMap<CustomPropId, String>>>,
    /// `:root` 元素计算得出的无损字号像素值（仅沿继承链传播供后代 `rem`/`rex`/`rch`/`rcap`/`ric` 使用，不参与本元素 `Eq`）。
    pub(crate) root_font_size_px: PropagationCarrier<Option<MathF64>>,
    /// `:root` 元素计算得出的无损行高像素值（仅沿继承链传播供后代 `rlh` 使用，不参与本元素 `Eq`）。
    pub(crate) root_line_height_px: PropagationCarrier<Option<MathF64>>,
    /// `forced-colors: active` 且 `forced-color-adjust: auto` 覆盖作者 `color` 前的未强制计算色
    ///（供 `forced-color-adjust: none` 子元素按 CSS Color Adjust 1 继承未强制计算色，区别于 `preserve-parent-color`）。
    pub(crate) unforced_color: Option<UnforcedColorSnapshot>,
    /// 非整数 `font-weight`（如 `402.5`、`1.25`）的无损精确值，供 `bolder`/`lighter` 阈值判定与 CSS 格式化保真。
    pub(crate) font_weight_exact: Option<MathF64>,
    /// 超出定点范围的无单位/百分比 `line-height` 精确保真值（用于 `1lh`/`1rlh`、子元素继承与规范像素格式化）。
    pub(crate) line_height_exact: Option<LineHeightExact>,
    /// 仅在强类型字段无法无损重建规范 CSS 串时按需记录的稀疏覆盖表（涵盖 35 个无独立槽位长手、
    /// 3D 变换、`cursor` 图像前缀、斜体角度、多图层时长、宽色域长手与折叠关键字），确保 `inherit` 与
    /// `ResolveTrace::computed_value` 零信息丢失且常规路径零分配。
    pub(crate) computed_text_overrides: Option<Arc<BTreeMap<StandardProperty, Arc<str>>>>,
    /// 非 `color` 颜色属性保留的 CSS Color 4 系统色身份（稀疏表，仅出现系统色时分配，
    /// 供 `forced-colors: active` 继承与显式 `inherit` 保持系统色语义）。
    pub(crate) system_color_props: Option<Arc<BTreeMap<StandardProperty, CascadeSystemColor>>>,
    /// 6 个初始计算值为 `currentColor` 的非继承颜色属性位掩码（零堆分配）。
    pub(crate) initial_current_color_mask: InitialCurrentColorMask,
    /// 非 `color` 颜色属性保留的符号 `currentColor` 表达式模板（稀疏表，仅出现 `currentColor`
    /// 依赖时分配，确保自动继承与显式 `inherit` 按子元素自身 `color` 重新求值）。
    pub(crate) current_color_exprs: Option<Arc<BTreeMap<StandardProperty, Arc<str>>>>,
    /// 祖先容器的字体度量链（$O(1)$ 持久化共享，仅供 `Inherited::from_parent` 传播，不参与本元素 `Eq`）。
    pub(crate) ancestor_container_fonts: PropagationCarrier<AncestorChain<ContainerFontMetrics>>,
    /// 祖先容器样式查询快照链（$O(1)$ 持久化共享，仅供 `Inherited::from_parent` 传播，不参与本元素 `Eq`）。
    pub(crate) ancestor_style_containers: PropagationCarrier<AncestorChain<ContainerStyleSnapshot>>,
    /// 当前节点父级的继承自定义属性快照（仅供 `Inherited::from_parent` 传播，不参与本元素 `Eq`）。
    pub(crate) parent_custom_props_snapshot: PropagationCarrier<Option<Arc<CustomProps>>>,
    /// 当前节点父级的已注册 `@property` 槽位快照（仅供 `Inherited::from_parent` 传播，不参与本元素 `Eq`）。
    pub(crate) parent_slots_snapshot: PropagationCarrier<Option<Arc<RegisteredProps>>>,
    /// 当前节点是否拥有真实父元素（`:root` 为 `false`，仅供 `Inherited::from_parent` 传播，不参与本元素 `Eq`）。
    pub(crate) has_parent: PropagationCarrier<bool>,
    /// `NodeFacts` 显式提供的容器类型回退（仅供 `Inherited::from_parent` 传播，不参与本元素 `Eq`）。
    pub(crate) facts_container_type: PropagationCarrier<ContainerTypeVal>,
    /// `NodeFacts` 显式提供的容器名回退（仅供 `Inherited::from_parent` 传播，不参与本元素 `Eq`）。
    pub(crate) facts_container_names: PropagationCarrier<Option<Arc<str>>>,
    /// 本元素自身的外层尺寸容器基数（仅供 `Inherited::from_parent` 传播，不参与本元素 `Eq`）。
    pub(crate) outer_cq_w: PropagationCarrier<Option<FixedPx>>,
    /// 本元素自身的外层块轴尺寸容器基数（仅供 `Inherited::from_parent` 传播，不参与本元素 `Eq`）。
    pub(crate) outer_cq_h: PropagationCarrier<Option<FixedPx>>,
    /// `NodeFacts` 提供的本元素容器实测尺寸（仅供 `Inherited::from_parent` 传播，不参与本元素 `Eq`）。
    pub(crate) facts_container_size: PropagationCarrier<Option<(FixedPx, FixedPx)>>,
    /// 本元素属性快照（稀疏分配：仅属性表或 `id`/`classes` 非空时写入，仅供 `Inherited::from_parent` 传播，不参与本元素 `Eq`）。
    pub(crate) container_attrs: PropagationCarrier<Option<Arc<BTreeMap<String, String>>>>,
    /// 携带 `attr()` 污点的自定义属性集合（稀疏表，用于向下游 `<url>` 消费方传播 W3C CSS Values 5 安全污点）。
    pub(crate) attr_tainted_custom: Option<Arc<std::collections::BTreeSet<CustomPropId>>>,
    /// `justify-items: legacy <left|center|right>` 的可继承传统对齐状态（供后代 `legacy` / 初始值解析）。
    pub(crate) legacy_justify_items: Option<LegacyJustifyItems>,
    /// `animation-duration` 是否被显式声明或继承（用于区分未声明初始 `auto` 与显式 `0s`）。
    pub(crate) animation_duration_explicit: bool,
    /// `animation-duration` 中尚未随 `animation-timeline` 折叠的含 `auto` 原值串（供跨属性阶段与子元素 `inherit` 复用）。
    pub(crate) animation_duration_unresolved: Option<Arc<str>>,
    /// 当任一被 `border-style: none|hidden` 归零的边声明了非 `medium`(3px) 宽度时保存归零前原始四边宽度
    ///（供子元素 `border-*-width: inherit` 在 Chrome 158 语义下还原父级未归零宽度，常态保持 `None`）。
    pub(crate) border_width_unzeroed: Option<BoxEdges<FixedPx>>,
    /// 多图层 `background-*`/`mask-*` 仅当最小周期 `p` 不整除图层数 `N` 时保存截断后的周期种子，
    /// 保证子元素 `inherit` 精确还原未展开周期且常态（`N % p == 0`）零额外堆分配与 `Eq` 等价。
    pub(crate) layer_inherit_seeds: Option<Arc<BTreeMap<StandardProperty, Arc<str>>>>,
}

/// 仅供 `Inherited::from_parent` 沿树传播宿主/DOM/祖先元数据的通用内部包装器；
/// DOM 属性、容器实测尺寸与祖先快照链不属于本元素的 CSS 计算样式，因此在 [`ComputedStyle`]
/// 的 `PartialEq`/`Eq` 比较中始终透明，而拆包后的 [`Inherited`] 字段仍保持全量结构比较敏感。
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct PropagationCarrier<T>(pub(crate) T);

impl<T> PartialEq for PropagationCarrier<T> {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl<T> Eq for PropagationCarrier<T> {}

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

/// 持久化单向链表形式的祖先容器栈：每次容器压栈仅 $O(1)$ 分配单节点并共享前缀，
/// 且 `Drop`、`PartialEq` 与 `Debug` 均为严格迭代实现，消除深容器树上的 $O(D^2)$ 复制与递归栈溢出风险。
pub(crate) struct AncestorChain<T> {
    head: Option<Arc<AncestorChainNode<T>>>,
}

struct AncestorChainNode<T> {
    entry: T,
    prev: Option<Arc<Self>>,
}

impl<T> Drop for AncestorChainNode<T> {
    fn drop(&mut self) {
        let mut cur = self.prev.take();
        while let Some(arc) = cur {
            match Arc::try_unwrap(arc) {
                Ok(mut node) => cur = node.prev.take(),
                Err(_) => break,
            }
        }
    }
}

impl<T> Default for AncestorChain<T> {
    fn default() -> Self {
        Self { head: None }
    }
}

impl<T> Clone for AncestorChain<T> {
    fn clone(&self) -> Self {
        Self {
            head: self.head.clone(),
        }
    }
}

impl<T: PartialEq> PartialEq for AncestorChain<T> {
    fn eq(&self, other: &Self) -> bool {
        let mut a = self.head.as_ref();
        let mut b = other.head.as_ref();
        loop {
            match (a, b) {
                (None, None) => return true,
                (Some(na), Some(nb)) => {
                    if Arc::ptr_eq(na, nb) {
                        return true;
                    }
                    if na.entry != nb.entry {
                        return false;
                    }
                    a = na.prev.as_ref();
                    b = nb.prev.as_ref();
                }
                _ => return false,
            }
        }
    }
}

impl<T: Eq> Eq for AncestorChain<T> {}

impl<T: fmt::Debug> fmt::Debug for AncestorChain<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

pub(crate) struct AncestorChainIter<'a, T> {
    next: Option<&'a AncestorChainNode<T>>,
}

impl<'a, T> Iterator for AncestorChainIter<'a, T> {
    type Item = &'a T;

    fn next(&mut self) -> Option<Self::Item> {
        let node = self.next?;
        self.next = node.prev.as_deref();
        Some(&node.entry)
    }
}

impl<T> AncestorChain<T> {
    pub(crate) fn push(&self, entry: T) -> Self {
        Self {
            head: Some(Arc::new(AncestorChainNode {
                entry,
                prev: self.head.clone(),
            })),
        }
    }

    pub(crate) fn iter(&self) -> AncestorChainIter<'_, T> {
        AncestorChainIter {
            next: self.head.as_deref(),
        }
    }
}

/// 沿继承链传播的容器祖先字体度量（供 `@container` 内 `em`/`ex`/`ch`/`cap`/`ic`/`lh` 求值）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ContainerFontMetrics {
    /// 容器包含轴类型。
    pub(crate) container_type: ContainerTypeVal,
    /// 可选空格分隔的 `container-name`。
    pub(crate) names: Option<Arc<str>>,
    /// 容器计算字号（定点像素）。
    pub(crate) font_size: FixedPx,
    /// 容器无损计算行高像素值。
    pub(crate) line_height_px: MathF64,
}

/// 沿继承链传播的容器祖先样式查询快照（仅在祖先具备 `container-name` 或非 `normal` `container-type` 时分配）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ContainerStyleSnapshot {
    /// 容器包含轴类型。
    pub(crate) container_type: ContainerTypeVal,
    /// 可选空格分隔的 `container-name`。
    pub(crate) names: Option<Arc<str>>,
    /// 容器自身可继承自定义属性（未注册 + `inherits: true` 已注册）。
    pub(crate) custom_props: Option<Arc<CustomProps>>,
    /// 容器自身全部已注册 `@property` 槽位（含 `inherits: false`）。
    pub(crate) slots: Option<Arc<RegisteredProps>>,
    /// 容器父级的自定义属性（用于求值 `style(--x: inherit)`）。
    pub(crate) parent_custom_props: Option<Arc<CustomProps>>,
    /// 容器父级的已注册 `@property` 槽位（用于求值非继承属性 `style(--x: inherit)`）。
    pub(crate) parent_slots: Option<Arc<RegisteredProps>>,
    /// 容器自身是否存在父元素（`:root` 为 `false`）。
    pub(crate) has_parent: bool,
    /// 容器计算字号（供 `style(--len: 2em)` 求值）。
    pub(crate) font_size: FixedPx,
    /// 容器无损计算行高像素值（供 `style(--len: 1lh)` 求值）。
    pub(crate) line_height_px: MathF64,
    /// 容器计算前景色（供 `style(--c: currentColor)` 求值）。
    pub(crate) color: ColorRgba,
    /// 容器非 sRGB `color` 文本。
    pub(crate) color_css: Option<Arc<str>>,
    /// 容器系统色身份。
    pub(crate) color_system: Option<CascadeSystemColor>,
    /// 容器无损精确色。
    pub(crate) color_exact: Option<ExactColor>,
    /// 容器计算 `color-scheme`（供 `style(--c: light-dark(...))` 求值）。
    pub(crate) color_scheme: Option<Arc<str>>,
    /// 容器自身的外层内联尺寸容器基数（`None` 表示回退至小视口宽度）。
    pub(crate) outer_cq_w: Option<FixedPx>,
    /// 容器自身的外层块轴尺寸容器基数（`None` 表示回退至小视口高度）。
    pub(crate) outer_cq_h: Option<FixedPx>,
    /// 容器自身属性快照（稀疏分配，供具名/尺寸祖先 `@container style(... attr(...))` 求值）。
    pub(crate) attrs: Option<Arc<BTreeMap<String, String>>>,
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

impl ComputedStyle {
    /// 构造带 CSS 规范初始值的计算样式。
    pub fn initial() -> Self {
        Self::default()
    }

    /// 返回指定边框边在 `border-style: none|hidden` 归零前的宽度（供子元素 `border-*-width: inherit` 读取）。
    pub(crate) fn unzeroed_border_width_side(&self, prop: StandardProperty) -> FixedPx {
        let (suppressed, current, raw) = match prop {
            StandardProperty::BorderTopWidth => (
                self.paint.border_style.top.suppresses_border_width(),
                self.layout.border_width.top,
                self.border_width_unzeroed.map(|b| b.top),
            ),
            StandardProperty::BorderRightWidth => (
                self.paint.border_style.right.suppresses_border_width(),
                self.layout.border_width.right,
                self.border_width_unzeroed.map(|b| b.right),
            ),
            StandardProperty::BorderBottomWidth => (
                self.paint.border_style.bottom.suppresses_border_width(),
                self.layout.border_width.bottom,
                self.border_width_unzeroed.map(|b| b.bottom),
            ),
            StandardProperty::BorderLeftWidth => (
                self.paint.border_style.left.suppresses_border_width(),
                self.layout.border_width.left,
                self.border_width_unzeroed.map(|b| b.left),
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
            self.computed_text_overrides
                .get_or_insert_with(|| Arc::new(BTreeMap::new())),
        )
        .insert(prop, text);
    }

    pub(crate) fn clear_text_override(&mut self, prop: StandardProperty) {
        if let Some(ref mut map) = self.computed_text_overrides
            && map.contains_key(&prop)
        {
            Arc::make_mut(map).remove(&prop);
            if map.is_empty() {
                self.computed_text_overrides = None;
            }
        }
    }

    pub(crate) fn set_layer_inherit_seed(&mut self, prop: StandardProperty, seed: Arc<str>) {
        Arc::make_mut(
            self.layer_inherit_seeds
                .get_or_insert_with(|| Arc::new(BTreeMap::new())),
        )
        .insert(prop, seed);
    }

    pub(crate) fn clear_layer_inherit_seed(&mut self, prop: StandardProperty) {
        if let Some(ref mut map) = self.layer_inherit_seeds
            && map.contains_key(&prop)
        {
            Arc::make_mut(map).remove(&prop);
            if map.is_empty() {
                self.layer_inherit_seeds = None;
            }
        }
    }

    pub(crate) fn layer_inherit_seed(&self, prop: StandardProperty) -> Option<&Arc<str>> {
        self.layer_inherit_seeds.as_ref().and_then(|m| m.get(&prop))
    }

    pub(crate) fn set_system_color_prop(
        &mut self,
        prop: StandardProperty,
        sys: CascadeSystemColor,
    ) {
        Arc::make_mut(
            self.system_color_props
                .get_or_insert_with(|| Arc::new(BTreeMap::new())),
        )
        .insert(prop, sys);
    }

    pub(crate) fn clear_system_color_prop(&mut self, prop: StandardProperty) {
        if let Some(ref mut map) = self.system_color_props
            && map.contains_key(&prop)
        {
            Arc::make_mut(map).remove(&prop);
            if map.is_empty() {
                self.system_color_props = None;
            }
        }
    }

    pub(crate) fn system_color_prop(&self, prop: StandardProperty) -> Option<CascadeSystemColor> {
        self.system_color_props
            .as_ref()
            .and_then(|m| m.get(&prop).copied())
    }

    pub(crate) fn set_current_color_expr(&mut self, prop: StandardProperty, expr: Arc<str>) {
        if expr.as_ref() == "currentcolor" && InitialCurrentColorMask::bit(prop).is_some() {
            self.initial_current_color_mask.insert(prop);
            self.remove_current_color_map_entry(prop);
            return;
        }
        self.initial_current_color_mask.remove(prop);
        Arc::make_mut(
            self.current_color_exprs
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
        if let Some(ref mut map) = self.current_color_exprs
            && map.contains_key(&prop)
        {
            Arc::make_mut(map).remove(&prop);
            if map.is_empty() {
                self.current_color_exprs = None;
            }
        }
    }

    pub(crate) fn current_color_expr(&self, prop: StandardProperty) -> Option<&str> {
        if let Some(expr) = self.current_color_exprs.as_ref().and_then(|m| m.get(&prop)) {
            return Some(expr.as_ref());
        }
        if self.initial_current_color_mask.contains(prop) {
            return Some("currentcolor");
        }
        None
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
    pub(crate) inherited_current_color_exprs: Option<Arc<BTreeMap<StandardProperty, Arc<str>>>>,
    /// 祖先容器（含自身为容器的父级）的字体度量链（从最近祖先向外迭代，供 `@container` 内 `em`/`lh` 求值）。
    pub(crate) container_fonts: AncestorChain<ContainerFontMetrics>,
    /// 直接父级全部已注册 `@property` 槽位（含 `inherits: false`，供未具名 `@container style(...)` 直接查询父级）。
    pub(crate) parent_slots: Option<Arc<RegisteredProps>>,
    /// 直接父级的自定义属性父值（即祖父级，供 `@container style(--x: inherit)` 查询直接父级）。
    pub(crate) parent_parent_custom_props: Option<Arc<CustomProps>>,
    /// 直接父级的已注册槽位父值（即祖父级，供非继承属性 `style(--x: inherit)`）。
    pub(crate) parent_parent_slots: Option<Arc<RegisteredProps>>,
    /// 直接父级是否拥有真实父元素（`:root` 的子节点为 `false`，孙节点及以上为 `true`）。
    pub(crate) parent_has_grandparent: bool,
    /// 祖先容器（含 `container-type: normal` 的具名容器）样式查询快照链（从最近祖先向外迭代）。
    pub(crate) ancestor_style_containers: AncestorChain<ContainerStyleSnapshot>,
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
    /// 父级 `justify-items` 若为 `legacy <left|center|right>`，沿继承链传播给后代的 `legacy` / 初始值。
    pub(crate) legacy_justify_items: Option<LegacyJustifyItems>,
    /// 区分真实父元素投影（`Inherited::from_parent`，`true`）与默认根主题继承基线（`Inherited::root`，`false`）。
    pub(crate) from_parent: bool,
}

impl Default for Inherited {
    fn default() -> Self {
        Self::root(&Environment::default())
    }
}

impl Inherited {
    /// 构造默认根主题基线的继承输入：字号取环境缩放后的根字号、方向取环境方向，
    /// 解析非根独立节点时代表自默认 `@layer theme { :root { … } }` 继承；解析 `:root` 自身时代表无父级。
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
            parent_slots: None,
            parent_parent_custom_props: None,
            parent_parent_slots: None,
            parent_has_grandparent: false,
            ancestor_style_containers: AncestorChain::default(),
            parent_outer_cq_w: None,
            parent_outer_cq_h: None,
            nearest_inline_cq_w: None,
            nearest_block_cq_h: None,
            parent_attrs: None,
            attr_tainted_custom: None,
            legacy_justify_items: None,
            from_parent: false,
        }
    }

    /// 从父节点的 [`ComputedStyle`] 投影出子节点的继承输入。
    pub fn from_parent(parent: &ComputedStyle) -> Self {
        let custom_props = match (&parent.custom, &parent.inherited_registered) {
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
        let font_size_custom_unscaled = parent.font_size_custom_unscaled.as_ref().and_then(|map| {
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
        let inherited_text_overrides = parent.computed_text_overrides.as_ref().and_then(|map| {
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
        let inherited_system_colors = parent.system_color_props.as_ref().and_then(|map| {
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
        let inherited_current_color_exprs = parent.current_color_exprs.as_ref().and_then(|map| {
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
        let eff_container_type = if parent.props.container_type != ContainerTypeVal::Normal {
            parent.props.container_type
        } else {
            parent.facts_container_type.0
        };
        let eff_container_names = parent
            .props
            .container_name
            .clone()
            .or_else(|| parent.facts_container_names.0.clone());
        let parent_fs_px = parent.text.font_size.to_f64_px();
        let parent_lh_px = super::calc_eval::computed_line_height_px(
            parent.text.line_height,
            parent.line_height_exact,
            parent_fs_px,
        );
        let container_fonts = if eff_container_type != ContainerTypeVal::Normal {
            parent
                .ancestor_container_fonts
                .0
                .push(ContainerFontMetrics {
                    container_type: eff_container_type,
                    names: eff_container_names.clone(),
                    font_size: parent.text.font_size,
                    line_height_px: MathF64::from_f64(parent_lh_px),
                })
        } else {
            parent.ancestor_container_fonts.0.clone()
        };
        let ancestor_style_containers =
            if eff_container_type != ContainerTypeVal::Normal || eff_container_names.is_some() {
                parent
                    .ancestor_style_containers
                    .0
                    .push(ContainerStyleSnapshot {
                        container_type: eff_container_type,
                        names: eff_container_names,
                        custom_props: custom_props.clone(),
                        slots: parent.slots.clone(),
                        parent_custom_props: parent.parent_custom_props_snapshot.0.clone(),
                        parent_slots: parent.parent_slots_snapshot.0.clone(),
                        has_parent: parent.has_parent.0,
                        font_size: parent.text.font_size,
                        line_height_px: MathF64::from_f64(parent_lh_px),
                        color: parent.text.color,
                        color_css: parent.color_css.clone(),
                        color_system: parent.color_system,
                        color_exact: parent.color_exact,
                        color_scheme: parent.props.color_scheme.clone(),
                        outer_cq_w: parent.outer_cq_w.0,
                        outer_cq_h: parent.outer_cq_h.0,
                        attrs: parent.container_attrs.0.clone(),
                    })
            } else {
                parent.ancestor_style_containers.0.clone()
            };
        let nearest_inline_cq_w = if matches!(
            eff_container_type,
            ContainerTypeVal::InlineSize | ContainerTypeVal::Size
        ) {
            parent.facts_container_size.0.map(|(w, _)| w)
        } else {
            parent.outer_cq_w.0
        };
        let nearest_block_cq_h = if eff_container_type == ContainerTypeVal::Size {
            parent.facts_container_size.0.map(|(_, h)| h)
        } else {
            parent.outer_cq_h.0
        };
        let attr_tainted_custom = parent.attr_tainted_custom.as_ref().and_then(|set| {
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
        Self {
            color: parent.text.color,
            direction: parent.props.direction,
            font_family: parent.text.font_family,
            font_size: parent.text.font_size,
            font_weight: parent.text.font_weight,
            font_style: parent.text.font_style,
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
            color_css: parent.color_css.clone(),
            color_system: parent.color_system,
            color_exact: parent.color_exact,
            font_size_custom_unscaled,
            root_font_size_px: parent.root_font_size_px.0,
            root_line_height_px: parent.root_line_height_px.0,
            unforced_color: parent.unforced_color.clone(),
            font_weight_exact: parent.font_weight_exact,
            line_height_exact: parent.line_height_exact,
            inherited_text_overrides,
            inherited_system_colors,
            inherited_current_color_exprs,
            container_fonts,
            parent_slots: parent.slots.clone(),
            parent_parent_custom_props: parent.parent_custom_props_snapshot.0.clone(),
            parent_parent_slots: parent.parent_slots_snapshot.0.clone(),
            parent_has_grandparent: parent.has_parent.0,
            ancestor_style_containers,
            parent_outer_cq_w: parent.outer_cq_w.0,
            parent_outer_cq_h: parent.outer_cq_h.0,
            nearest_inline_cq_w,
            nearest_block_cq_h,
            parent_attrs: parent.container_attrs.0.clone(),
            attr_tainted_custom,
            legacy_justify_items: parent.legacy_justify_items,
            from_parent: true,
        }
    }
}
