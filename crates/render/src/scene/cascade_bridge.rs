//! `ComputedStyle` → `taffy::Style` + `ResolvedStyle` 零解析类型化桥接层。
//!
//! 本模块仅读取 [`ComputedStyle`] 中的紧凑定点/类型化字段，绝不在帧路径解析任何
//! CSS 字符串。配合 [`WrittenProperties`] 与 `written_explicit` 实现 S01 并存期精确叠加：
//! - 纯新引擎元素（`element.styles().is_empty()`）：叠加全部 `out.written`（含祖先继承）；
//! - 混合过渡元素（如带静态 `style:*` 的旧 `class` 元素）：先跑既有 `resolve_style`，
//!   再无条件叠加本元素 `out.written_explicit`，纯祖先继承属性仅在不与本元素既有
//!   `element.styles()` 冲突时叠加，保证既有应用与黄金基线逐字节零漂移。

use std::sync::Arc;

use taffy::prelude::{
    AlignContent, AlignItems, AlignSelf as TaffyAlignSelf, Dimension, Display as TaffyDisplay,
    FlexDirection, FlexWrap, FromFr, FromLength, GridAutoFlow as TaffyGridAutoFlow, GridPlacement,
    JustifyContent, JustifyItems, JustifySelf, LengthPercentage as TaffyLP,
    LengthPercentageAuto as TaffyLPA, MaxTrackSizingFunction, MinTrackSizingFunction,
    Position as TaffyPosition, Style, TaffyAuto, TaffyMaxContent, TaffyMinContent,
    TrackSizingFunction,
};
use taffy::style::{
    Direction as TaffyDirection, GridTemplateComponent, GridTemplateRepetition, RepetitionCount,
};
use zenui_presentation::SnapshotElement;
use zenui_style::cascade::{
    AlignVal, AspectRatioVal, BorderStyleVal, BuiltinAnimationVal, CascadeDirection,
    ComputedLineHeight, ComputedStyle, ContainerTypeVal, CursorVal, DisplayVal, Environment,
    FlexDirectionVal, FlexWrapVal, GridAutoFlowVal, GridLinePlacement, GridRepeatCount,
    GridTrackBreadth, GridTrackEntry, GridTrackSize, Inherited, LengthPercentage,
    LengthPercentageOrAuto, ObjectFitVal, OverflowVal, OverflowWrapVal, PositionVal, Resolve,
    ResolveInput, ResolveOutput, ScrollbarWidthVal, SizeValue, SpacingVal, StandardProperty,
    TextAlignVal, TextDecorationLineFlags, TextOverflowVal, TextWrapModeVal, ThemeGeneration,
    Transform2dOp, TransitionEasing, TransitionPropertyMask, WordBreakVal, WrittenProperties,
    ZIndexVal,
};
use zenui_style::token::CubicBezier;
use zenui_style::{
    BorderStyle, Color, ContainerType, Cursor, ImageAlignX, ImageAlignY, LetterSpacing,
    LoopAnimation, ObjectFit, Overflow, OverflowWrap, PaintTransform, Property, TextAlign,
    TextDecoration, TextOverflow, TextWrapMode, WordBreak,
};

use crate::SceneError;
use crate::layout::calc_tree::{CalcArena, CalcEntry};

use super::cascade_tree::RetainedCascadeTree;
use super::motion::CascadeTransform;
use super::style::{LegacyWinners, PaintTransition, ResolvedStyle, Shadow};

/// 一次级联求值并叠加到 `(Style, ResolvedStyle, Cursor)` 的输出。
pub(super) struct CascadeOverlayResult {
    /// 已解析的计算样式，供缓存后传递给子元素做 `Inherited::from_parent`。
    pub(super) computed: ComputedStyle,
    /// 本节点写入的全部标准物理属性（含祖先继承），用于多行 `TextInput` 等显式声明判定。
    pub(super) written: WrittenProperties,
    /// 保留声明顺序与百分比基数的级联 2D 变换（仅当级联实际写入非空变换时为 `Some`）。
    pub(super) cascade_transform: Option<CascadeTransform>,
}

/// 若级联树处于激活状态，为该元素运行 [`Resolve::run_with_extra_inline`] 并叠加到布局/绘制样式上。
#[allow(clippy::too_many_arguments)]
pub(super) fn apply_cascade_overlay(
    cascade: &RetainedCascadeTree,
    cascade_env: &Environment,
    element: &SnapshotElement,
    parent_computed: Option<&ComputedStyle>,
    legacy_winners: LegacyWinners,
    calcs: &mut CalcArena,
    style: &mut Style,
    resolved: &mut ResolvedStyle,
    declared_cursor: &mut Option<Cursor>,
) -> Result<Option<CascadeOverlayResult>, SceneError> {
    if !cascade.is_active() {
        return Ok(None);
    }
    let Some(facts) = cascade.facts_for(element.key()) else {
        return Ok(None);
    };
    let mut inherited = match parent_computed {
        Some(parent) => Inherited::from_parent(parent),
        None => Inherited::root(cascade_env),
    };
    // 若祖先级联未显式写入 `font-size`，`em` 基准沿用元素当前已解析字号（S01 默认 14pt 或
    // 既有 `text-*` 字号），同时 `env.root_font_size` 保持 16px 供 `rem` / Tailwind 间距使用。
    if !inherited
        .written_inherited()
        .contains(StandardProperty::FontSize)
    {
        inherited.font_size =
            zenui_style::cascade::FixedPx::from_f64_px(f64::from(resolved.font_size()));
    }
    let mut input = ResolveInput::new(
        element.style_set(),
        &facts,
        &inherited,
        cascade_env,
        ThemeGeneration::new(0),
    );
    if let Some(parent) = parent_computed {
        input = input.with_parent_style(parent);
    }
    let out = Resolve::run_with_extra_inline(input, element.inline_decls()).map_err(|err| {
        SceneError::Layout {
            message: format!("style cascade failed for node {:?}: {err}", element.id()),
        }
    })?;

    let mut cascade_transform = None;
    if !out.written.is_empty() {
        cascade_transform = overlay_computed_style(
            &out,
            legacy_winners,
            calcs,
            style,
            resolved,
            declared_cursor,
        );
    }
    let mut computed = out.style;
    // S01 并存隔离：仍在旧 `StyleList` 通道、未挂载任何新引擎规则表的既有元素，
    // 其类型化 `style:*` 声明只作用于自身，不向后代新增 `written_inherited`，
    // 以与同元素的旧 `class` 非继承语义一致并守住既有黄金零漂移；
    // 若上方已有新引擎祖先传入 `written_inherited`，则原样透传。
    if !element.styles().is_empty() && !element.style_set().has_compiled_sheets() {
        computed.set_written_inherited(inherited.written_inherited());
    }
    Ok(Some(CascadeOverlayResult {
        computed,
        written: out.written,
        cascade_transform,
    }))
}

/// 判断属性 `prop` 是否应写入本次叠加：
/// - 本元素自身声明（`written_explicit`）永远生效；
/// - 纯祖先继承属性仅在不与本元素当前已激活胜出的旧声明冲突时生效。
fn should_apply(
    out: &ResolveOutput,
    prop: StandardProperty,
    legacy_winners: LegacyWinners,
    legacy_conflict: Option<Property>,
) -> bool {
    if !out.written.contains(prop) {
        return false;
    }
    if out.written_explicit.contains(prop) || legacy_winners.is_empty() {
        return true;
    }
    match legacy_conflict {
        Some(legacy_prop) => !legacy_winners.contains(legacy_prop),
        None => true,
    }
}

fn overlay_computed_style(
    out: &ResolveOutput,
    legacy_winners: LegacyWinners,
    calcs: &mut CalcArena,
    style: &mut Style,
    resolved: &mut ResolvedStyle,
    declared_cursor: &mut Option<Cursor>,
) -> Option<CascadeTransform> {
    let computed = &out.style;
    let w = out.written;

    overlay_layout(out, legacy_winners, calcs, style);
    overlay_borders_and_paint(out, legacy_winners, style, resolved);
    overlay_typography(out, legacy_winners, resolved);
    let cascade_transform =
        overlay_effects_and_misc(out, legacy_winners, resolved, declared_cursor);

    // 显式容器声明同步到 `ResolvedStyle.container`，驱动 `@container` 第二次布局测量。
    if w.contains(StandardProperty::ContainerType) {
        resolved.container = match computed.props.container_type {
            ContainerTypeVal::Normal => None,
            ContainerTypeVal::InlineSize => Some(ContainerType::InlineSize),
            ContainerTypeVal::Size => Some(ContainerType::Size),
        };
    }
    cascade_transform
}

fn overlay_layout(
    out: &ResolveOutput,
    legacy_winners: LegacyWinners,
    calcs: &mut CalcArena,
    style: &mut Style,
) {
    let l = &out.style.layout;
    let w = out.written;

    if should_apply(out, StandardProperty::Direction, legacy_winners, None) {
        style.direction = match out.style.props.direction {
            CascadeDirection::Ltr => TaffyDirection::Ltr,
            CascadeDirection::Rtl => TaffyDirection::Rtl,
        };
    }
    if w.contains(StandardProperty::Display) {
        style.display = match l.display {
            DisplayVal::None => TaffyDisplay::None,
            DisplayVal::Flex | DisplayVal::InlineFlex => TaffyDisplay::Flex,
            DisplayVal::Grid | DisplayVal::InlineGrid => TaffyDisplay::Grid,
            DisplayVal::FlowRoot => TaffyDisplay::FlowRoot,
            _ => TaffyDisplay::Block,
        };
        // `display: flex` 在 CSS 中默认主轴为 `row`；S01 intrinsic `view` 基底是 `column`，
        // 当作者显式声明 `display: flex` 且级联与激活的旧声明均未指定 `flex-direction` 时恢复 `row`。
        if matches!(l.display, DisplayVal::Flex | DisplayVal::InlineFlex)
            && !w.contains(StandardProperty::FlexDirection)
            && !legacy_winners.contains(Property::FlexDirection)
        {
            style.flex_direction = FlexDirection::Row;
        }
    }
    if w.contains(StandardProperty::Position) {
        style.position = match l.position {
            PositionVal::Absolute | PositionVal::Fixed => TaffyPosition::Absolute,
            PositionVal::Relative | PositionVal::Sticky => TaffyPosition::Relative,
            PositionVal::Static => TaffyPosition::Static,
        };
    }
    if w.contains(StandardProperty::Top) {
        style.inset.top = lpa_to_taffy(l.insets.top, calcs);
    }
    if w.contains(StandardProperty::Right) {
        style.inset.right = lpa_to_taffy(l.insets.right, calcs);
    }
    if w.contains(StandardProperty::Bottom) {
        style.inset.bottom = lpa_to_taffy(l.insets.bottom, calcs);
    }
    if w.contains(StandardProperty::Left) {
        style.inset.left = lpa_to_taffy(l.insets.left, calcs);
    }
    if w.contains(StandardProperty::Width) {
        style.size.width = size_to_taffy(l.width, calcs);
    }
    if w.contains(StandardProperty::Height) {
        style.size.height = size_to_taffy(l.height, calcs);
    }
    if w.contains(StandardProperty::MinWidth) {
        style.min_size.width = size_to_lpa(l.min_width, calcs);
    }
    if w.contains(StandardProperty::MaxWidth) {
        style.max_size.width = size_to_lpa(l.max_width, calcs);
    }
    if w.contains(StandardProperty::MinHeight) {
        style.min_size.height = size_to_lpa(l.min_height, calcs);
    }
    if w.contains(StandardProperty::MaxHeight) {
        style.max_size.height = size_to_lpa(l.max_height, calcs);
    }
    if w.contains(StandardProperty::AspectRatio) {
        style.aspect_ratio = match l.aspect_ratio {
            AspectRatioVal::Auto => None,
            AspectRatioVal::Ratio(n, d) | AspectRatioVal::AutoRatio(n, d) => {
                let denom = d.to_f32();
                (denom > 0.0).then_some(n.to_f32() / denom)
            }
        };
    }
    if w.contains(StandardProperty::PaddingTop) {
        style.padding.top = lp_to_taffy(l.padding.top, calcs);
    }
    if w.contains(StandardProperty::PaddingRight) {
        style.padding.right = lp_to_taffy(l.padding.right, calcs);
    }
    if w.contains(StandardProperty::PaddingBottom) {
        style.padding.bottom = lp_to_taffy(l.padding.bottom, calcs);
    }
    if w.contains(StandardProperty::PaddingLeft) {
        style.padding.left = lp_to_taffy(l.padding.left, calcs);
    }
    if w.contains(StandardProperty::MarginTop) {
        style.margin.top = lpa_to_taffy(l.margin.top, calcs);
    }
    if w.contains(StandardProperty::MarginRight) {
        style.margin.right = lpa_to_taffy(l.margin.right, calcs);
    }
    if w.contains(StandardProperty::MarginBottom) {
        style.margin.bottom = lpa_to_taffy(l.margin.bottom, calcs);
    }
    if w.contains(StandardProperty::MarginLeft) {
        style.margin.left = lpa_to_taffy(l.margin.left, calcs);
    }
    if w.contains(StandardProperty::FlexDirection) {
        style.flex_direction = match l.flex_direction {
            FlexDirectionVal::Row => FlexDirection::Row,
            FlexDirectionVal::RowReverse => FlexDirection::RowReverse,
            FlexDirectionVal::Column => FlexDirection::Column,
            FlexDirectionVal::ColumnReverse => FlexDirection::ColumnReverse,
        };
    }
    if w.contains(StandardProperty::FlexWrap) {
        style.flex_wrap = match l.flex_wrap {
            FlexWrapVal::Nowrap => FlexWrap::NoWrap,
            FlexWrapVal::Wrap => FlexWrap::Wrap,
            FlexWrapVal::WrapReverse => FlexWrap::WrapReverse,
        };
    }
    if w.contains(StandardProperty::FlexGrow) {
        style.flex_grow = l.flex_grow.to_f32().max(0.0);
    }
    if w.contains(StandardProperty::FlexShrink) {
        style.flex_shrink = l.flex_shrink.to_f32().max(0.0);
    }
    if w.contains(StandardProperty::FlexBasis) {
        style.flex_basis = size_to_taffy(l.flex_basis, calcs);
    }
    if w.contains(StandardProperty::AlignItems) {
        style.align_items = align_items_to_taffy(l.align_items);
    }
    if w.contains(StandardProperty::AlignSelf) {
        style.align_self = align_self_to_taffy(l.align_self);
    }
    if w.contains(StandardProperty::AlignContent) {
        style.align_content = align_content_to_taffy(l.align_content);
    }
    if w.contains(StandardProperty::JustifyContent) {
        style.justify_content = justify_content_to_taffy(l.justify_content);
    }
    if w.contains(StandardProperty::JustifyItems) {
        style.justify_items = justify_items_to_taffy(l.justify_items);
    }
    if w.contains(StandardProperty::JustifySelf) {
        style.justify_self = justify_self_to_taffy(l.justify_self);
    }
    if w.contains(StandardProperty::RowGap) {
        style.gap.height = lp_to_taffy(l.row_gap.to_length_percentage(), calcs);
    }
    if w.contains(StandardProperty::ColumnGap) {
        style.gap.width = lp_to_taffy(l.column_gap.to_length_percentage(), calcs);
    }
    if w.contains(StandardProperty::GridAutoFlow) {
        style.grid_auto_flow = match l.grid_auto_flow {
            GridAutoFlowVal::Row => TaffyGridAutoFlow::Row,
            GridAutoFlowVal::Column => TaffyGridAutoFlow::Column,
            GridAutoFlowVal::RowDense => TaffyGridAutoFlow::RowDense,
            GridAutoFlowVal::ColumnDense => TaffyGridAutoFlow::ColumnDense,
        };
    }
    let grid = out.style.grid.as_deref();
    if w.contains(StandardProperty::GridTemplateColumns) {
        style.grid_template_columns = grid
            .and_then(|g| g.template_columns_typed.as_deref())
            .map(|entries| {
                entries
                    .iter()
                    .map(|e| grid_entry_to_taffy(e, calcs))
                    .collect()
            })
            .unwrap_or_default();
    }
    if w.contains(StandardProperty::GridTemplateRows) {
        style.grid_template_rows = grid
            .and_then(|g| g.template_rows_typed.as_deref())
            .map(|entries| {
                entries
                    .iter()
                    .map(|e| grid_entry_to_taffy(e, calcs))
                    .collect()
            })
            .unwrap_or_default();
    }
    if w.contains(StandardProperty::GridAutoColumns) {
        style.grid_auto_columns = grid
            .and_then(|g| g.auto_columns_typed.as_deref())
            .map(|tracks| {
                tracks
                    .iter()
                    .map(|t| grid_track_size_to_taffy(*t, calcs))
                    .collect()
            })
            .unwrap_or_default();
    }
    if w.contains(StandardProperty::GridAutoRows) {
        style.grid_auto_rows = grid
            .and_then(|g| g.auto_rows_typed.as_deref())
            .map(|tracks| {
                tracks
                    .iter()
                    .map(|t| grid_track_size_to_taffy(*t, calcs))
                    .collect()
            })
            .unwrap_or_default();
    }
    if w.contains(StandardProperty::GridColumnStart) {
        style.grid_column.start =
            grid_line_to_taffy(grid.map_or(GridLinePlacement::Auto, |g| g.column_start_typed));
    }
    if w.contains(StandardProperty::GridColumnEnd) {
        style.grid_column.end =
            grid_line_to_taffy(grid.map_or(GridLinePlacement::Auto, |g| g.column_end_typed));
    }
    if w.contains(StandardProperty::GridRowStart) {
        style.grid_row.start =
            grid_line_to_taffy(grid.map_or(GridLinePlacement::Auto, |g| g.row_start_typed));
    }
    if w.contains(StandardProperty::GridRowEnd) {
        style.grid_row.end =
            grid_line_to_taffy(grid.map_or(GridLinePlacement::Auto, |g| g.row_end_typed));
    }
}

fn overlay_borders_and_paint(
    out: &ResolveOutput,
    legacy_winners: LegacyWinners,
    style: &mut Style,
    resolved: &mut ResolvedStyle,
) {
    let l = &out.style.layout;
    let p = &out.style.paint;
    let w = out.written;

    if w.contains(StandardProperty::BackgroundColor) {
        resolved.background = Some(Color::Literal(p.background_color.0));
    }
    if should_apply(
        out,
        StandardProperty::Color,
        legacy_winners,
        Some(Property::TextColor),
    ) {
        resolved.text_color = Some(Color::Literal(out.style.text.color.0));
    }

    let any_border_width = w.contains(StandardProperty::BorderTopWidth)
        || w.contains(StandardProperty::BorderRightWidth)
        || w.contains(StandardProperty::BorderBottomWidth)
        || w.contains(StandardProperty::BorderLeftWidth);
    let any_border_style = w.contains(StandardProperty::BorderTopStyle)
        || w.contains(StandardProperty::BorderRightStyle)
        || w.contains(StandardProperty::BorderBottomStyle)
        || w.contains(StandardProperty::BorderLeftStyle);
    if any_border_width || any_border_style {
        let sides = [
            (
                w.contains(StandardProperty::BorderTopWidth)
                    || w.contains(StandardProperty::BorderTopStyle),
                l.border_width.top.to_f32_px().max(0.0),
            ),
            (
                w.contains(StandardProperty::BorderRightWidth)
                    || w.contains(StandardProperty::BorderRightStyle),
                l.border_width.right.to_f32_px().max(0.0),
            ),
            (
                w.contains(StandardProperty::BorderBottomWidth)
                    || w.contains(StandardProperty::BorderBottomStyle),
                l.border_width.bottom.to_f32_px().max(0.0),
            ),
            (
                w.contains(StandardProperty::BorderLeftWidth)
                    || w.contains(StandardProperty::BorderLeftStyle),
                l.border_width.left.to_f32_px().max(0.0),
            ),
        ];
        if sides[0].0 {
            style.border.top = TaffyLP::length(sides[0].1);
            resolved.border_widths[0] = Some(sides[0].1);
        }
        if sides[1].0 {
            style.border.right = TaffyLP::length(sides[1].1);
            resolved.border_widths[1] = Some(sides[1].1);
        }
        if sides[2].0 {
            style.border.bottom = TaffyLP::length(sides[2].1);
            resolved.border_widths[2] = Some(sides[2].1);
        }
        if sides[3].0 {
            style.border.left = TaffyLP::length(sides[3].1);
            resolved.border_widths[3] = Some(sides[3].1);
        }
        if any_border_style {
            let visible = [
                p.border_style.top,
                p.border_style.right,
                p.border_style.bottom,
                p.border_style.left,
            ]
            .into_iter()
            .any(|bs| !matches!(bs, BorderStyleVal::None | BorderStyleVal::Hidden));
            resolved.border_style = if visible {
                BorderStyle::Solid
            } else {
                BorderStyle::None
            };
        }
    }

    if w.contains(StandardProperty::BorderTopColor) {
        resolved.border_color = Some(Color::Literal(p.border_color.top.0));
    } else if w.contains(StandardProperty::BorderRightColor) {
        resolved.border_color = Some(Color::Literal(p.border_color.right.0));
    } else if w.contains(StandardProperty::BorderBottomColor) {
        resolved.border_color = Some(Color::Literal(p.border_color.bottom.0));
    } else if w.contains(StandardProperty::BorderLeftColor) {
        resolved.border_color = Some(Color::Literal(p.border_color.left.0));
    }

    if w.contains(StandardProperty::BorderTopLeftRadius)
        || w.contains(StandardProperty::BorderTopRightRadius)
        || w.contains(StandardProperty::BorderBottomRightRadius)
        || w.contains(StandardProperty::BorderBottomLeftRadius)
    {
        // `CapabilityMatrix::CURRENT` 仅接受统一圆角，直接按 `top_left` 保留定长、胶囊或百分比/`calc()`。
        match p.border_radius.top_left {
            LengthPercentage::Px(px) => {
                let v = px.to_f32_px().max(0.0);
                if v >= 9999.0 {
                    resolved.radius_full = true;
                    resolved.radius = 0.0;
                    resolved.radius_lp = None;
                } else {
                    resolved.radius_full = false;
                    resolved.radius = v;
                    resolved.radius_lp = None;
                }
            }
            other => {
                resolved.radius_full = false;
                resolved.radius = 0.0;
                resolved.radius_lp = Some(other);
            }
        }
    }

    // CSS `outline-style: none|hidden` 抑制轮廓绘制，即使 `outline-width` 非零。
    if w.contains(StandardProperty::OutlineStyle) || w.contains(StandardProperty::OutlineWidth) {
        let active = !matches!(
            p.outline_style,
            BorderStyleVal::None | BorderStyleVal::Hidden
        );
        resolved.outline_width = if active {
            p.outline_width.to_f32_px().max(0.0)
        } else {
            0.0
        };
    }
    if w.contains(StandardProperty::OutlineColor) {
        resolved.outline_color = Some(Color::Literal(p.outline_color.0));
    }
    if w.contains(StandardProperty::OutlineOffset) {
        resolved.outline_offset = p.outline_offset.to_f32_px();
    }
    if w.contains(StandardProperty::Opacity) {
        resolved.opacity = p.opacity.to_f32().clamp(0.0, 1.0);
    }
    if w.contains(StandardProperty::ZIndex) {
        resolved.z_index = match l.z_index {
            ZIndexVal::Auto => None,
            ZIndexVal::Integer(n) => Some(n),
        };
    }
    if w.contains(StandardProperty::OverflowX) {
        resolved.overflow_x = overflow_to_zenui(l.overflow_x);
    }
    if w.contains(StandardProperty::OverflowY) {
        resolved.overflow_y = overflow_to_zenui(l.overflow_y);
    }
    if w.contains(StandardProperty::ScrollbarWidth) {
        resolved.scrollbar_width = match out.style.props.scrollbar_width {
            ScrollbarWidthVal::Auto => None,
            ScrollbarWidthVal::Thin => Some(6.0),
            ScrollbarWidthVal::None => Some(0.0),
        };
    }
    if w.contains(StandardProperty::BoxShadow) {
        resolved.shadow = p.box_shadow.as_deref().and_then(|layers| {
            layers.iter().find(|layer| !layer.inset).map(|layer| {
                Shadow::new(
                    layer.offset_x.to_f32_px(),
                    layer.offset_y.to_f32_px(),
                    layer.blur_radius.to_f32_px().max(0.0),
                    layer.spread_radius.to_f32_px(),
                    layer.color.0,
                )
            })
        });
    }
    if should_apply(
        out,
        StandardProperty::StrokeWidth,
        legacy_winners,
        Some(Property::IconStroke),
    ) {
        resolved.icon_stroke = p.stroke_width.resolve_px(24.0).max(0.0);
    }
    if w.contains(StandardProperty::ObjectFit) {
        resolved.object_fit = match p.object_fit {
            ObjectFitVal::Contain => ObjectFit::Contain,
            ObjectFitVal::Cover => ObjectFit::Cover,
            ObjectFitVal::Fill => ObjectFit::Fill,
            ObjectFitVal::None => ObjectFit::None,
            ObjectFitVal::ScaleDown => ObjectFit::ScaleDown,
        };
    }
    if w.contains(StandardProperty::ObjectPosition) {
        let pos = p.object_position_val;
        resolved.image_align_x = align_x_from_lp(pos.x);
        resolved.image_align_y = align_y_from_lp(pos.y);
    }
}

fn overlay_typography(
    out: &ResolveOutput,
    legacy_winners: LegacyWinners,
    resolved: &mut ResolvedStyle,
) {
    let t = &out.style.text;
    // `Resolve` 已将 `env.text_scale` 应用于 `font_size`，此处直接使用，绝不二次缩放。
    if should_apply(
        out,
        StandardProperty::FontSize,
        legacy_winners,
        Some(Property::FontSize),
    ) {
        resolved.text.size = t.font_size.to_f32_px().max(1.0);
    }
    if should_apply(
        out,
        StandardProperty::FontWeight,
        legacy_winners,
        Some(Property::FontWeight),
    ) {
        resolved.text.weight = t.font_weight;
    }
    if should_apply(
        out,
        StandardProperty::LineHeight,
        legacy_winners,
        Some(Property::LineHeight),
    ) {
        resolved.text.line_height = match t.line_height {
            ComputedLineHeight::Normal => 1.35,
            ComputedLineHeight::Number(n) => n.to_f32().max(0.1),
            ComputedLineHeight::Px(px) => (px.to_f32_px() / resolved.text.size.max(1.0)).max(0.1),
        };
    }
    if should_apply(
        out,
        StandardProperty::LetterSpacing,
        legacy_winners,
        Some(Property::LetterSpacing),
    ) {
        resolved.text.letter_spacing = match t.letter_spacing {
            SpacingVal::Normal => LetterSpacing::from_fixed(0),
            SpacingVal::Px(px) => {
                let em = px.to_f32_px() / resolved.text.size.max(1.0);
                let fixed = (em * 64.0)
                    .round()
                    .clamp(f32::from(i16::MIN), f32::from(i16::MAX))
                    as i16;
                LetterSpacing::from_fixed(fixed)
            }
            SpacingVal::Percent(pct) => {
                let fixed = (pct.to_f32_ratio() * 64.0)
                    .round()
                    .clamp(f32::from(i16::MIN), f32::from(i16::MAX))
                    as i16;
                LetterSpacing::from_fixed(fixed)
            }
            SpacingVal::Calc(lp) => {
                let px = lp.resolve_px(resolved.text.size.max(1.0));
                let em = px / resolved.text.size.max(1.0);
                let fixed = (em * 64.0)
                    .round()
                    .clamp(f32::from(i16::MIN), f32::from(i16::MAX))
                    as i16;
                LetterSpacing::from_fixed(fixed)
            }
        };
    }
    if should_apply(
        out,
        StandardProperty::TextAlign,
        legacy_winners,
        Some(Property::TextAlign),
    ) {
        let dir = out.style.props.direction;
        resolved.text.align = match t.text_align {
            TextAlignVal::Start | TextAlignVal::Justify => match dir {
                CascadeDirection::Ltr => TextAlign::Left,
                CascadeDirection::Rtl => TextAlign::Right,
            },
            TextAlignVal::End => match dir {
                CascadeDirection::Ltr => TextAlign::Right,
                CascadeDirection::Rtl => TextAlign::Left,
            },
            TextAlignVal::Left => TextAlign::Left,
            TextAlignVal::Right => TextAlign::Right,
            TextAlignVal::Center => TextAlign::Center,
        };
    }
    if out.written.contains(StandardProperty::TextDecorationLine) {
        resolved.text.decoration = if t
            .text_decoration_line
            .contains(TextDecorationLineFlags::UNDERLINE)
        {
            TextDecoration::Underline
        } else if t
            .text_decoration_line
            .contains(TextDecorationLineFlags::LINE_THROUGH)
        {
            TextDecoration::LineThrough
        } else {
            TextDecoration::None
        };
    }
    if out.written.contains(StandardProperty::TextOverflow) {
        resolved.text.text_overflow = match t.text_overflow {
            TextOverflowVal::Clip => TextOverflow::Clip,
            TextOverflowVal::Ellipsis => TextOverflow::Ellipsis,
        };
    }
    if should_apply(
        out,
        StandardProperty::TextWrapMode,
        legacy_winners,
        Some(Property::TextWrap),
    ) {
        resolved.text.text_wrap = match t.text_wrap_mode {
            TextWrapModeVal::Wrap => TextWrapMode::Wrap,
            TextWrapModeVal::Nowrap => TextWrapMode::NoWrap,
        };
    }
    if should_apply(
        out,
        StandardProperty::WordBreak,
        legacy_winners,
        Some(Property::WordBreak),
    ) {
        resolved.text.word_break = match t.word_break {
            WordBreakVal::Normal | WordBreakVal::AutoPhrase => WordBreak::Normal,
            WordBreakVal::BreakAll => WordBreak::BreakAll,
            WordBreakVal::KeepAll => WordBreak::KeepAll,
        };
    }
    if should_apply(
        out,
        StandardProperty::OverflowWrap,
        legacy_winners,
        Some(Property::OverflowWrap),
    ) {
        resolved.text.overflow_wrap = match t.overflow_wrap {
            OverflowWrapVal::Normal => OverflowWrap::Normal,
            OverflowWrapVal::BreakWord => OverflowWrap::BreakWord,
            OverflowWrapVal::Anywhere => OverflowWrap::Anywhere,
        };
    }
}

fn overlay_effects_and_misc(
    out: &ResolveOutput,
    legacy_winners: LegacyWinners,
    resolved: &mut ResolvedStyle,
    declared_cursor: &mut Option<Cursor>,
) -> Option<CascadeTransform> {
    let w = out.written;
    if should_apply(
        out,
        StandardProperty::Cursor,
        legacy_winners,
        Some(Property::Cursor),
    ) {
        *declared_cursor = cursor_to_zenui(out.style.props.cursor);
    }
    let effects = out.style.effects.as_deref();
    let mut cascade_transform = None;
    if w.contains(StandardProperty::Transform)
        || w.contains(StandardProperty::Translate)
        || w.contains(StandardProperty::Scale)
        || w.contains(StandardProperty::Rotate)
    {
        if let Some(effects) = effects {
            // CSS Transforms 2 组合顺序：`translate` → `rotate` → `scale` → `transform` 声明列。
            let mut ops: Vec<Transform2dOp> = Vec::new();
            if let Some((lx, ly)) = effects.translate {
                ops.push(Transform2dOp::Translate(lx, ly));
            }
            if let Some(deg) = effects.rotate {
                ops.push(Transform2dOp::Rotate(deg));
            }
            if let Some((fx, fy)) = effects.scale {
                ops.push(Transform2dOp::Scale(fx, fy));
            }
            if let Some(list) = effects.transform_ops.as_deref() {
                ops.extend_from_slice(list);
            }
            if ops.is_empty() {
                resolved.transform = PaintTransform::IDENTITY;
            } else {
                resolved.transform =
                    try_pack_legacy_transform(&ops).unwrap_or(PaintTransform::IDENTITY);
                cascade_transform = Some(CascadeTransform::new(Arc::from(ops.into_boxed_slice())));
            }
        } else {
            resolved.transform = PaintTransform::IDENTITY;
        }
    }
    if w.contains(StandardProperty::TransitionDuration)
        || w.contains(StandardProperty::TransitionTimingFunction)
        || w.contains(StandardProperty::TransitionProperty)
    {
        if let Some(effects) = effects
            && effects.transition_duration.millis() > 0
            && effects.transition_property_mask != TransitionPropertyMask::NONE
        {
            let ms = effects.transition_duration.millis();
            let duration_ms = ms.clamp(0, i32::from(u16::MAX)) as u16;
            let easing = effects.transition_easing.unwrap_or(TransitionEasing::EASE);
            let to_permille = |f: zenui_style::cascade::FixedFactor| -> i16 {
                (f.to_f32() * 1000.0)
                    .round()
                    .clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16
            };
            let bezier = CubicBezier::new(
                to_permille(easing.x1),
                to_permille(easing.y1),
                to_permille(easing.x2),
                to_permille(easing.y2),
            );
            resolved.transition = Some(PaintTransition::with_properties(
                duration_ms,
                bezier,
                effects.transition_property_mask,
            ));
        } else {
            resolved.transition = None;
        }
    }
    if w.contains(StandardProperty::AnimationName) {
        resolved.animation =
            match effects.map_or(BuiltinAnimationVal::None, |e| e.builtin_animation) {
                BuiltinAnimationVal::None => LoopAnimation::None,
                BuiltinAnimationVal::Spin => LoopAnimation::Spin,
                BuiltinAnimationVal::Pulse => LoopAnimation::Pulse,
            };
    }
    cascade_transform
}

/// 仅当变换列无百分比/calc、顺序与 `T * R * S` 无损等价且缩放落在 `i16` 范围内时填充旧
/// [`PaintTransform`] 摘要；否则保留 `IDENTITY`，由 [`CascadeTransform`] 驱动精确矩阵求值。
fn try_pack_legacy_transform(ops: &[Transform2dOp]) -> Option<PaintTransform> {
    let mut stage = 0u8;
    let mut tx = 0.0_f32;
    let mut ty = 0.0_f32;
    let mut rot = 0.0_f32;
    let mut sx = 1.0_f32;
    let mut sy = 1.0_f32;
    for &op in ops {
        match op {
            Transform2dOp::Translate(LengthPercentage::Px(lx), LengthPercentage::Px(ly))
                if stage == 0 =>
            {
                tx += lx.to_f32_px();
                ty += ly.to_f32_px();
            }
            Transform2dOp::Rotate(deg) if stage <= 1 => {
                stage = 1;
                rot += deg.to_f64_deg() as f32;
            }
            Transform2dOp::Scale(fx, fy) if stage <= 2 => {
                stage = 2;
                sx *= fx.to_f32();
                sy *= fy.to_f32();
            }
            _ => return None,
        }
    }
    if sx.abs() > 32.0 || sy.abs() > 32.0 {
        return None;
    }
    let tx_fixed = (tx * 64.0).round().clamp(i32::MIN as f32, i32::MAX as f32) as i32;
    let ty_fixed = (ty * 64.0).round().clamp(i32::MIN as f32, i32::MAX as f32) as i32;
    let sx_fixed = (sx * 1000.0).round() as i16;
    let sy_fixed = (sy * 1000.0).round() as i16;
    let rot_fixed = (rot * 64.0).round().clamp(i32::MIN as f32, i32::MAX as f32) as i32;
    Some(PaintTransform::from_fixed(
        tx_fixed, ty_fixed, sx_fixed, sy_fixed, rot_fixed,
    ))
}

fn lp_to_taffy(lp: LengthPercentage, calcs: &mut CalcArena) -> TaffyLP {
    match lp {
        LengthPercentage::Px(px) => TaffyLP::length(px.to_f32_px()),
        LengthPercentage::Percent(pct) => TaffyLP::percent(pct.to_f32_ratio()),
        LengthPercentage::Calc { percent, px } => TaffyLP::calc(calcs.intern(CalcEntry::Linear {
            px_raw: px.raw(),
            percent_raw: percent.raw(),
        })),
        LengthPercentage::Math(id) => TaffyLP::calc(calcs.intern(CalcEntry::Math(id))),
    }
}

fn lpa_to_taffy(lpa: LengthPercentageOrAuto, calcs: &mut CalcArena) -> TaffyLPA {
    match lpa {
        LengthPercentageOrAuto::Auto => TaffyLPA::AUTO,
        LengthPercentageOrAuto::Value(lp) => match lp {
            LengthPercentage::Px(px) => TaffyLPA::length(px.to_f32_px()),
            LengthPercentage::Percent(pct) => TaffyLPA::percent(pct.to_f32_ratio()),
            LengthPercentage::Calc { percent, px } => {
                TaffyLPA::calc(calcs.intern(CalcEntry::Linear {
                    px_raw: px.raw(),
                    percent_raw: percent.raw(),
                }))
            }
            LengthPercentage::Math(id) => TaffyLPA::calc(calcs.intern(CalcEntry::Math(id))),
        },
    }
}

fn size_to_taffy(val: SizeValue, calcs: &mut CalcArena) -> Dimension {
    match val {
        SizeValue::Auto
        | SizeValue::None
        | SizeValue::MinContent
        | SizeValue::MaxContent
        | SizeValue::FitContent
        | SizeValue::Stretch => Dimension::AUTO,
        SizeValue::Length(lp) => match lp {
            LengthPercentage::Px(px) => Dimension::length(px.to_f32_px()),
            LengthPercentage::Percent(pct) => Dimension::percent(pct.to_f32_ratio()),
            LengthPercentage::Calc { percent, px } => {
                Dimension::calc(calcs.intern(CalcEntry::Linear {
                    px_raw: px.raw(),
                    percent_raw: percent.raw(),
                }))
            }
            LengthPercentage::Math(id) => Dimension::calc(calcs.intern(CalcEntry::Math(id))),
        },
    }
}

fn size_to_lpa(val: SizeValue, calcs: &mut CalcArena) -> TaffyLPA {
    match val {
        SizeValue::Auto
        | SizeValue::None
        | SizeValue::MinContent
        | SizeValue::MaxContent
        | SizeValue::FitContent
        | SizeValue::Stretch => TaffyLPA::AUTO,
        SizeValue::Length(lp) => lpa_to_taffy(LengthPercentageOrAuto::Value(lp), calcs),
    }
}

fn align_items_to_taffy(v: AlignVal) -> AlignItems {
    match v {
        AlignVal::Normal | AlignVal::Auto => AlignItems::NORMAL,
        AlignVal::Stretch => AlignItems::STRETCH,
        AlignVal::Center => AlignItems::CENTER,
        AlignVal::Start | AlignVal::Left => AlignItems::START,
        AlignVal::End | AlignVal::Right => AlignItems::END,
        AlignVal::SelfStart => AlignItems::SELF_START,
        AlignVal::SelfEnd => AlignItems::SELF_END,
        AlignVal::FlexStart => AlignItems::FLEX_START,
        AlignVal::FlexEnd => AlignItems::FLEX_END,
        AlignVal::Baseline | AlignVal::FirstBaseline | AlignVal::LastBaseline => {
            AlignItems::BASELINE
        }
        AlignVal::SpaceBetween | AlignVal::SpaceAround | AlignVal::SpaceEvenly => {
            AlignItems::NORMAL
        }
    }
}

fn align_self_to_taffy(v: AlignVal) -> Option<TaffyAlignSelf> {
    match v {
        AlignVal::Auto => None,
        other => Some(align_items_to_taffy(other)),
    }
}

fn justify_items_to_taffy(v: AlignVal) -> JustifyItems {
    align_items_to_taffy(v)
}

fn justify_self_to_taffy(v: AlignVal) -> Option<JustifySelf> {
    align_self_to_taffy(v)
}

fn align_content_to_taffy(v: AlignVal) -> AlignContent {
    match v {
        AlignVal::Normal | AlignVal::Auto => AlignContent::NORMAL,
        AlignVal::Stretch => AlignContent::STRETCH,
        AlignVal::Center => AlignContent::CENTER,
        AlignVal::Start | AlignVal::SelfStart | AlignVal::Left => AlignContent::START,
        AlignVal::End | AlignVal::SelfEnd | AlignVal::Right => AlignContent::END,
        AlignVal::FlexStart => AlignContent::FLEX_START,
        AlignVal::FlexEnd => AlignContent::FLEX_END,
        AlignVal::SpaceBetween => AlignContent::SPACE_BETWEEN,
        AlignVal::SpaceAround => AlignContent::SPACE_AROUND,
        AlignVal::SpaceEvenly => AlignContent::SPACE_EVENLY,
        AlignVal::Baseline | AlignVal::FirstBaseline | AlignVal::LastBaseline => {
            AlignContent::NORMAL
        }
    }
}

fn justify_content_to_taffy(v: AlignVal) -> JustifyContent {
    align_content_to_taffy(v)
}

fn grid_entry_to_taffy(
    entry: &GridTrackEntry,
    calcs: &mut CalcArena,
) -> GridTemplateComponent<String> {
    match entry {
        GridTrackEntry::Single(size) => {
            GridTemplateComponent::Single(grid_track_size_to_taffy(*size, calcs))
        }
        GridTrackEntry::Repeat { count, tracks } => {
            let rep_count = match *count {
                GridRepeatCount::Count(n) => RepetitionCount::Count(n.max(1)),
                GridRepeatCount::AutoFill => RepetitionCount::AutoFill,
                GridRepeatCount::AutoFit => RepetitionCount::AutoFit,
            };
            let converted: Vec<TrackSizingFunction> = tracks
                .iter()
                .map(|t| grid_track_size_to_taffy(*t, calcs))
                .collect();
            GridTemplateComponent::Repeat(GridTemplateRepetition {
                count: rep_count,
                tracks: converted,
                line_names: Vec::new(),
            })
        }
    }
}

fn grid_track_size_to_taffy(size: GridTrackSize, calcs: &mut CalcArena) -> TrackSizingFunction {
    match size {
        GridTrackSize::Breadth(b) => match b {
            GridTrackBreadth::Fr(fr) => TrackSizingFunction::from_fr(fr.to_f32().max(0.0)),
            GridTrackBreadth::Auto => TrackSizingFunction::AUTO,
            GridTrackBreadth::MinContent => TrackSizingFunction::MIN_CONTENT,
            GridTrackBreadth::MaxContent => TrackSizingFunction::MAX_CONTENT,
            other => TrackSizingFunction {
                min: min_breadth_to_taffy(other, calcs),
                max: max_breadth_to_taffy(other, calcs),
            },
        },
        GridTrackSize::MinMax(min_b, max_b) => TrackSizingFunction {
            min: min_breadth_to_taffy(min_b, calcs),
            max: max_breadth_to_taffy(max_b, calcs),
        },
        GridTrackSize::FitContent(lp) => TrackSizingFunction {
            min: MinTrackSizingFunction::AUTO,
            max: match lp {
                LengthPercentage::Px(px) => MaxTrackSizingFunction::fit_content_px(px.to_f32_px()),
                LengthPercentage::Percent(pct) => {
                    MaxTrackSizingFunction::fit_content_percent(pct.to_f32_ratio())
                }
                LengthPercentage::Calc { percent, px } => {
                    MaxTrackSizingFunction::fit_content_calc(calcs.intern(CalcEntry::Linear {
                        px_raw: px.raw(),
                        percent_raw: percent.raw(),
                    }))
                }
                LengthPercentage::Math(id) => {
                    MaxTrackSizingFunction::fit_content_calc(calcs.intern(CalcEntry::Math(id)))
                }
            },
        },
    }
}

fn min_breadth_to_taffy(b: GridTrackBreadth, calcs: &mut CalcArena) -> MinTrackSizingFunction {
    match b {
        GridTrackBreadth::Px(px) => MinTrackSizingFunction::from_length(px.to_f32_px()),
        GridTrackBreadth::Percent(pct) => MinTrackSizingFunction::percent(pct.to_f32_ratio()),
        GridTrackBreadth::Calc { percent, px } => {
            MinTrackSizingFunction::calc(calcs.intern(CalcEntry::Linear {
                px_raw: px.raw(),
                percent_raw: percent.raw(),
            }))
        }
        GridTrackBreadth::Math(id) => {
            MinTrackSizingFunction::calc(calcs.intern(CalcEntry::Math(id)))
        }
        GridTrackBreadth::Auto | GridTrackBreadth::Fr(_) => MinTrackSizingFunction::AUTO,
        GridTrackBreadth::MinContent => MinTrackSizingFunction::MIN_CONTENT,
        GridTrackBreadth::MaxContent => MinTrackSizingFunction::MAX_CONTENT,
    }
}

fn max_breadth_to_taffy(b: GridTrackBreadth, calcs: &mut CalcArena) -> MaxTrackSizingFunction {
    match b {
        GridTrackBreadth::Px(px) => MaxTrackSizingFunction::from_length(px.to_f32_px()),
        GridTrackBreadth::Percent(pct) => MaxTrackSizingFunction::percent(pct.to_f32_ratio()),
        GridTrackBreadth::Calc { percent, px } => {
            MaxTrackSizingFunction::calc(calcs.intern(CalcEntry::Linear {
                px_raw: px.raw(),
                percent_raw: percent.raw(),
            }))
        }
        GridTrackBreadth::Math(id) => {
            MaxTrackSizingFunction::calc(calcs.intern(CalcEntry::Math(id)))
        }
        GridTrackBreadth::Fr(fr) => MaxTrackSizingFunction::from_fr(fr.to_f32().max(0.0)),
        GridTrackBreadth::Auto => MaxTrackSizingFunction::AUTO,
        GridTrackBreadth::MinContent => MaxTrackSizingFunction::MIN_CONTENT,
        GridTrackBreadth::MaxContent => MaxTrackSizingFunction::MAX_CONTENT,
    }
}

fn grid_line_to_taffy(line: GridLinePlacement) -> GridPlacement<String> {
    match line {
        GridLinePlacement::Auto => GridPlacement::Auto,
        GridLinePlacement::Line(n) => GridPlacement::Line(n.into()),
        GridLinePlacement::Span(n) => GridPlacement::Span(n.max(1)),
    }
}

fn overflow_to_zenui(v: OverflowVal) -> Overflow {
    match v {
        OverflowVal::Visible => Overflow::Visible,
        OverflowVal::Hidden | OverflowVal::Clip => Overflow::Hidden,
        OverflowVal::Scroll => Overflow::Scroll,
        OverflowVal::Auto => Overflow::Auto,
    }
}

fn align_x_from_lp(lp: LengthPercentage) -> ImageAlignX {
    match lp {
        LengthPercentage::Percent(p) => {
            let r = p.to_f32_ratio();
            if r <= 0.25 {
                ImageAlignX::Left
            } else if r >= 0.75 {
                ImageAlignX::Right
            } else {
                ImageAlignX::Center
            }
        }
        LengthPercentage::Px(px) => {
            if px.to_f32_px() <= 0.0 {
                ImageAlignX::Left
            } else {
                ImageAlignX::Center
            }
        }
        _ => ImageAlignX::Center,
    }
}

fn align_y_from_lp(lp: LengthPercentage) -> ImageAlignY {
    match lp {
        LengthPercentage::Percent(p) => {
            let r = p.to_f32_ratio();
            if r <= 0.25 {
                ImageAlignY::Start
            } else if r >= 0.75 {
                ImageAlignY::End
            } else {
                ImageAlignY::Center
            }
        }
        LengthPercentage::Px(px) => {
            if px.to_f32_px() <= 0.0 {
                ImageAlignY::Start
            } else {
                ImageAlignY::Center
            }
        }
        _ => ImageAlignY::Center,
    }
}

fn cursor_to_zenui(v: CursorVal) -> Option<Cursor> {
    match v {
        CursorVal::Auto => None,
        CursorVal::Default => Some(Cursor::Default),
        CursorVal::Text | CursorVal::VerticalText => Some(Cursor::Text),
        CursorVal::Pointer => Some(Cursor::Pointer),
        CursorVal::Grab => Some(Cursor::Grab),
        CursorVal::Grabbing => Some(Cursor::Grabbing),
        CursorVal::EwResize | CursorVal::ColResize => Some(Cursor::ResizeHorizontal),
        CursorVal::NsResize | CursorVal::RowResize => Some(Cursor::ResizeVertical),
        CursorVal::NotAllowed | CursorVal::NoDrop => Some(Cursor::NotAllowed),
        _ => Some(Cursor::Default),
    }
}
