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
                    let mut inv = BezPath::new();
                    append_path(&mut inv, &outer.to_path(0.1));
                    for &r in rects {
                        append_path(&mut inv, &shift_r(r).to_path(0.1));
                    }
                    scene.set_fill_rule(Fill::EvenOdd);
                    scene.push_clip_path(&inv);
                    scene.set_fill_rule(Fill::NonZero);
                    for run in runs {
                        glyphs_offset(scene, resources, run, ox, oy, glyph_fallbacks, glyph_scale);
                    }
                    scene.pop_clip();
                }
                TextShadowMask::Include(rects) => {
                    for &r in rects {
                        scene.push_clip_rect(&shift_r(r));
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
