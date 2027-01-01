//! 文本装饰线与文本阴影绘制原语（含 `::selection` 选区阴影掩码与亚像素粗细缩放）。

#[cfg(feature = "shadows")]
use vello_common::kurbo::Affine;
use vello_common::kurbo::{BezPath, Cap, Rect as KurboRect, Shape, Stroke};
use vello_common::peniko::Fill;
use zenui_style::cascade::{
    LengthPercentageOrAuto, TextDecorationLineFlags, TextDecorationStyleVal,
    TextDecorationThicknessVal,
};

use crate::palette::{RenderPalette, resolve_color};
#[cfg(feature = "shadows")]
use crate::scene::TextRun;
use crate::scene::{
    DecorationKind, DynamicColorOverride, PaintElement, PaintVisuals, ResolvedStyle,
    SelectionDecorationPlan, VisualLineIndex, decoration_kind_flag, decoration_paint_margins,
    double_decoration_metrics, effective_decoration_flags, estimate_decoration_baseline,
    propagated_decoration_flags, resolve_decoration_thickness, resolve_restyled_propagated_line,
    resolve_selection_decoration_plan, resolve_selection_line_metrics, resolve_underline_offset_px,
    wavy_decoration_metrics,
};
#[cfg(feature = "shadows")]
use crate::text::MAX_SYNTHETIC_OBLIQUE_DEG;

#[cfg(feature = "shadows")]
use super::clip_stack::ActiveClipStack;
use super::scale::{PaintScale, SUBPIXEL_REPEAT_THRESHOLD};
use super::shape::append_path;
#[cfg(feature = "shadows")]
use super::sink::PaintFilter;
use super::sink::PaintSink;
#[cfg(feature = "shadows")]
use super::{FilterBlurCtx, clamp_filter_blur_sigma, glyphs_offset};
use super::{border, color, fill, logical_rect, with_opacity};

#[cfg(feature = "shadows")]
#[derive(Clone, Copy)]
pub(super) enum TextShadowMask<'a> {
    All,
    Exclude(&'a [KurboRect], KurboRect),
    Include(&'a [KurboRect]),
}

/// 绘制单条文本装饰线（`solid`/`double`/`dotted`/`dashed`/`wavy`），支持 `< 1px` 亚像素粗细，
/// 并按物理像素分辨极限、可见裁剪窗与周期上限防护超长装饰线 DoS。
pub(super) fn paint_text_decoration(
    target: &mut impl PaintSink,
    rect: KurboRect,
    paint: [u8; 4],
    style: TextDecorationStyleVal,
    visible_local_clip: Option<KurboRect>,
    paint_scale: PaintScale,
) {
    const MAX_DECORATION_PERIODS: f64 = 4096.0;
    if paint[3] == 0
        || !rect.width().is_finite()
        || !rect.height().is_finite()
        || rect.width() <= 0.0
        || rect.height() <= 0.0
    {
        return;
    }
    let h = rect.height();
    let mid_y = rect.y0 + h * 0.5;
    let scale_x = paint_scale.axis_x();
    let (vis_x0, vis_x1) = match visible_local_clip {
        Some(v) => {
            let pad = h * 3.0 + 4.0;
            let lo = rect.x0.max(v.x0 - pad);
            let hi = rect.x1.min(v.x1 + pad);
            if hi <= lo {
                return;
            }
            (lo, hi)
        }
        None => (rect.x0, rect.x1),
    };
    let vis_len = vis_x1 - vis_x0;
    let skip_x = (vis_x0 - rect.x0).max(0.0);
    match style {
        TextDecorationStyleVal::Solid => fill(target, rect, paint),
        TextDecorationStyleVal::Double => {
            let (stripe, gap) = double_decoration_metrics(h);
            fill(
                target,
                KurboRect::new(rect.x0, rect.y0, rect.x1, rect.y0 + stripe),
                paint,
            );
            fill(
                target,
                KurboRect::new(
                    rect.x0,
                    rect.y0 + stripe + gap,
                    rect.x1,
                    rect.y0 + stripe * 2.0 + gap,
                ),
                paint,
            );
        }
        TextDecorationStyleVal::Dashed | TextDecorationStyleVal::Dotted => {
            let (pattern, period, duty, cap) = if style == TextDecorationStyleVal::Dashed {
                ([h * 3.0, h * 2.0], h * 5.0, 0.6_f32, Cap::Butt)
            } else {
                let (pattern, period, duty) = border::dotted_stroke_params(h);
                (pattern, period, duty, Cap::Round)
            };
            if !period.is_finite()
                || !scale_x.is_finite()
                || period * scale_x < SUBPIXEL_REPEAT_THRESHOLD
                || !vis_len.is_finite()
                || vis_len > period * MAX_DECORATION_PERIODS
            {
                fill(
                    target,
                    KurboRect::new(vis_x0, rect.y0, vis_x1, rect.y1),
                    with_opacity(paint, duty),
                );
                return;
            }
            let mut line = BezPath::new();
            line.move_to((vis_x0, mid_y));
            line.line_to((vis_x1, mid_y));
            target.set_paint(color(paint));
            target.set_stroke(
                Stroke::new(h)
                    .with_caps(cap)
                    .with_dashes(skip_x.rem_euclid(period), pattern),
            );
            target.stroke_path(&line);
        }
        TextDecorationStyleVal::Wavy => {
            let (amp, step, stroke_w) = wavy_decoration_metrics(h);
            if !step.is_finite()
                || !scale_x.is_finite()
                || step * scale_x < SUBPIXEL_REPEAT_THRESHOLD
                || !vis_len.is_finite()
                || vis_len > step * MAX_DECORATION_PERIODS
            {
                fill(
                    target,
                    KurboRect::new(vis_x0, rect.y0, vis_x1, rect.y1),
                    with_opacity(paint, 0.6),
                );
                return;
            }
            let (mut x, mut up) = if skip_x.is_finite() && (skip_x / step).abs() <= 1e15 {
                let k0 = (skip_x / step).floor() as i64;
                (rect.x0 + (k0 as f64) * step, k0.rem_euclid(2) == 0)
            } else {
                (vis_x0, true)
            };
            let mut wave = BezPath::new();
            wave.move_to((x, mid_y));
            while x < vis_x1 {
                let next_x = (x + step).min(rect.x1);
                let ctrl_x = (x + next_x) * 0.5;
                let ctrl_y = if up { mid_y - amp } else { mid_y + amp };
                wave.quad_to((ctrl_x, ctrl_y), (next_x, mid_y));
                x = next_x;
                up = !up;
            }
            target.set_paint(color(paint));
            target.set_stroke(Stroke::new(stroke_w));
            target.stroke_path(&wave);
        }
    }
}

/// 按 CSS 逆序绘制全部 `text-shadow` 图层（含模糊时使用单原语 `GaussianBlur` 滤镜层，
/// 经 [`ActiveClipStack::with_filter_layer`] 保证模糊前源字形不被裁剪且模糊后严格受全部祖先与自身裁剪；
/// 选区掩码在模糊前作用于平移后的源字形，使偏移与模糊晕影自由伸出选区边界）。
#[cfg(feature = "shadows")]
#[allow(clippy::too_many_arguments)]
pub(super) fn paint_text_shadows<S: PaintSink>(
    target: &mut S,
    runs: &[TextRun],
    shadows: Option<&[zenui_style::cascade::TextShadowLayer]>,
    mask: TextShadowMask<'_>,
    visible_local_clip: Option<KurboRect>,
    blur_ctx: FilterBlurCtx,
    clip_stack: &ActiveClipStack,
    item_transform: Affine,
    glyph_fallbacks: &mut u64,
    glyph_scale: f32,
) {
    let Some(shadows) = shadows else {
        return;
    };
    let mut t_left = f64::MAX;
    let mut t_top = f64::MAX;
    let mut t_right = f64::MIN;
    let mut t_bottom = f64::MIN;
    for run in runs {
        let size = f64::from(run.font_size());
        let deg = if run.skew_degrees().is_finite() {
            f64::from(
                run.skew_degrees()
                    .abs()
                    .clamp(0.0, MAX_SYNTHETIC_OBLIQUE_DEG),
            )
        } else {
            0.0
        };
        let skew_pad = if deg > 0.0 {
            size * deg.to_radians().tan()
        } else {
            0.0
        };
        let overhang = size * 0.5;
        let baseline = f64::from(run.baseline());
        for glyph in run.glyphs() {
            let x0 = f64::from(glyph.x.min(glyph.x + glyph.advance)) - skew_pad - overhang;
            let x1 = f64::from(glyph.x.max(glyph.x + glyph.advance)) + skew_pad + overhang;
            t_left = t_left.min(x0);
            t_top = t_top.min(baseline - size - overhang);
            t_right = t_right.max(x1);
            t_bottom = t_bottom.max(baseline + size + overhang);
        }
    }
    let text_bounds = if t_left < t_right && t_top < t_bottom {
        KurboRect::new(t_left, t_top, t_right, t_bottom)
    } else {
        KurboRect::ZERO
    };
    for ts in shadows.iter().rev() {
        let rgba = ts.color.0;
        if rgba[3] == 0 {
            continue;
        }
        let ox = ts.offset_x.to_f32_px();
        let oy = ts.offset_y.to_f32_px();
        let ox64 = f64::from(ox);
        let oy64 = f64::from(oy);
        let blur = ts.blur_radius.to_f32_px().max(0.0);
        let safe_sigma = if blur > 0.0 {
            clamp_filter_blur_sigma(blur_ctx, blur / 2.0, text_bounds, false)
        } else {
            0.0
        };
        let shift_r =
            |r: KurboRect| KurboRect::new(r.x0 + ox64, r.y0 + oy64, r.x1 + ox64, r.y1 + oy64);
        let shadow_cull = visible_local_clip.map(|vc| {
            let pad = f64::from(safe_sigma) * 3.0 + 4.0;
            vc.inflate(pad, pad)
        });
        let collect_shifted = |rects: &[KurboRect]| -> Vec<KurboRect> {
            rects
                .iter()
                .filter_map(|&r| {
                    let sr = shift_r(r);
                    match shadow_cull {
                        Some(sc) => {
                            let inter = sr.intersect(sc);
                            (inter.width() > 0.0 && inter.height() > 0.0).then_some(inter)
                        }
                        None => Some(sr),
                    }
                })
                .collect()
        };
        let mut draw_masked = |scene: &mut S| {
            scene.set_paint(color(rgba));
            match mask {
                TextShadowMask::All => {
                    for run in runs {
                        glyphs_offset(
                            scene,
                            run,
                            ox,
                            oy,
                            glyph_fallbacks,
                            glyph_scale,
                            item_transform,
                        );
                    }
                }
                TextShadowMask::Exclude(rects, bounds) => {
                    let outer = shift_r(bounds.union(text_bounds).inflate(4.0, 4.0));
                    let shifted = collect_shifted(rects);
                    let cutout = build_cutout_path(outer, &shifted);
                    if let Some(inv) = &cutout {
                        scene.set_fill_rule(Fill::EvenOdd);
                        scene.push_clip_path(inv);
                        scene.set_fill_rule(Fill::NonZero);
                    }
                    for run in runs {
                        glyphs_offset(
                            scene,
                            run,
                            ox,
                            oy,
                            glyph_fallbacks,
                            glyph_scale,
                            item_transform,
                        );
                    }
                    if cutout.is_some() {
                        scene.pop_clip();
                    }
                }
                TextShadowMask::Include(rects) => {
                    let shifted = collect_shifted(rects);
                    if let Some(union) = build_union_path(&shifted) {
                        scene.push_clip_path(&union);
                        for run in runs {
                            glyphs_offset(
                                scene,
                                run,
                                ox,
                                oy,
                                glyph_fallbacks,
                                glyph_scale,
                                item_transform,
                            );
                        }
                        scene.pop_clip();
                    }
                }
            }
        };
        if safe_sigma > 0.0 {
            let filter = PaintFilter::GaussianBlur {
                std_deviation: safe_sigma,
            };
            let _ = clip_stack.with_filter_layer(
                target,
                item_transform,
                filter,
                None,
                |scene| -> Result<(), ()> {
                    draw_masked(scene);
                    Ok(())
                },
            );
        } else if blur <= 0.0 || !blur_ctx.is_degenerate() {
            // 无模糊，或滤镜纹理预算耗尽且变换未退化：回退为清晰无模糊文本阴影，不静默丢弃。
            draw_masked(target);
        }
    }
}

#[derive(Clone, Copy, Default)]
struct SegNode {
    cover: u32,
    any: bool,
    all: bool,
}

fn seg_update(
    tree: &mut [SegNode],
    node: usize,
    nl: usize,
    nr: usize,
    ql: usize,
    qr: usize,
    delta: i32,
) {
    if qr <= nl || nr <= ql {
        return;
    }
    if ql <= nl && nr <= qr {
        if delta > 0 {
            tree[node].cover = tree[node].cover.saturating_add(1);
        } else {
            tree[node].cover = tree[node].cover.saturating_sub(1);
        }
    } else {
        let mid = nl + (nr - nl) / 2;
        seg_update(tree, node * 2 + 1, nl, mid, ql, qr, delta);
        seg_update(tree, node * 2 + 2, mid, nr, ql, qr, delta);
    }
    if tree[node].cover > 0 {
        tree[node].any = true;
        tree[node].all = true;
    } else if nl + 1 == nr {
        tree[node].any = false;
        tree[node].all = false;
    } else {
        let l = tree[node * 2 + 1];
        let r = tree[node * 2 + 2];
        tree[node].any = l.any || r.any;
        tree[node].all = l.all && r.all;
    }
}

fn seg_collect(
    tree: &[SegNode],
    node: usize,
    nl: usize,
    nr: usize,
    xs: &[f64],
    spans: &mut Vec<(f64, f64)>,
) {
    let cur = tree[node];
    if !cur.any {
        return;
    }
    if cur.all {
        let (a, b) = (xs[nl], xs[nr]);
        if let Some(last) = spans.last_mut()
            && last.1 == a
        {
            last.1 = b;
        } else {
            spans.push((a, b));
        }
        return;
    }
    let mid = nl + (nr - nl) / 2;
    seg_collect(tree, node * 2 + 1, nl, mid, xs, spans);
    seg_collect(tree, node * 2 + 2, mid, nr, xs, spans);
}

/// 合并同行重叠或相邻的水平选区区间，避免半透明选区装饰线在同一切片上二次叠绘。
pub(super) fn merge_horizontal_spans(
    spans: impl IntoIterator<Item = (f64, f64)>,
) -> Vec<(f64, f64)> {
    let mut intervals: Vec<(f64, f64)> = spans
        .into_iter()
        .filter(|&(a, b)| a.is_finite() && b.is_finite() && b > a)
        .collect();
    if intervals.len() <= 1 {
        return intervals;
    }
    crate::sort_util::sort_by_u128_key(&mut intervals, |&(a, b)| {
        crate::sort_util::f64_pair_total_key(a, b)
    });
    let mut merged: Vec<(f64, f64)> = Vec::with_capacity(intervals.len());
    for (a, b) in intervals {
        if let Some(last) = merged.last_mut()
            && a <= last.1
        {
            last.1 = last.1.max(b);
        } else {
            merged.push((a, b));
        }
    }
    merged
}

/// 沿 `full_line` 相位对齐绘制装饰线，并按 `[clip_x0, clip_x1]` 水平裁剪以防圆帽/波浪越界，
/// 同时将有效裁剪窗收窄至 `slice_clip ∩ visible_local_clip` 避免超长行短选区触发周期上限回退。
#[allow(clippy::too_many_arguments)]
fn paint_clipped_decoration_slice(
    target: &mut impl PaintSink,
    full_line: KurboRect,
    clip_x0: f64,
    clip_x1: f64,
    paint_rgba: [u8; 4],
    line_style: TextDecorationStyleVal,
    visible_local_clip: Option<KurboRect>,
    paint_scale: PaintScale,
) {
    if !clip_x0.is_finite() || !clip_x1.is_finite() || clip_x1 <= clip_x0 {
        return;
    }
    let h = full_line.height();
    if !h.is_finite() || h <= 0.0 || paint_rgba[3] == 0 {
        return;
    }
    let m = decoration_paint_margins(line_style, h);
    let slice_clip = KurboRect::new(
        clip_x0,
        full_line.y0 - m.pad_top - 2.0,
        clip_x1,
        full_line.y1 + m.pad_bottom + 2.0,
    );
    let effective_clip = match visible_local_clip {
        Some(vc) => {
            let inter_x0 = vc.x0.max(slice_clip.x0);
            let inter_y0 = vc.y0.max(slice_clip.y0);
            let inter_x1 = vc.x1.min(slice_clip.x1);
            let inter_y1 = vc.y1.min(slice_clip.y1);
            if inter_x1 <= inter_x0 || inter_y1 <= inter_y0 {
                return;
            }
            KurboRect::new(inter_x0, inter_y0, inter_x1, inter_y1)
        }
        None => slice_clip,
    };
    target.push_clip_rect(&slice_clip);
    paint_text_decoration(
        target,
        full_line,
        paint_rgba,
        line_style,
        Some(effective_clip),
        paint_scale,
    );
    target.pop_clip();
}

/// 按装饰线可达范围过滤选区矩形并保持原始未裁切坐标（避免行匹配偏移与虚线/波浪线相位漂移）。
pub(super) fn filter_selection_rects_for_decorations(
    rects: &[KurboRect],
    vc: Option<KurboRect>,
    reach_above: f64,
    reach_below: f64,
    pad_x: f64,
) -> Vec<KurboRect> {
    let Some(vc) = vc else {
        return rects.to_vec();
    };
    rects
        .iter()
        .copied()
        .filter(|r| {
            r.x1 + pad_x >= vc.x0
                && r.x0 - pad_x <= vc.x1
                && r.y1 + reach_below >= vc.y0
                && r.y0 - reach_above <= vc.y1
        })
        .collect()
}

/// 将任意一组可能垂直重叠（如 `line-height < 1.0`）或乱序的矩形分解为严格内点不相交、
/// 面积并集完全相等的水平带状矩形集合，避免 `EvenOdd` 奇偶翻转与半透明重绘叠色。
///
/// 对常规单调无重叠多行/双向选区走 `O(N)` 零排序快路径；存在重叠时走坐标压缩 + 覆盖计数线段树
/// Y 扫描线（`O((N + M) log N)`）并合并纵向连续同宽行带，消除大行数选区 `O(N²)` 退化。
pub(crate) fn disjoint_rect_union(rects: &[KurboRect]) -> Vec<KurboRect> {
    let nz = |v: f64| if v == 0.0 { 0.0 } else { v };
    let valid: Vec<KurboRect> = rects
        .iter()
        .filter(|r| {
            r.x0.is_finite()
                && r.y0.is_finite()
                && r.x1.is_finite()
                && r.y1.is_finite()
                && r.x1 > r.x0
                && r.y1 > r.y0
        })
        .map(|r| KurboRect::new(nz(r.x0), nz(r.y0), nz(r.x1), nz(r.y1)))
        .collect();
    if valid.len() <= 1 {
        return valid;
    }

    // `O(N)` 快路径：检测常规按行递增（允许同行从左到右不重叠片段）的严格不相交选区。
    let mut prev_band_max_y1 = f64::NEG_INFINITY;
    let mut row_y1 = valid[0].y1;
    let mut row_max_x1 = valid[0].x1;
    let mut already_disjoint = true;
    for r in &valid[1..] {
        if r.y0 >= row_y1 {
            prev_band_max_y1 = row_y1;
            row_y1 = r.y1;
            row_max_x1 = r.x1;
        } else if r.y0 >= prev_band_max_y1 && r.x0 >= row_max_x1 {
            row_y1 = row_y1.max(r.y1);
            row_max_x1 = r.x1;
        } else {
            already_disjoint = false;
            break;
        }
    }
    if already_disjoint {
        return valid;
    }

    // `O((N + M) log N)` 线段树 Y 扫描线并集分解。
    let mut xs: Vec<f64> = Vec::with_capacity(valid.len() * 2);
    for r in &valid {
        xs.push(r.x0);
        xs.push(r.x1);
    }
    crate::sort_util::sort_f64s(&mut xs);
    xs.dedup_by(|a, b| a.total_cmp(b).is_eq());
    let m = xs.len().saturating_sub(1);
    if m == 0 {
        return Vec::new();
    }
    let mut events: Vec<(f64, i32, usize, usize)> = Vec::with_capacity(valid.len() * 2);
    for r in &valid {
        let lx = xs.binary_search_by(|v| v.total_cmp(&r.x0)).unwrap();
        let rx = xs.binary_search_by(|v| v.total_cmp(&r.x1)).unwrap();
        if lx < rx {
            events.push((r.y0, 1, lx, rx));
            events.push((r.y1, -1, lx, rx));
        }
    }
    crate::sort_util::sort_by_u64_key(&mut events, |e| crate::sort_util::f64_total_key(e.0));

    let mut tree = vec![SegNode::default(); (m * 4).max(4)];
    let mut out: Vec<KurboRect> = Vec::with_capacity(valid.len());
    let mut row_spans: Vec<(f64, f64)> = Vec::new();
    let mut prev_row: Vec<(f64, f64)> = Vec::new();
    let mut prev_yb: Option<f64> = None;
    let mut prev_start = 0usize;

    let mut idx = 0usize;
    while idx < events.len() {
        let ya = events[idx].0;
        while idx < events.len() && events[idx].0 == ya {
            let (_, delta, lx, rx) = events[idx];
            seg_update(&mut tree, 0, 0, m, lx, rx, delta);
            idx += 1;
        }
        if idx >= events.len() {
            break;
        }
        let yb = events[idx].0;
        if yb <= ya {
            continue;
        }
        row_spans.clear();
        seg_collect(&tree, 0, 0, m, &xs, &mut row_spans);
        if row_spans.is_empty() {
            prev_yb = None;
            continue;
        }
        if prev_yb == Some(ya) && row_spans == prev_row {
            for r in &mut out[prev_start..] {
                r.y1 = yb;
            }
            prev_yb = Some(yb);
        } else {
            prev_start = out.len();
            for &(x0, x1) in &row_spans {
                out.push(KurboRect::new(x0, ya, x1, yb));
            }
            prev_row.clear();
            prev_row.extend_from_slice(&row_spans);
            prev_yb = Some(yb);
        }
    }
    out
}

/// 构造 `enclosing \ union(holes)` 的 `Fill::EvenOdd` 镂空路径：`enclosing` 自动包络全部孔洞，
/// 且孔洞已做不相交分解，彻底消除越界外溢与重叠区奇偶回翻。
pub(super) fn build_cutout_path(outer: KurboRect, holes: &[KurboRect]) -> Option<BezPath> {
    let disjoint = disjoint_rect_union(holes);
    if disjoint.is_empty() {
        return None;
    }
    let enclosing = disjoint
        .iter()
        .fold(outer, |acc, r| acc.union(*r))
        .inflate(2.0, 2.0);
    let mut inv = BezPath::new();
    append_path(&mut inv, &enclosing.to_path(0.1));
    for r in disjoint {
        append_path(&mut inv, &r.to_path(0.1));
    }
    Some(inv)
}

/// 构造 `union(rects)` 的不相交 `Fill::NonZero` 路径，避免重叠选区对半透明色/字形二次叠绘。
pub(super) fn build_union_path(rects: &[KurboRect]) -> Option<BezPath> {
    let disjoint = disjoint_rect_union(rects);
    if disjoint.is_empty() {
        return None;
    }
    let mut path = BezPath::new();
    for r in disjoint {
        append_path(&mut path, &r.to_path(0.1));
    }
    Some(path)
}

/// 按统一 `SelectionDecorationPlan` 依次绘制祖先传播装饰、元素自身装饰与 `::selection` 覆写/重染色装饰。
#[allow(clippy::too_many_arguments)]
pub(super) fn paint_text_decorations_and_selection<S: PaintSink>(
    target: &mut S,
    element: &PaintElement,
    style: ResolvedStyle,
    visuals: Option<&PaintVisuals>,
    placeholder_override: Option<&crate::scene::PlaceholderVisual>,
    active_sel: Option<&crate::scene::SelectionVisual>,
    selection_rects: &[KurboRect],
    text_rgba: [u8; 4],
    sel_text_rgba: [u8; 4],
    dec_color: [u8; 4],
    dec_style: TextDecorationStyleVal,
    visible_local_clip: Option<KurboRect>,
    paint_scale: PaintScale,
    palette: RenderPalette,
) {
    let base_flags = effective_decoration_flags(
        style.text_decoration(),
        visuals,
        placeholder_override.and_then(|ph| ph.text_decoration_line),
    );
    let prop_flags = propagated_decoration_flags(&element.propagated_decorations);
    let primary_dec_tracks_cc = visuals
        .is_none_or(|v| !matches!(v.text_decoration_color, DynamicColorOverride::Literal(_)));
    let plan = active_sel.map_or(SelectionDecorationPlan::EMPTY, |s| {
        resolve_selection_decoration_plan(base_flags, prop_flags, primary_dec_tracks_cc, s)
    });
    let base_thick_spec = placeholder_override
        .and_then(|ph| ph.text_decoration_thickness)
        .unwrap_or_else(|| {
            visuals.map_or(TextDecorationThicknessVal::Auto, |v| {
                v.text_decoration_thickness
            })
        });
    let base_off_spec = placeholder_override
        .and_then(|ph| ph.text_underline_offset)
        .unwrap_or_else(|| {
            visuals.map_or(LengthPercentageOrAuto::Auto, |v| v.text_underline_offset)
        });
    let dec_underline_offset = f64::from(resolve_underline_offset_px(
        base_off_spec,
        style.font_size(),
    ));
    let sel_dec_style = active_sel
        .and_then(|s| s.text_decoration_style)
        .unwrap_or(dec_style);
    let sel_thick_spec = active_sel
        .and_then(|s| s.text_decoration_thickness)
        .unwrap_or(base_thick_spec);
    let sel_off_spec = active_sel
        .and_then(|s| s.text_underline_offset)
        .unwrap_or(base_off_spec);

    let need_dec_lines = !plan.is_empty() && !selection_rects.is_empty();
    let line_index = if need_dec_lines {
        VisualLineIndex::build(&element.text)
    } else {
        VisualLineIndex::build(&[])
    };
    let mut dec_selection_rects: Vec<KurboRect> = Vec::new();
    let mut sel_by_line: Vec<Vec<KurboRect>> = Vec::new();
    if need_dec_lines {
        let mut max_fs = style.font_size();
        let mut max_ul_font = 0.0_f32;
        for l in &line_index.lines {
            max_fs = max_fs.max(l.font_size);
            max_ul_font = max_ul_font.max(l.font_underline_thickness);
        }
        let base_t = f64::from(resolve_decoration_thickness(
            base_thick_spec,
            max_fs,
            max_ul_font,
        ));
        let sel_t = f64::from(resolve_decoration_thickness(
            sel_thick_spec,
            max_fs,
            max_ul_font,
        ));
        let sel_u_off = f64::from(resolve_underline_offset_px(sel_off_spec, max_fs));
        let m_base = decoration_paint_margins(dec_style, base_t);
        let m_sel = decoration_paint_margins(sel_dec_style, sel_t);
        let mut max_t = base_t.max(sel_t);
        let mut max_px = m_base.pad_x.max(m_sel.pad_x);
        let mut max_pt = m_base.pad_top.max(m_sel.pad_top);
        let mut max_pb = m_base.pad_bottom.max(m_sel.pad_bottom);
        let mut max_pos_off = dec_underline_offset.max(sel_u_off).max(0.0);
        let mut max_neg_off = (-dec_underline_offset).max(-sel_u_off).max(0.0);
        if plan.propagated_cutout_flags != TextDecorationLineFlags::NONE {
            let sel_override_style = active_sel.and_then(|s| s.text_decoration_style);
            for draw in &element.propagated_decorations {
                let dt = f64::from(draw.rect.height);
                let m_prop = decoration_paint_margins(draw.style, dt);
                let eff_style = sel_override_style.unwrap_or(draw.style);
                let m_restyle = decoration_paint_margins(eff_style, dt.max(sel_t));
                max_t = max_t.max(dt);
                max_px = max_px.max(m_prop.pad_x).max(m_restyle.pad_x);
                max_pt = max_pt.max(m_prop.pad_top).max(m_restyle.pad_top);
                max_pb = max_pb.max(m_prop.pad_bottom).max(m_restyle.pad_bottom);
                max_pos_off = max_pos_off.max(f64::from(draw.underline_offset));
                max_neg_off = max_neg_off.max(f64::from(-draw.underline_offset));
            }
        }
        let reach_above = f64::from(max_fs) * 1.2 + max_neg_off + max_t + max_pt + 4.0;
        let reach_below = f64::from(max_fs) * 0.5 + max_pos_off + max_t + max_pb + 4.0;
        let pad_x = max_px + 4.0;
        dec_selection_rects = filter_selection_rects_for_decorations(
            selection_rects,
            visible_local_clip,
            reach_above,
            reach_below,
            pad_x,
        );
        if !line_index.lines.is_empty() {
            sel_by_line.resize_with(line_index.lines.len(), Vec::new);
        }
        for &r in &dec_selection_rects {
            if let Some(i) = line_index.nearest_by_mid_y(r.center().y) {
                sel_by_line[i].push(r);
            }
        }
    }

    let paint_cutout_decoration = |target: &mut S,
                                   dec_rect: KurboRect,
                                   paint: [u8; 4],
                                   d_style: TextDecorationStyleVal,
                                   do_cutout: bool,
                                   kind: DecorationKind,
                                   u_offset: f64,
                                   fs: f64| {
        let m = decoration_paint_margins(d_style, dec_rect.height());
        let pad_x = m.pad_x + 2.0;
        let pad_top = m.pad_top + 2.0;
        let pad_bottom = m.pad_bottom + 2.0;
        if let Some(vc) = visible_local_clip
            && (dec_rect.y1 + pad_bottom < vc.y0
                || dec_rect.y0 - pad_top > vc.y1
                || dec_rect.x1 + pad_x < vc.x0
                || dec_rect.x0 - pad_x > vc.x1)
        {
            return;
        }
        let cutout = if do_cutout && !dec_selection_rects.is_empty() {
            let est_base = estimate_decoration_baseline(kind, dec_rect.y0, u_offset, fs);
            let matching: &[KurboRect] = match line_index.nearest_by_baseline(est_base) {
                Some(idx) => &sel_by_line[idx],
                None => &dec_selection_rects,
            };
            if matching.is_empty() {
                None
            } else {
                let holes: Vec<KurboRect> = matching
                    .iter()
                    .map(|sr| {
                        let hx0 = if sr.x0 <= dec_rect.x0 + 1e-3 {
                            sr.x0.min(dec_rect.x0 - pad_x)
                        } else {
                            sr.x0
                        };
                        let hx1 = if sr.x1 >= dec_rect.x1 - 1e-3 {
                            sr.x1.max(dec_rect.x1 + pad_x)
                        } else {
                            sr.x1
                        };
                        KurboRect::new(hx0, dec_rect.y0 - pad_top, hx1, dec_rect.y1 + pad_bottom)
                    })
                    .collect();
                let outer = KurboRect::new(
                    dec_rect.x0 - pad_x,
                    dec_rect.y0 - pad_top,
                    dec_rect.x1 + pad_x,
                    dec_rect.y1 + pad_bottom,
                );
                build_cutout_path(outer, &holes)
            }
        } else {
            None
        };
        if let Some(inv) = &cutout {
            target.set_fill_rule(Fill::EvenOdd);
            target.push_clip_path(inv);
            target.set_fill_rule(Fill::NonZero);
        }
        paint_text_decoration(
            target,
            dec_rect,
            paint,
            d_style,
            visible_local_clip,
            paint_scale,
        );
        if cutout.is_some() {
            target.pop_clip();
        }
    };

    // 1. 祖先流内传播装饰（先底后顶，元素自身装饰盖在其上）。
    for draw in &element.propagated_decorations {
        let do_cutout = plan
            .propagated_cutout_flags
            .contains(decoration_kind_flag(draw.kind));
        let draw_rgba = draw.color.resolve(palette, resolve_color);
        paint_cutout_decoration(
            target,
            logical_rect(draw.rect),
            draw_rgba,
            draw.style,
            do_cutout,
            draw.kind,
            f64::from(draw.underline_offset),
            f64::from(draw.font_size),
        );
    }

    // 1b. 选区仅覆写颜色/样式/粗细/偏移（未声明 `text-decoration-line`）时，在选区切片内按各祖先装饰自身默认
    //     叠加选区覆写属性重绘被扣减的祖先传播装饰线，沿整行起点相位对齐并合并重叠切片后水平裁剪防溢边。
    if let Some(sel) = active_sel
        && plan.restyle_propagated_flags != TextDecorationLineFlags::NONE
        && !dec_selection_rects.is_empty()
    {
        for draw in &element.propagated_decorations {
            if !plan
                .restyle_propagated_flags
                .contains(decoration_kind_flag(draw.kind))
            {
                continue;
            }
            let Some((line_idx, y0, thick, line_style)) =
                resolve_restyled_propagated_line(draw, &line_index, sel)
            else {
                continue;
            };
            let matching: &[KurboRect] = match line_idx {
                Some(idx) => &sel_by_line[idx],
                None => &dec_selection_rects,
            };
            if matching.is_empty() {
                continue;
            }
            let draw_rgba = draw.color.resolve(palette, resolve_color);
            let paint_rgba = sel.text_decoration_color.resolve_with_current(
                sel_text_rgba,
                || draw_rgba,
                resolve_color,
            );
            let full_line = KurboRect::new(
                f64::from(draw.rect.x),
                y0,
                f64::from(draw.rect.right()),
                y0 + thick,
            );
            let merged = merge_horizontal_spans(
                matching
                    .iter()
                    .map(|sr| (sr.x0.max(full_line.x0), sr.x1.min(full_line.x1))),
            );
            for (x0, x1) in merged {
                paint_clipped_decoration_slice(
                    target,
                    full_line,
                    x0,
                    x1,
                    paint_rgba,
                    line_style,
                    visible_local_clip,
                    paint_scale,
                );
            }
        }
    }

    // 2. 元素自身装饰线与助记符（同步记录每条视觉行的自身装饰起止横坐标，供选区相位连续对齐）。
    let fs64 = f64::from(style.font_size());
    let mut own_line_spans: Vec<[Option<(f64, f64)>; 3]> = vec![[None; 3]; line_index.lines.len()];
    for (kind, decoration) in &element.decorations {
        let dec_rect = logical_rect(*decoration);
        match kind {
            DecorationKind::AccessKey => fill(target, dec_rect, text_rgba),
            DecorationKind::Underline
            | DecorationKind::Overline
            | DecorationKind::Strikethrough => {
                if !own_line_spans.is_empty() {
                    let slot = match kind {
                        DecorationKind::Underline => 0,
                        DecorationKind::Overline => 1,
                        _ => 2,
                    };
                    let est_base = estimate_decoration_baseline(
                        *kind,
                        dec_rect.y0,
                        dec_underline_offset,
                        fs64,
                    );
                    if let Some(li) = line_index.nearest_by_baseline(est_base) {
                        own_line_spans[li][slot] = Some(match own_line_spans[li][slot] {
                            Some((x0, x1)) => (x0.min(dec_rect.x0), x1.max(dec_rect.x1)),
                            None => (dec_rect.x0, dec_rect.x1),
                        });
                    }
                }
                let do_cutout = plan.own_cutout_flags.contains(decoration_kind_flag(*kind));
                paint_cutout_decoration(
                    target,
                    dec_rect,
                    dec_color,
                    dec_style,
                    do_cutout,
                    *kind,
                    dec_underline_offset,
                    fs64,
                );
            }
            DecorationKind::Selection
            | DecorationKind::PreeditUnderline
            | DecorationKind::Caret => {}
        }
    }

    let paint_selection_lines = |target: &mut S,
                                 flags: TextDecorationLineFlags,
                                 line_color: [u8; 4],
                                 line_style: TextDecorationStyleVal,
                                 thick_spec: TextDecorationThicknessVal,
                                 off_spec: LengthPercentageOrAuto| {
        if flags == TextDecorationLineFlags::NONE || dec_selection_rects.is_empty() {
            return;
        }
        let paint_line_spans = |target: &mut S,
                                li: Option<usize>,
                                baseline: f64,
                                fs: f32,
                                font_ul: f32,
                                spans: &[(f64, f64)]| {
            let thick = f64::from(resolve_decoration_thickness(thick_spec, fs, font_ul));
            if !thick.is_finite() || thick <= 0.0 {
                return;
            }
            let u_off = f64::from(resolve_underline_offset_px(off_spec, fs));
            let l_fs64 = f64::from(fs);
            for (slot, flag, y0) in [
                (0usize, TextDecorationLineFlags::UNDERLINE, baseline + u_off),
                (
                    1usize,
                    TextDecorationLineFlags::OVERLINE,
                    baseline - l_fs64 * 0.85,
                ),
                (
                    2usize,
                    TextDecorationLineFlags::LINE_THROUGH,
                    baseline - l_fs64 * 0.3,
                ),
            ] {
                if !flags.contains(flag) {
                    continue;
                }
                let own_span = li.and_then(|i| own_line_spans[i][slot]);
                for &(sx0, sx1) in spans {
                    let (fx0, fx1) =
                        own_span.map_or((sx0, sx1), |(ox0, ox1)| (ox0.min(sx0), ox1.max(sx1)));
                    paint_clipped_decoration_slice(
                        target,
                        KurboRect::new(fx0, y0, fx1, y0 + thick),
                        sx0,
                        sx1,
                        line_color,
                        line_style,
                        visible_local_clip,
                        paint_scale,
                    );
                }
            }
        };
        if !line_index.lines.is_empty() {
            for (li, rects) in sel_by_line.iter().enumerate() {
                if rects.is_empty() {
                    continue;
                }
                let merged = merge_horizontal_spans(rects.iter().map(|r| (r.x0, r.x1)));
                if merged.is_empty() {
                    continue;
                }
                let (baseline, fs, font_ul) =
                    resolve_selection_line_metrics(&line_index, Some(li), 0.0, style.font_size());
                paint_line_spans(target, Some(li), baseline, fs, font_ul, &merged);
            }
        } else {
            for &sel_rect in &dec_selection_rects {
                let (baseline, fs, font_ul) = resolve_selection_line_metrics(
                    &line_index,
                    None,
                    sel_rect.y1,
                    style.font_size(),
                );
                paint_line_spans(
                    target,
                    None,
                    baseline,
                    fs,
                    font_ul,
                    &[(sel_rect.x0, sel_rect.x1)],
                );
            }
        }
    };

    let resolve_primary_dec_color = |cur_text: [u8; 4]| -> [u8; 4] {
        visuals.map_or(cur_text, |v| {
            v.text_decoration_color
                .resolve_with_current(cur_text, || cur_text, resolve_color)
        })
    };

    // 3. 保留基线样式/粗细/偏移的重染色（当 `::selection` 覆写 `color` 且基线跟踪 `currentColor` 时）。
    if plan.recolor_base_flags != TextDecorationLineFlags::NONE {
        paint_selection_lines(
            target,
            plan.recolor_base_flags,
            resolve_primary_dec_color(sel_text_rgba),
            dec_style,
            base_thick_spec,
            base_off_spec,
        );
    }

    // 4. `::selection` 显式声明的装饰线覆写。
    if let Some(sel) = active_sel
        && plan.draw_flags != TextDecorationLineFlags::NONE
    {
        let sel_dec_color = sel.text_decoration_color.resolve_with_current(
            sel_text_rgba,
            || resolve_primary_dec_color(sel_text_rgba),
            resolve_color,
        );
        paint_selection_lines(
            target,
            plan.draw_flags,
            sel_dec_color,
            sel_dec_style,
            sel_thick_spec,
            sel_off_spec,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::TextRun;
    use vello_common::kurbo::Shape;

    #[test]
    fn disjoint_rect_union_and_cutout_handle_overlapping_and_protruding_rects() {
        // 模拟 `line-height: 0.5` 时上下两行选区在 `[10, 20]` 垂直重叠，且第二行向外突出 `outer`。
        let outer = KurboRect::new(0.0, 0.0, 80.0, 30.0);
        let r0 = KurboRect::new(10.0, 0.0, 60.0, 20.0);
        let r1 = KurboRect::new(20.0, 10.0, 95.0, 35.0);
        let pieces = disjoint_rect_union(&[r0, r1]);
        assert!(pieces.len() >= 3);

        // 1. 任意两片内部严格不相交。
        for i in 0..pieces.len() {
            for j in (i + 1)..pieces.len() {
                let inter = pieces[i].intersect(pieces[j]);
                assert!(
                    inter.area() <= 1e-12,
                    "disjoint pieces must not overlap: {:?} vs {:?}",
                    pieces[i],
                    pieces[j]
                );
            }
        }

        // 2. 总面积精确等于 `area(r0) + area(r1) - area(r0 ∩ r1)`。
        let union_area: f64 = pieces.iter().map(KurboRect::area).sum();
        let expected_area = r0.area() + r1.area() - r0.intersect(r1).area();
        assert!(
            (union_area - expected_area).abs() < 1e-9,
            "union area mismatch: got {union_area}, expected {expected_area}"
        );

        // 3. `build_cutout_path` 外包络完整包住突出孔洞 `r1`，且 `build_union_path` 覆盖完整并集包围盒。
        let cutout = build_cutout_path(outer, &[r0, r1]).expect("cutout");
        let cutout_bb = cutout.bounding_box();
        assert!(cutout_bb.x0 < r0.x0 && cutout_bb.x1 > r1.x1 && cutout_bb.y1 > r1.y1);

        let union_path = build_union_path(&[r0, r1]).expect("union");
        let union_bb = union_path.bounding_box();
        assert!((union_bb.x0 - 10.0).abs() < 1e-6 && (union_bb.x1 - 95.0).abs() < 1e-6);
        assert!((union_bb.y0 - 0.0).abs() < 1e-6 && (union_bb.y1 - 35.0).abs() < 1e-6);
    }

    #[test]
    fn disjoint_rect_union_linear_fast_path_large_overlap_and_vertical_coalescing() {
        // 1. 20,000 non-overlapping multiline + bidi rects hit the O(N) fast path cleanly.
        let mut non_overlap = Vec::with_capacity(20_000);
        for row in 0..10_000 {
            let y0 = (row as f64) * 20.0;
            non_overlap.push(KurboRect::new(0.0, y0, 40.0, y0 + 18.0));
            non_overlap.push(KurboRect::new(50.0, y0, 90.0, y0 + 18.0));
        }
        let fast = disjoint_rect_union(&non_overlap);
        assert_eq!(fast.len(), 20_000);
        assert_eq!(fast[0], non_overlap[0]);
        assert_eq!(fast[19_999], non_overlap[19_999]);

        // 2. 5,000 overlapping `line-height: 0.5` rects with varying widths decompose in O((N+M) log N)
        //    with exact union area and strict pairwise disjointness across adjacent bands.
        let mut overlap = Vec::with_capacity(5_000);
        for i in 0..5_000 {
            let y0 = (i as f64) * 10.0;
            let x1 = if i % 2 == 0 { 100.0 } else { 80.0 };
            overlap.push(KurboRect::new(0.0, y0, x1, y0 + 20.0));
        }
        let decomposed = disjoint_rect_union(&overlap);
        assert!(!decomposed.is_empty());
        // Row 0 [0,10]: width 100 (1000); rows 1..4999 [10, 50000]: every y has at least one even row (width 100);
        // last tail [50000, 50010]: odd row 4999 only (width 80, area 800). Total = 5000*10*100 + 800 = 5_000_800.
        let total_area: f64 = decomposed.iter().map(KurboRect::area).sum();
        assert!(
            (total_area - 5_000_800.0).abs() < 1e-6,
            "5000 overlapping rows union area mismatch: got {total_area}"
        );
        // Vertical coalescing merges the entire [0, 50000] constant-width band into 1 rect + tail [50000, 50010] -> 2 rects!
        assert_eq!(
            decomposed.len(),
            2,
            "vertical coalescing must collapse constant-span overlapping bands to 2 rects, got {}",
            decomposed.len()
        );
        assert!(decomposed[0].intersect(decomposed[1]).area() <= 1e-12);

        // 3. 2,000 stacked overlapping rects with identical horizontal span coalesce to 1 rect.
        let stacked: Vec<KurboRect> = (0..2_000)
            .map(|i| KurboRect::new(12.0, i as f64, 112.0, (i as f64) + 5.0))
            .collect();
        let merged = disjoint_rect_union(&stacked);
        assert_eq!(merged, vec![KurboRect::new(12.0, 0.0, 112.0, 2004.0)]);
    }

    #[test]
    fn disjoint_union_signed_zero_and_visual_line_dedup() {
        // 1. 混用 `-0.0` 与 `+0.0` 的重叠矩形不 panic 且面积并集精确。
        let r_neg = KurboRect::new(-0.0, -0.0, 40.0, 20.0);
        let r_pos = KurboRect::new(0.0, 0.0, 60.0, 10.0);
        let r_mid = KurboRect::new(-10.0, -0.0, 0.0, 15.0);
        let pieces = disjoint_rect_union(&[r_neg, r_pos, r_mid]);
        let area: f64 = pieces.iter().map(KurboRect::area).sum();
        assert!((area - (800.0 + 200.0 + 150.0)).abs() < 1e-9);
        assert!(build_union_path(&[r_neg, r_pos, r_mid]).is_some());

        // 2. 同一视觉行 3 个共享基线的 `TextRun` 合并为唯一行索引 `0`，无论 `target_y < Y`、`== Y` 或 `> Y` 均命中 `Some(0)`。
        let font = parley::FontData::new(
            parley::fontique::Blob::new(std::sync::Arc::new(zenui_test_support::TUFFY)),
            0,
        );
        let run0 = TextRun::new(
            font.clone(),
            16.0,
            Vec::new(),
            20.0,
            Vec::new(),
            0.0,
            0.0,
            zenui_style::cascade::FontSmoothingVal::Auto,
        );
        let run1 = TextRun::new(
            font.clone(),
            16.0,
            Vec::new(),
            20.0,
            Vec::new(),
            0.0,
            1.25,
            zenui_style::cascade::FontSmoothingVal::Auto,
        );
        let run2 = TextRun::new(
            font,
            16.0,
            Vec::new(),
            20.0,
            Vec::new(),
            0.0,
            0.0,
            zenui_style::cascade::FontSmoothingVal::Auto,
        );
        let idx = crate::scene::VisualLineIndex::build(&[run0, run1, run2]);
        assert_eq!(idx.lines.len(), 1);
        assert!((idx.lines[0].font_underline_thickness - 1.25).abs() < 1e-6);
        assert_eq!(idx.nearest_by_baseline(19.9), Some(0));
        assert_eq!(idx.nearest_by_baseline(20.0), Some(0));
        assert_eq!(idx.nearest_by_baseline(20.1), Some(0));
        assert_eq!(idx.nearest_by_mid_y(idx.lines[0].mid_y - 1.0), Some(0));
        assert_eq!(idx.nearest_by_mid_y(idx.lines[0].mid_y + 1.0), Some(0));

        // 3. 装饰线过滤窗口保留原始未裁切坐标，并保留行盒离开视口但下划线仍可见的选区矩形；
        //    同时校验单源 `decoration_paint_margins` 对 `Dotted` 仅水平外扩 `h / 2` 且纵向零外扩。
        let dot_m = decoration_paint_margins(TextDecorationStyleVal::Dotted, 8.0);
        assert!(
            (dot_m.pad_x - 4.0).abs() < 1e-9
                && dot_m.pad_top.abs() < 1e-9
                && dot_m.pad_bottom.abs() < 1e-9
        );
        let vc = KurboRect::new(30.0, 22.0, 130.0, 62.0);
        let above_visible_ul = KurboRect::new(4.0, 0.0, 160.0, 18.0);
        let far_above = KurboRect::new(4.0, -120.0, 160.0, -100.0);
        let kept = filter_selection_rects_for_decorations(
            &[above_visible_ul, far_above],
            Some(vc),
            20.0,
            30.0,
            4.0,
        );
        assert_eq!(kept, vec![above_visible_ul]);

        // 4. 同行重叠与相邻选区水平片段合并为严格不相交区间，杜绝半透明选区装饰线二次叠绘。
        let merged = merge_horizontal_spans([
            (25.0, 55.0),
            (10.0, 40.0),
            (55.0, 70.0),
            (90.0, 100.0),
            (40.0, 40.0),
            (f64::NAN, 10.0),
        ]);
        assert_eq!(merged, vec![(10.0, 70.0), (90.0, 100.0)]);
    }
}
