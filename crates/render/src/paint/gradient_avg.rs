//! CSS 渐变几何感知预乘 sRGB 均色积分引擎。
//!
//! 为线性、径向、圆锥及其 `repeating-*` 渐变提供统一、精确且有界复杂度的 1D/2D 面积均值积分：
//! - 线性渐变 2D tile 按梯形投影概率密度 `w(t)` 分三段仿射权重做闭式 $O(1)$ 周期累加；
//! - 径向渐变 2D tile 按第一象限精确无相消圆盘-矩形交面积 $A_Q(r)$ 单调累积权重积分；
//! - 圆锥渐变 2D tile 按无角点扇区精确四边形扫过面积 $A_{\text{sector}}(\tau)$ 单调累积权重积分；
//! - 径向/圆锥单轴亚像素回退均色严格按线性像素坐标 `du`（而非失真的 `dt`）单调分枝积分。

use std::f64::consts::PI;

use vello_common::color::{AlphaColor, ColorSpaceTag, DynamicColor, HueDirection, Missing, Srgb};
use vello_common::kurbo::Rect as KurboRect;

use super::gradient_stops::{
    ResolvedEntry, degenerate_hint_color, eval_hint_progress, eval_wrapped_entries_at,
    is_polar_color_space, resolve_edge_pad_color, resolve_interval_limit,
};

/// 按权重混合两个预乘 sRGB 颜色（`w0 + w1 == 1.0`）。
pub(super) fn blend_premul_srgb(
    c0: DynamicColor,
    w0: f64,
    c1: DynamicColor,
    w1: f64,
) -> DynamicColor {
    let p0 = c0.to_alpha_color::<Srgb>().premultiply();
    let p1 = c1.to_alpha_color::<Srgb>().premultiply();
    let blended = unpremultiply_srgb(
        f64::from(p0.components[0]) * w0 + f64::from(p1.components[0]) * w1,
        f64::from(p0.components[1]) * w0 + f64::from(p1.components[1]) * w1,
        f64::from(p0.components[2]) * w0 + f64::from(p1.components[2]) * w1,
        f64::from(p0.components[3]) * w0 + f64::from(p1.components[3]) * w1,
    );
    DynamicColor::from_alpha_color(blended)
}

pub(super) fn unpremultiply_srgb(pr: f64, pg: f64, pb: f64, pa: f64) -> AlphaColor<Srgb> {
    let a = (pa as f32).clamp(0.0, 1.0);
    if a <= 1e-6 {
        AlphaColor::<Srgb>::TRANSPARENT
    } else {
        AlphaColor::<Srgb>::new([
            ((pr as f32) / a).clamp(0.0, 1.0),
            ((pg as f32) / a).clamp(0.0, 1.0),
            ((pb as f32) / a).clamp(0.0, 1.0),
            a,
        ])
    }
}

/// 重复渐变走逐周期精确权重积分的最大周期数，超出后按 16 区间精确质量守恒仿射拟合走 $O(1)$ 闭式累加。
const MAX_EXACT_WEIGHTED_PERIODS: f64 = 64.0;

#[inline]
fn add_premul_weighted(acc: &mut [f64; 4], w_sum: &mut f64, c: DynamicColor, weight: f64) {
    if !weight.is_finite() || weight <= 0.0 {
        return;
    }
    *w_sum += weight;
    let pm = c.to_alpha_color::<Srgb>().premultiply();
    for (slot, &comp) in acc.iter_mut().zip(&pm.components) {
        *slot += f64::from(comp) * weight;
    }
}

/// 在单份非重复作者色标（平移 `shift` 后）的连续区间 `[lo, hi]` 上积分 `∫ (alpha + beta * t) C(t - shift) dt`
/// （返回未归一化的预乘 sRGB 积分和与对应精确几何权重之和）。
#[allow(clippy::too_many_arguments)]
fn integrate_entries_affine(
    entries: &[ResolvedEntry],
    shift: f64,
    lo: f64,
    hi: f64,
    alpha: f64,
    beta: f64,
    cs: ColorSpaceTag,
    hue: HueDirection,
    pads: bool,
) -> ([f64; 4], f64) {
    let mut acc = [0.0_f64; 4];
    let mut w_sum = 0.0_f64;
    if hi <= lo || entries.is_empty() || !lo.is_finite() || !hi.is_finite() {
        return (acc, 0.0);
    }
    let add_const_affine =
        |acc: &mut [f64; 4], w_sum: &mut f64, c: DynamicColor, a: f64, b: f64| {
            let len = b - a;
            if len <= 0.0 {
                return;
            }
            let w = len * (alpha + beta * 0.5 * (a + b));
            if !w.is_finite() || w <= 0.0 {
                return;
            }
            *w_sum += w;
            let pm = c.to_alpha_color::<Srgb>().premultiply();
            for (slot, &comp) in acc.iter_mut().zip(&pm.components) {
                *slot += f64::from(comp) * w;
            }
        };

    let first = entries[0];
    let last = entries[entries.len() - 1];
    if pads && first.pos + shift > lo {
        add_const_affine(
            &mut acc,
            &mut w_sum,
            resolve_edge_pad_color(entries, true, cs),
            lo,
            hi.min(first.pos + shift),
        );
    }

    let polar_non_shorter = is_polar_color_space(cs) && !matches!(hue, HueDirection::Shorter);
    let polar_longer = is_polar_color_space(cs) && matches!(hue, HueDirection::Longer);
    for win in entries.windows(2) {
        let e0 = win[0];
        let e1 = win[1];
        let seg_span = e1.pos - e0.pos;
        if seg_span <= 0.0 {
            continue;
        }
        let lo_s = (e0.pos + shift).max(lo);
        let hi_s = (e1.pos + shift).min(hi);
        let len = hi_s - lo_s;
        if len <= 0.0 {
            continue;
        }
        let h_norm = e1
            .hint_before
            .map(|ha| ((ha - e0.pos) / seg_span).clamp(0.0, 1.0));
        if let Some(c_deg) = degenerate_hint_color(e0.color, e1.color, h_norm, cs, hue) {
            add_const_affine(&mut acc, &mut w_sum, c_deg, lo_s, hi_s);
            continue;
        }
        let no_missing = e0.color.flags.missing() == Missing::EMPTY
            && e1.color.flags.missing() == Missing::EMPTY;
        // 极坐标 `HueDirection::Longer` 下同色两色标会走满整圈 360° 彩虹，绝不可跳过插值。
        if e0.color == e1.color && no_missing && !polar_longer {
            add_const_affine(&mut acc, &mut w_sum, e0.color, lo_s, hi_s);
            continue;
        }
        let has_non_mid_hint = h_norm.is_some_and(|hn| (hn - 0.5).abs() > 1e-3);
        let interp = e0.color.interpolate(e1.color, cs, hue);
        let eval_pm = |t_abs: f64| {
            let x = ((t_abs - shift - e0.pos) / seg_span).clamp(0.0, 1.0);
            interp
                .eval(eval_hint_progress(x, h_norm) as f32)
                .to_alpha_color::<Srgb>()
                .premultiply()
        };
        if cs == ColorSpaceTag::Srgb && !has_non_mid_hint && no_missing {
            // 线性预乘 sRGB × 仿射权重为二次多项式，3 点 Simpson 严格精确。
            let mid_t = 0.5 * (lo_s + hi_s);
            let (c0, cm, c1) = (eval_pm(lo_s), eval_pm(mid_t), eval_pm(hi_s));
            let (w0, wm, w1) = (
                alpha + beta * lo_s,
                alpha + beta * mid_t,
                alpha + beta * hi_s,
            );
            let seg_w = (w0 + 4.0 * wm + w1) * (len / 6.0);
            if seg_w.is_finite() && seg_w > 0.0 {
                w_sum += seg_w;
                for (ch, slot) in acc.iter_mut().enumerate() {
                    *slot += (w0 * f64::from(c0.components[ch])
                        + 4.0 * wm * f64::from(cm.components[ch])
                        + w1 * f64::from(c1.components[ch]))
                        * (len / 6.0);
                }
            }
        } else {
            let samples: usize = if polar_non_shorter || has_non_mid_hint {
                8
            } else {
                4
            };
            let dt = len / (samples as f64);
            for k in 0..samples {
                let tk = lo_s + dt * (k as f64 + 0.5);
                let wt = (alpha + beta * tk) * dt;
                if !wt.is_finite() || wt <= 0.0 {
                    continue;
                }
                w_sum += wt;
                let pm = eval_pm(tk);
                for (slot, &comp) in acc.iter_mut().zip(&pm.components) {
                    *slot += f64::from(comp) * wt;
                }
            }
        }
    }

    if pads && hi > last.pos + shift {
        add_const_affine(
            &mut acc,
            &mut w_sum,
            resolve_edge_pad_color(entries, false, cs),
            lo.max(last.pos + shift),
            hi,
        );
    }
    (acc, w_sum)
}

/// 预计算重复渐变单个周期 `[0, L]` 的零阶矩 `M0 = ∫ f(s) ds` 与一阶矩 `M1 = ∫ s f(s) ds`。
fn compute_period_moments(
    entries: &[ResolvedEntry],
    cs: ColorSpaceTag,
    hue: HueDirection,
) -> ([f64; 4], [f64; 4]) {
    let first_t = entries[0].pos;
    let span = entries[entries.len() - 1].pos - first_t;
    let (m0, _) = integrate_entries_affine(entries, -first_t, 0.0, span, 1.0, 0.0, cs, hue, false);
    let (m1, _) = integrate_entries_affine(entries, -first_t, 0.0, span, 0.0, 1.0, cs, hue, false);
    (m0, m1)
}

/// 在任意区间 `[a, b]` 上按仿射权重 `alpha + beta * t` 对重复渐变做 $O(1)$ 闭式精确积分累加，返回累加权重之和。
#[allow(clippy::too_many_arguments)]
fn accumulate_repeating_affine(
    acc: &mut [f64; 4],
    entries: &[ResolvedEntry],
    m0: [f64; 4],
    m1: [f64; 4],
    a: f64,
    b: f64,
    alpha: f64,
    beta: f64,
    cs: ColorSpaceTag,
    hue: HueDirection,
) -> f64 {
    if b <= a || !a.is_finite() || !b.is_finite() {
        return 0.0;
    }
    let first_t = entries[0].pos;
    let span = entries[entries.len() - 1].pos - first_t;
    if !span.is_finite() || span <= 0.0 {
        return 0.0;
    }
    let k_start = ((a - first_t) / span).ceil();
    let k_end = ((b - first_t) / span).floor();
    if !k_start.is_finite() || !k_end.is_finite() || k_start.abs() >= 1e15 || k_end.abs() >= 1e15 {
        // 周期索引超 `f64` 整数精确相位上限，直接按周期均色乘总仿射质量。
        let mass = (b - a) * (alpha + beta * 0.5 * (a + b));
        if !mass.is_finite() || mass <= 0.0 {
            return 0.0;
        }
        let factor = mass / span;
        for ch in 0..4 {
            acc[ch] += m0[ch] * factor;
        }
        return mass;
    }
    let mut w_sum = 0.0_f64;
    if k_end > k_start {
        let n = k_end - k_start;
        let t_start = first_t + k_start * span;
        let t_end = first_t + k_end * span;
        if t_start > a {
            let (head, hw) = integrate_entries_affine(
                entries,
                (k_start - 1.0) * span,
                a,
                t_start,
                alpha,
                beta,
                cs,
                hue,
                false,
            );
            for ch in 0..4 {
                acc[ch] += head[ch];
            }
            w_sum += hw;
        }
        let coeff_m0 = n * (alpha + beta * (t_start + 0.5 * (n - 1.0) * span));
        let coeff_m1 = n * beta;
        for ch in 0..4 {
            acc[ch] += coeff_m0 * m0[ch] + coeff_m1 * m1[ch];
        }
        let mid_w = (t_end - t_start) * (alpha + beta * 0.5 * (t_start + t_end));
        if mid_w.is_finite() && mid_w > 0.0 {
            w_sum += mid_w;
        }
        if b > t_end {
            let (tail, tw) = integrate_entries_affine(
                entries,
                k_end * span,
                t_end,
                b,
                alpha,
                beta,
                cs,
                hue,
                false,
            );
            for ch in 0..4 {
                acc[ch] += tail[ch];
            }
            w_sum += tw;
        }
    } else {
        // 覆盖 `(k_lo - 1)..=(k_hi + 1)` 并以统一周期边界 `first_t + (k + 1) * span` 切分，消除 1-ULP 边界漏缝。
        let k_lo = (((a - first_t) / span).floor() as i64).saturating_sub(1);
        let k_hi = (((b - first_t) / span).floor() as i64).saturating_add(1);
        let steps = k_hi.saturating_sub(k_lo).clamp(0, 4);
        for s in 0..=steps {
            let k = k_lo.saturating_add(s);
            let shift = (k as f64) * span;
            let lo_c = (first_t + shift).max(a);
            let hi_c = (first_t + ((k.saturating_add(1)) as f64) * span).min(b);
            if hi_c > lo_c {
                let (part, pw) = integrate_entries_affine(
                    entries, shift, lo_c, hi_c, alpha, beta, cs, hue, false,
                );
                for ch in 0..4 {
                    acc[ch] += part[ch];
                }
                w_sum += pw;
            }
        }
    }
    w_sum
}

/// 对任意非递减精确累积权重 `cum_w(t)` 在 `[t_a, t_b]` 上逐作者段（低频精确 / 高频 16 区间仿射闭式）积分，返回累加权重之和。
#[allow(clippy::too_many_arguments)]
fn integrate_weighted_monotonic(
    acc: &mut [f64; 4],
    entries: &[ResolvedEntry],
    repeating: bool,
    t_a: f64,
    t_b: f64,
    cs: ColorSpaceTag,
    hue: HueDirection,
    cached_moments: Option<([f64; 4], [f64; 4])>,
    cum_w: &impl Fn(f64) -> f64,
) -> f64 {
    if t_b <= t_a || !t_a.is_finite() || !t_b.is_finite() || entries.is_empty() {
        return 0.0;
    }
    let first_t = entries[0].pos;
    let last_t = entries[entries.len() - 1].pos;
    let span = last_t - first_t;
    let is_rep = repeating && span.is_finite() && span > 0.0;
    let mut w_sum = 0.0_f64;

    if is_rep && (t_b - t_a) / span > MAX_EXACT_WEIGHTED_PERIODS {
        let (m0, m1) = cached_moments.unwrap_or_else(|| compute_period_moments(entries, cs, hue));
        const BINS: usize = 16;
        let h = (t_b - t_a) / (BINS as f64);
        for i in 0..BINS {
            let b0 = t_a + (i as f64) * h;
            let b1 = if i + 1 == BINS { t_b } else { b0 + h };
            let bm = 0.5 * (b0 + b1);
            let w0 = cum_w(b0);
            let wm = cum_w(bm);
            let w1 = cum_w(b1);
            let w_l = (wm - w0).max(0.0);
            let w_r = (w1 - wm).max(0.0);
            let w_bin = w_l + w_r;
            if w_bin <= 0.0 {
                continue;
            }
            let bh = b1 - b0;
            if bh <= 0.0 {
                continue;
            }
            let slope_max = 2.0 * w_bin / (bh * bh);
            let beta = (4.0 * (w_r - w_l) / (bh * bh)).clamp(-slope_max, slope_max);
            let alpha = w_bin / bh - beta * bm;
            w_sum +=
                accumulate_repeating_affine(acc, entries, m0, m1, b0, b1, alpha, beta, cs, hue);
        }
        return w_sum;
    }

    let polar_non_shorter = is_polar_color_space(cs) && !matches!(hue, HueDirection::Shorter);
    let polar_longer = is_polar_color_space(cs) && matches!(hue, HueDirection::Longer);
    let integrate_copy =
        |acc: &mut [f64; 4], w_sum: &mut f64, shift: f64, lo_c: f64, hi_c: f64, pads: bool| {
            if hi_c <= lo_c {
                return;
            }
            if pads && first_t + shift > lo_c {
                let end = hi_c.min(first_t + shift);
                add_premul_weighted(
                    acc,
                    w_sum,
                    resolve_edge_pad_color(entries, true, cs),
                    (cum_w(end) - cum_w(lo_c)).max(0.0),
                );
            }
            for win in entries.windows(2) {
                let (e0, e1) = (win[0], win[1]);
                let seg_span = e1.pos - e0.pos;
                if seg_span <= 0.0 {
                    continue;
                }
                let lo_s = (e0.pos + shift).max(lo_c);
                let hi_s = (e1.pos + shift).min(hi_c);
                if hi_s <= lo_s {
                    continue;
                }
                let h_norm = e1
                    .hint_before
                    .map(|ha| ((ha - e0.pos) / seg_span).clamp(0.0, 1.0));
                if let Some(c_deg) = degenerate_hint_color(e0.color, e1.color, h_norm, cs, hue) {
                    add_premul_weighted(acc, w_sum, c_deg, (cum_w(hi_s) - cum_w(lo_s)).max(0.0));
                    continue;
                }
                let no_missing = e0.color.flags.missing() == Missing::EMPTY
                    && e1.color.flags.missing() == Missing::EMPTY;
                if e0.color == e1.color && no_missing && !polar_longer {
                    add_premul_weighted(acc, w_sum, e0.color, (cum_w(hi_s) - cum_w(lo_s)).max(0.0));
                    continue;
                }
                let has_non_mid_hint = h_norm.is_some_and(|hn| (hn - 0.5).abs() > 1e-3);
                let samples: usize = if polar_non_shorter || has_non_mid_hint {
                    8
                } else {
                    4
                };
                let interp = e0.color.interpolate(e1.color, cs, hue);
                let mut prev_t = lo_s;
                let mut prev_w = cum_w(lo_s);
                for k in 1..=samples {
                    let next_t = if k == samples {
                        hi_s
                    } else {
                        lo_s + (hi_s - lo_s) * (k as f64 / samples as f64)
                    };
                    let next_w = cum_w(next_t);
                    let dw = (next_w - prev_w).max(0.0);
                    if dw > 0.0 {
                        let mid_t = 0.5 * (prev_t + next_t);
                        let x = ((mid_t - shift - e0.pos) / seg_span).clamp(0.0, 1.0);
                        let u = eval_hint_progress(x, h_norm);
                        add_premul_weighted(acc, w_sum, interp.eval(u as f32), dw);
                    }
                    prev_t = next_t;
                    prev_w = next_w;
                }
            }
            if pads && hi_c > last_t + shift {
                let start = lo_c.max(last_t + shift);
                add_premul_weighted(
                    acc,
                    w_sum,
                    resolve_edge_pad_color(entries, false, cs),
                    (cum_w(hi_c) - cum_w(start)).max(0.0),
                );
            }
        };

    if is_rep {
        let k_lo_f = ((t_a - last_t) / span).ceil();
        let k_hi_f = ((t_b - first_t) / span).floor();
        if !k_lo_f.is_finite()
            || !k_hi_f.is_finite()
            || k_lo_f.abs() >= 1e15
            || k_hi_f.abs() >= 1e15
        {
            let (m0, _) =
                cached_moments.unwrap_or_else(|| compute_period_moments(entries, cs, hue));
            let mass = (cum_w(t_b) - cum_w(t_a)).max(0.0);
            if mass.is_finite() && mass > 0.0 {
                let factor = mass / span;
                for ch in 0..4 {
                    acc[ch] += m0[ch] * factor;
                }
                w_sum += mass;
            }
            return w_sum;
        }
        let k_lo = (k_lo_f as i64).saturating_sub(1);
        let k_hi = (k_hi_f as i64).saturating_add(1);
        if k_hi >= k_lo {
            let count = k_hi.saturating_sub(k_lo).min(130);
            for step in 0..=count {
                let k = k_lo.saturating_add(step);
                let shift = (k as f64) * span;
                let lo_c = (first_t + shift).max(t_a);
                let hi_c = (first_t + ((k.saturating_add(1)) as f64) * span).min(t_b);
                integrate_copy(acc, &mut w_sum, shift, lo_c, hi_c, false);
            }
        }
    } else {
        integrate_copy(acc, &mut w_sum, 0.0, t_a, t_b, true);
    }
    w_sum
}

/// 在任意一维可见参数区间 `[t_lo, t_hi]` 上做逐作者段精确预乘 sRGB 均色积分。
pub(super) fn average_1d_interval(
    entries: &[ResolvedEntry],
    repeating: bool,
    t_lo: f64,
    t_hi: f64,
    cs: ColorSpaceTag,
    hue: HueDirection,
) -> AlphaColor<Srgb> {
    if entries.len() == 1 {
        return entries[0].color.to_alpha_color::<Srgb>();
    }
    let first_t = entries[0].pos;
    let last_t = entries[entries.len() - 1].pos;
    let span = last_t - first_t;
    if repeating && (!span.is_finite() || span <= 0.0) {
        return entries[entries.len() - 1].color.to_alpha_color::<Srgb>();
    }
    let total = (t_hi - t_lo).max(0.0);
    if !total.is_finite() || total <= 0.0 {
        return eval_wrapped_entries_at(entries, repeating, t_lo, cs, hue, true)
            .to_alpha_color::<Srgb>();
    }

    let mut acc = [0.0_f64; 4];
    let w_sum = if repeating {
        let (m0, m1) = compute_period_moments(entries, cs, hue);
        accumulate_repeating_affine(&mut acc, entries, m0, m1, t_lo, t_hi, 1.0, 0.0, cs, hue)
    } else {
        let (a, w) = integrate_entries_affine(entries, 0.0, t_lo, t_hi, 1.0, 0.0, cs, hue, true);
        acc = a;
        w
    };
    if !w_sum.is_finite() || w_sum <= 0.0 {
        return eval_wrapped_entries_at(entries, repeating, 0.5 * (t_lo + t_hi), cs, hue, true)
            .to_alpha_color::<Srgb>();
    }
    unpremultiply_srgb(
        acc[0] / w_sum,
        acc[1] / w_sum,
        acc[2] / w_sum,
        acc[3] / w_sum,
    )
}

/// 在任意方向线性渐变的矩形 tile 上按精确梯形投影概率密度 `w(t)` 做 $O(1)$ 周期累加求面积均值。
#[allow(clippy::too_many_arguments)]
pub(super) fn average_linear_tile_2d(
    entries: &[ResolvedEntry],
    repeating: bool,
    w: f64,
    h: f64,
    dx: f64,
    dy: f64,
    axis_len: f64,
    cs: ColorSpaceTag,
    hue: HueDirection,
) -> AlphaColor<Srgb> {
    if entries.len() == 1 {
        return entries[0].color.to_alpha_color::<Srgb>();
    }
    let first_t = entries[0].pos;
    let last_t = entries[entries.len() - 1].pos;
    let span = last_t - first_t;
    if repeating && (!span.is_finite() || span <= 0.0) {
        return entries[entries.len() - 1].color.to_alpha_color::<Srgb>();
    }
    let a = (w * dx).abs() / axis_len;
    let b = (h * dy).abs() / axis_len;
    let p = a.min(b);
    let q = a.max(b);
    if !p.is_finite() || !q.is_finite() || p <= 1e-9 {
        return average_1d_interval(entries, repeating, 0.0, 1.0, cs, hue);
    }
    let inv_pq = 1.0 / (p * q);
    let inv_q = 1.0 / q;

    let mut acc = [0.0_f64; 4];
    let mut w_sum = 0.0_f64;
    let regions = [
        (0.0, p, 0.0, inv_pq),
        (p, q, inv_q, 0.0),
        (q, 1.0, inv_pq, -inv_pq),
    ];
    if repeating {
        let (m0, m1) = compute_period_moments(entries, cs, hue);
        for (ra, rb, alpha, beta) in regions {
            if rb > ra {
                w_sum += accumulate_repeating_affine(
                    &mut acc, entries, m0, m1, ra, rb, alpha, beta, cs, hue,
                );
            }
        }
    } else {
        for (ra, rb, alpha, beta) in regions {
            if rb > ra {
                let (part, pw) =
                    integrate_entries_affine(entries, 0.0, ra, rb, alpha, beta, cs, hue, true);
                for ch in 0..4 {
                    acc[ch] += part[ch];
                }
                w_sum += pw;
            }
        }
    }
    if !w_sum.is_finite() || w_sum <= 0.0 {
        return eval_wrapped_entries_at(entries, repeating, 0.5, cs, hue, true)
            .to_alpha_color::<Srgb>();
    }
    unpremultiply_srgb(
        acc[0] / w_sum,
        acc[1] / w_sum,
        acc[2] / w_sum,
        acc[3] / w_sum,
    )
}

/// 第一象限矩形 `[a, b] × [c, d]`（`0 <= a < b, 0 <= c < d`）与圆盘 `u² + v² <= r²` 的精确无相消交面积。
fn quadrant_rect_disk_area(a: f64, b: f64, c: f64, d: f64, r: f64) -> f64 {
    if r <= 0.0 {
        return 0.0;
    }
    let r_min = a.hypot(c);
    if r <= r_min {
        return 0.0;
    }
    let r_max = b.hypot(d);
    if r >= r_max {
        return (b - a) * (d - c);
    }
    let u_full = ((r - d).max(0.0) * (r + d)).sqrt().clamp(a, b);
    let u_end = ((r - c).max(0.0) * (r + c)).sqrt().clamp(a, b);
    let mut area = (d - c) * (u_full - a);
    if u_end > u_full {
        let v1 = ((r - u_full).max(0.0) * (r + u_full)).sqrt();
        let v2 = ((r - u_end).max(0.0) * (r + u_end)).sqrt();
        let trap = (u_end - u_full) * (0.5 * (v1 + v2) - c).max(0.0);
        let dtheta = (v1 * u_end - u_full * v2)
            .max(0.0)
            .atan2((u_full * u_end + v1 * v2).max(0.0));
        let seg_factor = if dtheta < 1e-3 {
            let d2 = dtheta * dtheta;
            (dtheta * d2 / 6.0) * (1.0 - d2 / 20.0)
        } else {
            (dtheta - dtheta.sin()).max(0.0)
        };
        area += trap + 0.5 * r * r * seg_factor;
    }
    area
}

/// 径向渐变 2D tile 精确面积加权预乘 sRGB 均值（按归一化圆盘-矩形精确交面积作为累积权重）。
#[allow(clippy::too_many_arguments)]
pub(super) fn average_radial_tile_2d(
    entries: &[ResolvedEntry],
    repeating: bool,
    tile: KurboRect,
    cx: f64,
    cy: f64,
    rx: f64,
    ry: f64,
    cs: ColorSpaceTag,
    hue: HueDirection,
) -> AlphaColor<Srgb> {
    if entries.len() == 1 {
        return entries[0].color.to_alpha_color::<Srgb>();
    }
    let first_t = entries[0].pos;
    let last_t = entries[entries.len() - 1].pos;
    let span = last_t - first_t;
    if repeating && (!span.is_finite() || span <= 0.0) {
        return entries[entries.len() - 1].color.to_alpha_color::<Srgb>();
    }
    let u0 = (tile.x0 - cx) / rx;
    let u1 = (tile.x1 - cx) / rx;
    let v0 = (tile.y0 - cy) / ry;
    let v1 = (tile.y1 - cy) / ry;
    let t_center = ((tile.center().x - cx) / rx).hypot((tile.center().y - cy) / ry);
    let total_area = (u1 - u0) * (v1 - v0);
    if !total_area.is_finite() || total_area <= 0.0 {
        return eval_wrapped_entries_at(entries, repeating, t_center, cs, hue, true)
            .to_alpha_color::<Srgb>();
    }

    let mut u_ranges: [(f64, f64); 2] = [(0.0, 0.0); 2];
    let mut u_cnt = 0usize;
    if u0 < 0.0 {
        u_ranges[u_cnt] = ((-u1).max(0.0), -u0);
        u_cnt += 1;
    }
    if u1 > 0.0 {
        u_ranges[u_cnt] = (u0.max(0.0), u1);
        u_cnt += 1;
    }
    let mut v_ranges: [(f64, f64); 2] = [(0.0, 0.0); 2];
    let mut v_cnt = 0usize;
    if v0 < 0.0 {
        v_ranges[v_cnt] = ((-v1).max(0.0), -v0);
        v_cnt += 1;
    }
    if v1 > 0.0 {
        v_ranges[v_cnt] = (v0.max(0.0), v1);
        v_cnt += 1;
    }
    let mut quads: [(f64, f64, f64, f64); 4] = [(0.0, 0.0, 0.0, 0.0); 4];
    let mut q_cnt = 0usize;
    for &(a, b) in &u_ranges[..u_cnt] {
        for &(c, d) in &v_ranges[..v_cnt] {
            if b > a && d > c {
                quads[q_cnt] = (a, b, c, d);
                q_cnt += 1;
            }
        }
    }
    if q_cnt == 0 {
        return eval_wrapped_entries_at(entries, repeating, t_center, cs, hue, true)
            .to_alpha_color::<Srgb>();
    }

    let mut t_min = f64::INFINITY;
    let mut t_max = 0.0_f64;
    for &(a, b, c, d) in &quads[..q_cnt] {
        t_min = t_min.min(a.hypot(c));
        t_max = t_max.max(b.hypot(d));
    }
    if !t_min.is_finite() || !t_max.is_finite() || t_max <= t_min {
        return eval_wrapped_entries_at(entries, repeating, t_center, cs, hue, true)
            .to_alpha_color::<Srgb>();
    }
    let cum_w = |r: f64| -> f64 {
        let mut s = 0.0;
        for &(a, b, c, d) in &quads[..q_cnt] {
            s += quadrant_rect_disk_area(a, b, c, d, r);
        }
        s
    };
    let mut acc = [0.0_f64; 4];
    let w_sum = integrate_weighted_monotonic(
        &mut acc, entries, repeating, t_min, t_max, cs, hue, None, &cum_w,
    );
    if !w_sum.is_finite() || w_sum <= 0.0 {
        return eval_wrapped_entries_at(entries, repeating, t_center, cs, hue, true)
            .to_alpha_color::<Srgb>();
    }
    unpremultiply_srgb(
        acc[0] / w_sum,
        acc[1] / w_sum,
        acc[2] / w_sum,
        acc[3] / w_sum,
    )
}

#[derive(Clone, Copy)]
enum RectEdge {
    Origin,
    X(f64),
    Y(f64),
}

fn intersect_ray_edge(
    cx: f64,
    cy: f64,
    dx: f64,
    dy: f64,
    edge: RectEdge,
    tile: KurboRect,
) -> (f64, f64) {
    let (px, py) = match edge {
        RectEdge::Origin => (cx, cy),
        RectEdge::X(xv) => {
            if dx.abs() <= 1e-15 {
                (xv, cy.clamp(tile.y0, tile.y1))
            } else {
                let s = ((xv - cx) / dx).max(0.0);
                (xv, (cy + s * dy).clamp(tile.y0, tile.y1))
            }
        }
        RectEdge::Y(yv) => {
            if dy.abs() <= 1e-15 {
                (cx.clamp(tile.x0, tile.x1), yv)
            } else {
                let s = ((yv - cy) / dy).max(0.0);
                ((cx + s * dx).clamp(tile.x0, tile.x1), yv)
            }
        }
    };
    (px, py)
}

fn classify_ray_edges(
    cx: f64,
    cy: f64,
    dx: f64,
    dy: f64,
    tile: KurboRect,
) -> Option<(RectEdge, RectEdge)> {
    let (tx0, e_x0, tx1, e_x1) = if dx.abs() > 1e-15 {
        let a = (tile.x0 - cx) / dx;
        let b = (tile.x1 - cx) / dx;
        if a <= b {
            (a, RectEdge::X(tile.x0), b, RectEdge::X(tile.x1))
        } else {
            (b, RectEdge::X(tile.x1), a, RectEdge::X(tile.x0))
        }
    } else if cx >= tile.x0 && cx <= tile.x1 {
        (
            f64::NEG_INFINITY,
            RectEdge::Origin,
            f64::INFINITY,
            RectEdge::Origin,
        )
    } else {
        return None;
    };
    let (ty0, e_y0, ty1, e_y1) = if dy.abs() > 1e-15 {
        let a = (tile.y0 - cy) / dy;
        let b = (tile.y1 - cy) / dy;
        if a <= b {
            (a, RectEdge::Y(tile.y0), b, RectEdge::Y(tile.y1))
        } else {
            (b, RectEdge::Y(tile.y1), a, RectEdge::Y(tile.y0))
        }
    } else if cy >= tile.y0 && cy <= tile.y1 {
        (
            f64::NEG_INFINITY,
            RectEdge::Origin,
            f64::INFINITY,
            RectEdge::Origin,
        )
    } else {
        return None;
    };
    let (t_in, edge_in) = if tx0 >= ty0 { (tx0, e_x0) } else { (ty0, e_y0) };
    let (t_out, edge_out) = if tx1 <= ty1 { (tx1, e_x1) } else { (ty1, e_y1) };
    let entry_t = t_in.max(0.0);
    if !t_out.is_finite() || t_out <= entry_t {
        return None;
    }
    let entry_edge = if t_in <= 0.0 {
        RectEdge::Origin
    } else {
        edge_in
    };
    Some((entry_edge, edge_out))
}

#[inline]
fn conic_dir(from_deg: f64, tau: f64) -> (f64, f64) {
    let ang = (from_deg + tau * 360.0).to_radians();
    (ang.sin(), -ang.cos())
}

#[inline]
fn quad_swept_area(a0: (f64, f64), b0: (f64, f64), a1: (f64, f64), b1: (f64, f64)) -> f64 {
    let c1 = (b0.0 - a0.0) * (b1.1 - a0.1) - (b0.1 - a0.1) * (b1.0 - a0.0);
    let c2 = (b1.0 - a0.0) * (a1.1 - a0.1) - (b1.1 - a0.1) * (a1.0 - a0.0);
    0.5 * (c1.abs() + c2.abs())
}

/// 将可能跨 `0°/360°` 整数接缝的展开圆锥角度区间 `[u_min, u_max]` 按接缝拆段并折入 `[0, 1]` 做长度加权均色。
fn average_conic_unwrapped_range(
    entries: &[ResolvedEntry],
    repeating: bool,
    u_min: f64,
    u_max: f64,
    cs: ColorSpaceTag,
    hue: HueDirection,
) -> AlphaColor<Srgb> {
    let mut cuts = Vec::with_capacity(6);
    cuts.push(u_min);
    for seam in [-1.0_f64, 0.0, 1.0, 2.0] {
        if seam > u_min && seam < u_max {
            cuts.push(seam);
        }
    }
    cuts.push(u_max);
    let mut acc = [0.0_f64; 4];
    let mut w_sum = 0.0_f64;
    for win in cuts.windows(2) {
        let (s0, s1) = (win[0], win[1]);
        let w = s1 - s0;
        if !w.is_finite() || w <= 0.0 {
            continue;
        }
        let shift = (0.5 * (s0 + s1)).floor();
        let a = (s0 - shift).clamp(0.0, 1.0);
        let b = (s1 - shift).clamp(0.0, 1.0);
        let c = if b > a {
            DynamicColor::from_alpha_color(average_1d_interval(entries, repeating, a, b, cs, hue))
        } else {
            // 极远端 `1.0 - eps == 1.0` 发生 ULP 合并时取接缝内侧单边极限。
            let near_one = a >= 0.5;
            eval_wrapped_entries_at(
                entries,
                repeating,
                if near_one { 1.0 } else { 0.0 },
                cs,
                hue,
                !near_one,
            )
        };
        add_premul_weighted(&mut acc, &mut w_sum, c, w);
    }
    if !w_sum.is_finite() || w_sum <= 0.0 {
        let mid = (0.5 * (u_min + u_max)).rem_euclid(1.0);
        return eval_wrapped_entries_at(entries, repeating, mid, cs, hue, true)
            .to_alpha_color::<Srgb>();
    }
    unpremultiply_srgb(
        acc[0] / w_sum,
        acc[1] / w_sum,
        acc[2] / w_sum,
        acc[3] / w_sum,
    )
}

/// 圆锥渐变 2D tile 精确楔形面积加权预乘 sRGB 均值（拆分为至多 5 个无角点扇区逐段积分，零相消）。
#[allow(clippy::too_many_arguments)]
pub(super) fn average_conic_tile_2d(
    entries: &[ResolvedEntry],
    repeating: bool,
    tile: KurboRect,
    cx: f64,
    cy: f64,
    from_deg: f64,
    cs: ColorSpaceTag,
    hue: HueDirection,
) -> AlphaColor<Srgb> {
    if entries.len() == 1 {
        return entries[0].color.to_alpha_color::<Srgb>();
    }
    let first_t = entries[0].pos;
    let span = entries[entries.len() - 1].pos - first_t;
    if repeating && (!span.is_finite() || span <= 0.0) {
        return entries[entries.len() - 1].color.to_alpha_color::<Srgb>();
    }
    let from_deg = from_deg.rem_euclid(360.0);
    let turn_of = |vx: f64, vy: f64| -> f64 {
        (vx.atan2(-vy).to_degrees() - from_deg).rem_euclid(360.0) / 360.0
    };
    let mid_x = 0.5 * (tile.x0 + tile.x1) - cx;
    let mid_y = 0.5 * (tile.y0 + tile.y1) - cy;
    let tau_center = turn_of(mid_x, mid_y);
    let tile_area = tile.width() * tile.height();
    if !tile_area.is_finite() || tile_area <= 0.0 {
        return eval_wrapped_entries_at(entries, repeating, tau_center, cs, hue, true)
            .to_alpha_color::<Srgb>();
    }

    let corners = [
        (tile.x0, tile.y0),
        (tile.x1, tile.y0),
        (tile.x1, tile.y1),
        (tile.x0, tile.y1),
    ];

    let mut sectors: Vec<(f64, f64)> = Vec::with_capacity(6);
    let strictly_inside = cx > tile.x0 && cx < tile.x1 && cy > tile.y0 && cy < tile.y1;
    let mut ext_u_range: Option<(f64, f64)> = None;
    if strictly_inside {
        let mut cuts = Vec::with_capacity(6);
        cuts.push(0.0);
        for (px, py) in corners {
            cuts.push(turn_of(px - cx, py - cy));
        }
        cuts.push(1.0);
        crate::sort_util::sort_f64s(&mut cuts);
        for win in cuts.windows(2) {
            if win[1] - win[0] > 0.0 {
                sectors.push((win[0], win[1]));
            }
        }
    } else {
        let corner_eps = tile.width().hypot(tile.height()) * 1e-12;
        let mut u_cuts: Vec<f64> = Vec::with_capacity(6);
        for (px, py) in corners {
            let vx = px - cx;
            let vy = py - cy;
            if vx.hypot(vy) <= corner_eps {
                continue;
            }
            let cross = mid_x * vy - mid_y * vx;
            let dot = mid_x * vx + mid_y * vy;
            let delta = cross.atan2(dot) / (2.0 * PI);
            u_cuts.push(tau_center + delta);
        }
        if u_cuts.len() < 2 {
            return eval_wrapped_entries_at(entries, repeating, tau_center, cs, hue, true)
                .to_alpha_color::<Srgb>();
        }
        crate::sort_util::sort_f64s(&mut u_cuts);
        let u_min = u_cuts[0];
        let u_max = u_cuts[u_cuts.len() - 1];
        ext_u_range = Some((u_min, u_max));
        let u_eps = ((u_max - u_min) * 1e-9).max(f64::MIN_POSITIVE);
        for seam in [-1.0_f64, 0.0, 1.0, 2.0] {
            if seam > u_min && seam < u_max {
                u_cuts.push(seam);
            }
        }
        crate::sort_util::sort_f64s(&mut u_cuts);
        for win in u_cuts.windows(2) {
            if win[1] - win[0] <= u_eps {
                continue;
            }
            let shift = (0.5 * (win[0] + win[1])).floor();
            let a = (win[0] - shift).clamp(0.0, 1.0);
            let b = (win[1] - shift).clamp(0.0, 1.0);
            if b > a + u_eps {
                sectors.push((a, b));
            }
        }
    }

    let cached_moments = (repeating && span.is_finite() && span > 0.0)
        .then(|| compute_period_moments(entries, cs, hue));

    let mut acc = [0.0_f64; 4];
    let mut w_sum = 0.0_f64;
    for (tau_a, tau_b) in sectors {
        let (mdx, mdy) = conic_dir(from_deg, 0.5 * (tau_a + tau_b));
        let Some((entry_edge, exit_edge)) = classify_ray_edges(cx, cy, mdx, mdy, tile) else {
            continue;
        };
        let (dx0, dy0) = conic_dir(from_deg, tau_a);
        let a0 = intersect_ray_edge(cx, cy, dx0, dy0, entry_edge, tile);
        let b0 = intersect_ray_edge(cx, cy, dx0, dy0, exit_edge, tile);
        let cum_w = |tau: f64| -> f64 {
            let (dx, dy) = conic_dir(from_deg, tau);
            let a1 = intersect_ray_edge(cx, cy, dx, dy, entry_edge, tile);
            let b1 = intersect_ray_edge(cx, cy, dx, dy, exit_edge, tile);
            quad_swept_area(a0, b0, a1, b1)
        };
        let sec_area = cum_w(tau_b);
        if sec_area <= 0.0 || !sec_area.is_finite() {
            continue;
        }
        w_sum += integrate_weighted_monotonic(
            &mut acc,
            entries,
            repeating,
            tau_a,
            tau_b,
            cs,
            hue,
            cached_moments,
            &cum_w,
        );
    }
    if !w_sum.is_finite() || w_sum <= 0.0 || (ext_u_range.is_some() && w_sum < 0.9 * tile_area) {
        if let Some((u_min, u_max)) = ext_u_range
            && u_max > u_min
            && u_min.is_finite()
            && u_max.is_finite()
        {
            return average_conic_unwrapped_range(entries, repeating, u_min, u_max, cs, hue);
        }
        return eval_wrapped_entries_at(entries, repeating, tau_center, cs, hue, true)
            .to_alpha_color::<Srgb>();
    }
    unpremultiply_srgb(
        acc[0] / w_sum,
        acc[1] / w_sum,
        acc[2] / w_sum,
        acc[3] / w_sum,
    )
}

/// 在单调连续参数分枝 `[u_a, u_b]` 上严格按像素坐标 `du` 积分单轴 1D 均值（供径向/圆锥 1D 回退共享），返回累加权重之和。
#[allow(clippy::too_many_arguments)]
fn integrate_branch_1d_u(
    acc: &mut [f64; 4],
    entries: &[ResolvedEntry],
    repeating: bool,
    u_a: f64,
    u_b: f64,
    t_a: f64,
    t_b: f64,
    cs: ColorSpaceTag,
    hue: HueDirection,
    cached_moments: Option<([f64; 4], [f64; 4])>,
    eval_t_at_u: &impl Fn(f64) -> f64,
    u_of_t: &impl Fn(f64) -> f64,
) -> f64 {
    let du = u_b - u_a;
    if !du.is_finite() || du <= 1e-12 {
        return 0.0;
    }
    let t_lo = t_a.min(t_b);
    let t_hi = t_a.max(t_b);
    let mut w_sum = 0.0_f64;
    if !t_lo.is_finite() || !t_hi.is_finite() || t_hi - t_lo <= 1e-12 {
        let c = if t_lo.is_finite() && t_hi.is_finite() && t_hi > t_lo {
            DynamicColor::from_alpha_color(average_1d_interval(
                entries, repeating, t_lo, t_hi, cs, hue,
            ))
        } else {
            let t_pt = 0.5 * (t_a + t_b);
            eval_wrapped_entries_at(entries, repeating, t_pt, cs, hue, t_pt < 0.5)
        };
        add_premul_weighted(acc, &mut w_sum, c, du);
        return w_sum;
    }
    let increasing = t_b >= t_a;
    let first_t = entries[0].pos;
    let span = entries[entries.len() - 1].pos - first_t;
    let is_rep = repeating && span.is_finite() && span > 0.0;

    if !is_rep || (t_hi - t_lo) / span <= MAX_EXACT_WEIGHTED_PERIODS {
        let cum_w = |t: f64| -> f64 {
            let u = u_of_t(t).clamp(u_a, u_b);
            if increasing { u - u_a } else { u_b - u }
        };
        return integrate_weighted_monotonic(
            acc,
            entries,
            repeating,
            t_lo,
            t_hi,
            cs,
            hue,
            cached_moments,
            &cum_w,
        );
    }

    // 高频重复分枝：按等距 `u` 拆成 16 段，稀疏尾部（<= 4 周期）仍走逐段精确积分，
    // 密集段按质量守恒仿射拟合走 $O(1)$ 闭式累加，消除近圆心圆锥 `du != dt` 严重失真。
    let (m0, m1) = cached_moments.unwrap_or_else(|| compute_period_moments(entries, cs, hue));
    const U_BINS: usize = 16;
    for i in 0..U_BINS {
        let uj0 = u_a + du * (i as f64 / U_BINS as f64);
        let uj1 = if i + 1 == U_BINS {
            u_b
        } else {
            u_a + du * ((i + 1) as f64 / U_BINS as f64)
        };
        let tj0 = if i == 0 { t_a } else { eval_t_at_u(uj0) };
        let tj1 = if i + 1 == U_BINS {
            t_b
        } else {
            eval_t_at_u(uj1)
        };
        let bin_lo = tj0.min(tj1);
        let bin_hi = tj0.max(tj1);
        let bin_du = uj1 - uj0;
        if bin_hi - bin_lo <= 1e-12 {
            let c = if bin_hi > bin_lo {
                DynamicColor::from_alpha_color(average_1d_interval(
                    entries, repeating, bin_lo, bin_hi, cs, hue,
                ))
            } else {
                let t_pt = 0.5 * (tj0 + tj1);
                eval_wrapped_entries_at(entries, repeating, t_pt, cs, hue, t_pt < 0.5)
            };
            add_premul_weighted(acc, &mut w_sum, c, bin_du);
            continue;
        }
        let cum_bin = |t: f64| -> f64 {
            let u = u_of_t(t).clamp(uj0, uj1);
            if increasing { u - uj0 } else { uj1 - u }
        };
        if (bin_hi - bin_lo) / span <= 4.0 {
            w_sum += integrate_weighted_monotonic(
                acc,
                entries,
                repeating,
                bin_lo,
                bin_hi,
                cs,
                hue,
                Some((m0, m1)),
                &cum_bin,
            );
        } else {
            let bm = 0.5 * (bin_lo + bin_hi);
            let wm = cum_bin(bm);
            let w_l = wm.clamp(0.0, bin_du);
            let w_r = (bin_du - w_l).max(0.0);
            let bh = bin_hi - bin_lo;
            let slope_max = 2.0 * bin_du / (bh * bh);
            let beta = (4.0 * (w_r - w_l) / (bh * bh)).clamp(-slope_max, slope_max);
            let alpha = bin_du / bh - beta * bm;
            w_sum += accumulate_repeating_affine(
                acc, entries, m0, m1, bin_lo, bin_hi, alpha, beta, cs, hue,
            );
        }
    }
    w_sum
}

/// 径向渐变单轴亚像素直线的精确 `du` 加权 1D 均色（自动拆分圆心折叠两分枝并保留精确 `du/dt` 雅可比）。
#[allow(clippy::too_many_arguments)]
pub(super) fn average_radial_line_1d(
    entries: &[ResolvedEntry],
    repeating: bool,
    a: f64,
    s0: f64,
    ds: f64,
    cs: ColorSpaceTag,
    hue: HueDirection,
) -> AlphaColor<Srgb> {
    if entries.len() == 1 {
        return entries[0].color.to_alpha_color::<Srgb>();
    }
    let first_t = entries[0].pos;
    let span = entries[entries.len() - 1].pos - first_t;
    if repeating && (!span.is_finite() || span <= 0.0) {
        return entries[entries.len() - 1].color.to_alpha_color::<Srgb>();
    }
    let eval_t = |u: f64| a.hypot(s0 + u * ds);
    if !ds.is_finite() || ds.abs() <= 1e-12 {
        return eval_wrapped_entries_at(entries, repeating, eval_t(0.5), cs, hue, true)
            .to_alpha_color::<Srgb>();
    }
    let u_center = -s0 / ds;
    let cached_moments = (repeating && span.is_finite() && span > 0.0)
        .then(|| compute_period_moments(entries, cs, hue));
    let mut branches: [(f64, f64); 2] = [(0.0, 0.0); 2];
    let b_cnt = if u_center > 1e-9 && u_center < 1.0 - 1e-9 {
        branches[0] = (0.0, u_center);
        branches[1] = (u_center, 1.0);
        2
    } else {
        branches[0] = (0.0, 1.0);
        1
    };
    let abs_a = a.abs();
    let mut acc = [0.0_f64; 4];
    let mut w_sum = 0.0_f64;
    for &(u_a, u_b) in &branches[..b_cnt] {
        let sign = if s0 + 0.5 * (u_a + u_b) * ds >= 0.0 {
            1.0
        } else {
            -1.0
        };
        let u_of_t = |t: f64| -> f64 {
            let s_mag = ((t - abs_a).max(0.0) * (t + abs_a)).sqrt();
            (sign * s_mag - s0) / ds
        };
        w_sum += integrate_branch_1d_u(
            &mut acc,
            entries,
            repeating,
            u_a,
            u_b,
            eval_t(u_a),
            eval_t(u_b),
            cs,
            hue,
            cached_moments,
            &eval_t,
            &u_of_t,
        );
    }
    if !w_sum.is_finite() || w_sum <= 0.0 {
        return eval_wrapped_entries_at(entries, repeating, eval_t(0.5), cs, hue, true)
            .to_alpha_color::<Srgb>();
    }
    unpremultiply_srgb(
        acc[0] / w_sum,
        acc[1] / w_sum,
        acc[2] / w_sum,
        acc[3] / w_sum,
    )
}

/// 圆锥渐变任意直线段 `p0 -> p1` 上的精确 `du` 加权 1D 均色（支持完整中线、sub-Nyquist 局部区间与次轴正交切片）。
#[allow(clippy::too_many_arguments)]
pub(super) fn average_conic_segment_1d(
    entries: &[ResolvedEntry],
    repeating: bool,
    p0: (f64, f64),
    p1: (f64, f64),
    cx: f64,
    cy: f64,
    from_deg: f64,
    cs: ColorSpaceTag,
    hue: HueDirection,
) -> AlphaColor<Srgb> {
    if entries.len() == 1 {
        return entries[0].color.to_alpha_color::<Srgb>();
    }
    let first_t = entries[0].pos;
    let span = entries[entries.len() - 1].pos - first_t;
    if repeating && (!span.is_finite() || span <= 0.0) {
        return entries[entries.len() - 1].color.to_alpha_color::<Srgb>();
    }
    let from_deg = from_deg.rem_euclid(360.0);
    let sx = p1.0 - p0.0;
    let sy = p1.1 - p0.1;
    let seg_len = sx.hypot(sy);
    let turn_of = |vx: f64, vy: f64| -> f64 {
        (vx.atan2(-vy).to_degrees() - from_deg).rem_euclid(360.0) / 360.0
    };
    let eval_t = |u: f64| -> f64 { turn_of(p0.0 + u * sx - cx, p0.1 + u * sy - cy) };
    if !seg_len.is_finite() || seg_len <= 0.0 {
        return eval_wrapped_entries_at(entries, repeating, eval_t(0.5), cs, hue, true)
            .to_alpha_color::<Srgb>();
    }
    let v0x = p0.0 - cx;
    let v0y = p0.1 - cy;
    let v1x = p1.0 - cx;
    let v1y = p1.1 - cy;
    let cross = v0x * v1y - v0y * v1x;
    let dot = v0x * v1x + v0y * v1y;
    let dt_turn = cross.atan2(dot) / (2.0 * PI);
    if !dt_turn.is_finite() || cross.abs() <= 1e-12 * seg_len * seg_len {
        let u_c = (-(v0x * sx + v0y * sy)) / (seg_len * seg_len);
        if u_c > 1e-7 && u_c < 1.0 - 1e-7 {
            let c0 = eval_wrapped_entries_at(entries, repeating, eval_t(0.5 * u_c), cs, hue, true);
            let c1 = eval_wrapped_entries_at(
                entries,
                repeating,
                eval_t(0.5 * (u_c + 1.0)),
                cs,
                hue,
                true,
            );
            return blend_premul_srgb(c0, u_c, c1, 1.0 - u_c).to_alpha_color::<Srgb>();
        }
        return eval_wrapped_entries_at(entries, repeating, eval_t(0.5), cs, hue, true)
            .to_alpha_color::<Srgb>();
    }
    if dt_turn == 0.0 {
        return eval_wrapped_entries_at(entries, repeating, eval_t(0.5), cs, hue, true)
            .to_alpha_color::<Srgb>();
    }
    let ray_to_u = |t_val: f64| -> Option<f64> {
        let (dir_x, dir_y) = conic_dir(from_deg, t_val);
        let det = sx * dir_y - sy * dir_x;
        if det.abs() <= 1e-15 * seg_len {
            return None;
        }
        let s = (sx * v0y - sy * v0x) / det;
        if s <= 0.0 {
            return None;
        }
        let u = (dir_x * v0y - dir_y * v0x) / det;
        u.is_finite().then_some(u)
    };

    // 直接用精确笛卡尔射线求交检测 `0°/360°` 接缝（避免极远圆心处 `rem_euclid` ULP 丢失）。
    let mut branches: [(f64, f64); 2] = [(0.0, 0.0); 2];
    let b_cnt = if let Some(u_seam) = ray_to_u(0.0)
        && u_seam > 1e-9
        && u_seam < 1.0 - 1e-9
    {
        branches[0] = (0.0, u_seam);
        branches[1] = (u_seam, 1.0);
        2
    } else {
        branches[0] = (0.0, 1.0);
        1
    };

    let cached_moments = (repeating && span.is_finite() && span > 0.0)
        .then(|| compute_period_moments(entries, cs, hue));
    let mut acc = [0.0_f64; 4];
    let mut w_sum = 0.0_f64;
    for (b_idx, &(u_a, u_b)) in branches[..b_cnt].iter().enumerate() {
        let eps = ((u_b - u_a) * 1e-4).min(1e-7);
        let t_a_in = eval_t(u_a + eps);
        let t_b_in = eval_t(u_b - eps);
        let mut t_a = resolve_interval_limit(eval_t(u_a), t_a_in, true);
        let mut t_b = resolve_interval_limit(eval_t(u_b), t_b_in, true);
        if b_cnt == 2 {
            // 接缝两侧按 `dt_turn` 符号锁定单边极限，防止极远端 `1.0 - eps == 1.0` 误绕回 `0.0`。
            if b_idx == 0 {
                if dt_turn > 0.0 {
                    t_b = 1.0;
                    if t_a < 0.5 {
                        t_a = 1.0;
                    }
                } else {
                    t_b = 0.0;
                    if t_a > 0.5 {
                        t_a = 0.0;
                    }
                }
            } else if dt_turn > 0.0 {
                t_a = 0.0;
                if t_b > 0.5 {
                    t_b = 0.0;
                }
            } else {
                t_a = 1.0;
                if t_b < 0.5 {
                    t_b = 1.0;
                }
            }
        }
        let u_of_t = |t: f64| -> f64 {
            ray_to_u(t).unwrap_or_else(|| {
                if (t - t_a).abs() <= (t - t_b).abs() {
                    u_a
                } else {
                    u_b
                }
            })
        };
        w_sum += integrate_branch_1d_u(
            &mut acc,
            entries,
            repeating,
            u_a,
            u_b,
            t_a,
            t_b,
            cs,
            hue,
            cached_moments,
            &eval_t,
            &u_of_t,
        );
    }
    if !w_sum.is_finite() || w_sum <= 0.0 {
        return eval_wrapped_entries_at(entries, repeating, eval_t(0.5), cs, hue, true)
            .to_alpha_color::<Srgb>();
    }
    unpremultiply_srgb(
        acc[0] / w_sum,
        acc[1] / w_sum,
        acc[2] / w_sum,
        acc[3] / w_sum,
    )
}

/// 圆锥渐变单轴亚像素中线的精确 `du` 加权 1D 均色。
#[allow(clippy::too_many_arguments)]
pub(super) fn average_conic_line_1d(
    entries: &[ResolvedEntry],
    repeating: bool,
    tile: KurboRect,
    project_along_x: bool,
    cx: f64,
    cy: f64,
    from_deg: f64,
    cs: ColorSpaceTag,
    hue: HueDirection,
) -> AlphaColor<Srgb> {
    let (p0, p1) = if project_along_x {
        let y_mid = tile.y0 + tile.height() * 0.5;
        ((tile.x0, y_mid), (tile.x1, y_mid))
    } else {
        let x_mid = tile.x0 + tile.width() * 0.5;
        ((x_mid, tile.y0), (x_mid, tile.y1))
    };
    average_conic_segment_1d(entries, repeating, p0, p1, cx, cy, from_deg, cs, hue)
}

#[cfg(test)]
#[path = "tests/gradient_avg_tests.rs"]
mod tests;
