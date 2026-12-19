//! 级联计算值到 Taffy 布局类型与场景绘制类型的纯值转换辅助。

use std::sync::Arc;

use taffy::prelude::{
    AlignContent, AlignItems, AlignSelf as TaffyAlignSelf, Dimension, Display as TaffyDisplay,
    FlexDirection as TaffyFlexDirection, FlexWrap as TaffyFlexWrap, FromFr, FromLength,
    GridAutoFlow as TaffyGridAutoFlow, GridPlacement, JustifyContent, JustifyItems, JustifySelf,
    LengthPercentage as TaffyLP, LengthPercentageAuto as TaffyLPA, MaxTrackSizingFunction,
    MinTrackSizingFunction, Position as TaffyPosition, Style as TaffyStyle, TaffyAuto,
    TaffyMaxContent, TaffyMinContent, TrackSizingFunction,
};
use taffy::style::{
    BoxSizing as TaffyBoxSizing, Clear as TaffyClear, ExpandedDimension, ExpandedLengthPercentage,
    ExpandedLengthPercentageAuto, Float as TaffyFloat, GridTemplateArea, GridTemplateAreas,
    GridTemplateComponent, GridTemplateRepetition, Overflow as TaffyOverflow, RepetitionCount,
};
use zenui_style::cascade::{
    AlignVal, AspectRatioVal, BorderStyleVal, BoxShadowLayer, BoxSizingVal, BuiltinAnimationVal,
    CascadeDirection, ClearVal, ColorRgba, ComputedStyle, CursorVal, DisplayVal, Effects, FixedDeg,
    FixedFactor, FixedMs, FixedPercent, FixedPx, FlexDirectionVal, FlexWrapVal, FloatVal, GapVal,
    GridAutoFlowVal, GridLineNameList, GridLinePlacement, GridRepeatCount, GridTemplateAreasVal,
    GridTrackBreadth, GridTrackEntry, GridTrackSize, GridTracks, LengthPercentage,
    LengthPercentageOrAuto, ObjectFitVal, ObjectPositionVal, OverflowVal, OverflowWrapVal,
    PositionVal, ResolveOutput, ScrollbarWidthVal, SizeValue, SpacingVal, StandardProperty,
    TextAlignVal, TextDecorationLineFlags, TextOverflowVal, TextWrapModeVal, Transform2dOp,
    TransitionEasing, WordBreakVal, WrittenProperties, ZIndexVal,
};
use zenui_style::{
    BorderStyle, Color, Cursor, ImageAlignX, ImageAlignY, LoopAnimation, ObjectFit, Overflow,
    OverflowWrap, PaintTransform, Property, TextAlign, TextDecoration, TextOverflow, TextWrapMode,
    WordBreak,
};

use super::style::{LegacyWinners, ResolvedStyle};
use crate::layout::calc_tree::{CalcArena, CalcEntry};

/// 按 `PaintMatrix::from_transform`（`T * R * S`）顺序把旧 [`PaintTransform`] 展开为级联变换操作。
pub(super) fn append_legacy_transform_ops(tf: PaintTransform, ops: &mut Vec<Transform2dOp>) {
    let tx = tf.translate_x();
    let ty = tf.translate_y();
    if tx != 0.0 || ty != 0.0 {
        ops.push(Transform2dOp::Translate(
            LengthPercentage::Px(FixedPx::from_f64_px(f64::from(tx))),
            LengthPercentage::Px(FixedPx::from_f64_px(f64::from(ty))),
        ));
    }
    let rot = tf.rotate_degrees();
    if rot != 0.0 {
        ops.push(Transform2dOp::Rotate(FixedDeg::from_f64_deg(f64::from(
            rot,
        ))));
    }
    let sx = tf.scale_x();
    let sy = tf.scale_y();
    if (sx - 1.0).abs() > 1e-6 || (sy - 1.0).abs() > 1e-6 {
        ops.push(Transform2dOp::Scale(
            FixedFactor::from_f64(f64::from(sx)),
            FixedFactor::from_f64(f64::from(sy)),
        ));
    }
}

/// 仅当变换列无百分比/calc、顺序与 `T * R * S` 无损等价且缩放落在 `i16` 范围内时填充旧
/// [`PaintTransform`] 摘要；否则保留 `IDENTITY`，由 `CascadeTransform` 驱动精确矩阵求值。
pub(super) fn try_pack_legacy_transform(ops: &[Transform2dOp]) -> Option<PaintTransform> {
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
    let exact = ((tx_fixed as f32 / 64.0) - tx).abs() < 1e-4
        && ((ty_fixed as f32 / 64.0) - ty).abs() < 1e-4
        && ((f32::from(sx_fixed) / 1000.0) - sx).abs() < 1e-4
        && ((f32::from(sy_fixed) / 1000.0) - sy).abs() < 1e-4
        && ((rot_fixed as f32 / 64.0) - rot).abs() < 1e-4;
    if !exact {
        return None;
    }
    Some(PaintTransform::from_fixed(
        tx_fixed, ty_fixed, sx_fixed, sy_fixed, rot_fixed,
    ))
}

pub(super) fn lp_to_taffy(lp: LengthPercentage, calcs: &mut CalcArena) -> TaffyLP {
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

pub(super) fn lpa_to_taffy(lpa: LengthPercentageOrAuto, calcs: &mut CalcArena) -> TaffyLPA {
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

pub(super) fn size_to_taffy(val: SizeValue, calcs: &mut CalcArena) -> Dimension {
    match val {
        SizeValue::Auto | SizeValue::None => Dimension::AUTO,
        SizeValue::MinContent => Dimension::min_content(),
        SizeValue::MaxContent => Dimension::max_content(),
        SizeValue::FitContent => Dimension::fit_content(),
        SizeValue::Stretch => Dimension::stretch(),
        SizeValue::Content => Dimension::content(),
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

pub(super) fn size_to_lpa(val: SizeValue, calcs: &mut CalcArena) -> TaffyLPA {
    match val {
        SizeValue::Auto
        | SizeValue::None
        | SizeValue::MinContent
        | SizeValue::MaxContent
        | SizeValue::FitContent
        | SizeValue::Stretch
        | SizeValue::Content => TaffyLPA::AUTO,
        SizeValue::Length(lp) => lpa_to_taffy(LengthPercentageOrAuto::Value(lp), calcs),
    }
}

pub(super) const fn box_sizing_to_taffy(v: BoxSizingVal) -> TaffyBoxSizing {
    match v {
        BoxSizingVal::BorderBox => TaffyBoxSizing::BorderBox,
        BoxSizingVal::ContentBox => TaffyBoxSizing::ContentBox,
    }
}

pub(super) const fn float_to_taffy(v: FloatVal, dir: CascadeDirection) -> TaffyFloat {
    match v {
        FloatVal::None => TaffyFloat::None,
        FloatVal::Left => TaffyFloat::Left,
        FloatVal::Right => TaffyFloat::Right,
        FloatVal::InlineStart => match dir {
            CascadeDirection::Ltr => TaffyFloat::Left,
            CascadeDirection::Rtl => TaffyFloat::Right,
        },
        FloatVal::InlineEnd => match dir {
            CascadeDirection::Ltr => TaffyFloat::Right,
            CascadeDirection::Rtl => TaffyFloat::Left,
        },
    }
}

pub(super) const fn clear_to_taffy(v: ClearVal, dir: CascadeDirection) -> TaffyClear {
    match v {
        ClearVal::None => TaffyClear::None,
        ClearVal::Left => TaffyClear::Left,
        ClearVal::Right => TaffyClear::Right,
        ClearVal::Both => TaffyClear::Both,
        ClearVal::InlineStart => match dir {
            CascadeDirection::Ltr => TaffyClear::Left,
            CascadeDirection::Rtl => TaffyClear::Right,
        },
        ClearVal::InlineEnd => match dir {
            CascadeDirection::Ltr => TaffyClear::Right,
            CascadeDirection::Rtl => TaffyClear::Left,
        },
    }
}

pub(super) const fn overflow_to_taffy(v: Overflow) -> TaffyOverflow {
    match v {
        Overflow::Visible => TaffyOverflow::Visible,
        Overflow::Hidden => TaffyOverflow::Hidden,
        Overflow::Clip => TaffyOverflow::Clip,
        Overflow::Scroll | Overflow::Auto => TaffyOverflow::Scroll,
    }
}

pub(super) fn align_items_to_taffy(v: AlignVal) -> AlignItems {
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

pub(super) fn align_self_to_taffy(v: AlignVal) -> Option<TaffyAlignSelf> {
    match v {
        AlignVal::Auto => None,
        other => Some(align_items_to_taffy(other)),
    }
}

pub(super) fn justify_items_to_taffy(v: AlignVal, dir: CascadeDirection) -> JustifyItems {
    let rtl = dir == CascadeDirection::Rtl;
    match v {
        AlignVal::Left => {
            if rtl {
                JustifyItems::END
            } else {
                JustifyItems::START
            }
        }
        AlignVal::Right => {
            if rtl {
                JustifyItems::START
            } else {
                JustifyItems::END
            }
        }
        other => align_items_to_taffy(other),
    }
}

pub(super) fn justify_self_to_taffy(
    v: AlignVal,
    parent_dir: CascadeDirection,
) -> Option<JustifySelf> {
    match v {
        AlignVal::Auto => None,
        other => Some(justify_items_to_taffy(other, parent_dir)),
    }
}

pub(super) fn align_content_to_taffy(v: AlignVal) -> AlignContent {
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

pub(super) fn justify_content_to_taffy(
    v: AlignVal,
    dir: CascadeDirection,
    vertical_main_axis: bool,
) -> JustifyContent {
    let rtl = dir == CascadeDirection::Rtl;
    match v {
        AlignVal::Left if vertical_main_axis => JustifyContent::START,
        AlignVal::Right if vertical_main_axis => JustifyContent::START,
        AlignVal::Left => {
            if rtl {
                JustifyContent::END
            } else {
                JustifyContent::START
            }
        }
        AlignVal::Right => {
            if rtl {
                JustifyContent::START
            } else {
                JustifyContent::END
            }
        }
        other => align_content_to_taffy(other),
    }
}

pub(super) fn grid_entry_to_taffy(
    entry: &GridTrackEntry,
    calcs: &mut CalcArena,
) -> GridTemplateComponent<String> {
    match entry {
        GridTrackEntry::Single(size) => {
            GridTemplateComponent::Single(grid_track_size_to_taffy(*size, calcs))
        }
        GridTrackEntry::Repeat {
            count,
            tracks,
            line_names,
        } => {
            let rep_count = match *count {
                GridRepeatCount::Count(n) => RepetitionCount::Count(n.max(1)),
                GridRepeatCount::AutoFill => RepetitionCount::AutoFill,
                GridRepeatCount::AutoFit => RepetitionCount::AutoFit,
            };
            let converted: Vec<TrackSizingFunction> = tracks
                .iter()
                .map(|t| grid_track_size_to_taffy(*t, calcs))
                .collect();
            let converted_names = grid_line_names_to_taffy(line_names);
            GridTemplateComponent::Repeat(GridTemplateRepetition {
                count: rep_count,
                tracks: converted,
                line_names: converted_names,
            })
        }
    }
}

pub(super) fn grid_track_size_to_taffy(
    size: GridTrackSize,
    calcs: &mut CalcArena,
) -> TrackSizingFunction {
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

pub(super) fn grid_line_names_to_taffy(names: &GridLineNameList) -> Vec<Vec<String>> {
    if names.is_empty() {
        return Vec::new();
    }
    names
        .iter()
        .map(|set| set.iter().map(|s| s.to_string()).collect())
        .collect()
}

pub(super) fn grid_areas_to_taffy(areas: &GridTemplateAreasVal) -> GridTemplateAreas<String> {
    GridTemplateAreas {
        areas: areas
            .areas
            .iter()
            .map(|rect| GridTemplateArea {
                name: rect.name.to_string(),
                row_start: rect.row_start,
                row_end: rect.row_end,
                column_start: rect.column_start,
                column_end: rect.column_end,
            })
            .collect(),
        row_count: areas.row_count,
        column_count: areas.column_count,
    }
}

pub(super) fn grid_line_to_taffy(line: &GridLinePlacement) -> GridPlacement<String> {
    match line {
        GridLinePlacement::Auto => GridPlacement::Auto,
        GridLinePlacement::Line(n) => GridPlacement::Line((*n).into()),
        GridLinePlacement::Span(n) => GridPlacement::Span((*n).max(1)),
        GridLinePlacement::NamedLine(name, idx) => GridPlacement::NamedLine(name.to_string(), *idx),
        GridLinePlacement::NamedSpan(name, n) => GridPlacement::NamedSpan(name.to_string(), *n),
    }
}

pub(super) fn overflow_to_zenui(v: OverflowVal) -> Overflow {
    match v {
        OverflowVal::Visible => Overflow::Visible,
        OverflowVal::Hidden => Overflow::Hidden,
        OverflowVal::Clip => Overflow::Clip,
        OverflowVal::Scroll => Overflow::Scroll,
        OverflowVal::Auto => Overflow::Auto,
    }
}

pub(super) fn align_x_from_lp(lp: LengthPercentage) -> ImageAlignX {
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

pub(super) fn align_y_from_lp(lp: LengthPercentage) -> ImageAlignY {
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

pub(super) fn cursor_to_zenui(v: CursorVal) -> Option<Cursor> {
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

/// 判断旧 `StyleList` 中因缺失主题令牌而延后的属性是否已被级联 `utilities` 以上写入或回退完全覆盖。
pub(super) fn legacy_property_superseded_by_cascade(prop: Property, out: &ResolveOutput) -> bool {
    let targets: &[StandardProperty] = match prop {
        Property::PaddingX => &[
            StandardProperty::PaddingLeft,
            StandardProperty::PaddingRight,
        ],
        Property::PaddingY => &[
            StandardProperty::PaddingTop,
            StandardProperty::PaddingBottom,
        ],
        Property::PaddingTop => &[StandardProperty::PaddingTop],
        Property::PaddingRight => &[StandardProperty::PaddingRight],
        Property::PaddingBottom => &[StandardProperty::PaddingBottom],
        Property::PaddingLeft => &[StandardProperty::PaddingLeft],
        Property::Gap => &[StandardProperty::RowGap, StandardProperty::ColumnGap],
        Property::RowGap => &[StandardProperty::RowGap],
        Property::ColumnGap => &[StandardProperty::ColumnGap],
        Property::Width => &[StandardProperty::Width],
        Property::Height => &[StandardProperty::Height],
        Property::MinWidth => &[StandardProperty::MinWidth],
        Property::MinHeight => &[StandardProperty::MinHeight],
        Property::MaxWidth => &[StandardProperty::MaxWidth],
        Property::MaxHeight => &[StandardProperty::MaxHeight],
        Property::InsetTop => &[StandardProperty::Top],
        Property::InsetRight => &[StandardProperty::Right],
        Property::InsetBottom => &[StandardProperty::Bottom],
        Property::InsetLeft => &[StandardProperty::Left],
        Property::GridTemplateColumns => &[StandardProperty::GridTemplateColumns],
        Property::GridTemplateRows => &[StandardProperty::GridTemplateRows],
        Property::GridAutoColumns => &[StandardProperty::GridAutoColumns],
        Property::GridAutoRows => &[StandardProperty::GridAutoRows],
        Property::Radius => &[
            StandardProperty::BorderTopLeftRadius,
            StandardProperty::BorderTopRightRadius,
            StandardProperty::BorderBottomRightRadius,
            StandardProperty::BorderBottomLeftRadius,
        ],
        Property::ZIndex => &[StandardProperty::ZIndex],
        Property::ScrollbarWidth => &[StandardProperty::ScrollbarWidth],
        Property::FontSize => &[StandardProperty::FontSize],
        Property::FontWeight => &[StandardProperty::FontWeight],
        Property::LineHeight => &[StandardProperty::LineHeight],
        Property::LetterSpacing => &[StandardProperty::LetterSpacing],
        Property::BorderWidth => &[
            StandardProperty::BorderTopWidth,
            StandardProperty::BorderRightWidth,
            StandardProperty::BorderBottomWidth,
            StandardProperty::BorderLeftWidth,
        ],
        Property::BorderTop => &[StandardProperty::BorderTopWidth],
        Property::BorderRight => &[StandardProperty::BorderRightWidth],
        Property::BorderBottom => &[StandardProperty::BorderBottomWidth],
        Property::BorderLeft => &[StandardProperty::BorderLeftWidth],
        Property::IconStroke => &[StandardProperty::StrokeWidth],
        Property::OutlineWidth => &[StandardProperty::OutlineWidth],
        Property::OutlineOffset => &[StandardProperty::OutlineOffset],
        Property::Background => &[StandardProperty::BackgroundColor],
        Property::TextColor => &[StandardProperty::Color],
        Property::BorderColor => &[
            StandardProperty::BorderTopColor,
            StandardProperty::BorderRightColor,
            StandardProperty::BorderBottomColor,
            StandardProperty::BorderLeftColor,
        ],
        Property::OutlineColor => &[StandardProperty::OutlineColor],
        Property::Shadow => &[StandardProperty::BoxShadow],
        Property::Opacity => &[StandardProperty::Opacity],
        Property::Transform => &[StandardProperty::Transform],
        Property::Transition => &[
            StandardProperty::TransitionDuration,
            StandardProperty::TransitionTimingFunction,
        ],
        _ => &[],
    };
    !targets.is_empty()
        && targets.iter().all(|&sp| {
            out.written_utilities_or_above.contains(sp)
                || out.reverted_utilities_or_above.contains(sp)
        })
}

fn taffy_lp_to_cascade(v: TaffyLP) -> Option<LengthPercentage> {
    match v.expand() {
        ExpandedLengthPercentage::Length(px) => {
            Some(LengthPercentage::Px(FixedPx::from_f64_px(f64::from(px))))
        }
        ExpandedLengthPercentage::Percent(r) => Some(LengthPercentage::Percent(
            FixedPercent::from_f64_percent(f64::from(r) * 100.0),
        )),
        _ => None,
    }
}

fn taffy_lpa_to_cascade(v: TaffyLPA) -> Option<LengthPercentageOrAuto> {
    match v.expand() {
        ExpandedLengthPercentageAuto::Auto => Some(LengthPercentageOrAuto::Auto),
        ExpandedLengthPercentageAuto::Length(px) => Some(LengthPercentageOrAuto::Value(
            LengthPercentage::Px(FixedPx::from_f64_px(f64::from(px))),
        )),
        ExpandedLengthPercentageAuto::Percent(r) => Some(LengthPercentageOrAuto::Value(
            LengthPercentage::Percent(FixedPercent::from_f64_percent(f64::from(r) * 100.0)),
        )),
        _ => None,
    }
}

fn taffy_dim_to_size(v: Dimension, is_max: bool) -> Option<SizeValue> {
    match v.expand() {
        ExpandedDimension::Auto => Some(if is_max {
            SizeValue::None
        } else {
            SizeValue::Auto
        }),
        ExpandedDimension::Length(px) => Some(SizeValue::Length(LengthPercentage::Px(
            FixedPx::from_f64_px(f64::from(px)),
        ))),
        ExpandedDimension::Percent(r) => Some(SizeValue::Length(LengthPercentage::Percent(
            FixedPercent::from_f64_percent(f64::from(r) * 100.0),
        ))),
        _ => None,
    }
}

fn taffy_align_items_to_cascade(v: AlignItems) -> AlignVal {
    if v == AlignItems::START {
        AlignVal::Start
    } else if v == AlignItems::END {
        AlignVal::End
    } else if v == AlignItems::FLEX_START {
        AlignVal::FlexStart
    } else if v == AlignItems::FLEX_END {
        AlignVal::FlexEnd
    } else if v == AlignItems::CENTER {
        AlignVal::Center
    } else if v == AlignItems::BASELINE {
        AlignVal::Baseline
    } else if v == AlignItems::STRETCH {
        AlignVal::Stretch
    } else if v == AlignItems::SELF_START {
        AlignVal::SelfStart
    } else if v == AlignItems::SELF_END {
        AlignVal::SelfEnd
    } else {
        AlignVal::Normal
    }
}

fn taffy_justify_content_to_cascade(v: JustifyContent) -> AlignVal {
    if v == JustifyContent::START {
        AlignVal::Start
    } else if v == JustifyContent::END {
        AlignVal::End
    } else if v == JustifyContent::FLEX_START {
        AlignVal::FlexStart
    } else if v == JustifyContent::FLEX_END {
        AlignVal::FlexEnd
    } else if v == JustifyContent::CENTER {
        AlignVal::Center
    } else if v == JustifyContent::STRETCH {
        AlignVal::Stretch
    } else if v == JustifyContent::SPACE_BETWEEN {
        AlignVal::SpaceBetween
    } else if v == JustifyContent::SPACE_EVENLY {
        AlignVal::SpaceEvenly
    } else if v == JustifyContent::SPACE_AROUND {
        AlignVal::SpaceAround
    } else {
        AlignVal::Normal
    }
}

fn overflow_from_zenui(v: Overflow) -> OverflowVal {
    match v {
        Overflow::Visible => OverflowVal::Visible,
        Overflow::Hidden => OverflowVal::Hidden,
        Overflow::Clip => OverflowVal::Clip,
        Overflow::Scroll => OverflowVal::Scroll,
        Overflow::Auto => OverflowVal::Auto,
    }
}

fn cursor_from_zenui(v: Option<Cursor>) -> CursorVal {
    match v {
        None => CursorVal::Auto,
        Some(Cursor::Default) => CursorVal::Default,
        Some(Cursor::Text) => CursorVal::Text,
        Some(Cursor::Pointer) => CursorVal::Pointer,
        Some(Cursor::Grab) => CursorVal::Grab,
        Some(Cursor::Grabbing) => CursorVal::Grabbing,
        Some(Cursor::ResizeHorizontal) => CursorVal::EwResize,
        Some(Cursor::ResizeVertical) => CursorVal::NsResize,
        Some(Cursor::NotAllowed) => CursorVal::NotAllowed,
    }
}

fn taffy_track_to_cascade(track: &TrackSizingFunction) -> Option<GridTrackSize> {
    let min_b = match track.min.expand() {
        taffy::style::ExpandedMinTrackSizingFunction::Auto => GridTrackBreadth::Auto,
        taffy::style::ExpandedMinTrackSizingFunction::MinContent => GridTrackBreadth::MinContent,
        taffy::style::ExpandedMinTrackSizingFunction::MaxContent => GridTrackBreadth::MaxContent,
        taffy::style::ExpandedMinTrackSizingFunction::Length(px) => {
            GridTrackBreadth::Px(FixedPx::from_f64_px(f64::from(px)))
        }
        taffy::style::ExpandedMinTrackSizingFunction::Percent(r) => {
            GridTrackBreadth::Percent(FixedPercent::from_f64_percent(f64::from(r) * 100.0))
        }
        _ => return None,
    };
    let max_b = match track.max.expand() {
        taffy::style::ExpandedMaxTrackSizingFunction::Auto => GridTrackBreadth::Auto,
        taffy::style::ExpandedMaxTrackSizingFunction::MinContent => GridTrackBreadth::MinContent,
        taffy::style::ExpandedMaxTrackSizingFunction::MaxContent => GridTrackBreadth::MaxContent,
        taffy::style::ExpandedMaxTrackSizingFunction::Length(px) => {
            GridTrackBreadth::Px(FixedPx::from_f64_px(f64::from(px)))
        }
        taffy::style::ExpandedMaxTrackSizingFunction::Percent(r) => {
            GridTrackBreadth::Percent(FixedPercent::from_f64_percent(f64::from(r) * 100.0))
        }
        taffy::style::ExpandedMaxTrackSizingFunction::Fr(fr) => {
            GridTrackBreadth::Fr(FixedFactor::from_f64(f64::from(fr)))
        }
        _ => return None,
    };
    Some(if min_b == max_b {
        GridTrackSize::Breadth(min_b)
    } else if min_b == GridTrackBreadth::Auto && matches!(max_b, GridTrackBreadth::Fr(_)) {
        GridTrackSize::Breadth(max_b)
    } else {
        GridTrackSize::MinMax(min_b, max_b)
    })
}

fn taffy_grid_template_to_cascade(
    items: &[GridTemplateComponent<String>],
) -> Option<Arc<[GridTrackEntry]>> {
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        match item {
            GridTemplateComponent::Single(t) => {
                out.push(GridTrackEntry::Single(taffy_track_to_cascade(t)?));
            }
            GridTemplateComponent::Repeat(rep) => {
                let count = match rep.count {
                    RepetitionCount::Count(n) => GridRepeatCount::Count(n),
                    RepetitionCount::AutoFill => GridRepeatCount::AutoFill,
                    RepetitionCount::AutoFit => GridRepeatCount::AutoFit,
                };
                let mut tracks = Vec::with_capacity(rep.tracks.len());
                for t in &rep.tracks {
                    tracks.push(taffy_track_to_cascade(t)?);
                }
                out.push(GridTrackEntry::Repeat {
                    count,
                    tracks: Arc::from(tracks),
                    line_names: GridLineNameList::default(),
                });
            }
        }
    }
    Some(Arc::from(out))
}

fn taffy_grid_placement_to_cascade(p: &GridPlacement<String>) -> GridLinePlacement {
    match p {
        GridPlacement::Auto => GridLinePlacement::Auto,
        GridPlacement::Line(l) => GridLinePlacement::Line(l.as_i16()),
        GridPlacement::Span(n) => GridLinePlacement::Span(*n),
        GridPlacement::NamedLine(name, idx) => {
            GridLinePlacement::NamedLine(Arc::from(name.as_str()), *idx)
        }
        GridPlacement::NamedSpan(name, n) => {
            GridLinePlacement::NamedSpan(Arc::from(name.as_str()), *n)
        }
    }
}

/// 将旧 `StyleList` 通道胜出、但未进入 `LegacyCoexistence` 的已生效值投影回 `ComputedStyle`：
/// - 非继承属性（Bucket B）同时投影到 `primary` 与 `descendant`，使伪元素与子元素的 CSS-wide
///   `inherit` 均能读取源元素的最终已用值（且 `descendant` 变化驱动增量失效）；
/// - 继承属性（Bucket C）仅投影到 `primary`（绝不写入 `descendant`），确保伪元素继承源元素旧
///   `ClassList` 排版/光标/描边，同时严格保持 S01 旧属性不向普通子元素隐式继承的隔离契约。
#[allow(clippy::too_many_arguments)]
pub(super) fn project_legacy_winners_into_computed(
    written_utilities_or_above: WrittenProperties,
    reverted_utilities_or_above: WrittenProperties,
    legacy_winners: LegacyWinners,
    forced_auto: bool,
    style: &TaffyStyle,
    resolved: &ResolvedStyle,
    declared_cursor: Option<Cursor>,
    primary: &mut Arc<ComputedStyle>,
    descendant: &mut Arc<ComputedStyle>,
) {
    use StandardProperty as P;
    let legacy_won = |prop: StandardProperty, conflicts: &[Property]| -> bool {
        conflicts.iter().any(|&p| legacy_winners.contains(p))
            && !written_utilities_or_above.contains(prop)
            && !reverted_utilities_or_above.contains(prop)
    };
    let color_rgba = |c: Option<Color>| -> Option<ColorRgba> {
        match c? {
            Color::Literal(rgba) => Some(ColorRgba(rgba)),
            Color::Token(_) | Color::TokenAlpha(_, _) => None,
        }
    };

    struct LazyTargets<'a> {
        primary: &'a mut Arc<ComputedStyle>,
        descendant: &'a mut Arc<ComputedStyle>,
        shared_initial: bool,
        b_written: bool,
    }
    impl LazyTargets<'_> {
        fn write_b(&mut self, mut f: impl FnMut(&mut ComputedStyle)) {
            self.b_written = true;
            f(Arc::make_mut(self.primary));
            if !self.shared_initial {
                f(Arc::make_mut(self.descendant));
            }
        }
        fn finish_b(&mut self) {
            if self.b_written && self.shared_initial {
                *self.descendant = Arc::clone(self.primary);
            }
        }
        fn write_c(&mut self, mut f: impl FnMut(&mut ComputedStyle)) {
            f(Arc::make_mut(self.primary));
        }
    }

    let mut targets = LazyTargets {
        shared_initial: Arc::ptr_eq(primary, descendant),
        primary,
        descendant,
        b_written: false,
    };

    // --- Bucket B: 文本非继承 ---
    if legacy_won(P::TextDecorationLine, &[Property::TextDecoration]) {
        let dl = match resolved.text.decoration {
            TextDecoration::None => TextDecorationLineFlags::NONE,
            TextDecoration::Underline => TextDecorationLineFlags::UNDERLINE,
            TextDecoration::LineThrough => TextDecorationLineFlags::LINE_THROUGH,
        };
        targets.write_b(|t| t.text.text_decoration_line = dl);
    }
    if legacy_won(P::TextOverflow, &[Property::TextOverflow]) {
        let ov = match resolved.text.text_overflow {
            TextOverflow::Clip => TextOverflowVal::Clip,
            TextOverflow::Ellipsis => TextOverflowVal::Ellipsis,
        };
        targets.write_b(|t| t.text.text_overflow = ov);
    }
    if legacy_won(P::WebkitLineClamp, &[Property::LineClamp]) {
        let lc = resolved.text.line_clamp.unwrap_or(0);
        targets.write_b(|t| t.text.line_clamp = lc);
    }
    // --- Bucket B: 绘制颜色与特效（`forced-colors: active` + `forced-color-adjust: auto` 下不覆盖强制系统色） ---
    if !forced_auto
        && legacy_won(P::BackgroundColor, &[Property::Background])
        && let Some(rgba) = color_rgba(resolved.background)
    {
        targets.write_b(|t| {
            t.paint.background_color = rgba;
            t.clear_legacy_projected_color_slot(P::BackgroundColor);
        });
    }
    if !forced_auto && let Some(rgba) = color_rgba(resolved.border_color) {
        for sp in [
            P::BorderTopColor,
            P::BorderRightColor,
            P::BorderBottomColor,
            P::BorderLeftColor,
        ] {
            if legacy_won(sp, &[Property::BorderColor]) {
                targets.write_b(|t| {
                    match sp {
                        P::BorderTopColor => t.paint.border_color.top = rgba,
                        P::BorderRightColor => t.paint.border_color.right = rgba,
                        P::BorderBottomColor => t.paint.border_color.bottom = rgba,
                        P::BorderLeftColor => t.paint.border_color.left = rgba,
                        _ => {}
                    }
                    t.clear_legacy_projected_color_slot(sp);
                });
            }
        }
    }
    let bstyle = match resolved.border_style {
        BorderStyle::Solid => BorderStyleVal::Solid,
        BorderStyle::None => BorderStyleVal::None,
    };
    for sp in [
        P::BorderTopStyle,
        P::BorderRightStyle,
        P::BorderBottomStyle,
        P::BorderLeftStyle,
    ] {
        if legacy_won(sp, &[Property::BorderStyle]) {
            targets.write_b(|t| match sp {
                P::BorderTopStyle => t.paint.border_style.top = bstyle,
                P::BorderRightStyle => t.paint.border_style.right = bstyle,
                P::BorderBottomStyle => t.paint.border_style.bottom = bstyle,
                P::BorderLeftStyle => t.paint.border_style.left = bstyle,
                _ => {}
            });
        }
    }
    if !forced_auto
        && legacy_won(P::OutlineColor, &[Property::OutlineColor])
        && let Some(rgba) = color_rgba(resolved.outline_color)
    {
        targets.write_b(|t| {
            t.paint.outline_color = rgba;
            t.clear_legacy_projected_color_slot(P::OutlineColor);
        });
    }
    if legacy_won(P::OutlineOffset, &[Property::OutlineOffset]) {
        let off = FixedPx::from_f64_px(f64::from(resolved.outline_offset));
        targets.write_b(|t| t.paint.outline_offset = off);
    }
    let rad_lp = LengthPercentage::Px(if resolved.radius_full {
        FixedPx::MAX_CSS
    } else {
        FixedPx::from_f64_px(f64::from(resolved.radius))
    });
    for sp in [
        P::BorderTopLeftRadius,
        P::BorderTopRightRadius,
        P::BorderBottomRightRadius,
        P::BorderBottomLeftRadius,
    ] {
        if legacy_won(sp, &[Property::Radius]) {
            targets.write_b(|t| {
                match sp {
                    P::BorderTopLeftRadius => t.paint.border_radius.top_left = rad_lp,
                    P::BorderTopRightRadius => t.paint.border_radius.top_right = rad_lp,
                    P::BorderBottomRightRadius => t.paint.border_radius.bottom_right = rad_lp,
                    P::BorderBottomLeftRadius => t.paint.border_radius.bottom_left = rad_lp,
                    _ => {}
                }
                t.sync_border_radius_y_corner(sp, rad_lp);
            });
        }
    }
    if legacy_won(P::Opacity, &[Property::Opacity]) {
        let op = FixedFactor::from_f64(f64::from(resolved.opacity));
        targets.write_b(|t| t.paint.opacity = op);
    }
    if legacy_won(P::ZIndex, &[Property::ZIndex]) {
        let zi = resolved.z_index.map_or(ZIndexVal::Auto, ZIndexVal::Integer);
        targets.write_b(|t| t.layout.z_index = zi);
    }
    if legacy_won(P::OverflowX, &[Property::OverflowX]) {
        let ox = overflow_from_zenui(resolved.overflow_x);
        targets.write_b(|t| t.layout.overflow_x = ox);
    }
    if legacy_won(P::OverflowY, &[Property::OverflowY]) {
        let oy = overflow_from_zenui(resolved.overflow_y);
        targets.write_b(|t| t.layout.overflow_y = oy);
    }
    if legacy_won(P::ScrollbarWidth, &[Property::ScrollbarWidth]) {
        let sw = match resolved.scrollbar_width {
            Some(w) if w <= 0.0 => ScrollbarWidthVal::None,
            Some(w) if w <= 8.0 => ScrollbarWidthVal::Thin,
            _ => ScrollbarWidthVal::Auto,
        };
        targets.write_b(|t| t.props.scrollbar_width = sw);
    }
    if !forced_auto && legacy_won(P::BoxShadow, &[Property::Shadow]) {
        let bs: Option<Arc<[BoxShadowLayer]>> = resolved.shadow.map(|s| {
            Arc::from([BoxShadowLayer {
                inset: false,
                offset_x: FixedPx::from_f64_px(f64::from(s.offset_x())),
                offset_y: FixedPx::from_f64_px(f64::from(s.offset_y())),
                blur_radius: FixedPx::from_f64_px(f64::from(s.blur())),
                spread_radius: FixedPx::from_f64_px(f64::from(s.spread())),
                color: ColorRgba(s.color()),
            }])
        });
        targets.write_b(|t| {
            t.paint.box_shadow = bs.clone();
            t.clear_legacy_projected_color_slot(P::BoxShadow);
        });
    }
    if legacy_won(P::ObjectFit, &[Property::ObjectFit]) {
        let of = match resolved.object_fit {
            ObjectFit::Fill => ObjectFitVal::Fill,
            ObjectFit::Contain => ObjectFitVal::Contain,
            ObjectFit::Cover => ObjectFitVal::Cover,
            ObjectFit::None => ObjectFitVal::None,
            ObjectFit::ScaleDown => ObjectFitVal::ScaleDown,
        };
        targets.write_b(|t| t.paint.object_fit = of);
    }
    if legacy_won(
        P::ObjectPosition,
        &[Property::ObjectPositionX, Property::ObjectPositionY],
    ) {
        let rtl = resolved.direction == zenui_style::Direction::Rtl;
        let x_pct = match resolved.image_align_x {
            ImageAlignX::Left => 0.0,
            ImageAlignX::Right => 100.0,
            ImageAlignX::Start => {
                if rtl {
                    100.0
                } else {
                    0.0
                }
            }
            ImageAlignX::End => {
                if rtl {
                    0.0
                } else {
                    100.0
                }
            }
            ImageAlignX::Center => 50.0,
        };
        let y_pct = match resolved.image_align_y {
            ImageAlignY::Start => 0.0,
            ImageAlignY::Center => 50.0,
            ImageAlignY::End => 100.0,
        };
        let op = ObjectPositionVal {
            x: LengthPercentage::Percent(FixedPercent::from_f64_percent(x_pct)),
            y: LengthPercentage::Percent(FixedPercent::from_f64_percent(y_pct)),
        };
        targets.write_b(|t| {
            t.paint.object_position_val = op;
            t.paint.object_position = None;
        });
    }
    // --- Bucket B: 布局非继承 ---
    if legacy_won(P::Display, &[Property::Display]) {
        let d = match style.display {
            TaffyDisplay::Flex => DisplayVal::Flex,
            TaffyDisplay::Grid => DisplayVal::Grid,
            TaffyDisplay::Block => DisplayVal::Block,
            TaffyDisplay::FlowRoot => DisplayVal::FlowRoot,
            TaffyDisplay::None => DisplayVal::None,
        };
        targets.write_b(|t| t.layout.display = d);
    }
    if legacy_won(P::FlexDirection, &[Property::FlexDirection]) {
        let fd = match style.flex_direction {
            TaffyFlexDirection::Row => FlexDirectionVal::Row,
            TaffyFlexDirection::RowReverse => FlexDirectionVal::RowReverse,
            TaffyFlexDirection::Column => FlexDirectionVal::Column,
            TaffyFlexDirection::ColumnReverse => FlexDirectionVal::ColumnReverse,
        };
        targets.write_b(|t| t.layout.flex_direction = fd);
    }
    if legacy_won(P::FlexWrap, &[Property::FlexWrap]) {
        let fw = match style.flex_wrap {
            TaffyFlexWrap::NoWrap => FlexWrapVal::Nowrap,
            TaffyFlexWrap::Wrap | TaffyFlexWrap::Balance => FlexWrapVal::Wrap,
            TaffyFlexWrap::WrapReverse | TaffyFlexWrap::BalanceReverse => FlexWrapVal::WrapReverse,
        };
        targets.write_b(|t| t.layout.flex_wrap = fw);
    }
    if legacy_won(P::AlignItems, &[Property::AlignItems]) {
        let ai = taffy_align_items_to_cascade(style.align_items);
        targets.write_b(|t| t.layout.align_items = ai);
    }
    if legacy_won(P::AlignSelf, &[Property::AlignSelf]) {
        let align_self_val = style
            .align_self
            .map_or(AlignVal::Auto, taffy_align_items_to_cascade);
        targets.write_b(|t| t.layout.align_self = align_self_val);
    }
    if legacy_won(P::JustifyContent, &[Property::JustifyContent]) {
        let jc = taffy_justify_content_to_cascade(style.justify_content);
        targets.write_b(|t| t.layout.justify_content = jc);
    }
    if legacy_won(P::FlexGrow, &[Property::FlexGrow]) {
        let fg = FixedFactor::from_f64(f64::from(style.flex_grow));
        targets.write_b(|t| t.layout.flex_grow = fg);
    }
    if legacy_won(P::FlexShrink, &[Property::FlexShrink, Property::FlexGrow]) {
        let fs = FixedFactor::from_f64(f64::from(style.flex_shrink));
        targets.write_b(|t| t.layout.flex_shrink = fs);
    }
    if legacy_won(P::FlexBasis, &[Property::FlexGrow])
        && let Some(sz) = taffy_dim_to_size(style.flex_basis, false)
    {
        targets.write_b(|t| t.layout.flex_basis = sz);
    }
    if legacy_won(P::RowGap, &[Property::Gap, Property::RowGap])
        && let Some(lp) = taffy_lp_to_cascade(style.gap.height)
    {
        targets.write_b(|t| t.layout.row_gap = GapVal::Length(lp));
    }
    if legacy_won(P::ColumnGap, &[Property::Gap, Property::ColumnGap])
        && let Some(lp) = taffy_lp_to_cascade(style.gap.width)
    {
        targets.write_b(|t| t.layout.column_gap = GapVal::Length(lp));
    }
    for (sp, conflicts, raw_lp) in [
        (
            P::PaddingTop,
            &[Property::PaddingY, Property::PaddingTop][..],
            style.padding.top,
        ),
        (
            P::PaddingRight,
            &[Property::PaddingX, Property::PaddingRight][..],
            style.padding.right,
        ),
        (
            P::PaddingBottom,
            &[Property::PaddingY, Property::PaddingBottom][..],
            style.padding.bottom,
        ),
        (
            P::PaddingLeft,
            &[Property::PaddingX, Property::PaddingLeft][..],
            style.padding.left,
        ),
    ] {
        if legacy_won(sp, conflicts)
            && let Some(lp) = taffy_lp_to_cascade(raw_lp)
        {
            targets.write_b(|t| match sp {
                P::PaddingTop => t.layout.padding.top = lp,
                P::PaddingRight => t.layout.padding.right = lp,
                P::PaddingBottom => t.layout.padding.bottom = lp,
                P::PaddingLeft => t.layout.padding.left = lp,
                _ => {}
            });
        }
    }
    for (sp, prop, dim, is_max) in [
        (P::Width, Property::Width, style.size.width, false),
        (P::Height, Property::Height, style.size.height, false),
        (
            P::MinWidth,
            Property::MinWidth,
            style.min_size.width.into(),
            false,
        ),
        (
            P::MinHeight,
            Property::MinHeight,
            style.min_size.height.into(),
            false,
        ),
        (
            P::MaxWidth,
            Property::MaxWidth,
            style.max_size.width.into(),
            true,
        ),
        (
            P::MaxHeight,
            Property::MaxHeight,
            style.max_size.height.into(),
            true,
        ),
    ] {
        if legacy_won(sp, &[prop])
            && let Some(sz) = taffy_dim_to_size(dim, is_max)
        {
            targets.write_b(|t| match sp {
                P::Width => t.layout.width = sz,
                P::Height => t.layout.height = sz,
                P::MinWidth => t.layout.min_width = sz,
                P::MinHeight => t.layout.min_height = sz,
                P::MaxWidth => t.layout.max_width = sz,
                P::MaxHeight => t.layout.max_height = sz,
                _ => {}
            });
        }
    }
    if legacy_won(P::Position, &[Property::Position]) {
        let pos = match style.position {
            TaffyPosition::Static => PositionVal::Static,
            TaffyPosition::Relative => PositionVal::Relative,
            TaffyPosition::Absolute => PositionVal::Absolute,
            TaffyPosition::Fixed => PositionVal::Fixed,
            TaffyPosition::Sticky => PositionVal::Sticky,
        };
        targets.write_b(|t| t.layout.position = pos);
    }
    for (sp, prop, raw_lpa) in [
        (P::Top, Property::InsetTop, style.inset.top),
        (P::Right, Property::InsetRight, style.inset.right),
        (P::Bottom, Property::InsetBottom, style.inset.bottom),
        (P::Left, Property::InsetLeft, style.inset.left),
    ] {
        if legacy_won(sp, &[prop])
            && let Some(lpa) = taffy_lpa_to_cascade(raw_lpa)
        {
            targets.write_b(|t| match sp {
                P::Top => t.layout.insets.top = lpa,
                P::Right => t.layout.insets.right = lpa,
                P::Bottom => t.layout.insets.bottom = lpa,
                P::Left => t.layout.insets.left = lpa,
                _ => {}
            });
        }
    }
    if legacy_won(P::AspectRatio, &[Property::AspectRatio]) {
        let ar = style.aspect_ratio.map_or(AspectRatioVal::Auto, |r| {
            AspectRatioVal::Ratio(FixedFactor::from_f64(f64::from(r)), FixedFactor::ONE)
        });
        targets.write_b(|t| t.layout.aspect_ratio = ar);
    }
    if legacy_won(P::GridAutoFlow, &[Property::GridAutoFlow]) {
        let gaf = match style.grid_auto_flow {
            TaffyGridAutoFlow::Row => GridAutoFlowVal::Row,
            TaffyGridAutoFlow::Column => GridAutoFlowVal::Column,
            TaffyGridAutoFlow::RowDense => GridAutoFlowVal::RowDense,
            TaffyGridAutoFlow::ColumnDense => GridAutoFlowVal::ColumnDense,
        };
        targets.write_b(|t| t.layout.grid_auto_flow = gaf);
    }
    let grid_checks = [
        (P::GridTemplateColumns, Property::GridTemplateColumns),
        (P::GridTemplateRows, Property::GridTemplateRows),
        (P::GridAutoColumns, Property::GridAutoColumns),
        (P::GridAutoRows, Property::GridAutoRows),
        (P::GridColumnStart, Property::GridColumn),
        (P::GridColumnEnd, Property::GridColumn),
        (P::GridRowStart, Property::GridRow),
        (P::GridRowEnd, Property::GridRow),
    ];
    if grid_checks
        .iter()
        .any(|&(sp, prop)| legacy_won(sp, &[prop]))
    {
        targets.write_b(|t| {
            let grid = Arc::make_mut(
                t.grid
                    .get_or_insert_with(|| Arc::new(GridTracks::default())),
            );
            if legacy_won(P::GridTemplateColumns, &[Property::GridTemplateColumns]) {
                grid.template_columns_typed =
                    taffy_grid_template_to_cascade(&style.grid_template_columns);
            }
            if legacy_won(P::GridTemplateRows, &[Property::GridTemplateRows]) {
                grid.template_rows_typed =
                    taffy_grid_template_to_cascade(&style.grid_template_rows);
            }
            if legacy_won(P::GridAutoColumns, &[Property::GridAutoColumns]) {
                let tracks: Option<Vec<_>> = style
                    .grid_auto_columns
                    .iter()
                    .map(taffy_track_to_cascade)
                    .collect();
                grid.auto_columns_typed = tracks.map(Arc::from);
            }
            if legacy_won(P::GridAutoRows, &[Property::GridAutoRows]) {
                let tracks: Option<Vec<_>> = style
                    .grid_auto_rows
                    .iter()
                    .map(taffy_track_to_cascade)
                    .collect();
                grid.auto_rows_typed = tracks.map(Arc::from);
            }
            if legacy_won(P::GridColumnStart, &[Property::GridColumn]) {
                grid.column_start_typed = taffy_grid_placement_to_cascade(&style.grid_column.start);
            }
            if legacy_won(P::GridColumnEnd, &[Property::GridColumn]) {
                grid.column_end_typed = taffy_grid_placement_to_cascade(&style.grid_column.end);
            }
            if legacy_won(P::GridRowStart, &[Property::GridRow]) {
                grid.row_start_typed = taffy_grid_placement_to_cascade(&style.grid_row.start);
            }
            if legacy_won(P::GridRowEnd, &[Property::GridRow]) {
                grid.row_end_typed = taffy_grid_placement_to_cascade(&style.grid_row.end);
            }
        });
    }
    // --- Bucket B: 动效非继承 ---
    let tr_won = legacy_won(P::Transform, &[Property::Transform]);
    let td_won = legacy_won(P::TransitionDuration, &[Property::Transition]);
    let tp_won = legacy_won(P::TransitionProperty, &[Property::Transition]);
    let te_won = legacy_won(P::TransitionTimingFunction, &[Property::Transition]);
    let an_won = legacy_won(P::AnimationName, &[Property::Animation]);
    if tr_won || td_won || tp_won || te_won || an_won {
        targets.write_b(|t| {
            let eff = Arc::make_mut(
                t.effects
                    .get_or_insert_with(|| Arc::new(Effects::default())),
            );
            if tr_won {
                let mut ops = Vec::new();
                append_legacy_transform_ops(resolved.transform, &mut ops);
                eff.transform_ops = (!ops.is_empty()).then(|| Arc::from(ops));
            }
            if td_won && let Some(tr) = resolved.transition {
                eff.transition_duration = FixedMs::from_f64_ms(f64::from(tr.duration_ms()));
            }
            if tp_won && let Some(tr) = resolved.transition {
                eff.transition_property_mask = tr.properties();
            }
            if te_won && let Some(tr) = resolved.transition {
                let c = tr.easing();
                eff.transition_easing = Some(TransitionEasing {
                    x1: FixedFactor::from_f64(f64::from(c.x1()) / 1000.0),
                    y1: FixedFactor::from_f64(f64::from(c.y1()) / 1000.0),
                    x2: FixedFactor::from_f64(f64::from(c.x2()) / 1000.0),
                    y2: FixedFactor::from_f64(f64::from(c.y2()) / 1000.0),
                });
            }
            if an_won {
                eff.builtin_animation = match resolved.animation {
                    LoopAnimation::None => BuiltinAnimationVal::None,
                    LoopAnimation::Spin => BuiltinAnimationVal::Spin,
                    LoopAnimation::Pulse => BuiltinAnimationVal::Pulse,
                };
            }
        });
    }
    targets.finish_b();

    // --- Bucket C: 继承属性（仅写入 `primary`，绝不泄漏给普通后代） ---
    if legacy_won(P::FontWeight, &[Property::FontWeight]) {
        targets.write_c(|t| t.text.font_weight = resolved.text.weight);
    }
    if legacy_won(P::TextAlign, &[Property::TextAlign]) {
        let ta = match resolved.text.align {
            TextAlign::Start => TextAlignVal::Start,
            TextAlign::End => TextAlignVal::End,
            TextAlign::Left => TextAlignVal::Left,
            TextAlign::Right => TextAlignVal::Right,
            TextAlign::Center => TextAlignVal::Center,
        };
        targets.write_c(|t| t.text.text_align = ta);
    }
    if legacy_won(P::LetterSpacing, &[Property::LetterSpacing]) {
        let ls = resolved.text.letter_spacing;
        let sp = if ls.fixed() == 0 {
            SpacingVal::Normal
        } else {
            SpacingVal::Px(FixedPx::from_f64_px(f64::from(
                ls.resolve(resolved.text.size),
            )))
        };
        targets.write_c(|t| t.text.letter_spacing = sp);
    }
    if legacy_won(P::WordBreak, &[Property::WordBreak]) {
        let wb = match resolved.text.word_break {
            WordBreak::Normal => WordBreakVal::Normal,
            WordBreak::BreakAll => WordBreakVal::BreakAll,
            WordBreak::KeepAll => WordBreakVal::KeepAll,
        };
        targets.write_c(|t| t.text.word_break = wb);
    }
    if legacy_won(P::TextWrapMode, &[Property::TextWrap]) {
        let tw = match resolved.text.text_wrap {
            TextWrapMode::Wrap => TextWrapModeVal::Wrap,
            TextWrapMode::NoWrap => TextWrapModeVal::Nowrap,
        };
        targets.write_c(|t| t.text.text_wrap_mode = tw);
    }
    if legacy_won(P::OverflowWrap, &[Property::OverflowWrap]) {
        let ow = match resolved.text.overflow_wrap {
            OverflowWrap::Normal => OverflowWrapVal::Normal,
            OverflowWrap::BreakWord => OverflowWrapVal::BreakWord,
            OverflowWrap::Anywhere => OverflowWrapVal::Anywhere,
        };
        targets.write_c(|t| t.text.overflow_wrap = ow);
    }
    if legacy_won(P::Cursor, &[Property::Cursor]) {
        let cur = cursor_from_zenui(declared_cursor);
        targets.write_c(|t| t.props.cursor = cur);
    }
    if legacy_won(P::StrokeWidth, &[Property::IconStroke]) {
        let sw = LengthPercentage::Px(FixedPx::from_f64_px(f64::from(resolved.icon_stroke)));
        targets.write_c(|t| t.paint.stroke_width = sw);
    }
}
