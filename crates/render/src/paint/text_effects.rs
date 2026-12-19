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
                    let shifted: Vec<KurboRect> = rects.iter().map(|&r| shift_r(r)).collect();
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
                    let shifted: Vec<KurboRect> = rects.iter().map(|&r| shift_r(r)).collect();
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

/// 将任意一组可能垂直重叠（如 `line-height < 1.0`）或乱序的矩形分解为严格内点不相交、
/// 面积并集完全相等的水平带状矩形集合，避免 `EvenOdd` 奇偶翻转与半透明重绘叠色。
pub(super) fn disjoint_rect_union(rects: &[KurboRect]) -> Vec<KurboRect> {
    let valid: Vec<KurboRect> = rects
        .iter()
        .copied()
        .filter(|r| {
            r.x0.is_finite()
                && r.y0.is_finite()
                && r.x1.is_finite()
                && r.y1.is_finite()
                && r.x1 > r.x0
                && r.y1 > r.y0
        })
        .collect();
    if valid.len() <= 1 {
        return valid;
    }
    let mut ys: Vec<f64> = Vec::with_capacity(valid.len() * 2);
    for r in &valid {
        ys.push(r.y0);
        ys.push(r.y1);
    }
    ys.sort_by(f64::total_cmp);
    ys.dedup();
    let mut out = Vec::with_capacity(valid.len());
    let mut xs: Vec<(f64, f64)> = Vec::new();
    for w in ys.windows(2) {
        let (ya, yb) = (w[0], w[1]);
        if yb <= ya {
            continue;
        }
        xs.clear();
        for r in &valid {
            if r.y0 <= ya && r.y1 >= yb {
                xs.push((r.x0, r.x1));
            }
        }
        if xs.is_empty() {
            continue;
        }
        xs.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)));
        let mut cur = xs[0];
        for &(x0, x1) in &xs[1..] {
            if x0 <= cur.1 {
                cur.1 = cur.1.max(x1);
            } else {
                out.push(KurboRect::new(cur.0, ya, cur.1, yb));
                cur = (x0, x1);
            }
        }
        out.push(KurboRect::new(cur.0, ya, cur.1, yb));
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
}
