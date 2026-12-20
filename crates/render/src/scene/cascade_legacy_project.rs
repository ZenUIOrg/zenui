//! 旧 `StyleList` 通道胜出值到级联 [`ComputedStyle`] 的单源逆向投影。
//!
//! 仅投影未进入 `LegacyCoexistence` 的胜出旧属性：
//! - Bucket B（非继承属性）同时写入 `primary` 与 `descendant`，使伪元素与子元素的 CSS-wide
//!   `inherit` 均能读取源元素已生效的旧通道值，并在 `descendant` 变化时驱动增量失效；
//! - Bucket C（继承属性）仅写入 `primary`（绝不写入 `descendant`），确保伪元素继承源元素旧
//!   `ClassList` 排版/光标/描边，同时严格保持 S01 旧属性不向普通子元素隐式继承的隔离契约；
//! - 区分叠加前快照（防止非均匀圆角、复合变换、水平 `-webkit-box` 行截断等副作用污染）与
//!   叠加后终态 `final_resolved`（保证配对 `overflow`、`object-position` 方向与 `letter-spacing` 字号一致）。

use std::sync::{Arc, OnceLock};

use taffy::prelude::{
    AlignItems, Dimension, Display as TaffyDisplay, FlexDirection as TaffyFlexDirection,
    FlexWrap as TaffyFlexWrap, GridAutoFlow as TaffyGridAutoFlow, GridPlacement, JustifyContent,
    LengthPercentage as TaffyLP, LengthPercentageAuto as TaffyLPA, Position as TaffyPosition,
    Style as TaffyStyle, TrackSizingFunction,
};
use taffy::style::{
    ExpandedDimension, ExpandedLengthPercentage, ExpandedLengthPercentageAuto,
    ExpandedMaxTrackSizingFunction, ExpandedMinTrackSizingFunction, GridTemplateComponent,
    RepetitionCount,
};
use zenui_style::cascade::motion_ir::{
    AnimationDirectionVal, AnimationFillModeVal, AnimationIterationCountVal, AnimationNameVal,
    AnimationPlayStateVal, EasingFunction, MotionStyle, TransitionBehaviorVal, TransitionTarget,
};
use zenui_style::cascade::{
    AlignVal, AspectRatioVal, BorderStyleVal, BoxShadowLayer, BuiltinAnimationVal, ColorRgba,
    ComputedStyle, CursorVal, DisplayVal, Effects, FixedFactor, FixedMs, FixedPercent, FixedPx,
    FlexDirectionVal, FlexWrapVal, GapVal, GridAutoFlowVal, GridLineNameList, GridLinePlacement,
    GridRepeatCount, GridTrackBreadth, GridTrackEntry, GridTrackSize, GridTracks, LengthPercentage,
    LengthPercentageOrAuto, ObjectFitVal, ObjectPositionVal, OverflowVal, OverflowWrapVal,
    PositionVal, ScrollbarWidthVal, SizeValue, SpacingVal, StandardProperty, TextAlignVal,
    TextDecorationLineFlags, TextOverflowVal, TextWrapModeVal, TransitionEasing,
    TransitionPropertyMask, WordBreakVal, WrittenProperties, ZIndexVal,
};
use zenui_style::{
    BorderStyle, Color, Cursor, Direction, ImageAlignX, ImageAlignY, LoopAnimation, ObjectFit,
    Overflow, OverflowWrap, Property, TextAlign, TextDecoration, TextOverflow, TextWrapMode,
    WordBreak,
};

use super::cascade_bridge_conv::append_legacy_transform_ops;
use super::scroll::DEFAULT_SCROLLBAR_WIDTH;
use super::style::{LegacyWinners, ResolvedStyle};

fn cached_arc_str(cell: &OnceLock<Arc<str>>, s: &'static str) -> Arc<str> {
    Arc::clone(cell.get_or_init(|| Arc::from(s)))
}

fn taffy_lp_to_cascade(v: TaffyLP, non_negative: bool) -> Option<LengthPercentage> {
    match v.expand() {
        ExpandedLengthPercentage::Length(px) => {
            let v = f64::from(px);
            Some(LengthPercentage::Px(FixedPx::from_f64_px(
                if non_negative { v.max(0.0) } else { v },
            )))
        }
        ExpandedLengthPercentage::Percent(r) => {
            let p = f64::from(r) * 100.0;
            Some(LengthPercentage::Percent(FixedPercent::from_f64_percent(
                if non_negative { p.max(0.0) } else { p },
            )))
        }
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
            FixedPx::from_f64_px(f64::from(px).max(0.0)),
        ))),
        ExpandedDimension::Percent(r) => Some(SizeValue::Length(LengthPercentage::Percent(
            FixedPercent::from_f64_percent((f64::from(r) * 100.0).max(0.0)),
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
        // 与 S01 能力矩阵及 `legacy_inline.rs` 一致：`cursor-col-resize`/`cursor-row-resize` 对应 `ColResize`/`RowResize`。
        Some(Cursor::ResizeHorizontal) => CursorVal::ColResize,
        Some(Cursor::ResizeVertical) => CursorVal::RowResize,
        Some(Cursor::NotAllowed) => CursorVal::NotAllowed,
    }
}

fn taffy_track_to_cascade(track: &TrackSizingFunction) -> Option<GridTrackSize> {
    let min_b = match track.min.expand() {
        ExpandedMinTrackSizingFunction::Auto => GridTrackBreadth::Auto,
        ExpandedMinTrackSizingFunction::MinContent => GridTrackBreadth::MinContent,
        ExpandedMinTrackSizingFunction::MaxContent => GridTrackBreadth::MaxContent,
        ExpandedMinTrackSizingFunction::Length(px) => {
            GridTrackBreadth::Px(FixedPx::from_f64_px(f64::from(px).max(0.0)))
        }
        ExpandedMinTrackSizingFunction::Percent(r) => GridTrackBreadth::Percent(
            FixedPercent::from_f64_percent((f64::from(r) * 100.0).max(0.0)),
        ),
        _ => return None,
    };
    let max_b = match track.max.expand() {
        ExpandedMaxTrackSizingFunction::Auto => GridTrackBreadth::Auto,
        ExpandedMaxTrackSizingFunction::MinContent => GridTrackBreadth::MinContent,
        ExpandedMaxTrackSizingFunction::MaxContent => GridTrackBreadth::MaxContent,
        ExpandedMaxTrackSizingFunction::Length(px) => {
            GridTrackBreadth::Px(FixedPx::from_f64_px(f64::from(px).max(0.0)))
        }
        ExpandedMaxTrackSizingFunction::Percent(r) => GridTrackBreadth::Percent(
            FixedPercent::from_f64_percent((f64::from(r) * 100.0).max(0.0)),
        ),
        ExpandedMaxTrackSizingFunction::Fr(fr) => {
            GridTrackBreadth::Fr(FixedFactor::from_f64(f64::from(fr).max(0.0)))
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
    if items.is_empty() {
        return None;
    }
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

fn taffy_auto_tracks_to_cascade(tracks: &[TrackSizingFunction]) -> Option<Arc<[GridTrackSize]>> {
    if tracks.is_empty() {
        return None;
    }
    let converted: Option<Vec<GridTrackSize>> = tracks.iter().map(taffy_track_to_cascade).collect();
    let converted = converted?;
    if converted.len() == 1 && converted[0] == GridTrackSize::Breadth(GridTrackBreadth::Auto) {
        return None;
    }
    Some(Arc::from(converted))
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

fn legacy_transition_property_str(mask: TransitionPropertyMask) -> Arc<str> {
    static NONE_STR: OnceLock<Arc<str>> = OnceLock::new();
    static ALL_S01_STR: OnceLock<Arc<str>> = OnceLock::new();
    if mask == TransitionPropertyMask::NONE {
        return cached_arc_str(&NONE_STR, "none");
    }
    if mask == TransitionPropertyMask::ALL {
        return cached_arc_str(
            &ALL_S01_STR,
            "color, background-color, border-color, outline-color, text-decoration-color, fill, stroke, opacity, border-radius, box-shadow, transform",
        );
    }
    let mut names = Vec::new();
    for (bit, name) in [
        (TransitionPropertyMask::COLOR, "color"),
        (TransitionPropertyMask::BACKGROUND_COLOR, "background-color"),
        (TransitionPropertyMask::BORDER_COLOR, "border-color"),
        (TransitionPropertyMask::OUTLINE_COLOR, "outline-color"),
        (
            TransitionPropertyMask::TEXT_DECORATION_COLOR,
            "text-decoration-color",
        ),
        (TransitionPropertyMask::FILL, "fill"),
        (TransitionPropertyMask::STROKE, "stroke"),
        (TransitionPropertyMask::OPACITY, "opacity"),
        (TransitionPropertyMask::BORDER_RADIUS, "border-radius"),
        (TransitionPropertyMask::BOX_SHADOW, "box-shadow"),
        (TransitionPropertyMask::TRANSFORM, "transform"),
    ] {
        if mask.contains(bit) {
            names.push(name);
        }
    }
    if names.is_empty() {
        cached_arc_str(&NONE_STR, "none")
    } else {
        Arc::from(names.join(", "))
    }
}

fn format_transition_easing(te: TransitionEasing) -> Arc<str> {
    static LINEAR_STR: OnceLock<Arc<str>> = OnceLock::new();
    static EASE_IN_STR: OnceLock<Arc<str>> = OnceLock::new();
    static EASE_OUT_STR: OnceLock<Arc<str>> = OnceLock::new();
    static EASE_IN_OUT_STR: OnceLock<Arc<str>> = OnceLock::new();
    if te == TransitionEasing::LINEAR {
        cached_arc_str(&LINEAR_STR, "linear")
    } else if te == TransitionEasing::EASE_IN {
        cached_arc_str(&EASE_IN_STR, "ease-in")
    } else if te == TransitionEasing::EASE_OUT {
        cached_arc_str(&EASE_OUT_STR, "ease-out")
    } else if te == TransitionEasing::EASE_IN_OUT {
        cached_arc_str(&EASE_IN_OUT_STR, "ease-in-out")
    } else {
        Arc::from(format!(
            "cubic-bezier({}, {}, {}, {})",
            te.x1.to_f64(),
            te.y1.to_f64(),
            te.x2.to_f64(),
            te.y2.to_f64()
        ))
    }
}

fn discrete_object_position_text(x_pct: f64, y_pct: f64) -> Option<Arc<str>> {
    match (x_pct as i32, y_pct as i32) {
        (50, 50) => None,
        (0, 0) => Some(Arc::from("0% 0%")),
        (50, 0) => Some(Arc::from("50% 0%")),
        (100, 0) => Some(Arc::from("100% 0%")),
        (0, 50) => Some(Arc::from("0% 50%")),
        (100, 50) => Some(Arc::from("100% 50%")),
        (0, 100) => Some(Arc::from("0% 100%")),
        (50, 100) => Some(Arc::from("50% 100%")),
        (100, 100) => Some(Arc::from("100% 100%")),
        _ => Some(Arc::from(format!("{x_pct}% {y_pct}%"))),
    }
}

struct LazyTargets<'a> {
    primary: &'a mut Arc<ComputedStyle>,
    descendant: &'a mut Arc<ComputedStyle>,
    shared_initial: bool,
    b_written: bool,
    c_written: bool,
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
        if self.b_written {
            Arc::make_mut(self.primary).canonicalize_sparse_blocks();
            if self.shared_initial {
                *self.descendant = Arc::clone(self.primary);
            } else {
                Arc::make_mut(self.descendant).canonicalize_sparse_blocks();
            }
        }
    }

    fn write_c(&mut self, mut f: impl FnMut(&mut ComputedStyle)) {
        self.c_written = true;
        f(Arc::make_mut(self.primary));
    }

    fn finish_c(&mut self) {
        if self.c_written {
            Arc::make_mut(self.primary).canonicalize_sparse_blocks();
        }
    }
}

/// 将旧 `StyleList` 通道胜出、但未进入 `LegacyCoexistence` 的已生效值投影回 `ComputedStyle`。
#[allow(clippy::too_many_arguments)]
pub(super) fn project_legacy_winners_into_computed(
    written_utilities_or_above: WrittenProperties,
    reverted_utilities_or_above: WrittenProperties,
    legacy_winners: LegacyWinners,
    forced_auto: bool,
    leg_style: &TaffyStyle,
    leg_resolved: &ResolvedStyle,
    final_resolved: &ResolvedStyle,
    leg_cursor: Option<Cursor>,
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

    let mut targets = LazyTargets {
        shared_initial: Arc::ptr_eq(primary, descendant),
        primary,
        descendant,
        b_written: false,
        c_written: false,
    };

    // --- Bucket B: 文本非继承 ---
    if legacy_won(P::TextDecorationLine, &[Property::TextDecoration]) {
        let dl = match leg_resolved.text.decoration {
            TextDecoration::None => TextDecorationLineFlags::NONE,
            TextDecoration::Underline => TextDecorationLineFlags::UNDERLINE,
            TextDecoration::LineThrough => TextDecorationLineFlags::LINE_THROUGH,
        };
        targets.write_b(|t| {
            t.text.text_decoration_line = dl;
            t.clear_legacy_projected_slot(P::TextDecorationLine);
        });
    }
    if legacy_won(P::TextOverflow, &[Property::TextOverflow]) {
        let ov = match leg_resolved.text.text_overflow {
            TextOverflow::Clip => TextOverflowVal::Clip,
            TextOverflow::Ellipsis => TextOverflowVal::Ellipsis,
        };
        targets.write_b(|t| {
            t.text.text_overflow = ov;
            t.clear_legacy_projected_slot(P::TextOverflow);
        });
    }
    if legacy_won(P::WebkitLineClamp, &[Property::LineClamp]) {
        let lc = leg_resolved.text.line_clamp.unwrap_or(0);
        targets.write_b(|t| {
            t.text.line_clamp = lc;
            t.clear_legacy_projected_slot(P::WebkitLineClamp);
        });
    }

    // --- Bucket B: 绘制颜色与特效（`forced-colors: active` + `forced-color-adjust: auto` 下不覆盖强制系统色） ---
    if !forced_auto
        && legacy_won(P::BackgroundColor, &[Property::Background])
        && let Some(rgba) = color_rgba(leg_resolved.background)
    {
        targets.write_b(|t| {
            t.paint.background_color = rgba;
            t.clear_legacy_projected_color_slot(P::BackgroundColor);
        });
    }
    if !forced_auto && let Some(rgba) = color_rgba(leg_resolved.border_color) {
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
    let bstyle = match leg_resolved.border_style {
        BorderStyle::Solid => BorderStyleVal::Solid,
        BorderStyle::None => BorderStyleVal::None,
    };
    for (sp, side_prop) in [
        (P::BorderTopStyle, Property::BorderTop),
        (P::BorderRightStyle, Property::BorderRight),
        (P::BorderBottomStyle, Property::BorderBottom),
        (P::BorderLeftStyle, Property::BorderLeft),
    ] {
        if legacy_won(
            sp,
            &[Property::BorderStyle, Property::BorderWidth, side_prop],
        ) {
            targets.write_b(|t| {
                match sp {
                    P::BorderTopStyle => t.paint.border_style.top = bstyle,
                    P::BorderRightStyle => t.paint.border_style.right = bstyle,
                    P::BorderBottomStyle => t.paint.border_style.bottom = bstyle,
                    P::BorderLeftStyle => t.paint.border_style.left = bstyle,
                    _ => {}
                }
                t.clear_legacy_projected_slot(sp);
            });
        }
    }
    if !forced_auto
        && legacy_won(P::OutlineColor, &[Property::OutlineColor])
        && let Some(rgba) = color_rgba(leg_resolved.outline_color)
    {
        targets.write_b(|t| {
            t.paint.outline_color = rgba;
            t.clear_legacy_projected_color_slot(P::OutlineColor);
        });
    }
    if legacy_won(P::OutlineOffset, &[Property::OutlineOffset]) {
        let off = FixedPx::from_f64_px(f64::from(leg_resolved.outline_offset));
        targets.write_b(|t| {
            t.paint.outline_offset = off;
            t.clear_legacy_projected_slot(P::OutlineOffset);
        });
    }
    let rad_lp = LengthPercentage::Px(if leg_resolved.radius_full {
        FixedPx::MAX_CSS
    } else {
        FixedPx::from_f64_px(f64::from(leg_resolved.radius).max(0.0))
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
                t.clear_legacy_projected_slot(sp);
            });
        }
    }
    if legacy_won(P::Opacity, &[Property::Opacity]) {
        let op = FixedFactor::from_f64(f64::from(leg_resolved.opacity).clamp(0.0, 1.0));
        targets.write_b(|t| {
            t.paint.opacity = op;
            t.clear_legacy_projected_slot(P::Opacity);
        });
    }
    if legacy_won(P::ZIndex, &[Property::ZIndex]) {
        let zi = leg_resolved
            .z_index
            .map_or(ZIndexVal::Auto, ZIndexVal::Integer);
        targets.write_b(|t| {
            t.layout.z_index = zi;
            t.clear_legacy_projected_slot(P::ZIndex);
        });
    }
    // CSS Overflow 3：任一轴由旧通道胜出时，按叠加后终态配对同步两轴有效值，避免残留非法 `(Hidden, Visible)` 或幽灵 `Auto`。
    if legacy_won(P::OverflowX, &[Property::OverflowX])
        || legacy_won(P::OverflowY, &[Property::OverflowY])
    {
        let ox = overflow_from_zenui(final_resolved.effective_overflow_x());
        let oy = overflow_from_zenui(final_resolved.effective_overflow_y());
        targets.write_b(|t| {
            t.layout.overflow_x = ox;
            t.layout.overflow_y = oy;
            t.clear_legacy_projected_slot(P::OverflowX);
            t.clear_legacy_projected_slot(P::OverflowY);
        });
    }
    if legacy_won(P::ScrollbarWidth, &[Property::ScrollbarWidth]) {
        let sw = match leg_resolved.scrollbar_width {
            Some(w) if w <= 0.0 => ScrollbarWidthVal::None,
            Some(w) if w < DEFAULT_SCROLLBAR_WIDTH => ScrollbarWidthVal::Thin,
            _ => ScrollbarWidthVal::Auto,
        };
        targets.write_b(|t| {
            t.props.scrollbar_width = sw;
            t.clear_legacy_projected_slot(P::ScrollbarWidth);
        });
    }
    if !forced_auto && legacy_won(P::BoxShadow, &[Property::Shadow]) {
        let bs: Option<Arc<[BoxShadowLayer]>> = leg_resolved.shadow.and_then(|s| {
            if s.offset_x() == 0.0 && s.offset_y() == 0.0 && s.blur() <= 0.0 && s.spread() == 0.0 {
                return None;
            }
            Some(Arc::from([BoxShadowLayer {
                inset: false,
                offset_x: FixedPx::from_f64_px(f64::from(s.offset_x())),
                offset_y: FixedPx::from_f64_px(f64::from(s.offset_y())),
                blur_radius: FixedPx::from_f64_px(f64::from(s.blur()).max(0.0)),
                spread_radius: FixedPx::from_f64_px(f64::from(s.spread())),
                color: ColorRgba(s.color()),
            }]))
        });
        targets.write_b(|t| {
            t.paint.box_shadow = bs.clone();
            t.clear_legacy_projected_color_slot(P::BoxShadow);
        });
    }
    if legacy_won(P::ObjectFit, &[Property::ObjectFit]) {
        let of = match leg_resolved.object_fit {
            ObjectFit::Fill => ObjectFitVal::Fill,
            ObjectFit::Contain => ObjectFitVal::Contain,
            ObjectFit::Cover => ObjectFitVal::Cover,
            ObjectFit::None => ObjectFitVal::None,
            ObjectFit::ScaleDown => ObjectFitVal::ScaleDown,
        };
        targets.write_b(|t| {
            t.paint.object_fit = of;
            t.clear_legacy_projected_slot(P::ObjectFit);
        });
    }
    if legacy_won(
        P::ObjectPosition,
        &[Property::ObjectPositionX, Property::ObjectPositionY],
    ) {
        let rtl = final_resolved.direction == Direction::Rtl;
        let x_pct = match leg_resolved.image_align_x {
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
        let y_pct = match leg_resolved.image_align_y {
            ImageAlignY::Start => 0.0,
            ImageAlignY::Center => 50.0,
            ImageAlignY::End => 100.0,
        };
        let op = ObjectPositionVal {
            x: LengthPercentage::Percent(FixedPercent::from_f64_percent(x_pct)),
            y: LengthPercentage::Percent(FixedPercent::from_f64_percent(y_pct)),
        };
        let op_text = discrete_object_position_text(x_pct, y_pct);
        targets.write_b(|t| {
            t.paint.object_position_val = op;
            t.paint.object_position = op_text.clone();
            t.clear_legacy_projected_slot(P::ObjectPosition);
        });
    }

    // --- Bucket B: 布局非继承 ---
    if legacy_won(P::Display, &[Property::Display]) {
        let d = match leg_style.display {
            TaffyDisplay::Flex => DisplayVal::Flex,
            TaffyDisplay::Grid => DisplayVal::Grid,
            TaffyDisplay::Block => DisplayVal::Block,
            TaffyDisplay::FlowRoot => DisplayVal::FlowRoot,
            TaffyDisplay::None => DisplayVal::None,
        };
        targets.write_b(|t| {
            t.layout.display = d;
            t.display_webkit_box = false;
            t.clear_legacy_projected_slot(P::Display);
        });
    }
    if legacy_won(P::FlexDirection, &[Property::FlexDirection]) {
        let fd = match leg_style.flex_direction {
            TaffyFlexDirection::Row => FlexDirectionVal::Row,
            TaffyFlexDirection::RowReverse => FlexDirectionVal::RowReverse,
            TaffyFlexDirection::Column => FlexDirectionVal::Column,
            TaffyFlexDirection::ColumnReverse => FlexDirectionVal::ColumnReverse,
        };
        targets.write_b(|t| {
            t.layout.flex_direction = fd;
            t.clear_legacy_projected_slot(P::FlexDirection);
        });
    }
    if legacy_won(P::FlexWrap, &[Property::FlexWrap]) {
        let fw = match leg_style.flex_wrap {
            TaffyFlexWrap::NoWrap => FlexWrapVal::Nowrap,
            TaffyFlexWrap::Wrap | TaffyFlexWrap::Balance => FlexWrapVal::Wrap,
            TaffyFlexWrap::WrapReverse | TaffyFlexWrap::BalanceReverse => FlexWrapVal::WrapReverse,
        };
        targets.write_b(|t| {
            t.layout.flex_wrap = fw;
            t.clear_legacy_projected_slot(P::FlexWrap);
        });
    }
    if legacy_won(P::AlignItems, &[Property::AlignItems]) {
        let ai = taffy_align_items_to_cascade(leg_style.align_items);
        targets.write_b(|t| {
            t.layout.align_items = ai;
            t.clear_legacy_projected_slot(P::AlignItems);
        });
    }
    if legacy_won(P::AlignSelf, &[Property::AlignSelf]) {
        let align_self_val = leg_style
            .align_self
            .map_or(AlignVal::Auto, taffy_align_items_to_cascade);
        targets.write_b(|t| {
            t.layout.align_self = align_self_val;
            t.clear_legacy_projected_slot(P::AlignSelf);
        });
    }
    if legacy_won(P::JustifyContent, &[Property::JustifyContent]) {
        let jc = taffy_justify_content_to_cascade(leg_style.justify_content);
        targets.write_b(|t| {
            t.layout.justify_content = jc;
            t.clear_legacy_projected_slot(P::JustifyContent);
        });
    }
    if legacy_won(P::FlexGrow, &[Property::FlexGrow]) {
        let fg = FixedFactor::from_f64(f64::from(leg_style.flex_grow).max(0.0));
        targets.write_b(|t| {
            t.layout.flex_grow = fg;
            t.clear_legacy_projected_slot(P::FlexGrow);
        });
    }
    if legacy_won(P::FlexShrink, &[Property::FlexShrink, Property::FlexGrow]) {
        let fs = FixedFactor::from_f64(f64::from(leg_style.flex_shrink).max(0.0));
        targets.write_b(|t| {
            t.layout.flex_shrink = fs;
            t.clear_legacy_projected_slot(P::FlexShrink);
        });
    }
    if legacy_won(P::FlexBasis, &[Property::FlexGrow])
        && let Some(sz) = taffy_dim_to_size(leg_style.flex_basis, false)
    {
        targets.write_b(|t| {
            t.layout.flex_basis = sz;
            t.clear_legacy_projected_slot(P::FlexBasis);
        });
    }
    if legacy_won(P::RowGap, &[Property::Gap, Property::RowGap])
        && let Some(lp) = taffy_lp_to_cascade(leg_style.gap.height, true)
    {
        targets.write_b(|t| {
            t.layout.row_gap = GapVal::Length(lp);
            t.clear_legacy_projected_slot(P::RowGap);
        });
    }
    if legacy_won(P::ColumnGap, &[Property::Gap, Property::ColumnGap])
        && let Some(lp) = taffy_lp_to_cascade(leg_style.gap.width, true)
    {
        targets.write_b(|t| {
            t.layout.column_gap = GapVal::Length(lp);
            t.clear_legacy_projected_slot(P::ColumnGap);
        });
    }
    for (sp, conflicts, raw_lp) in [
        (
            P::PaddingTop,
            &[Property::PaddingY, Property::PaddingTop][..],
            leg_style.padding.top,
        ),
        (
            P::PaddingRight,
            &[Property::PaddingX, Property::PaddingRight][..],
            leg_style.padding.right,
        ),
        (
            P::PaddingBottom,
            &[Property::PaddingY, Property::PaddingBottom][..],
            leg_style.padding.bottom,
        ),
        (
            P::PaddingLeft,
            &[Property::PaddingX, Property::PaddingLeft][..],
            leg_style.padding.left,
        ),
    ] {
        if legacy_won(sp, conflicts)
            && let Some(lp) = taffy_lp_to_cascade(raw_lp, true)
        {
            targets.write_b(|t| {
                match sp {
                    P::PaddingTop => t.layout.padding.top = lp,
                    P::PaddingRight => t.layout.padding.right = lp,
                    P::PaddingBottom => t.layout.padding.bottom = lp,
                    P::PaddingLeft => t.layout.padding.left = lp,
                    _ => {}
                }
                t.clear_legacy_projected_slot(sp);
            });
        }
    }
    for (sp, prop, dim, is_max) in [
        (P::Width, Property::Width, leg_style.size.width, false),
        (P::Height, Property::Height, leg_style.size.height, false),
        (
            P::MinWidth,
            Property::MinWidth,
            leg_style.min_size.width.into(),
            false,
        ),
        (
            P::MinHeight,
            Property::MinHeight,
            leg_style.min_size.height.into(),
            false,
        ),
        (
            P::MaxWidth,
            Property::MaxWidth,
            leg_style.max_size.width.into(),
            true,
        ),
        (
            P::MaxHeight,
            Property::MaxHeight,
            leg_style.max_size.height.into(),
            true,
        ),
    ] {
        if legacy_won(sp, &[prop])
            && let Some(sz) = taffy_dim_to_size(dim, is_max)
        {
            targets.write_b(|t| {
                match sp {
                    P::Width => t.layout.width = sz,
                    P::Height => t.layout.height = sz,
                    P::MinWidth => t.layout.min_width = sz,
                    P::MinHeight => t.layout.min_height = sz,
                    P::MaxWidth => t.layout.max_width = sz,
                    P::MaxHeight => t.layout.max_height = sz,
                    _ => {}
                }
                t.clear_legacy_projected_slot(sp);
            });
        }
    }
    if legacy_won(P::Position, &[Property::Position]) {
        let pos = match leg_style.position {
            TaffyPosition::Static => PositionVal::Static,
            TaffyPosition::Relative => PositionVal::Relative,
            TaffyPosition::Absolute => PositionVal::Absolute,
            TaffyPosition::Fixed => PositionVal::Fixed,
            TaffyPosition::Sticky => PositionVal::Sticky,
        };
        targets.write_b(|t| {
            t.layout.position = pos;
            t.clear_legacy_projected_slot(P::Position);
        });
    }
    for (sp, prop, raw_lpa) in [
        (P::Top, Property::InsetTop, leg_style.inset.top),
        (P::Right, Property::InsetRight, leg_style.inset.right),
        (P::Bottom, Property::InsetBottom, leg_style.inset.bottom),
        (P::Left, Property::InsetLeft, leg_style.inset.left),
    ] {
        if legacy_won(sp, &[prop])
            && let Some(lpa) = taffy_lpa_to_cascade(raw_lpa)
        {
            targets.write_b(|t| {
                match sp {
                    P::Top => t.layout.insets.top = lpa,
                    P::Right => t.layout.insets.right = lpa,
                    P::Bottom => t.layout.insets.bottom = lpa,
                    P::Left => t.layout.insets.left = lpa,
                    _ => {}
                }
                t.clear_legacy_projected_slot(sp);
            });
        }
    }
    if legacy_won(P::AspectRatio, &[Property::AspectRatio]) {
        let ar = leg_style.aspect_ratio.map_or(AspectRatioVal::Auto, |r| {
            AspectRatioVal::Ratio(FixedFactor::from_f64(f64::from(r)), FixedFactor::ONE)
        });
        targets.write_b(|t| {
            t.layout.aspect_ratio = ar;
            t.clear_legacy_projected_slot(P::AspectRatio);
        });
    }
    if legacy_won(P::GridAutoFlow, &[Property::GridAutoFlow]) {
        let gaf = match leg_style.grid_auto_flow {
            TaffyGridAutoFlow::Row => GridAutoFlowVal::Row,
            TaffyGridAutoFlow::Column => GridAutoFlowVal::Column,
            TaffyGridAutoFlow::RowDense => GridAutoFlowVal::RowDense,
            TaffyGridAutoFlow::ColumnDense => GridAutoFlowVal::ColumnDense,
        };
        targets.write_b(|t| {
            t.layout.grid_auto_flow = gaf;
            t.clear_legacy_projected_slot(P::GridAutoFlow);
        });
    }

    // --- Bucket B: 网格非继承（同步清空落败组件层残留的具名线与文本伴随字段） ---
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
            {
                let grid = Arc::make_mut(
                    t.grid
                        .get_or_insert_with(|| Arc::new(GridTracks::default())),
                );
                if legacy_won(P::GridTemplateColumns, &[Property::GridTemplateColumns]) {
                    grid.template_columns_typed =
                        taffy_grid_template_to_cascade(&leg_style.grid_template_columns);
                    grid.template_column_names_typed = None;
                    grid.template_columns = None;
                }
                if legacy_won(P::GridTemplateRows, &[Property::GridTemplateRows]) {
                    grid.template_rows_typed =
                        taffy_grid_template_to_cascade(&leg_style.grid_template_rows);
                    grid.template_row_names_typed = None;
                    grid.template_rows = None;
                }
                if legacy_won(P::GridAutoColumns, &[Property::GridAutoColumns]) {
                    grid.auto_columns_typed =
                        taffy_auto_tracks_to_cascade(&leg_style.grid_auto_columns);
                    grid.auto_columns = None;
                }
                if legacy_won(P::GridAutoRows, &[Property::GridAutoRows]) {
                    grid.auto_rows_typed = taffy_auto_tracks_to_cascade(&leg_style.grid_auto_rows);
                    grid.auto_rows = None;
                }
                if legacy_won(P::GridColumnStart, &[Property::GridColumn]) {
                    grid.column_start_typed =
                        taffy_grid_placement_to_cascade(&leg_style.grid_column.start);
                    grid.column_start = None;
                }
                if legacy_won(P::GridColumnEnd, &[Property::GridColumn]) {
                    grid.column_end_typed =
                        taffy_grid_placement_to_cascade(&leg_style.grid_column.end);
                    grid.column_end = None;
                }
                if legacy_won(P::GridRowStart, &[Property::GridRow]) {
                    grid.row_start_typed =
                        taffy_grid_placement_to_cascade(&leg_style.grid_row.start);
                    grid.row_start = None;
                }
                if legacy_won(P::GridRowEnd, &[Property::GridRow]) {
                    grid.row_end_typed = taffy_grid_placement_to_cascade(&leg_style.grid_row.end);
                    grid.row_end = None;
                }
            }
            for &(sp, prop) in &grid_checks {
                if legacy_won(sp, &[prop]) {
                    t.clear_legacy_projected_slot(sp);
                }
            }
        });
    }

    // --- Bucket B: 动效非继承（含 `transition-none` 重置与 8 个 `animation-*` 伴随长手全量同步） ---
    let tr_won = legacy_won(P::Transform, &[Property::Transform]);
    let td_won = legacy_won(P::TransitionDuration, &[Property::Transition]);
    let tp_won = legacy_won(P::TransitionProperty, &[Property::Transition]);
    let te_won = legacy_won(P::TransitionTimingFunction, &[Property::Transition]);
    let an_name_won = legacy_won(P::AnimationName, &[Property::Animation]);
    let an_dur_won = legacy_won(P::AnimationDuration, &[Property::Animation]);
    let an_tf_won = legacy_won(P::AnimationTimingFunction, &[Property::Animation]);
    let an_iter_won = legacy_won(P::AnimationIterationCount, &[Property::Animation]);
    let an_delay_won = legacy_won(P::AnimationDelay, &[Property::Animation]);
    let an_dir_won = legacy_won(P::AnimationDirection, &[Property::Animation]);
    let an_fill_won = legacy_won(P::AnimationFillMode, &[Property::Animation]);
    let an_play_won = legacy_won(P::AnimationPlayState, &[Property::Animation]);
    if tr_won
        || td_won
        || tp_won
        || te_won
        || an_name_won
        || an_dur_won
        || an_tf_won
        || an_iter_won
        || an_delay_won
        || an_dir_won
        || an_fill_won
        || an_play_won
    {
        static SPIN_STR: OnceLock<Arc<str>> = OnceLock::new();
        static PULSE_STR: OnceLock<Arc<str>> = OnceLock::new();
        static LINEAR_STR: OnceLock<Arc<str>> = OnceLock::new();
        static EASE_IN_OUT_STR: OnceLock<Arc<str>> = OnceLock::new();
        static INFINITE_STR: OnceLock<Arc<str>> = OnceLock::new();

        targets.write_b(|t| {
            {
                let eff = Arc::make_mut(
                    t.effects
                        .get_or_insert_with(|| Arc::new(Effects::default())),
                );
                if tr_won {
                    let mut ops = Vec::new();
                    append_legacy_transform_ops(
                        leg_resolved.transform,
                        leg_resolved.has_declared_transform,
                        &mut ops,
                    );
                    eff.transform_ops = (!ops.is_empty()).then(|| Arc::from(ops));
                    eff.transform = None;
                }
                if td_won {
                    eff.transition_duration = leg_resolved.transition.map_or(FixedMs::ZERO, |tr| {
                        FixedMs::from_f64_ms(f64::from(tr.duration_millis()))
                    });
                }
                if tp_won {
                    // 旧 `Property::Transition` 仅编码 `(duration, easing)`（`transition-none` 经由 `0ms` 禁用），
                    // 隐含目标属性掩码恒为 `ALL`（与 `overlay_effects_and_misc` 单源对齐，避免与内联 `transition-duration` 分歧）。
                    let mask = leg_resolved
                        .transition
                        .map_or(TransitionPropertyMask::ALL, |tr| tr.properties());
                    eff.transition_property_mask = mask;
                    eff.transition_property = Some(legacy_transition_property_str(mask));
                }
                if te_won {
                    let easing = leg_resolved
                        .transition
                        .map(|tr| tr.to_exact_easing())
                        .filter(|&te| te != TransitionEasing::EASE);
                    eff.transition_easing = easing;
                    eff.transition_timing_function = easing.map(format_transition_easing);
                }
                if an_name_won {
                    let (builtin, name) = match leg_resolved.animation {
                        LoopAnimation::None => (BuiltinAnimationVal::None, None),
                        LoopAnimation::Spin => (
                            BuiltinAnimationVal::Spin,
                            Some(cached_arc_str(&SPIN_STR, "spin")),
                        ),
                        LoopAnimation::Pulse => (
                            BuiltinAnimationVal::Pulse,
                            Some(cached_arc_str(&PULSE_STR, "pulse")),
                        ),
                    };
                    eff.builtin_animation = builtin;
                    eff.animation_name = name;
                }
                if an_dur_won {
                    eff.animation_duration = match leg_resolved.animation {
                        LoopAnimation::None => FixedMs::ZERO,
                        LoopAnimation::Spin => FixedMs::from_f64_ms(1000.0),
                        LoopAnimation::Pulse => FixedMs::from_f64_ms(1600.0),
                    };
                }
                if an_tf_won {
                    let (easing, tf_str) = match leg_resolved.animation {
                        LoopAnimation::None => (None, None),
                        LoopAnimation::Spin => (
                            Some(TransitionEasing::LINEAR),
                            Some(cached_arc_str(&LINEAR_STR, "linear")),
                        ),
                        LoopAnimation::Pulse => (
                            Some(TransitionEasing::EASE_IN_OUT),
                            Some(cached_arc_str(&EASE_IN_OUT_STR, "ease-in-out")),
                        ),
                    };
                    eff.animation_easing = easing;
                    eff.animation_timing_function = tf_str;
                }
                if an_iter_won {
                    eff.animation_iteration_count = match leg_resolved.animation {
                        LoopAnimation::None => None,
                        LoopAnimation::Spin | LoopAnimation::Pulse => {
                            Some(cached_arc_str(&INFINITE_STR, "infinite"))
                        }
                    };
                }
                if an_delay_won {
                    eff.animation_delay = FixedMs::ZERO;
                }
                if an_dir_won {
                    eff.animation_direction = None;
                }
                if an_fill_won {
                    eff.animation_fill_mode = None;
                }
                if an_play_won {
                    eff.animation_play_state = None;
                }
                if td_won
                    || tp_won
                    || te_won
                    || an_name_won
                    || an_dur_won
                    || an_tf_won
                    || an_iter_won
                    || an_delay_won
                    || an_dir_won
                    || an_fill_won
                    || an_play_won
                {
                    let motion = Arc::make_mut(
                        eff.motion
                            .get_or_insert_with(|| Arc::new(MotionStyle::default())),
                    );
                    if td_won {
                        motion.transition_durations = Some(Arc::from([eff.transition_duration]));
                    }
                    if tp_won {
                        let mask = eff.transition_property_mask;
                        let targets: Vec<TransitionTarget> = if mask == TransitionPropertyMask::NONE
                        {
                            vec![TransitionTarget::None]
                        } else if mask == TransitionPropertyMask::ALL {
                            vec![TransitionTarget::All]
                        } else {
                            let mut v = Vec::new();
                            for (bit, prop) in [
                                (TransitionPropertyMask::COLOR, P::Color),
                                (TransitionPropertyMask::BACKGROUND_COLOR, P::BackgroundColor),
                                (TransitionPropertyMask::BORDER_COLOR, P::BorderColor),
                                (TransitionPropertyMask::OUTLINE_COLOR, P::OutlineColor),
                                (
                                    TransitionPropertyMask::TEXT_DECORATION_COLOR,
                                    P::TextDecorationColor,
                                ),
                                (TransitionPropertyMask::FILL, P::Fill),
                                (TransitionPropertyMask::STROKE, P::Stroke),
                                (TransitionPropertyMask::OPACITY, P::Opacity),
                                (TransitionPropertyMask::BORDER_RADIUS, P::BorderRadius),
                                (TransitionPropertyMask::BOX_SHADOW, P::BoxShadow),
                                (TransitionPropertyMask::TRANSFORM, P::Transform),
                            ] {
                                if mask.contains(bit) {
                                    v.push(TransitionTarget::Standard(prop));
                                }
                            }
                            if v.is_empty() {
                                vec![TransitionTarget::None]
                            } else {
                                v
                            }
                        };
                        motion.transition_properties = Some(Arc::from(targets));
                        motion.transition_behaviors =
                            Some(Arc::from([TransitionBehaviorVal::Normal]));
                    }
                    if te_won {
                        motion.transition_easings = Some(Arc::from([EasingFunction::CubicBezier(
                            eff.transition_easing.unwrap_or(TransitionEasing::EASE),
                        )]));
                    }
                    if an_name_won {
                        motion.animation_names = Some(Arc::from([match eff.builtin_animation {
                            BuiltinAnimationVal::None => AnimationNameVal::None,
                            BuiltinAnimationVal::Spin => {
                                AnimationNameVal::Named(cached_arc_str(&SPIN_STR, "spin"))
                            }
                            BuiltinAnimationVal::Pulse => {
                                AnimationNameVal::Named(cached_arc_str(&PULSE_STR, "pulse"))
                            }
                        }]));
                    }
                    if an_dur_won {
                        motion.animation_durations = Some(Arc::from([eff.animation_duration]));
                    }
                    if an_tf_won {
                        motion.animation_easings = Some(Arc::from([EasingFunction::CubicBezier(
                            eff.animation_easing.unwrap_or(TransitionEasing::EASE),
                        )]));
                    }
                    if an_iter_won {
                        motion.animation_iteration_counts =
                            Some(Arc::from([match eff.builtin_animation {
                                BuiltinAnimationVal::None => AnimationIterationCountVal::Finite(
                                    zenui_style::cascade::motion_ir::MotionFloat::from_f64(1.0),
                                ),
                                BuiltinAnimationVal::Spin | BuiltinAnimationVal::Pulse => {
                                    AnimationIterationCountVal::Infinite
                                }
                            }]));
                    }
                    if an_delay_won {
                        motion.animation_delays = Some(Arc::from([FixedMs::ZERO]));
                    }
                    if an_dir_won {
                        motion.animation_directions =
                            Some(Arc::from([AnimationDirectionVal::Normal]));
                    }
                    if an_fill_won {
                        motion.animation_fill_modes = Some(Arc::from([AnimationFillModeVal::None]));
                    }
                    if an_play_won {
                        motion.animation_play_states =
                            Some(Arc::from([AnimationPlayStateVal::Running]));
                    }
                    if motion.is_default() {
                        eff.motion = None;
                    }
                }
            }
            for (won, sp) in [
                (tr_won, P::Transform),
                (td_won, P::TransitionDuration),
                (tp_won, P::TransitionProperty),
                (te_won, P::TransitionTimingFunction),
                (an_name_won, P::AnimationName),
                (an_dur_won, P::AnimationDuration),
                (an_tf_won, P::AnimationTimingFunction),
                (an_iter_won, P::AnimationIterationCount),
                (an_delay_won, P::AnimationDelay),
                (an_dir_won, P::AnimationDirection),
                (an_fill_won, P::AnimationFillMode),
                (an_play_won, P::AnimationPlayState),
            ] {
                if won {
                    t.clear_legacy_projected_slot(sp);
                }
            }
        });
    }
    targets.finish_b();

    // --- Bucket C: 继承属性（仅写入 `primary`，绝不泄漏给普通后代；登记 `written_inherited` 供伪元素隐式继承） ---
    if legacy_won(P::FontWeight, &[Property::FontWeight]) {
        let fw = leg_resolved.text.weight;
        targets.write_c(|t| {
            t.text.font_weight = fw;
            t.clear_legacy_projected_slot(P::FontWeight);
            t.mark_legacy_projected_inherited(P::FontWeight);
        });
    }
    if legacy_won(P::TextAlign, &[Property::TextAlign]) {
        let ta = match leg_resolved.text.align {
            TextAlign::Start => TextAlignVal::Start,
            TextAlign::End => TextAlignVal::End,
            TextAlign::Left => TextAlignVal::Left,
            TextAlign::Right => TextAlignVal::Right,
            TextAlign::Center => TextAlignVal::Center,
        };
        targets.write_c(|t| {
            t.text.text_align = ta;
            t.clear_legacy_projected_slot(P::TextAlign);
            t.mark_legacy_projected_inherited(P::TextAlign);
        });
    }
    if legacy_won(P::LetterSpacing, &[Property::LetterSpacing]) {
        let ls = leg_resolved.text.letter_spacing;
        let sp = if ls.fixed() == 0 {
            SpacingVal::Normal
        } else {
            let px = FixedPx::from_f64_px(f64::from(ls.resolve(final_resolved.text.size)));
            if px == FixedPx::ZERO {
                SpacingVal::Normal
            } else {
                SpacingVal::Px(px)
            }
        };
        targets.write_c(|t| {
            t.text.letter_spacing = sp;
            t.clear_legacy_projected_slot(P::LetterSpacing);
            t.mark_legacy_projected_inherited(P::LetterSpacing);
        });
    }
    if legacy_won(P::WordBreak, &[Property::WordBreak]) {
        let wb = match leg_resolved.text.word_break {
            WordBreak::Normal => WordBreakVal::Normal,
            WordBreak::BreakAll => WordBreakVal::BreakAll,
            WordBreak::KeepAll => WordBreakVal::KeepAll,
        };
        targets.write_c(|t| {
            t.text.word_break = wb;
            t.clear_legacy_projected_slot(P::WordBreak);
            t.mark_legacy_projected_inherited(P::WordBreak);
        });
    }
    if legacy_won(P::TextWrapMode, &[Property::TextWrap]) {
        let tw = match leg_resolved.text.text_wrap {
            TextWrapMode::Wrap => TextWrapModeVal::Wrap,
            TextWrapMode::NoWrap => TextWrapModeVal::Nowrap,
        };
        targets.write_c(|t| {
            t.text.text_wrap_mode = tw;
            t.clear_legacy_projected_slot(P::TextWrapMode);
            t.mark_legacy_projected_inherited(P::TextWrapMode);
        });
    }
    if legacy_won(P::OverflowWrap, &[Property::OverflowWrap]) {
        let ow = match leg_resolved.text.overflow_wrap {
            OverflowWrap::Normal => OverflowWrapVal::Normal,
            OverflowWrap::BreakWord => OverflowWrapVal::BreakWord,
            OverflowWrap::Anywhere => OverflowWrapVal::Anywhere,
        };
        targets.write_c(|t| {
            t.text.overflow_wrap = ow;
            t.clear_legacy_projected_slot(P::OverflowWrap);
            t.mark_legacy_projected_inherited(P::OverflowWrap);
        });
    }
    if legacy_won(P::Cursor, &[Property::Cursor]) {
        let cur = cursor_from_zenui(leg_cursor);
        targets.write_c(|t| {
            t.props.cursor = cur;
            t.clear_legacy_projected_slot(P::Cursor);
            t.mark_legacy_projected_inherited(P::Cursor);
        });
    }
    if legacy_won(P::StrokeWidth, &[Property::IconStroke]) {
        let sw = LengthPercentage::Px(FixedPx::from_f64_px(
            f64::from(leg_resolved.icon_stroke).max(0.0),
        ));
        targets.write_c(|t| {
            t.paint.stroke_width = sw;
            t.clear_legacy_projected_slot(P::StrokeWidth);
            t.mark_legacy_projected_inherited(P::StrokeWidth);
        });
    }
    targets.finish_c();
}
