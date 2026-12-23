//! 级联计算值到 Taffy 布局类型与场景绘制类型的纯值转换辅助。

use taffy::prelude::{
    AlignContent, AlignItems, AlignSelf as TaffyAlignSelf, Dimension, FromFr, FromLength,
    GridPlacement, JustifyContent, JustifyItems, JustifySelf, LengthPercentage as TaffyLP,
    LengthPercentageAuto as TaffyLPA, MaxTrackSizingFunction, MinTrackSizingFunction, TaffyAuto,
    TaffyMaxContent, TaffyMinContent, TrackSizingFunction,
};
use taffy::style::{
    BoxSizing as TaffyBoxSizing, Clear as TaffyClear, Float as TaffyFloat, GridTemplateArea,
    GridTemplateAreas, GridTemplateComponent, GridTemplateRepetition, Overflow as TaffyOverflow,
    RepetitionCount,
};
use zenui_style::cascade::{
    AlignVal, BorderStyleVal, BoxSizingVal, CascadeDirection, ClearVal, ComputedLineHeight,
    CursorVal, FloatVal, FontStyleVal, GridLineNameList, GridLinePlacement, GridRepeatCount,
    GridTemplateAreasVal, GridTrackBreadth, GridTrackEntry, GridTrackSize, LengthPercentage,
    LengthPercentageOrAuto, OverflowVal, OverflowWrapVal, ResolveOutput, SizeValue, SpacingVal,
    StandardProperty, TextDecorationLineFlags, TextWrapModeVal, Transform2dOp, WebkitBoxOrientVal,
    WordBreakVal,
};
use zenui_style::{
    BorderStyle, Color, Cursor, ImageAlignX, ImageAlignY, LetterSpacing, Overflow, OverflowWrap,
    PaintTransform, TextDecoration, TextWrapMode, WordBreak,
};

use crate::layout::calc_tree::{CalcArena, CalcEntry};

use super::cascade_bridge::{should_apply, webkit_box_active};
use super::paint_visuals::PaintVisuals;
use super::style::ResolvedStyle;

/// 仅当变换列无百分比/calc、顺序与 `T * R * S` 无损等价且缩放落在 `i16` 范围内时填充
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

/// 单源同步 `taffy::Style` 的有效溢出、覆盖式滚动条槽宽与 `contain: layout | paint`
/// （同时写入 `taffy::Style::contain` 与独立块格式化上下文，保持 Taffy 内建隔离路径对齐）。
pub(super) fn apply_effective_contain_and_overflow(
    style: &mut taffy::Style,
    resolved: super::style::ResolvedStyle,
) {
    style.overflow.x = overflow_to_taffy(resolved.effective_overflow_x());
    style.overflow.y = overflow_to_taffy(resolved.effective_overflow_y());
    let mut taffy_contain = taffy::style::Contain::NONE;
    if resolved.contain().layout() {
        taffy_contain |= taffy::style::Contain::LAYOUT;
    }
    if resolved.contain().paint() {
        taffy_contain |= taffy::style::Contain::PAINT;
    }
    style.contain = taffy_contain;
    if style.display == taffy::prelude::Display::Block
        && resolved.contain().establishes_formatting_context()
    {
        style.display = taffy::prelude::Display::FlowRoot;
    }
    style.scrollbar_width = 0.0;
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
        CursorVal::None => Some(Cursor::None),
        CursorVal::Help => Some(Cursor::Help),
        CursorVal::Pointer => Some(Cursor::Pointer),
        CursorVal::Progress => Some(Cursor::Progress),
        CursorVal::Wait => Some(Cursor::Wait),
        CursorVal::Crosshair => Some(Cursor::Crosshair),
        CursorVal::Text | CursorVal::VerticalText => Some(Cursor::Text),
        CursorVal::Move | CursorVal::AllScroll => Some(Cursor::Move),
        CursorVal::Grab => Some(Cursor::Grab),
        CursorVal::Grabbing => Some(Cursor::Grabbing),
        CursorVal::EwResize | CursorVal::ColResize | CursorVal::EResize | CursorVal::WResize => {
            Some(Cursor::ResizeHorizontal)
        }
        CursorVal::NsResize | CursorVal::RowResize | CursorVal::NResize | CursorVal::SResize => {
            Some(Cursor::ResizeVertical)
        }
        CursorVal::NeswResize | CursorVal::NeResize | CursorVal::SwResize => {
            Some(Cursor::ResizeNesw)
        }
        CursorVal::NwseResize | CursorVal::NwResize | CursorVal::SeResize => {
            Some(Cursor::ResizeNwse)
        }
        CursorVal::NotAllowed | CursorVal::NoDrop => Some(Cursor::NotAllowed),
        _ => Some(Cursor::Default),
    }
}

/// 计算四条边当前是否处于可见绘制状态（样式非 `none`/`hidden` 且有效宽度大于 0），
/// 用于在动画叠加期区分目标态已被抑制的边与固有主题边框控件的未触及边。
pub(super) fn border_sides_visible(
    resolved: ResolvedStyle,
    vis: &PaintVisuals,
    has_intrinsic_border: bool,
) -> [bool; 4] {
    let default_w = if has_intrinsic_border { 1.0 } else { 0.0 };
    let fallback_style = if resolved.border_style == BorderStyle::None {
        BorderStyleVal::None
    } else {
        BorderStyleVal::Solid
    };
    let styles = vis.border_styles.unwrap_or([fallback_style; 4]);
    std::array::from_fn(|i| {
        !matches!(styles[i], BorderStyleVal::None | BorderStyleVal::Hidden)
            && resolved.border_widths[i].unwrap_or(default_w) > 0.0
    })
}

/// 叠加四边边框颜色与 CSS 初始 `currentColor` 回落（同时保护固有主题边框控件的未触及边）。
#[allow(clippy::too_many_arguments)]
pub(super) fn overlay_border_colors(
    out: &ResolveOutput,
    has_intrinsic_border: bool,
    is_animation_overlay: bool,
    color_applies: bool,
    any_author_border: bool,
    prev_visible: Option<[bool; 4]>,
    resolved: &mut ResolvedStyle,
    vis: &mut PaintVisuals,
) {
    use StandardProperty as P;
    let p = &out.style.paint;
    let c_t = should_apply(out, P::BorderTopColor);
    let c_r = should_apply(out, P::BorderRightColor);
    let c_b = should_apply(out, P::BorderBottomColor);
    let c_l = should_apply(out, P::BorderLeftColor);
    let became_visible = prev_visible.map(|pv| {
        let cur = border_sides_visible(*resolved, vis, has_intrinsic_border);
        std::array::from_fn::<bool, 4, _>(|i| !pv[i] && cur[i])
    });
    let any_became_visible = became_visible.is_some_and(|b| b.iter().any(|&v| v));
    if c_t || c_r || c_b || c_l || any_became_visible {
        let prev_colors =
            is_animation_overlay.then(|| vis.border_colors.unwrap_or([resolved.border_color; 4]));
        let cascade_default_for_unwritten =
            any_author_border || color_applies || !has_intrinsic_border;
        let pick_c = |applied: bool, prop: P, rgba: [u8; 4], side: usize| {
            if let Some(prev) = prev_colors {
                let pv = prev_visible.unwrap_or([true; 4]);
                // 目标态因 `border-*-style: none|hidden` 或 `0px` 未实体化默认 `currentColor` 时，
                // 离散/宽度过渡恢复可见边必须还原 CSS 初始 `currentColor`，不回落 `palette.border`。
                if prev[side].is_none()
                    && (became_visible.is_some_and(|b| b[side])
                        || (any_became_visible && !pv[side]))
                {
                    return Some(Color::Literal(rgba));
                }
                if !applied
                    || (!color_applies
                        && prev[side].is_none()
                        && out.style.is_direct_current_color(prop))
                {
                    return prev[side];
                }
                return Some(Color::Literal(rgba));
            }
            if applied || cascade_default_for_unwritten {
                Some(Color::Literal(rgba))
            } else {
                None
            }
        };
        let colors = [
            pick_c(c_t, P::BorderTopColor, p.border_color.top.0, 0),
            pick_c(c_r, P::BorderRightColor, p.border_color.right.0, 1),
            pick_c(c_b, P::BorderBottomColor, p.border_color.bottom.0, 2),
            pick_c(c_l, P::BorderLeftColor, p.border_color.left.0, 3),
        ];
        let all_same = colors[0] == colors[1] && colors[1] == colors[2] && colors[2] == colors[3];
        if all_same {
            resolved.border_color = colors[0];
            vis.border_colors = None;
        } else {
            vis.border_colors = Some(colors);
        }
    } else if !is_animation_overlay {
        let default_border_w = if has_intrinsic_border { 1.0 } else { 0.0 };
        if resolved.border_style != BorderStyle::None
            && resolved
                .border_widths
                .iter()
                .any(|w| w.unwrap_or(default_border_w) > 0.0)
            && (any_author_border || color_applies)
        {
            resolved.border_color = Some(Color::Literal(p.border_color.top.0));
        }
    }
}

/// 叠加轮廓样式、宽度与 CSS 初始 `currentColor` 颜色回落。
pub(super) fn overlay_outline(
    out: &ResolveOutput,
    is_animation_overlay: bool,
    color_applies: bool,
    resolved: &mut ResolvedStyle,
) {
    let p = &out.style.paint;
    let outline_was_hidden = resolved.outline_width <= 0.0;
    let outline_s = should_apply(out, StandardProperty::OutlineStyle);
    let outline_w = should_apply(out, StandardProperty::OutlineWidth);
    if outline_s || outline_w {
        let suppressed = matches!(
            p.outline_style,
            BorderStyleVal::None | BorderStyleVal::Hidden
        );
        if suppressed && outline_s {
            resolved.outline_width = 0.0;
        } else if outline_w {
            resolved.outline_width = if !suppressed {
                p.outline_width.to_f32_px().max(0.0)
            } else {
                0.0
            };
        } else if !is_animation_overlay || resolved.outline_width == 0.0 {
            resolved.outline_width = p.outline_width.to_f32_px().max(0.0);
        }
    }
    let outline_became_visible =
        is_animation_overlay && outline_was_hidden && resolved.outline_width > 0.0;
    let outline_c = should_apply(out, StandardProperty::OutlineColor);
    if outline_c {
        if !(is_animation_overlay
            && !outline_became_visible
            && !color_applies
            && resolved.outline_color.is_none()
            && out
                .style
                .is_direct_current_color(StandardProperty::OutlineColor))
        {
            resolved.outline_color = Some(Color::Literal(p.outline_color.0));
        }
    } else if resolved.outline_width > 0.0
        && (outline_became_visible
            || (!is_animation_overlay && (outline_s || outline_w || color_applies)))
    {
        // CSS 初始 `outline-color` 为 `currentColor`：级联驱动或动画恢复可见轮廓时防止绘制层回落 `palette.ring`。
        resolved.outline_color = Some(Color::Literal(p.outline_color.0));
    }
}

/// 将级联排版计算值叠加到 [`ResolvedStyle::text`]（涵盖全部 S03/S08 排版属性）。
pub(super) fn overlay_typography(out: &ResolveOutput, resolved: &mut ResolvedStyle) {
    let t = &out.style.text;
    if should_apply(out, StandardProperty::FontFamily) {
        resolved.text.font_family = t.font_family;
    }
    // `Resolve` 已将 `env.text_scale` 应用于 `font_size`，此处直接使用，绝不二次缩放。
    if should_apply(out, StandardProperty::FontSize) {
        resolved.text.size = t.font_size.to_f32_px().max(0.0);
    }
    if should_apply(out, StandardProperty::FontWeight) {
        resolved.text.weight = t.font_weight;
    }
    if should_apply(out, StandardProperty::FontStyle) {
        resolved.text.font_style = t.font_style;
        resolved.text.font_oblique_angle_cdeg = if t.font_style == FontStyleVal::Oblique {
            out.style.font_oblique_angle_cdeg()
        } else {
            0
        };
    }
    if should_apply(out, StandardProperty::FontStretch) {
        resolved.text.font_stretch = t.font_stretch;
    }
    if should_apply(out, StandardProperty::FontVariantCaps) {
        resolved.text.font_variant_caps = t.font_variant_caps;
    }
    if should_apply(out, StandardProperty::FontVariantNumeric) {
        resolved.text.font_variant_numeric = t.font_variant_numeric;
    }
    if should_apply(out, StandardProperty::FontFeatureSettings) {
        resolved.text.font_features = t.font_features;
    }
    if should_apply(out, StandardProperty::FontVariationSettings) {
        resolved.text.font_variations = t.font_variations;
    }
    if should_apply(out, StandardProperty::WebkitFontSmoothing) {
        resolved.text.font_smoothing = t.font_smoothing;
    }
    if should_apply(out, StandardProperty::WebkitLineClamp) {
        resolved.text.line_clamp = (t.line_clamp > 0).then_some(t.line_clamp);
    }
    if webkit_box_active(out)
        && matches!(
            out.style.webkit_box_orient,
            WebkitBoxOrientVal::Horizontal | WebkitBoxOrientVal::InlineAxis
        )
    {
        resolved.text.line_clamp = None;
    }
    if should_apply(out, StandardProperty::LineHeight) {
        resolved.text.line_height = match t.line_height {
            ComputedLineHeight::Normal => 1.5,
            ComputedLineHeight::Number(n) => n.to_f32().max(0.0),
            ComputedLineHeight::Px(px) => {
                if resolved.text.size > 0.0 {
                    (px.to_f32_px() / resolved.text.size).max(0.0)
                } else {
                    0.0
                }
            }
        };
    }
    if should_apply(out, StandardProperty::LetterSpacing) {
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
    if should_apply(out, StandardProperty::WordSpacing) {
        resolved.text.word_spacing = t.word_spacing;
    }
    if should_apply(out, StandardProperty::TextAlign) {
        resolved.text.align = t.text_align;
    }
    if should_apply(out, StandardProperty::TextIndent) {
        resolved.text.text_indent = t.text_indent;
        resolved.text.text_indent_flags = t.text_indent_flags;
    }
    if should_apply(out, StandardProperty::TextTransform) {
        resolved.text.text_transform = t.text_transform;
    }
    if should_apply(out, StandardProperty::TextDecorationLine) {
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
    if should_apply(out, StandardProperty::TextOverflow) {
        resolved.text.text_overflow = t.text_overflow;
    }
    if should_apply(out, StandardProperty::TextWrapMode) {
        resolved.text.text_wrap = match t.text_wrap_mode {
            TextWrapModeVal::Wrap => TextWrapMode::Wrap,
            TextWrapModeVal::Nowrap => TextWrapMode::NoWrap,
        };
    }
    if should_apply(out, StandardProperty::TextWrapStyle) {
        resolved.text.text_wrap_style = t.text_wrap_style;
    }
    if should_apply(out, StandardProperty::WhiteSpaceCollapse) {
        resolved.text.white_space_collapse = t.white_space_collapse;
    }
    if should_apply(out, StandardProperty::WordBreak) {
        resolved.text.word_break = match t.word_break {
            WordBreakVal::Normal | WordBreakVal::AutoPhrase => WordBreak::Normal,
            WordBreakVal::BreakAll => WordBreak::BreakAll,
            WordBreakVal::KeepAll => WordBreak::KeepAll,
        };
    }
    if should_apply(out, StandardProperty::OverflowWrap) {
        resolved.text.overflow_wrap = match t.overflow_wrap {
            OverflowWrapVal::Normal => OverflowWrap::Normal,
            OverflowWrapVal::BreakWord => OverflowWrap::BreakWord,
            OverflowWrapVal::Anywhere => OverflowWrap::Anywhere,
        };
    }
    if should_apply(out, StandardProperty::Hyphens) {
        resolved.text.hyphens = t.hyphens;
    }
    if should_apply(out, StandardProperty::TabSize) {
        resolved.text.tab_size = t.tab_size;
    }
}
