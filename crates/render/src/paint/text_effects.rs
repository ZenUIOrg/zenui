//! 文本装饰线与文本阴影绘制原语（含 `::selection` 选区阴影掩码与亚像素粗细缩放）。

use vello_gpu::filter_effects::{EdgeMode, Filter, FilterPrimitive};
use vello_gpu::kurbo::{BezPath, Cap, Rect as KurboRect, Shape, Stroke};
use vello_gpu::peniko::Fill;
use zenui_style::cascade::TextDecorationStyleVal;

use crate::scene::TextRun;
use crate::text::MAX_SYNTHETIC_OBLIQUE_DEG;

use super::scale::PaintScale;
use super::shape::append_path;
use super::{
    ActiveClips, FilterBlurCtx, border, clamp_filter_blur_sigma, color, fill, glyphs_offset,
    gradient_build, with_clipped_filter_layer, with_opacity,
};

#[derive(Clone, Copy)]
pub(super) enum TextShadowMask<'a> {
    All,
    Exclude(&'a [KurboRect], KurboRect),
    Include(&'a [KurboRect]),
}

/// 绘制单条文本装饰线（`solid`/`double`/`dotted`/`dashed`/`wavy`），支持 `< 1px` 亚像素粗细，
/// 并按物理像素分辨极限、可见裁剪窗与周期上限防护超长装饰线 DoS。
pub(super) fn paint_text_decoration(
    target: &mut vello_gpu::Scene,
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
    let min_s = h.min(1.0);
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
            let stripe = (h * 0.6).max(min_s);
            let gap = (h * 0.8).max(min_s);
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
                || period * scale_x < gradient_build::SUBPIXEL_REPEAT_THRESHOLD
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
            let amp = (h * 1.1).max(1.5 * min_s);
            let step = (h * 2.0).max(3.0 * min_s);
            if !step.is_finite()
                || !scale_x.is_finite()
                || step * scale_x < gradient_build::SUBPIXEL_REPEAT_THRESHOLD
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
            target.set_stroke(Stroke::new((h * 0.85).max(min_s)));
            target.stroke_path(&wave);
        }
    }
}

/// 按 CSS 逆序绘制全部 `text-shadow` 图层（含模糊时使用单原语 `GaussianBlur` 滤镜层，
/// 经 [`with_clipped_filter_layer`] 保证模糊前源字形不被裁剪且模糊后严格受 `item.clip`/`overflow` 裁剪；
/// 选区掩码在模糊前作用于平移后的源字形，使偏移与模糊晕影自由伸出选区边界）。
#[allow(clippy::too_many_arguments)]
pub(super) fn paint_text_shadows(
    target: &mut vello_gpu::Scene,
    resources: &mut vello_gpu::Resources,
    runs: &[TextRun],
    shadows: Option<&[zenui_style::cascade::TextShadowLayer]>,
    mask: TextShadowMask<'_>,
    visible_local_clip: Option<KurboRect>,
    blur_ctx: FilterBlurCtx,
    clips: &ActiveClips,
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
        let mut draw_masked = |scene: &mut vello_gpu::Scene| {
            scene.set_paint(color(rgba));
            match mask {
                TextShadowMask::All => {
                    for run in runs {
                        glyphs_offset(scene, resources, run, ox, oy, glyph_fallbacks, glyph_scale);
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
                        glyphs_offset(scene, resources, run, ox, oy, glyph_fallbacks, glyph_scale);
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
                                resources,
                                run,
                                ox,
                                oy,
                                glyph_fallbacks,
                                glyph_scale,
                            );
                        }
                        scene.pop_clip();
                    }
                }
            }
        };
        if safe_sigma > 0.0 {
            let filter =
                Filter::from_primitive(FilterPrimitive::gaussian_blur(safe_sigma, EdgeMode::None));
            with_clipped_filter_layer(target, clips, None, filter, draw_masked);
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

/// 去重后的文本视觉行度量（合并同一视觉行上多 `TextRun` 的重复基线，消除二分重复键偏置）。
#[derive(Clone, Copy, Debug)]
pub(super) struct VisualLine {
    pub(super) baseline: f64,
    pub(super) font_size: f32,
    pub(super) font_underline_thickness: f32,
    pub(super) mid_y: f64,
}

/// 按视觉行去重的 `O(log L)` 行查找索引（同时支持按基线与按行中线无偏查找）。
pub(super) struct VisualLineIndex {
    pub(super) lines: Vec<VisualLine>,
    mid_order: Vec<(f64, usize)>,
}

impl VisualLineIndex {
    pub(super) fn build(runs: &[TextRun]) -> Self {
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

    pub(super) fn nearest_by_baseline(&self, target_y: f64) -> Option<usize> {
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

    pub(super) fn nearest_by_mid_y(&self, target_y: f64) -> Option<usize> {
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

/// 返回指定装饰线样式与粗细相对中心矩形 `(x0..x1, y0..y0+h)` 所需的保守外扩 `(pad_x, pad_y)`。
pub(super) fn decoration_style_extents(
    style: TextDecorationStyleVal,
    thickness: f64,
) -> (f64, f64) {
    let h = thickness.max(0.0);
    match style {
        TextDecorationStyleVal::Solid | TextDecorationStyleVal::Dashed => (0.5, 0.5),
        TextDecorationStyleVal::Dotted => (h * 0.5 + 0.5, h * 0.5 + 0.5),
        TextDecorationStyleVal::Double => (0.5, h * 3.0 + 1.0),
        TextDecorationStyleVal::Wavy => (h * 0.5 + 1.0, (h * 1.15).max(1.5) + h * 0.5 + 1.0),
    }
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
pub(super) fn disjoint_rect_union(rects: &[KurboRect]) -> Vec<KurboRect> {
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
    xs.sort_by(f64::total_cmp);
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
    events.sort_by(|a, b| a.0.total_cmp(&b.0));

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

#[cfg(test)]
mod tests {
    use super::*;
    use vello_gpu::kurbo::Shape;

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
    fn c22_disjoint_union_signed_zero_and_visual_line_dedup() {
        // 1. A3: 混用 `-0.0` 与 `+0.0` 的重叠矩形不 panic 且面积并集精确。
        let r_neg = KurboRect::new(-0.0, -0.0, 40.0, 20.0);
        let r_pos = KurboRect::new(0.0, 0.0, 60.0, 10.0);
        let r_mid = KurboRect::new(-10.0, -0.0, 0.0, 15.0);
        let pieces = disjoint_rect_union(&[r_neg, r_pos, r_mid]);
        let area: f64 = pieces.iter().map(KurboRect::area).sum();
        assert!((area - (800.0 + 200.0 + 150.0)).abs() < 1e-9);
        assert!(build_union_path(&[r_neg, r_pos, r_mid]).is_some());

        // 2. A1: 同一视觉行 3 个共享基线的 `TextRun` 合并为唯一行索引 `0`，无论 `target_y < Y`、`== Y` 或 `> Y` 均命中 `Some(0)`。
        let font = parley::FontData::new(
            parley::fontique::Blob::new(std::sync::Arc::new(zenui_test_support::TUFFY)),
            0,
        );
        let run0 = TextRun::new(font.clone(), 16.0, Vec::new(), 20.0, Vec::new(), 0.0, 0.0);
        let run1 = TextRun::new(font.clone(), 16.0, Vec::new(), 20.0, Vec::new(), 0.0, 1.25);
        let run2 = TextRun::new(font, 16.0, Vec::new(), 20.0, Vec::new(), 0.0, 0.0);
        let idx = VisualLineIndex::build(&[run0, run1, run2]);
        assert_eq!(idx.lines.len(), 1);
        assert!((idx.lines[0].font_underline_thickness - 1.25).abs() < 1e-6);
        assert_eq!(idx.nearest_by_baseline(19.9), Some(0));
        assert_eq!(idx.nearest_by_baseline(20.0), Some(0));
        assert_eq!(idx.nearest_by_baseline(20.1), Some(0));
        assert_eq!(idx.nearest_by_mid_y(idx.lines[0].mid_y - 1.0), Some(0));
        assert_eq!(idx.nearest_by_mid_y(idx.lines[0].mid_y + 1.0), Some(0));

        // 3. A2: 装饰线过滤窗口保留原始未裁切坐标，并保留行盒离开视口但下划线仍可见的选区矩形。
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
    }
}
