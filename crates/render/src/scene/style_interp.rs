//! 场景绘制样式的阴影、过渡与旧胜出位集类型。

use taffy::prelude::{
    FromFr, FromLength, GridPlacement, Line, MaxTrackSizingFunction, MinTrackSizingFunction,
    TaffyAuto, TaffyMaxContent, TaffyMinContent, TaffyZero, TrackSizingFunction,
};
use taffy::style::{
    Direction as TaffyDirection, GridTemplateComponent, GridTemplateRepetition, RepetitionCount,
};
use zenui_presentation::SnapshotElement;
use zenui_style::cascade::{
    FixedFactor, FontStyleVal, LengthPercentageOrAuto, TextAlignVal, TextDecorationLineFlags,
    TextDecorationThicknessVal, TransitionEasing, TransitionPropertyMask,
};
use zenui_style::token::{CubicBezier, LineHeight};
use zenui_style::{Direction, GridSpan, GridTemplate, GridTrack, Property, TextDecoration};

use crate::icon::IconElement;
use crate::layout::geometry::{Point, Rect};
use crate::text::{MAX_SYNTHETIC_OBLIQUE_DEG, ShapedText, TextStyle, line_geometry};

use super::style::{Intrinsic, ResolvedStyle};
use super::{DecorationKind, PositionedGlyph, TextRun, Visual};

/// 主题 `shadow.*` token 解析后的绘制阴影。
///
/// 几何以逻辑点表示；颜色是主题 `color.shadow` 解析后的 RGBA 字节。阴影画在
/// 元素边框盒之下，不进入布局、命中或辅助功能边界。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shadow {
    offset_x: f32,
    offset_y: f32,
    blur: f32,
    spread: f32,
    color: [u8; 4],
}

impl Shadow {
    /// 以逻辑点几何与 RGBA 颜色构造。
    pub const fn new(offset_x: f32, offset_y: f32, blur: f32, spread: f32, color: [u8; 4]) -> Self {
        Self {
            offset_x,
            offset_y,
            blur,
            spread,
            color,
        }
    }

    /// 水平偏移（逻辑点）。
    pub const fn offset_x(self) -> f32 {
        self.offset_x
    }

    /// 垂直偏移（逻辑点）。
    pub const fn offset_y(self) -> f32 {
        self.offset_y
    }

    /// 模糊半径（逻辑点）；0 表示硬边。
    pub const fn blur(self) -> f32 {
        self.blur
    }

    /// 扩散半径（逻辑点）；负值收缩。
    pub const fn spread(self) -> f32 {
        self.spread
    }

    /// 阴影颜色（RGBA 字节）。
    pub const fn color(self) -> [u8; 4] {
        self.color
    }
}

/// 确定性 32 步二分三次贝塞尔曲线采样器（支持越界回弹 `y` 控制点）。
pub(crate) fn sample_cubic_bezier_f64(x1: f64, y1: f64, x2: f64, y2: f64, progress: f32) -> f32 {
    let x = f64::from(progress.clamp(0.0, 1.0));
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }
    let curve = |t: f64| {
        let inv = 1.0 - t;
        3.0 * inv * inv * t * x1 + 3.0 * inv * t * t * x2 + t * t * t
    };
    let mut low = 0.0_f64;
    let mut high = 1.0_f64;
    for _ in 0..32 {
        let mid = (low + high) * 0.5;
        if curve(mid) < x {
            low = mid;
        } else {
            high = mid;
        }
    }
    let t = (low + high) * 0.5;
    let inv = 1.0 - t;
    (3.0 * inv * inv * t * y1 + 3.0 * inv * t * t * y2 + t * t * t) as f32
}

/// 一条已解析的 paint 过渡：毫秒时长、缓动曲线与目标属性掩码。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaintTransition {
    duration_ms: u32,
    easing: CubicBezier,
    exact_easing: Option<TransitionEasing>,
    properties: TransitionPropertyMask,
}

impl PaintTransition {
    /// 以毫秒时长与曲线构造（默认作用于全部 S01 绘制过渡属性）。
    pub const fn new(duration_ms: u16, easing: CubicBezier) -> Self {
        Self::with_properties(duration_ms, easing, TransitionPropertyMask::ALL)
    }

    /// 以毫秒时长、缓动曲线与目标属性掩码构造。
    pub const fn with_properties(
        duration_ms: u16,
        easing: CubicBezier,
        properties: TransitionPropertyMask,
    ) -> Self {
        Self {
            duration_ms: duration_ms as u32,
            easing,
            exact_easing: None,
            properties,
        }
    }

    /// 以无截断的级联时长（`u32` 毫秒）与精确三次贝塞尔控制点构造。
    pub(crate) fn from_cascade(
        duration_ms: u32,
        exact: TransitionEasing,
        properties: TransitionPropertyMask,
    ) -> Self {
        let to_permille = |f: FixedFactor| -> i16 {
            (f.to_f32() * 1000.0)
                .round()
                .clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16
        };
        let easing = CubicBezier::new(
            to_permille(exact.x1),
            to_permille(exact.y1),
            to_permille(exact.x2),
            to_permille(exact.y2),
        );
        Self {
            duration_ms,
            easing,
            exact_easing: Some(exact),
            properties,
        }
    }

    /// 动画时长（毫秒，`u16` 兼容视图；超过 65,535 ms 时饱和，精确值请用 [`Self::duration_millis`]）。
    pub const fn duration_ms(self) -> u16 {
        if self.duration_ms > u16::MAX as u32 {
            u16::MAX
        } else {
            self.duration_ms as u16
        }
    }

    /// 动画时长（毫秒，无 `u16` 截断）；0 表示没有中间帧。
    pub const fn duration_millis(self) -> u32 {
        self.duration_ms
    }

    /// 缓动曲线（千分比兼容视图；大越界控制点精确值请用 [`Self::easing_points`]）。
    pub const fn easing(self) -> CubicBezier {
        self.easing
    }

    /// 无截断的三次贝塞尔控制点 `(x1, y1, x2, y2)`。
    pub fn easing_points(self) -> (f32, f32, f32, f32) {
        if let Some(te) = self.exact_easing {
            (
                te.x1.to_f32(),
                te.y1.to_f32(),
                te.x2.to_f32(),
                te.y2.to_f32(),
            )
        } else {
            (
                f32::from(self.easing.x1()) / 1_000.0,
                f32::from(self.easing.y1()) / 1_000.0,
                f32::from(self.easing.x2()) / 1_000.0,
                f32::from(self.easing.y2()) / 1_000.0,
            )
        }
    }

    /// 转为级联精确缓动控制点，供级联长手合并继承旧过渡曲线时使用。
    pub(crate) fn to_exact_easing(self) -> TransitionEasing {
        if let Some(te) = self.exact_easing {
            te
        } else {
            TransitionEasing {
                x1: FixedFactor::from_f64(f64::from(self.easing.x1()) / 1_000.0),
                y1: FixedFactor::from_f64(f64::from(self.easing.y1()) / 1_000.0),
                x2: FixedFactor::from_f64(f64::from(self.easing.x2()) / 1_000.0),
                y2: FixedFactor::from_f64(f64::from(self.easing.y2()) / 1_000.0),
            }
        }
    }

    /// 级联精确缓动覆盖（用于无截断采样）。
    pub(crate) const fn exact_easing(self) -> Option<TransitionEasing> {
        self.exact_easing
    }

    /// 参与本过渡的 S01 绘制属性掩码。
    pub const fn properties(self) -> TransitionPropertyMask {
        self.properties
    }
}

/// 旧 `resolve_style` 在当前条件与状态环境下的实际胜出属性集合（零堆分配位集）。
///
/// 供并存期级联桥区分「当前激活的旧声明」与「未激活的条件变体声明（如未悬停的 `hover:*`）」。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct LegacyWinners(u128);

const _: () = assert!((Property::Animation as usize) < 128);

impl LegacyWinners {
    #[inline]
    pub(crate) fn insert(&mut self, property: Property) {
        self.0 |= 1u128 << (property as usize);
    }

    #[inline]
    pub(crate) const fn contains(self, property: Property) -> bool {
        (self.0 & (1u128 << (property as usize))) != 0
    }

    #[inline]
    pub(crate) const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

/// 显式网格模板到 Taffy 轨道组件。
pub(super) fn grid_template<S: taffy::CheapCloneStr>(
    template: GridTemplate,
) -> Vec<GridTemplateComponent<S>> {
    match template {
        GridTemplate::None => Vec::new(),
        GridTemplate::Single(track) => vec![GridTemplateComponent::Single(taffy_track(track))],
        GridTemplate::Repeat { count, track } => {
            if count == 0 {
                return Vec::new();
            }
            vec![GridTemplateComponent::Repeat(GridTemplateRepetition {
                count: RepetitionCount::Count(u16::from(count)),
                tracks: vec![taffy_track(track)],
                line_names: Vec::new(),
            })]
        }
    }
}

/// 一个轨道尺寸到 Taffy 尺寸函数。
pub(super) fn taffy_track(track: GridTrack) -> TrackSizingFunction {
    match track {
        GridTrack::Auto => TrackSizingFunction::AUTO,
        GridTrack::MinContent => TrackSizingFunction::MIN_CONTENT,
        GridTrack::MaxContent => TrackSizingFunction::MAX_CONTENT,
        GridTrack::Fixed(points) => TrackSizingFunction::from_length(points.max(0) as f32),
        GridTrack::Fraction(fraction) => TrackSizingFunction {
            min: MinTrackSizingFunction::ZERO,
            max: MaxTrackSizingFunction::from_fr(f64::from(fraction.max(1))),
        },
    }
}

/// 一个轴上的跨度到 Taffy 线放置。
pub(super) fn grid_line<S: taffy::CheapCloneStr>(span: GridSpan) -> Line<GridPlacement<S>> {
    match span {
        GridSpan::Tracks(0) => Line {
            start: GridPlacement::Auto,
            end: GridPlacement::Auto,
        },
        GridSpan::Tracks(tracks) => Line {
            start: GridPlacement::Span(tracks),
            end: GridPlacement::Auto,
        },
        GridSpan::Full => Line {
            start: taffy::style_helpers::line(1),
            end: taffy::style_helpers::line(-1),
        },
    }
}

pub(super) fn line_multiplier(line: LineHeight) -> f32 {
    line.fixed() as f32 / 64.0
}

/// 把环境或元素方向映射到 Taffy 的布局方向。
pub(super) const fn taffy_direction(direction: Direction) -> TaffyDirection {
    match direction {
        Direction::Ltr => TaffyDirection::Ltr,
        Direction::Rtl => TaffyDirection::Rtl,
    }
}

/// 逻辑文本对齐到物理边；显式 left/right/center/justify 不随方向翻转。
pub(super) const fn physical_text_align(align: TextAlignVal, direction: Direction) -> TextAlignVal {
    match align {
        TextAlignVal::Start if direction.is_rtl() => TextAlignVal::Right,
        TextAlignVal::Start => TextAlignVal::Left,
        TextAlignVal::End if direction.is_rtl() => TextAlignVal::Left,
        TextAlignVal::End => TextAlignVal::Right,
        TextAlignVal::Left | TextAlignVal::Center | TextAlignVal::Right | TextAlignVal::Justify => {
            align
        }
    }
}

/// 后端为该元素绘制哪一种内建视觉。
pub(super) fn visual(intrinsic: Intrinsic, element: &SnapshotElement) -> Visual {
    match intrinsic {
        Intrinsic::Text => Visual::Text,
        Intrinsic::Button => Visual::Button {
            pressed: element.pressed(),
        },
        Intrinsic::Checkbox => Visual::Checkbox {
            checked: element.checked().unwrap_or(false),
        },
        Intrinsic::TextInput => Visual::TextInput,
        Intrinsic::Icon => Visual::Icon,
        Intrinsic::Image => Visual::Image,
        Intrinsic::View | Intrinsic::Form | Intrinsic::Overlay => Visual::Container,
    }
}

/// 场景坐标下的 run：内容坐标统一平移；shaping 本身与偏移无关。
pub(super) fn translated_runs(runs: &[TextRun], translation: Point) -> Vec<TextRun> {
    runs.iter()
        .map(|run| {
            TextRun::new(
                run.font().clone(),
                run.font_size(),
                run.normalized_coords().to_vec(),
                run.baseline() + translation.y,
                run.glyphs()
                    .iter()
                    .map(|glyph| PositionedGlyph {
                        id: glyph.id,
                        x: glyph.x + translation.x,
                        y: glyph.y + translation.y,
                        advance: glyph.advance,
                    })
                    .collect(),
                run.skew_degrees(),
                run.underline_thickness(),
                run.font_smoothing(),
            )
        })
        .collect()
}

/// 将离屏文本盒矩形按有效 `text-shadow`（含 `::placeholder` 覆写）、非默认装饰偏移/粗细与
/// 斜体/合成倾斜外探量外扩，使边框盒离屏但文本特效落入视口的文本仍被整形。
pub(super) fn expand_for_text_overflow_effects(
    rect: Rect,
    visuals: Option<&super::PaintVisuals>,
    propagated: &[super::text_decoration::PropagatedDecorationSpec],
    style: TextStyle,
    is_placeholder_text: bool,
) -> Rect {
    let mut left = rect.x;
    let mut top = rect.y;
    let mut right = rect.right();
    let mut bottom = rect.bottom();
    let mut include = |r: Rect| {
        left = left.min(r.x);
        top = top.min(r.y);
        right = right.max(r.right());
        bottom = bottom.max(r.bottom());
    };
    let indent_pad_x = style.resolved_indent_px(rect.width).abs();
    let dec_rect = if indent_pad_x > 0.0 {
        Rect::new(
            rect.x - indent_pad_x,
            rect.y,
            rect.width + indent_pad_x * 2.0,
            rect.height,
        )
    } else {
        rect
    };
    super::text_decoration::include_all_pre_shaping_decoration_pads(
        dec_rect,
        style,
        visuals,
        propagated,
        is_placeholder_text,
        &mut include,
    );
    let skew_pad_x = match style.font_style {
        FontStyleVal::Normal => 0.0,
        FontStyleVal::Italic => style.size * 0.35,
        FontStyleVal::Oblique => {
            let deg = if style.font_oblique_angle_cdeg == 0 {
                14.0
            } else {
                (f32::from(style.font_oblique_angle_cdeg) / 100.0)
                    .abs()
                    .clamp(0.0, MAX_SYNTHETIC_OBLIQUE_DEG)
            };
            style.size * deg.to_radians().tan()
        }
    };
    let horiz_pad_x = skew_pad_x + indent_pad_x;
    if horiz_pad_x > 0.0 {
        include(Rect::new(
            rect.x - horiz_pad_x,
            rect.y,
            rect.width + horiz_pad_x * 2.0,
            rect.height,
        ));
    }
    let Some(vis) = visuals else {
        return Rect::new(left, top, right - left, bottom - top);
    };
    let ph = is_placeholder_text
        .then_some(vis.placeholder_visual.as_ref())
        .flatten();
    let active_shadows = if let Some(ph) = ph
        && ph.text_shadows_explicit
    {
        ph.text_shadows.as_deref()
    } else {
        vis.text_shadows.as_deref()
    };
    let mut include_shadow_extents = |shadows: &[zenui_style::cascade::TextShadowLayer]| {
        for ts in shadows {
            let blur = ts.blur_radius.to_f32_px().max(0.0) * 2.0;
            let ox = ts.offset_x.to_f32_px();
            let oy = ts.offset_y.to_f32_px();
            include(Rect::new(
                rect.x - horiz_pad_x + ox - blur,
                rect.y + oy - blur,
                rect.width + (horiz_pad_x + blur) * 2.0,
                rect.height + blur * 2.0,
            ));
        }
    };
    if let Some(shadows) = active_shadows {
        include_shadow_extents(shadows);
    }
    let sel = (!is_placeholder_text)
        .then_some(vis.selection_visual.as_ref())
        .flatten();
    if let Some(sel_shadows) = sel.and_then(|s| s.text_shadows.as_deref()) {
        include_shadow_extents(sel_shadows);
    }
    Rect::new(left, top, right - left, bottom - top)
}

/// 单源解析有效文本装饰线粗细（`Auto` 按字号 8%，`FromFont` 取字体下划线度量，缺度量时回退 `Auto`）。
pub(crate) fn resolve_decoration_thickness(
    spec: TextDecorationThicknessVal,
    font_size: f32,
    font_underline_size: f32,
) -> f32 {
    match spec {
        TextDecorationThicknessVal::Auto => (font_size * 0.08).max(1.0),
        TextDecorationThicknessVal::FromFont => {
            if font_underline_size.is_finite() && font_underline_size > 0.0 {
                font_underline_size
            } else {
                (font_size * 0.08).max(1.0)
            }
        }
        TextDecorationThicknessVal::Value(lp) => lp.resolve_px(font_size).max(0.0),
    }
}

/// 单源解析有效文本装饰线位掩码（供 `text_decorations_with_overrides`、`paint_bounds` 与 `paint_item` 共用）。
pub(crate) fn effective_decoration_flags(
    base: TextDecoration,
    visuals: Option<&super::PaintVisuals>,
    override_line: Option<TextDecorationLineFlags>,
) -> TextDecorationLineFlags {
    override_line
        .or_else(|| visuals.and_then(|v| v.text_decoration_line))
        .unwrap_or(match base {
            TextDecoration::None => TextDecorationLineFlags::NONE,
            TextDecoration::Underline => TextDecorationLineFlags::UNDERLINE,
            TextDecoration::LineThrough => TextDecorationLineFlags::LINE_THROUGH,
        })
}

/// 返回 `(local_ink_bounds, local_damage_bounds)`：前者为不含 1px 抗锯齿余量的精确墨迹范围
/// （供绘制可见性判定），后者额外加 1px 抗锯齿余量供 `PaintElement.bounds` 与增量 damage 使用。
#[allow(clippy::too_many_arguments)]
pub(super) fn paint_bounds(
    rect: Rect,
    runs: &[TextRun],
    decorations: &[(DecorationKind, Rect)],
    propagated_decorations: &[super::text_decoration::PropagatedDecorationDraw],
    caret: Option<Rect>,
    icon: Option<&IconElement>,
    outline_extent: f32,
    resolved: ResolvedStyle,
    visuals: Option<&super::PaintVisuals>,
    is_placeholder_text: bool,
) -> (Rect, Rect) {
    let mut left = rect.x;
    let mut top = rect.y;
    let mut right = rect.right();
    let mut bottom = rect.bottom();
    let mut include = |candidate: Rect| {
        left = left.min(candidate.x);
        top = top.min(candidate.y);
        right = right.max(candidate.right());
        bottom = bottom.max(candidate.bottom());
    };
    let mut text_left = f32::MAX;
    let mut text_top = f32::MAX;
    let mut text_right = f32::MIN;
    let mut text_bottom = f32::MIN;
    let mut max_glyph_size = 0.0_f32;
    let is_italic = resolved.text_style().font_style == FontStyleVal::Italic;
    for run in runs {
        let size = run.font_size();
        max_glyph_size = max_glyph_size.max(size);
        let skew_pad = if run.skew_degrees().is_finite() && run.skew_degrees() != 0.0 {
            let deg = run
                .skew_degrees()
                .abs()
                .clamp(0.0, MAX_SYNTHETIC_OBLIQUE_DEG);
            (size * deg.to_radians().tan()).max(0.0)
        } else if is_italic {
            // 真斜体字体 `skew_degrees == 0`，但右侧笔画常超出 advance，与预整形外扩保持一致。
            size * 0.35
        } else {
            0.0
        };
        for glyph in run.glyphs() {
            let g_left = glyph.x.min(glyph.x + glyph.advance) - skew_pad;
            let g_width = glyph.advance.abs() + skew_pad * 2.0;
            let g = Rect::new(g_left, run.baseline() - size, g_width, size * 2.0);
            include(g);
            text_left = text_left.min(g.x);
            text_top = text_top.min(g.y);
            text_right = text_right.max(g.right());
            text_bottom = text_bottom.max(g.bottom());
        }
    }
    let active_text_shadows = visuals.and_then(|v| {
        if is_placeholder_text
            && let Some(ph) = v.placeholder_visual.as_ref()
            && ph.text_shadows_explicit
        {
            ph.text_shadows.as_deref()
        } else {
            v.text_shadows.as_deref()
        }
    });
    let shadow_overhang = max_glyph_size * 0.5;
    let mut include_text_shadows = |shadows: &[zenui_style::cascade::TextShadowLayer]| {
        for ts in shadows {
            let blur = ts.blur_radius.to_f32_px().max(0.0) * 2.0;
            let ox = ts.offset_x.to_f32_px();
            let oy = ts.offset_y.to_f32_px();
            include(Rect::new(
                text_left - shadow_overhang + ox - blur,
                text_top - shadow_overhang + oy - blur,
                (text_right - text_left) + (shadow_overhang + blur) * 2.0,
                (text_bottom - text_top) + (shadow_overhang + blur) * 2.0,
            ));
        }
    };
    if text_left < text_right
        && let Some(text_shadows) = active_text_shadows
    {
        include_text_shadows(text_shadows);
    }
    let active_sel = (!is_placeholder_text)
        .then(|| visuals.and_then(|v| v.selection_visual.as_ref()))
        .flatten();
    let has_selection = decorations
        .iter()
        .any(|(kind, _)| *kind == DecorationKind::Selection);
    if has_selection
        && text_left < text_right
        && let Some(sel_shadows) = active_sel.and_then(|s| s.text_shadows.as_deref())
    {
        include_text_shadows(sel_shadows);
    }
    let active_dec_style = if is_placeholder_text
        && let Some(ph_style) = visuals
            .and_then(|v| v.placeholder_visual.as_ref())
            .and_then(|ph| ph.text_decoration_style)
    {
        ph_style
    } else {
        visuals.map_or(zenui_style::cascade::TextDecorationStyleVal::Solid, |v| {
            v.text_decoration_style
        })
    };
    for (kind, decoration) in decorations {
        let expanded = match kind {
            DecorationKind::Underline
            | DecorationKind::Overline
            | DecorationKind::Strikethrough => {
                super::text_decoration::decoration_paint_extent(*decoration, active_dec_style)
            }
            DecorationKind::Selection
            | DecorationKind::PreeditUnderline
            | DecorationKind::AccessKey
            | DecorationKind::Caret => *decoration,
        };
        include(expanded);
    }
    for draw in propagated_decorations {
        include(super::text_decoration::decoration_paint_extent(
            draw.rect, draw.style,
        ));
    }
    if has_selection && let Some(sel) = active_sel {
        super::text_decoration::include_selection_decoration_bounds(
            runs,
            decorations,
            propagated_decorations,
            resolved,
            visuals,
            sel,
            &mut include,
        );
    }
    if let Some(caret) = caret {
        include(caret);
    }
    let mut include_outer_shadow = |ox: f32, oy: f32, blur: f32, spread: f32| {
        let sw = rect.width + spread * 2.0;
        let sh = rect.height + spread * 2.0;
        if sw <= 0.0 || sh <= 0.0 {
            return;
        }
        let blur_pad = blur.max(0.0) * 2.0;
        include(Rect::new(
            rect.x + ox - spread - blur_pad,
            rect.y + oy - spread - blur_pad,
            sw + blur_pad * 2.0,
            sh + blur_pad * 2.0,
        ));
    };
    if let Some(layers) = visuals.and_then(|v| v.box_shadows.as_deref()) {
        for layer in layers {
            if layer.inset || layer.color.0[3] == 0 {
                continue;
            }
            include_outer_shadow(
                layer.offset_x.to_f32_px(),
                layer.offset_y.to_f32_px(),
                layer.blur_radius.to_f32_px(),
                layer.spread_radius.to_f32_px(),
            );
        }
    } else if let Some(shadow) = resolved.shadow() {
        include_outer_shadow(
            shadow.offset_x(),
            shadow.offset_y(),
            shadow.blur(),
            shadow.spread(),
        );
    }
    let ink_margin = icon.map_or(0.0, |icon| icon.stroke_width() / 2.0) + outline_extent.max(0.0);
    let damage_margin = ink_margin + 1.0;
    let ink = Rect::new(
        left - ink_margin,
        top - ink_margin,
        right - left + ink_margin * 2.0,
        bottom - top + ink_margin * 2.0,
    );
    let damage = Rect::new(
        left - damage_margin,
        top - damage_margin,
        right - left + damage_margin * 2.0,
        bottom - top + damage_margin * 2.0,
    );
    (ink, damage)
}

/// 去重后的文本视觉行度量（合并同一视觉行上多 `TextRun` 的重复基线，消除二分重复键偏置）。
#[derive(Clone, Copy, Debug)]
pub(crate) struct VisualLine {
    pub(crate) baseline: f64,
    pub(crate) font_size: f32,
    pub(crate) font_underline_thickness: f32,
    pub(crate) mid_y: f64,
}

/// 按视觉行去重的 `O(log L)` 行查找索引（`paint_bounds` 与 `paint` 共用单一真相源）。
pub(crate) struct VisualLineIndex {
    pub(crate) lines: Vec<VisualLine>,
    mid_order: Vec<(f64, usize)>,
}

impl VisualLineIndex {
    pub(crate) fn build(runs: &[TextRun]) -> Self {
        if runs.is_empty() {
            return Self {
                lines: Vec::new(),
                mid_order: Vec::new(),
            };
        }
        let mut raw: Vec<(f64, f32, f32)> = runs
            .iter()
            .map(|r| {
                (
                    f64::from(r.baseline()),
                    r.font_size(),
                    r.underline_thickness(),
                )
            })
            .collect();
        raw.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut lines: Vec<VisualLine> = Vec::with_capacity(raw.len());
        for (b, fs, ul) in raw {
            if let Some(prev) = lines.last_mut()
                && (b - prev.baseline).abs() <= 1e-3
            {
                if fs > prev.font_size {
                    prev.font_size = fs;
                    prev.mid_y = prev.baseline - 0.35 * f64::from(fs);
                }
                if prev.font_underline_thickness <= 0.0 && ul > 0.0 {
                    prev.font_underline_thickness = ul;
                }
            } else {
                lines.push(VisualLine {
                    baseline: b,
                    font_size: fs,
                    font_underline_thickness: ul,
                    mid_y: b - 0.35 * f64::from(fs),
                });
            }
        }
        let mut mid_order: Vec<(f64, usize)> = lines
            .iter()
            .enumerate()
            .map(|(idx, l)| (l.mid_y, idx))
            .collect();
        mid_order.sort_by(|a, b| a.0.total_cmp(&b.0));
        Self { lines, mid_order }
    }

    pub(crate) fn nearest_by_baseline(&self, target_y: f64) -> Option<usize> {
        if self.lines.is_empty() {
            return None;
        }
        let pos = self.lines.partition_point(|l| l.baseline < target_y);
        match (
            pos.checked_sub(1).map(|i| (self.lines[i].baseline, i)),
            self.lines.get(pos).map(|l| (l.baseline, pos)),
        ) {
            (Some((yl, il)), Some((yr, ir))) => {
                Some(if (yl - target_y).abs() <= (yr - target_y).abs() {
                    il
                } else {
                    ir
                })
            }
            (Some((_, i)), None) | (None, Some((_, i))) => Some(i),
            (None, None) => None,
        }
    }

    pub(crate) fn nearest_by_mid_y(&self, target_y: f64) -> Option<usize> {
        if self.mid_order.is_empty() {
            return None;
        }
        let pos = self.mid_order.partition_point(|&(y, _)| y < target_y);
        match (
            pos.checked_sub(1).map(|i| self.mid_order[i]),
            self.mid_order.get(pos).copied(),
        ) {
            (Some((yl, il)), Some((yr, ir))) => {
                Some(if (yl - target_y).abs() <= (yr - target_y).abs() {
                    il
                } else {
                    ir
                })
            }
            (Some((_, i)), None) | (None, Some((_, i))) => Some(i),
            (None, None) => None,
        }
    }
}

/// 文本装饰线的绘制矩形；行范围来自与字形相同的已接受布局（支持下划线/上划线/删除线组合及粗细偏移）。
pub(super) fn text_decorations(
    style: TextStyle,
    visuals: Option<&super::PaintVisuals>,
    shaped: &ShapedText,
    origin: Point,
) -> Vec<(DecorationKind, Rect)> {
    text_decorations_with_overrides(style, visuals, None, shaped, origin)
}

/// 占位符文本装饰线（优先应用 `::placeholder` 显式声明的装饰线掩码、粗细与下划线偏移）。
pub(super) fn placeholder_text_decorations(
    style: TextStyle,
    visuals: Option<&super::PaintVisuals>,
    placeholder: Option<&super::pseudo::PlaceholderVisual>,
    shaped: &ShapedText,
    origin: Point,
) -> Vec<(DecorationKind, Rect)> {
    text_decorations_with_overrides(style, visuals, placeholder, shaped, origin)
}

fn text_decorations_with_overrides(
    style: TextStyle,
    visuals: Option<&super::PaintVisuals>,
    placeholder: Option<&super::pseudo::PlaceholderVisual>,
    shaped: &ShapedText,
    origin: Point,
) -> Vec<(DecorationKind, Rect)> {
    let flags = effective_decoration_flags(
        style.decoration,
        visuals,
        placeholder.and_then(|ph| ph.text_decoration_line),
    );
    if flags == TextDecorationLineFlags::NONE {
        return Vec::new();
    }
    let thickness_spec = placeholder
        .and_then(|ph| ph.text_decoration_thickness)
        .unwrap_or_else(|| {
            visuals.map_or(TextDecorationThicknessVal::Auto, |v| {
                v.text_decoration_thickness
            })
        });
    let underline_offset = super::text_decoration::resolve_underline_offset_px(
        placeholder
            .and_then(|ph| ph.text_underline_offset)
            .unwrap_or_else(|| {
                visuals.map_or(LengthPercentageOrAuto::Auto, |v| v.text_underline_offset)
            }),
        style.size,
    );
    let mut out = Vec::new();
    for line in line_geometry(shaped.layout(), origin) {
        let thickness =
            resolve_decoration_thickness(thickness_spec, style.size, line.underline_thickness);
        if !thickness.is_finite() || thickness <= 0.0 {
            continue;
        }
        let width = line.right - line.left;
        if flags.contains(TextDecorationLineFlags::UNDERLINE) {
            out.push((
                DecorationKind::Underline,
                Rect::new(
                    line.left,
                    line.baseline + underline_offset,
                    width,
                    thickness,
                ),
            ));
        }
        if flags.contains(TextDecorationLineFlags::OVERLINE) {
            out.push((
                DecorationKind::Overline,
                Rect::new(
                    line.left,
                    line.baseline - style.size * 0.85,
                    width,
                    thickness,
                ),
            ));
        }
        if flags.contains(TextDecorationLineFlags::LINE_THROUGH) {
            out.push((
                DecorationKind::Strikethrough,
                Rect::new(
                    line.left,
                    line.baseline - style.size * 0.3,
                    width,
                    thickness,
                ),
            ));
        }
    }
    out
}

/// 后代生效裁剪：祖先裁剪与自身 padding box（扣除 `scrollbar-gutter` 槽宽）在非 `visible` 轴上的交集。
pub(super) fn content_clip(
    rect: Rect,
    layout: &taffy::Layout,
    resolved: ResolvedStyle,
    paint_visuals: Option<&super::PaintVisuals>,
    clip: Rect,
) -> Rect {
    let (gl, gr) = super::scroll_snap::scrollbar_gutter_insets(resolved, paint_visuals);
    let pb = Rect::new(
        rect.x + layout.border.left + gl,
        rect.y + layout.border.top,
        (rect.width - layout.border.left - layout.border.right - gl - gr).max(0.0),
        (rect.height - layout.border.top - layout.border.bottom).max(0.0),
    );
    content_clip_for_box(pb, resolved, clip)
}

pub(super) fn content_clip_for_box(pb: Rect, resolved: ResolvedStyle, clip: Rect) -> Rect {
    let (x, w) = if resolved.effective_overflow_x().clips() {
        let x = clip.x.max(pb.x);
        (x, (clip.right().min(pb.right()) - x).max(0.0))
    } else {
        (clip.x, clip.width)
    };
    let (y, h) = if resolved.effective_overflow_y().clips() {
        let y = clip.y.max(pb.y);
        (y, (clip.bottom().min(pb.bottom()) - y).max(0.0))
    } else {
        (clip.y, clip.height)
    };
    Rect::new(x, y, w, h)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::pseudo::SelectionVisual;
    use zenui_style::cascade::TextDecorationStyleVal;

    #[test]
    fn paint_bounds_selection_from_font_multi_run_and_dotted_extent() {
        // 1. `Dotted` 圆帽仅水平外扩 `h / 2`，纵向严格保持 `[y, y + h]`。
        let r = Rect::new(10.0, 20.0, 100.0, 8.0);
        let ext = super::super::text_decoration::decoration_paint_extent(
            r,
            TextDecorationStyleVal::Dotted,
        );
        assert!((ext.x - 6.0).abs() < 1e-6);
        assert!((ext.y - 20.0).abs() < 1e-6);
        assert!((ext.width - 108.0).abs() < 1e-6);
        assert!((ext.height - 8.0).abs() < 1e-6);

        // 2. 同一视觉行多 run（首 run `underline_thickness == 0.0`、次 run `== 6.0`）下，
        //    `paint_bounds` 与 `VisualLineIndex::build` 一致采纳 `6.0px` 字体下划线度量。
        let font = parley::FontData::new(
            parley::fontique::Blob::new(std::sync::Arc::new(zenui_test_support::TUFFY)),
            0,
        );
        let run0 = TextRun::new(
            font.clone(),
            20.0,
            Vec::new(),
            40.0,
            Vec::new(),
            0.0,
            0.0,
            zenui_style::cascade::FontSmoothingVal::Auto,
        );
        let run1 = TextRun::new(
            font,
            20.0,
            Vec::new(),
            40.0,
            Vec::new(),
            0.0,
            6.0,
            zenui_style::cascade::FontSmoothingVal::Auto,
        );
        let sel_vis = SelectionVisual {
            background_color: None,
            color: None,
            text_shadows_explicit: false,
            text_shadows: None,
            text_decoration_line: Some(TextDecorationLineFlags::UNDERLINE),
            text_decoration_color: super::super::DynamicColorOverride::Inherit,
            text_decoration_style: None,
            text_decoration_thickness: Some(TextDecorationThicknessVal::FromFont),
            text_underline_offset: Some(LengthPercentageOrAuto::Value(
                zenui_style::cascade::LengthPercentage::Px(
                    zenui_style::cascade::FixedPx::from_px_i32(10),
                ),
            )),
        };
        let visuals = super::super::PaintVisuals {
            selection_visual: Some(sel_vis),
            ..Default::default()
        };
        let box_rect = Rect::new(0.0, 0.0, 120.0, 44.0);
        let decs = [(DecorationKind::Selection, Rect::new(0.0, 22.0, 100.0, 20.0))];
        let (ink, _dmg) = paint_bounds(
            box_rect,
            &[run0, run1],
            &decs,
            &[],
            None,
            None,
            0.0,
            ResolvedStyle::initial(),
            Some(&visuals),
            false,
        );
        // baseline(40) + offset(10) + font_underline_thickness(6) = 56.0（若误取 0.0 走 auto=1.6 仅 51.6）。
        assert!(
            (ink.bottom() - 56.0).abs() < 1e-4,
            "multi-run selection from-font paint_bounds must reach 56.0, got {}",
            ink.bottom()
        );
    }
}
