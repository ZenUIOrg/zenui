//! CSS 渐变色标解析、宽色域无损插值物化与非线性 1D 投影细分。
//!
//! 职责：
//! - 按 CSS Images 4 规则解析作者色标与过渡提示（[`ResolvedEntry`]），保留原始段结构；
//! - 将任意色空间/色相方向（含极坐标 `hsl`/`hwb`/`lch`/`oklch` 的 `longer`/`increasing`/`decreasing`
//!   以及极端过渡提示）无损物化为 `vello_gpu` `ColorStops`：极坐标非 `shorter` 方向按 `<= 45°`
//!   步长在原色空间 `cs` 细分并降级为 `(cs, HueDirection::Shorter)`，彻底消除 sRGB 烘焙色域裁切、
//!   反向弧反转与外延 360° 彩虹伪影；
//! - 为径向/圆锥单轴亚像素投影提供保序无饥饿的优先级 + `s`-二分细分 [`project_nonlinear_stops_1d`]；
//!   几何感知均色积分统一位于 [`super::gradient_avg`]。

#[cfg(test)]
use vello_common::color::{AlphaColor, Srgb};
use vello_common::color::{ColorSpaceTag, DynamicColor, Flags, HueDirection, Missing};
use vello_common::peniko::{ColorStop, ColorStops};
use zenui_style::cascade::{
    GradientColorSpace, GradientHueDirection, GradientStopColor, GradientStopItem, GradientStopPos,
};

use super::{color, with_opacity};

/// 经 CSS Images 4 默认首末补齐、前向单调夹紧与线性补齐后的作者色标项（未预展开过渡提示）。
#[derive(Clone, Copy)]
pub(super) struct ResolvedEntry {
    pub(super) pos: f64,
    pub(super) color: DynamicColor,
    /// 位于上一色标与本色标之间的规范化过渡提示绝对位置（已前向单调夹紧至 `>= prev.pos`，段内求值时夹紧到 `[prev.pos, self.pos]`）。
    pub(super) hint_before: Option<f64>,
}

pub(super) fn map_color_space(cs: GradientColorSpace) -> ColorSpaceTag {
    match cs {
        GradientColorSpace::Default | GradientColorSpace::Srgb => ColorSpaceTag::Srgb,
        GradientColorSpace::SrgbLinear => ColorSpaceTag::LinearSrgb,
        GradientColorSpace::DisplayP3 => ColorSpaceTag::DisplayP3,
        GradientColorSpace::A98Rgb => ColorSpaceTag::A98Rgb,
        GradientColorSpace::ProphotoRgb => ColorSpaceTag::ProphotoRgb,
        GradientColorSpace::Rec2020 => ColorSpaceTag::Rec2020,
        GradientColorSpace::Lab => ColorSpaceTag::Lab,
        GradientColorSpace::Oklab => ColorSpaceTag::Oklab,
        GradientColorSpace::XyzD50 => ColorSpaceTag::XyzD50,
        GradientColorSpace::XyzD65 => ColorSpaceTag::XyzD65,
        GradientColorSpace::Hsl => ColorSpaceTag::Hsl,
        GradientColorSpace::Hwb => ColorSpaceTag::Hwb,
        GradientColorSpace::Lch => ColorSpaceTag::Lch,
        GradientColorSpace::Oklch => ColorSpaceTag::Oklch,
    }
}

pub(super) fn map_hue_direction(dir: GradientHueDirection) -> HueDirection {
    match dir {
        GradientHueDirection::Shorter => HueDirection::Shorter,
        GradientHueDirection::Longer => HueDirection::Longer,
        GradientHueDirection::Increasing => HueDirection::Increasing,
        GradientHueDirection::Decreasing => HueDirection::Decreasing,
    }
}

pub(super) const fn is_polar_color_space(cs: ColorSpaceTag) -> bool {
    matches!(
        cs,
        ColorSpaceTag::Hsl | ColorSpaceTag::Hwb | ColorSpaceTag::Lch | ColorSpaceTag::Oklch
    )
}

/// 将类型化渐变色标转为无损 `DynamicColor`（保留宽色域空间与 CSS Color 4 `none` 缺失分量）。
pub(super) fn to_dynamic_color(c: GradientStopColor, opacity: f32) -> DynamicColor {
    if let Some((space, ch, alpha)) = c.wide_components() {
        let cs = map_color_space(space);
        let mut missing = Missing::EMPTY;
        if ch[0].is_none() {
            missing.insert(0);
        }
        if ch[1].is_none() {
            missing.insert(1);
        }
        if ch[2].is_none() {
            missing.insert(2);
        }
        let a = match alpha {
            Some(v) => (v * opacity).clamp(0.0, 1.0),
            None => {
                missing.insert(3);
                0.0
            }
        };
        DynamicColor {
            cs,
            flags: Flags::from_missing(missing),
            components: [
                ch[0].unwrap_or(0.0),
                ch[1].unwrap_or(0.0),
                ch[2].unwrap_or(0.0),
                a,
            ],
        }
    } else {
        let rgba = with_opacity(c.to_rgba8().0, opacity);
        DynamicColor::from_alpha_color(color(rgba))
    }
}

pub(super) fn eval_stop_pos(pos: GradientStopPos, axis_len: f64, is_conic: bool) -> f64 {
    match pos {
        GradientStopPos::Length(lp) => {
            if is_conic {
                lp.resolve_px_f64(1.0)
            } else {
                lp.resolve_px_f64(axis_len) / axis_len
            }
        }
        GradientStopPos::Percent(pct) => pct.to_f64_percent() / 100.0,
        GradientStopPos::Angle(deg) => deg.to_f64_deg() / 360.0,
    }
}

/// 按 CSS Images 4 解析作者色标与过渡提示位置：补齐首末默认值、对色标与过渡提示统一执行
/// 单调夹紧（提示同时抬高 `max_pos`）并线性补齐中间未定位色标，保留原始段结构供后续无损求值。
pub(super) fn resolve_author_entries(
    raw: &[GradientStopItem],
    axis_len: f64,
    is_conic: bool,
    opacity: f32,
) -> Option<Vec<ResolvedEntry>> {
    struct Pending {
        pos: Option<f64>,
        color: DynamicColor,
        hint_before: Option<f64>,
    }
    let mut entries: Vec<Pending> = Vec::with_capacity(raw.len());
    let mut pending_hint: Option<f64> = None;
    for item in raw {
        match *item {
            GradientStopItem::ColorStop { color: c, position } => {
                entries.push(Pending {
                    pos: position.map(|p| eval_stop_pos(p, axis_len, is_conic)),
                    color: to_dynamic_color(c, opacity),
                    hint_before: pending_hint.take(),
                });
            }
            GradientStopItem::Hint(h) => {
                pending_hint = Some(eval_stop_pos(h, axis_len, is_conic));
            }
        }
    }
    if entries.is_empty() {
        return None;
    }
    if entries.len() == 1 {
        let p = entries[0].pos.unwrap_or(0.0);
        return Some(vec![ResolvedEntry {
            pos: p,
            color: entries[0].color,
            hint_before: None,
        }]);
    }
    entries[0].pos.get_or_insert(0.0);
    if let Some(last) = entries.last_mut() {
        last.pos.get_or_insert(1.0);
    }
    // CSS Images 4：过渡提示与显式色标位置共同参与前向单调夹紧，
    // 例如 `red 20%, 80%, blue 50%` 中 `80%` 提示将后续 `50%` 抬升至 `80%`。
    let mut max_pos = entries[0].pos.unwrap_or(0.0);
    for e in &mut entries[1..] {
        if let Some(h) = e.hint_before {
            let clamped = h.max(max_pos);
            e.hint_before = Some(clamped);
            max_pos = clamped;
        }
        if let Some(p) = e.pos {
            let clamped = p.max(max_pos);
            e.pos = Some(clamped);
            max_pos = clamped;
        }
    }
    // 线性补齐中间未定位色标。
    let mut i = 0usize;
    while i < entries.len() {
        if entries[i].pos.is_some() {
            i += 1;
            continue;
        }
        let start_idx = i - 1;
        let mut end_idx = i;
        while end_idx < entries.len() && entries[end_idx].pos.is_none() {
            end_idx += 1;
        }
        let p0 = entries[start_idx].pos.unwrap_or(0.0);
        let p1 = entries[end_idx].pos.unwrap_or(1.0);
        let steps = (end_idx - start_idx) as f64;
        for (k, entry) in entries[(start_idx + 1)..end_idx].iter_mut().enumerate() {
            entry.pos = Some(p0 + (p1 - p0) * ((k + 1) as f64 / steps));
        }
        i = end_idx + 1;
    }
    Some(
        entries
            .into_iter()
            .map(|e| ResolvedEntry {
                pos: e.pos.unwrap_or(1.0),
                color: e.color,
                hint_before: e.hint_before,
            })
            .collect(),
    )
}

/// 将段内归一化坐标 `x ∈ [0, 1]` 经 CSS Images 4 过渡提示曲线映射到插值进度 `u ∈ [0, 1]`。
pub(super) fn eval_hint_progress(x: f64, h_norm: Option<f64>) -> f64 {
    let x = x.clamp(0.0, 1.0);
    if let Some(h) = h_norm {
        let h = h.clamp(0.0, 1.0);
        if h <= 0.0 {
            return 1.0;
        }
        if h >= 1.0 {
            return 0.0;
        }
        if (h - 0.5).abs() > 1e-3 {
            let exp = (0.5_f64).ln() / h.ln();
            return x.powf(exp).clamp(0.0, 1.0);
        }
    }
    x
}

/// 退化 `0%`/`100%` 颜色过渡提示的统一求值（遵循 CSS Color 4 对 `none` 缺失分量沿段内邻居结转规则）。
pub(super) fn degenerate_hint_color(
    c0: DynamicColor,
    c1: DynamicColor,
    h_norm: Option<f64>,
    cs: ColorSpaceTag,
    hue: HueDirection,
) -> Option<DynamicColor> {
    let h = h_norm?;
    if h <= 0.0 {
        Some(if c1.flags.missing() != Missing::EMPTY {
            c0.interpolate(c1, cs, hue).eval(1.0)
        } else {
            c1
        })
    } else if h >= 1.0 {
        Some(if c0.flags.missing() != Missing::EMPTY {
            c0.interpolate(c1, cs, hue).eval(0.0)
        } else {
            c0
        })
    } else {
        None
    }
}

/// 按 CSS Images 4 过渡提示曲线在单个作者色标段 `[p0, p1]` 内求值 `t` 处的无损色。
#[allow(clippy::too_many_arguments)]
pub(super) fn eval_segment_at(
    p0: f64,
    c0: DynamicColor,
    p1: f64,
    c1: DynamicColor,
    hint_abs: Option<f64>,
    t: f64,
    cs: ColorSpaceTag,
    hue: HueDirection,
) -> DynamicColor {
    let span = p1 - p0;
    if !span.is_finite() || span <= 0.0 {
        return c1;
    }
    let x = ((t - p0) / span).clamp(0.0, 1.0);
    let h_norm = hint_abs.map(|ha| ((ha - p0) / span).clamp(0.0, 1.0));
    if let Some(c) = degenerate_hint_color(c0, c1, h_norm, cs, hue) {
        return c;
    }
    let u = eval_hint_progress(x, h_norm);
    c0.interpolate(c1, cs, hue).eval(u as f32)
}

/// 解析首末外延纯色区颜色：端点带 `none` 缺失分量且紧邻非零跨度段时沿相邻段在 `cs` 内结转，
/// 单色标或零跨度端点硬切保留原色（缺失分量按规范退化为 `0`）。
pub(super) fn resolve_edge_pad_color(
    entries: &[ResolvedEntry],
    is_leading: bool,
    cs: ColorSpaceTag,
) -> DynamicColor {
    if is_leading {
        let first = entries[0];
        if entries.len() >= 2
            && first.color.flags.missing() != Missing::EMPTY
            && entries[1].pos > first.pos
        {
            return first
                .color
                .interpolate(entries[1].color, cs, HueDirection::Shorter)
                .eval(0.0);
        }
        first.color
    } else {
        let last_idx = entries.len() - 1;
        let last = entries[last_idx];
        if last_idx > 0
            && last.color.flags.missing() != Missing::EMPTY
            && last.pos > entries[last_idx - 1].pos
        {
            return entries[last_idx - 1]
                .color
                .interpolate(last.color, cs, HueDirection::Shorter)
                .eval(1.0);
        }
        last.color
    }
}

/// 在未展开的作者色标列中求值任意位置 `t` 处的无损插值色（`t < first` 取首色，`t > last` 取末色；
/// 命中重合色标簇时按 `prefer_right_on_tie` 取整簇最右或最左侧极限色，同时考虑紧邻退化 0%/100% 过渡提示）。
pub(super) fn eval_entries_at(
    entries: &[ResolvedEntry],
    t: f64,
    cs: ColorSpaceTag,
    hue: HueDirection,
    prefer_right_on_tie: bool,
) -> DynamicColor {
    let last = entries.len() - 1;
    let total_span = (entries[last].pos - entries[0].pos).abs();
    let pos_scale = entries[0].pos.abs().max(entries[last].pos.abs());
    let ulp_floor = (pos_scale.max(t.abs()) * 1e-13).max(1e-15);
    let tie_eps = if total_span > 0.0 {
        (total_span * 1e-7).min(1e-9).max(ulp_floor)
    } else {
        ulp_floor
    };
    if entries.len() == 1 || t < entries[0].pos - tie_eps {
        return resolve_edge_pad_color(entries, true, cs);
    }
    if t > entries[last].pos + tie_eps {
        return resolve_edge_pad_color(entries, false, cs);
    }
    let mut tie_first = None;
    let mut tie_last = None;
    for (idx, e) in entries.iter().enumerate() {
        if (e.pos - t).abs() <= tie_eps {
            tie_first.get_or_insert(idx);
            tie_last = Some(idx);
        }
    }
    if let (Some(first_idx), Some(last_idx)) = (tie_first, tie_last) {
        if prefer_right_on_tie {
            if last_idx + 1 < entries.len() {
                let next = entries[last_idx + 1];
                let span = next.pos - entries[last_idx].pos;
                if span > 0.0 {
                    let h_norm = next
                        .hint_before
                        .map(|ha| ((ha - entries[last_idx].pos) / span).clamp(0.0, 1.0));
                    if let Some(c) =
                        degenerate_hint_color(entries[last_idx].color, next.color, h_norm, cs, hue)
                    {
                        return c;
                    }
                    // 若存在 `none` 缺失分量，右极限须在右段内按 CSS Color 4 沿右邻结转。
                    if entries[last_idx].color.flags.missing() != Missing::EMPTY {
                        return entries[last_idx]
                            .color
                            .interpolate(next.color, cs, hue)
                            .eval(0.0);
                    }
                }
            }
            return if last_idx == last {
                resolve_edge_pad_color(entries, false, cs)
            } else {
                entries[last_idx].color
            };
        }
        if first_idx > 0 {
            let prev = entries[first_idx - 1];
            let span = entries[first_idx].pos - prev.pos;
            if span > 0.0 {
                let h_norm = entries[first_idx]
                    .hint_before
                    .map(|ha| ((ha - prev.pos) / span).clamp(0.0, 1.0));
                if let Some(c) =
                    degenerate_hint_color(prev.color, entries[first_idx].color, h_norm, cs, hue)
                {
                    return c;
                }
                if entries[first_idx].color.flags.missing() != Missing::EMPTY {
                    return prev
                        .color
                        .interpolate(entries[first_idx].color, cs, hue)
                        .eval(1.0);
                }
            }
        }
        return if first_idx == 0 {
            resolve_edge_pad_color(entries, true, cs)
        } else {
            entries[first_idx].color
        };
    }
    for win in entries.windows(2) {
        let e0 = win[0];
        let e1 = win[1];
        if t >= e0.pos && t <= e1.pos {
            if e1.pos - e0.pos <= tie_eps {
                return if prefer_right_on_tie {
                    e1.color
                } else {
                    e0.color
                };
            }
            return eval_segment_at(
                e0.pos,
                e0.color,
                e1.pos,
                e1.color,
                e1.hint_before,
                t,
                cs,
                hue,
            );
        }
    }
    resolve_edge_pad_color(entries, false, cs)
}

/// 在重复/非重复渐变语义下求值任意 `t_raw` 的无损极限色（周期边界按 `approaching_from_above` 取首末极限）。
pub(super) fn eval_wrapped_entries_at(
    entries: &[ResolvedEntry],
    repeating: bool,
    t_raw: f64,
    cs: ColorSpaceTag,
    hue: HueDirection,
    approaching_from_above: bool,
) -> DynamicColor {
    let first_t = entries[0].pos;
    let last_t = entries[entries.len() - 1].pos;
    let span = last_t - first_t;
    if repeating && span > 0.0 && span.is_finite() {
        let rem = (t_raw - first_t).rem_euclid(span);
        let pos_scale = t_raw.abs().max(first_t.abs()).max(last_t.abs());
        let eps = (pos_scale * 1e-13).max(span * 1e-12);
        if rem <= eps || (span - rem).abs() <= eps {
            if approaching_from_above {
                eval_entries_at(entries, first_t, cs, hue, true)
            } else {
                eval_entries_at(entries, last_t, cs, hue, false)
            }
        } else {
            eval_entries_at(entries, first_t + rem, cs, hue, approaching_from_above)
        }
    } else {
        eval_entries_at(entries, t_raw, cs, hue, approaching_from_above)
    }
}

/// 将作者色标列无损物化到区间 `[lo, hi]` 并归一化为 `[0.0, 1.0]` 的 `ColorStops`。
///
/// - 始终保留原始色空间 `cs` 与无损宽色域 `DynamicColor`（不做 sRGB 烘焙裁切）；
/// - 对极坐标色空间（`hsl`/`hwb`/`lch`/`oklch`）的非 `Shorter` 色相方向（`Longer`/`Increasing`/`Decreasing`），
///   按作者原段在 `cs` 内以 `<= 45°` 步长细分并统一降级为 `(cs, HueDirection::Shorter)`，确保外延填充、
///   裁剪与浮点舍入下既精确复现目标色相弧又无 360° 彩虹伪影；
/// - 对非中点过渡提示按精确反函数 `x(u) = u^(ln(h)/ln(0.5))` 均匀采样 `u`，保证极端提示（如 `1%`/`99%`）误差 `< 0.5%`。
pub(super) fn materialize_stops_for_range(
    entries: &[ResolvedEntry],
    lo: f64,
    hi: f64,
    cs: ColorSpaceTag,
    hue: HueDirection,
    preserve_left_outer: bool,
    preserve_right_outer: bool,
) -> (ColorStops, ColorSpaceTag, HueDirection) {
    let lower_polar = is_polar_color_space(cs) && !matches!(hue, HueDirection::Shorter);
    let out_hue = if lower_polar {
        HueDirection::Shorter
    } else {
        hue
    };
    let raw_span = hi - lo;
    if !raw_span.is_finite() || raw_span <= 0.0 {
        let c = eval_entries_at(entries, lo, cs, hue, true);
        return (
            ColorStops::from(
                [
                    ColorStop {
                        offset: 0.0,
                        color: c,
                    },
                    ColorStop {
                        offset: 1.0,
                        color: c,
                    },
                ]
                .as_slice(),
            ),
            cs,
            out_hue,
        );
    }
    let span_all = raw_span;
    let eps = (span_all * 1e-9).max(lo.abs().max(hi.abs()) * 1e-14);
    let eps_inner = eps * 1e-3;
    let mut out: Vec<ColorStop> = Vec::with_capacity(entries.len() * 4 + 4);
    let push_stop = |out: &mut Vec<ColorStop>, t: f64, c: DynamicColor| {
        let offset = ((t - lo) / span_all).clamp(0.0, 1.0) as f32;
        if out
            .last()
            .is_some_and(|prev| prev.offset == offset && prev.color == c)
        {
            return;
        }
        out.push(ColorStop { offset, color: c });
    };

    let first = entries[0];
    let last = entries[entries.len() - 1];
    let leading_pad = resolve_edge_pad_color(entries, true, cs);
    let trailing_pad = resolve_edge_pad_color(entries, false, cs);

    // 左外延纯色区（`first.pos > lo`），或 `lo` 处存在退化 `0%` 提示需保留左外延色时显式输出首色标。
    let need_left_pad_stop = preserve_left_outer
        && (first.pos - lo).abs() <= eps
        && entries.len() >= 2
        && (entries[1].pos - first.pos) > eps
        && entries[1].hint_before.is_some_and(|ha| {
            ((ha - first.pos) / (entries[1].pos - first.pos)).clamp(0.0, 1.0) <= 0.0
        });
    if first.pos > lo + eps {
        push_stop(&mut out, lo, leading_pad);
        push_stop(&mut out, first.pos.min(hi), leading_pad);
    } else if need_left_pad_stop {
        push_stop(&mut out, lo, leading_pad);
    }

    // 多段非中点提示全局采样预算：单提示保持 64 步，百段级对抗样式平滑降步防止单 LUT 爆炸。
    let hinted_segs = entries
        .windows(2)
        .filter(|w| {
            let s = w[1].pos - w[0].pos;
            w[1].pos >= lo - eps
                && w[0].pos <= hi + eps
                && s > eps
                && w[1].hint_before.is_some_and(|ha| {
                    let h = ((ha - w[0].pos) / s).clamp(0.0, 1.0);
                    h > 0.0 && h < 1.0 && (h - 0.5).abs() > 1e-3
                })
        })
        .count();
    let per_hint_steps = (1024 / hinted_segs.max(1)).clamp(4, 64) as u32;

    for (idx, win) in entries.windows(2).enumerate() {
        let e0 = win[0];
        let e1 = win[1];
        if e1.pos < lo - eps || e0.pos > hi + eps {
            continue;
        }
        let seg_span = e1.pos - e0.pos;
        if seg_span <= eps {
            let p = e0.pos;
            let emit_at = (p > lo + eps && p < hi - eps)
                || (preserve_left_outer && (p - lo).abs() <= eps)
                || (preserve_right_outer && (p - hi).abs() <= eps);
            if emit_at {
                if idx == 0 {
                    push_stop(&mut out, p, leading_pad);
                }
                if idx + 1 == entries.len() - 1 {
                    push_stop(&mut out, p, trailing_pad);
                }
            }
            continue;
        }
        let a = e0.pos.max(lo);
        let b = e1.pos.min(hi);
        if b <= a + eps_inner {
            continue;
        }
        let h_norm = e1
            .hint_before
            .map(|ha| ((ha - e0.pos) / seg_span).clamp(0.0, 1.0));
        if let Some(c) = degenerate_hint_color(e0.color, e1.color, h_norm, cs, hue) {
            push_stop(&mut out, a, c);
            push_stop(&mut out, b, c);
            continue;
        }

        let x_a = ((a - e0.pos) / seg_span).clamp(0.0, 1.0);
        let x_b = ((b - e0.pos) / seg_span).clamp(0.0, 1.0);
        let has_non_mid_hint = h_norm.is_some_and(|h| (h - 0.5).abs() > 1e-3);
        let has_missing_in_srgb = cs == ColorSpaceTag::Srgb
            && (e0.color.flags.missing() != Missing::EMPTY
                || e1.color.flags.missing() != Missing::EMPTY);

        // 常见快路径：非降级极坐标、无非中点提示、sRGB 无未结转 `none` 且未裁剪端点，直接保留原色标零额外节点。
        if !lower_polar
            && !has_non_mid_hint
            && !has_missing_in_srgb
            && x_a <= 1e-12
            && x_b >= 1.0 - 1e-12
        {
            push_stop(&mut out, e0.pos, e0.color);
            push_stop(&mut out, e1.pos, e1.color);
            continue;
        }

        let interp = e0.color.interpolate(e1.color, cs, hue);
        let mut xs: Vec<f64> = Vec::with_capacity(48);
        xs.push(x_a);
        if let Some(h) = h_norm.filter(|&h| (h - 0.5).abs() > 1e-3) {
            // 沿输出插值进度 `u = k / steps` 反求 `x = u^(ln(h) / ln(0.5))`（中点精确命中 `x = h`）；
            // <= 16 段陡峭提示按 64 步+尾分位加密（全区间误差 <= 1.7/255），超量提示在 1024 总步预算内平滑退化至 >= 4 步。
            let extreme = !(0.35..=0.65).contains(&h);
            let steps: u32 = if extreme {
                per_hint_steps
            } else {
                per_hint_steps.min(24)
            };
            let inv_exp = h.ln() / (0.5_f64).ln();
            for k in 1..steps {
                let u = f64::from(k) / f64::from(steps);
                let x = u.powf(inv_exp);
                if x > x_a + 1e-12 && x < x_b - 1e-12 {
                    xs.push(x);
                }
            }
            if per_hint_steps >= 16 {
                const EXTREME_TAIL_US: [f64; 8] = [
                    1.0 / 256.0,
                    1.0 / 128.0,
                    3.0 / 256.0,
                    1.0 / 64.0,
                    63.0 / 64.0,
                    253.0 / 256.0,
                    127.0 / 128.0,
                    255.0 / 256.0,
                ];
                const EXTREME_COARSE_XS: [f64; 9] =
                    [0.005, 0.02, 0.1, 0.25, 0.5, 0.75, 0.9, 0.98, 0.995];
                let (tail_us, coarse_xs): (&[f64], &[f64]) = if extreme {
                    (&EXTREME_TAIL_US, &EXTREME_COARSE_XS)
                } else {
                    (&[1.0 / 64.0, 63.0 / 64.0], &[0.25, 0.5, 0.75])
                };
                xs.extend(
                    tail_us
                        .iter()
                        .map(|&u| u.powf(inv_exp))
                        .chain(coarse_xs.iter().copied())
                        .filter(|&x| x > x_a + 1e-12 && x < x_b - 1e-12),
                );
            }
        } else if lower_polar {
            // 8 步细分保证每步 `|Δh| <= 360° / 8 = 45° < 180°`，在 `HueDirection::Shorter` 下精确保弧。
            let steps = (((x_b - x_a) * 8.0).ceil() as usize).max(1);
            for k in 1..steps {
                let x = x_a + (x_b - x_a) * (k as f64 / steps as f64);
                if x > x_a + 1e-12 && x < x_b - 1e-12 {
                    xs.push(x);
                }
            }
        }
        xs.push(x_b);
        crate::sort_util::sort_f64s(&mut xs);

        let mut prev_x = -1.0_f64;
        for x in xs {
            if (x - prev_x).abs() <= 1e-12 {
                continue;
            }
            prev_x = x;
            let u = eval_hint_progress(x, h_norm);
            let c = interp.eval(u as f32);
            push_stop(&mut out, e0.pos + seg_span * x, c);
        }
    }

    // 右外延纯色区（`last.pos < hi`），或 `hi` 处存在退化 `100%` 提示需保留右外延色时显式输出末色标。
    let need_right_pad_stop = preserve_right_outer
        && (last.pos - hi).abs() <= eps
        && entries.len() >= 2
        && (last.pos - entries[entries.len() - 2].pos) > eps
        && last.hint_before.is_some_and(|ha| {
            let prev_pos = entries[entries.len() - 2].pos;
            ((ha - prev_pos) / (last.pos - prev_pos)).clamp(0.0, 1.0) >= 1.0
        });
    if last.pos < hi - eps {
        push_stop(&mut out, last.pos.max(lo), trailing_pad);
        push_stop(&mut out, hi, trailing_pad);
    } else if need_right_pad_stop {
        push_stop(&mut out, hi, trailing_pad);
    }

    if out.is_empty() {
        push_stop(&mut out, lo, eval_entries_at(entries, lo, cs, hue, true));
        push_stop(&mut out, hi, eval_entries_at(entries, hi, cs, hue, false));
    } else if out.len() == 1 {
        out.push(ColorStop {
            offset: 1.0,
            color: out[0].color,
        });
    }
    (ColorStops::from(out.as_slice()), cs, out_hue)
}

/// 亚像素 1D 投影的精确节点数与输出色标数硬上限。
pub(super) const MAX_NONLINEAR_PROJ_KNOTS: usize = 2048;
pub(super) const MAX_NONLINEAR_PROJ_STOPS: usize = 4096;

#[inline]
fn push_dedup_stop(stops: &mut Vec<ColorStop>, u: f64, c: DynamicColor) {
    let offset = u.clamp(0.0, 1.0) as f32;
    if !stops
        .last()
        .is_some_and(|prev| prev.offset == offset && prev.color == c)
    {
        stops.push(ColorStop { offset, color: c });
    }
}

#[inline]
fn period_window_shift(is_rep: bool, first_t: f64, span_all: f64, t_mid: f64) -> (f64, f64) {
    if !is_rep {
        return (0.0, f64::INFINITY);
    }
    let k = ((t_mid - first_t) / span_all).floor();
    let shift = if k.is_finite() && k.abs() < 1e15 {
        k * span_all
    } else {
        0.0
    };
    (shift, (span_all * 1e-9).max(t_mid.abs() * 1e-12).max(1e-14))
}

/// 解析区间端点的真实参数极限：若 `t_raw` 相对区间内侧 `t_in` 跨圆锥 `0°/360°` 接缝跳变，则返回 `t_in` 同侧极限。
pub(super) fn resolve_interval_limit(t_raw: f64, t_in: f64, wraps_unit_circle: bool) -> f64 {
    if !wraps_unit_circle || (t_raw - t_in).abs() <= 0.25 {
        return t_raw;
    }
    if t_in > 0.5 && t_raw < 0.5 {
        1.0
    } else if t_in < 0.5 && t_raw > 0.5 {
        0.0
    } else {
        t_raw
    }
}

/// 在已按所有不连续点切分完毕的平滑区间 `(u_a, u_b)` 上发出无损 `ColorStop` 序列：
/// - 始终使用 `cs + HueDirection::Shorter`（兼容 `t(u)` 递减、极坐标 `longer/increasing/decreasing`
///   与宽色域 `DynamicColor`，无 sRGB 烘焙裁切）；
/// - 重复渐变按区间中点 `t_mid` 固定单一整数周期号 `k` 直接平移展开，避免 `rem_euclid` 临近周期边界误回绕；
/// - 使用优先级最大误差优先 + 40 轮 `s`-二分细分（绝不左子树深度优先饥饿右半区间），保证非 `Shorter`
///   极坐标每一子段严格 `< 180°`；若因跨段或数值退化无法保弧，返回 `false` 供调用方安全回退。
#[allow(clippy::too_many_arguments)]
fn emit_smooth_interval(
    stops: &mut Vec<ColorStop>,
    entries: &[ResolvedEntry],
    repeating: bool,
    cs: ColorSpaceTag,
    hue: HueDirection,
    u_a: f64,
    u_b: f64,
    t_a: f64,
    t_b: f64,
    t_a_in: f64,
    t_b_in: f64,
    t_mid: f64,
    prefer_right_a: bool,
    prefer_right_b: bool,
    extra_budget: &mut usize,
    eval_t_at_u: &dyn Fn(f64) -> f64,
) -> bool {
    let first_t = entries[0].pos;
    let last_t = entries[entries.len() - 1].pos;
    let span_all = last_t - first_t;
    let is_rep = repeating && span_all > 0.0 && span_all.is_finite();
    let polar_non_shorter = is_polar_color_space(cs) && !matches!(hue, HueDirection::Shorter);
    let polar_shorter = is_polar_color_space(cs) && matches!(hue, HueDirection::Shorter);

    // 区间已按周期断点切分：由严格内点 `t_mid` 确定唯一周期索引 `period_k`，消除独立 `rem_euclid` 误跨缝。
    let (shift, period_tol) = period_window_shift(is_rep, first_t, span_all, t_mid);
    let in_period = |t_val: f64| -> bool {
        if !is_rep {
            return true;
        }
        let loc = t_val - shift;
        loc >= first_t - period_tol && loc <= last_t + period_tol
    };
    let map_t = |t_val: f64| -> f64 {
        if is_rep {
            (t_val - shift).clamp(first_t, last_t)
        } else {
            t_val
        }
    };

    let mut a_in_period = in_period(t_a);
    let mut b_in_period = in_period(t_b);
    let (mut c_a, mut c_b) = if a_in_period && b_in_period {
        (
            eval_entries_at(entries, map_t(t_a), cs, hue, prefer_right_a),
            eval_entries_at(entries, map_t(t_b), cs, hue, prefer_right_b),
        )
    } else {
        (
            eval_wrapped_entries_at(entries, repeating, t_a, cs, hue, prefer_right_a),
            eval_wrapped_entries_at(entries, repeating, t_b, cs, hue, prefer_right_b),
        )
    };

    let t_mid_w = map_t(t_mid);
    let pos_scale = first_t.abs().max(last_t.abs()).max(t_mid_w.abs());
    let ulp_eps = (pos_scale * 1e-13).max(1e-15);
    let active_seg = entries.windows(2).find(|w| {
        let s = w[1].pos - w[0].pos;
        let mid_eps = (s * 1e-6).min(1e-9).max(ulp_eps);
        s > 0.0 && t_mid_w >= w[0].pos - mid_eps && t_mid_w <= w[1].pos + mid_eps
    });

    let Some(seg) = active_seg else {
        push_dedup_stop(stops, u_a, c_a);
        push_dedup_stop(stops, u_b, c_b);
        if !polar_non_shorter {
            return true;
        }
        // 非重复纯外延区（整段均在首色标左侧或末色标右侧）颜色恒定，安全保弧；跨入作者段则触发回退。
        let pad_eps = ulp_eps * 10.0;
        let tw_a = map_t(t_a);
        let tw_b = map_t(t_b);
        return a_in_period
            && b_in_period
            && ((tw_a <= first_t + pad_eps && tw_b <= first_t + pad_eps)
                || (tw_a >= last_t - pad_eps && tw_b >= last_t - pad_eps));
    };
    let e0 = seg[0];
    let e1 = seg[1];
    let seg_span = e1.pos - e0.pos;
    let seg_eps = (seg_span * 1e-5).min(1e-7).max(ulp_eps * 10.0);
    let mut tw_a = map_t(t_a);
    let mut tw_b = map_t(t_b);
    let tw_a_in = map_t(t_a_in);
    let tw_b_in = map_t(t_b_in);
    // 若端点因 `< 1e-7` 节点去重微幅落在相邻段或相邻周期、但区间内点已落入本段，则贴合到本段边界并刷新端点极限色。
    if (!a_in_period || tw_a < e0.pos - seg_eps || tw_a > e1.pos + seg_eps)
        && in_period(t_a_in)
        && tw_a_in >= e0.pos - seg_eps
        && tw_a_in <= e1.pos + seg_eps
    {
        tw_a = if a_in_period {
            tw_a.clamp(e0.pos, e1.pos)
        } else if (tw_a_in - e0.pos).abs() <= (e1.pos - tw_a_in).abs() {
            e0.pos
        } else {
            e1.pos
        };
        a_in_period = true;
        c_a = eval_entries_at(entries, tw_a, cs, hue, prefer_right_a);
    }
    if (!b_in_period || tw_b < e0.pos - seg_eps || tw_b > e1.pos + seg_eps)
        && in_period(t_b_in)
        && tw_b_in >= e0.pos - seg_eps
        && tw_b_in <= e1.pos + seg_eps
    {
        tw_b = if b_in_period {
            tw_b.clamp(e0.pos, e1.pos)
        } else if (tw_b_in - e0.pos).abs() <= (e1.pos - tw_b_in).abs() {
            e0.pos
        } else {
            e1.pos
        };
        b_in_period = true;
        c_b = eval_entries_at(entries, tw_b, cs, hue, prefer_right_b);
    }
    let same_seg = a_in_period
        && b_in_period
        && (tw_b - tw_a).abs() <= seg_span + seg_eps * 10.0
        && tw_a >= e0.pos - seg_eps
        && tw_a <= e1.pos + seg_eps
        && tw_b >= e0.pos - seg_eps
        && tw_b <= e1.pos + seg_eps;
    if !same_seg {
        push_dedup_stop(stops, u_a, c_a);
        push_dedup_stop(stops, u_b, c_b);
        return !polar_non_shorter;
    }

    let h_norm = e1
        .hint_before
        .map(|ha| ((ha - e0.pos) / seg_span).clamp(0.0, 1.0));
    let is_degenerate_hint = h_norm.is_some_and(|h| h <= 0.0 || h >= 1.0);
    if is_degenerate_hint {
        push_dedup_stop(stops, u_a, c_a);
        push_dedup_stop(stops, u_b, c_b);
        return true;
    }

    let seg_u_tw = |tw: f64| -> f64 {
        let x = ((tw - e0.pos) / seg_span).clamp(0.0, 1.0);
        eval_hint_progress(x, h_norm)
    };
    let s_a = seg_u_tw(tw_a);
    let s_b = seg_u_tw(tw_b);
    let s_mid = seg_u_tw(t_mid_w);
    let polar_step_limit = if polar_non_shorter {
        1.0 / 8.0
    } else if polar_shorter {
        0.5
    } else {
        f64::INFINITY
    };
    let need_any_subdiv =
        (s_b - s_a).abs() > polar_step_limit || (s_mid - 0.5 * (s_a + s_b)).abs() > 0.015;
    if !need_any_subdiv || *extra_budget == 0 {
        push_dedup_stop(stops, u_a, c_a);
        push_dedup_stop(stops, u_b, c_b);
        return !(polar_non_shorter && (s_b - s_a).abs() >= 0.49);
    }

    #[derive(Clone, Copy)]
    struct SubSeg {
        u0: f64,
        u1: f64,
        s0: f64,
        s1: f64,
        um: f64,
        sm: f64,
        depth: u8,
    }

    let find_u_for_s = |u0: f64, u1: f64, s0: f64, s1: f64, s_target: f64| -> f64 {
        let mut lo = u0;
        let mut hi = u1;
        let inc = s1 >= s0;
        for _ in 0..40 {
            let mid = 0.5 * (lo + hi);
            let sm = seg_u_tw(map_t(eval_t_at_u(mid)));
            if (inc && sm < s_target) || (!inc && sm > s_target) {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let u_split = 0.5 * (lo + hi);
        if u_split > u0 + 1e-12 && u_split < u1 - 1e-12 {
            u_split
        } else {
            0.5 * (u0 + u1)
        }
    };

    let make_seg = |u0: f64, u1: f64, s0: f64, s1: f64, depth: u8| -> SubSeg {
        let um = 0.5 * (u0 + u1);
        let sm = seg_u_tw(map_t(eval_t_at_u(um)));
        SubSeg {
            u0,
            u1,
            s0,
            s1,
            um,
            sm,
            depth,
        }
    };

    let mut segs: Vec<SubSeg> = Vec::with_capacity((*extra_budget).min(16) + 1);
    segs.push(SubSeg {
        u0: u_a,
        u1: u_b,
        s0: s_a,
        s1: s_b,
        um: 0.5 * (u_a + u_b),
        sm: s_mid,
        depth: 0,
    });

    while *extra_budget > 0 {
        // Tier 1（保弧关键层，不受 `depth` 上限约束）：确保非 `Shorter` 极坐标无任何子段 `>= 180°`。
        let mut chosen: Option<(usize, bool)> = None;
        if polar_non_shorter {
            let mut best_ds = 0.45_f64;
            for (idx, seg) in segs.iter().enumerate() {
                let ds = (seg.s1 - seg.s0).abs();
                if ds >= best_ds && (seg.u1 - seg.u0) > 1e-9 {
                    best_ds = ds;
                    chosen = Some((idx, true));
                }
            }
        }
        // Tier 2（保真质量层）：优先细化大色相步长，其次细化最大中点曲率误差。
        if chosen.is_none() {
            let mut best_score = 0.0_f64;
            for (idx, seg) in segs.iter().enumerate() {
                if seg.depth >= 6 || (seg.u1 - seg.u0) <= 1e-9 {
                    continue;
                }
                let ds = (seg.s1 - seg.s0).abs();
                let curve = (seg.sm - 0.5 * (seg.s0 + seg.s1)).abs();
                let (score, use_s_bisect) = if ds > polar_step_limit {
                    (1.0 + ds, curve >= 0.05)
                } else if curve > 0.015 {
                    (curve, false)
                } else {
                    (0.0, false)
                };
                if score > best_score {
                    best_score = score;
                    chosen = Some((idx, use_s_bisect));
                }
            }
        }
        let Some((idx, use_s_bisect)) = chosen else {
            break;
        };
        let seg = segs[idx];
        let (u_split, s_split) = if use_s_bisect {
            let us = find_u_for_s(seg.u0, seg.u1, seg.s0, seg.s1, 0.5 * (seg.s0 + seg.s1));
            (us, seg_u_tw(map_t(eval_t_at_u(us))))
        } else {
            (seg.um, seg.sm)
        };
        let next_depth = seg.depth.saturating_add(1);
        let left = make_seg(seg.u0, u_split, seg.s0, s_split, next_depth);
        let right = make_seg(u_split, seg.u1, s_split, seg.s1, next_depth);
        segs[idx] = left;
        segs.push(right);
        *extra_budget -= 1;
    }

    crate::sort_util::sort_by_u64_key(&mut segs, |s| crate::sort_util::f64_total_key(s.u0));
    let interp = e0.color.interpolate(e1.color, cs, hue);
    let mut hue_safe = true;
    let last_idx = segs.len().saturating_sub(1);
    for (idx, seg) in segs.iter().enumerate() {
        if polar_non_shorter && (seg.s1 - seg.s0).abs() >= 0.49 {
            hue_safe = false;
        }
        let c0 = if idx == 0 {
            c_a
        } else {
            interp.eval(seg.s0 as f32)
        };
        let c1 = if idx == last_idx {
            c_b
        } else {
            interp.eval(seg.s1 as f32)
        };
        push_dedup_stop(stops, seg.u0, c0);
        push_dedup_stop(stops, seg.u1, c1);
    }
    hue_safe
}

/// 极端作者色标表超预算或非重复极坐标无法保弧时的有界重采样回退：
/// 对非 `Shorter` 极坐标在直角宽色域 `Oklab` 中采样，彻底消除 `HueDirection::Shorter` 下 `>= 180°` 反向色相弧，
/// 同时完整保留宽色域与局部 sub-Nyquist 折叠区均色。
#[allow(clippy::too_many_arguments)]
fn resample_nonlinear_1d_bounded(
    entries: &[ResolvedEntry],
    repeating: bool,
    cs: ColorSpaceTag,
    hue: HueDirection,
    wraps_unit_circle: bool,
    collapsed_zones: &[(f64, f64, DynamicColor)],
    seed_knots: &[f64],
    eval_t_at_u: &dyn Fn(f64) -> f64,
) -> (Vec<ColorStop>, ColorSpaceTag) {
    const RESAMPLE_STEPS: usize = 512;
    let polar_non_shorter = is_polar_color_space(cs) && !matches!(hue, HueDirection::Shorter);
    let out_cs = if polar_non_shorter {
        ColorSpaceTag::Oklab
    } else {
        cs
    };
    let to_out = |c: DynamicColor| {
        if polar_non_shorter {
            c.convert(ColorSpaceTag::Oklab)
        } else {
            c
        }
    };

    let extra_cap = if seed_knots.len() <= 256 {
        seed_knots.len()
    } else {
        0
    };
    let mut grid = Vec::with_capacity(RESAMPLE_STEPS + 1 + collapsed_zones.len() * 2 + extra_cap);
    grid.push(0.0_f64);
    for &(z0, z1, _) in collapsed_zones {
        if z0 > 1e-7 && z0 < 1.0 - 1e-7 {
            grid.push(z0);
        }
        if z1 > 1e-7 && z1 < 1.0 - 1e-7 {
            grid.push(z1);
        }
    }
    if extra_cap > 0 {
        for &u in seed_knots {
            if u.is_finite()
                && u > 1e-7
                && u < 1.0 - 1e-7
                && !collapsed_zones
                    .iter()
                    .any(|&(z0, z1, _)| u > z0 + 1e-7 && u < z1 - 1e-7)
            {
                grid.push(u);
            }
        }
    }
    for k in 1..RESAMPLE_STEPS {
        let u = (k as f64) / (RESAMPLE_STEPS as f64);
        let inside_zone = collapsed_zones
            .iter()
            .any(|&(z0, z1, _)| u > z0 + 1e-7 && u < z1 - 1e-7);
        if !inside_zone {
            grid.push(u);
        }
    }
    grid.push(1.0_f64);
    crate::sort_util::sort_f64s(&mut grid);
    let mut knots: Vec<f64> = Vec::with_capacity(grid.len());
    for u in grid {
        if knots.last().is_none_or(|&prev| (u - prev).abs() > 1e-7) {
            knots.push(u);
        }
    }
    if knots.last().copied().unwrap_or(0.0) < 1.0 {
        knots.push(1.0);
    }
    // 圆锥接缝（`0°/360°`）二分精确切分，避免单格跨缝导致 `average_1d_interval` 反向积满 359° 补弧。
    if wraps_unit_circle {
        let mut seam_knots: Vec<f64> = Vec::new();
        for win in knots.windows(2) {
            let (u_a, u_b) = (win[0], win[1]);
            let u_mid = 0.5 * (u_a + u_b);
            if collapsed_zones
                .iter()
                .any(|&(z0, z1, _)| u_mid >= z0 && u_mid <= z1)
            {
                continue;
            }
            let t_a = eval_t_at_u(u_a);
            let t_b = eval_t_at_u(u_b);
            if (t_b - t_a).abs() > 0.5 {
                let mut lo = u_a;
                let mut hi = u_b;
                let mut t_lo = t_a;
                for _ in 0..40 {
                    let mid = 0.5 * (lo + hi);
                    let t_m = eval_t_at_u(mid);
                    if (t_m - t_lo).abs() > 0.5 {
                        hi = mid;
                    } else {
                        lo = mid;
                        t_lo = t_m;
                    }
                }
                let u_seam = 0.5 * (lo + hi);
                if u_seam > u_a + 1e-12 && u_seam < u_b - 1e-12 {
                    seam_knots.push(u_seam);
                }
            }
        }
        if !seam_knots.is_empty() {
            knots.extend(seam_knots);
            crate::sort_util::sort_f64s(&mut knots);
            knots.dedup_by(|a, b| (*a - *b).abs() <= 1e-12);
        }
    }

    let first_t = entries[0].pos;
    let last_t = entries[entries.len() - 1].pos;
    let span_all = last_t - first_t;
    let is_rep = repeating && span_all > 0.0 && span_all.is_finite();
    let mut stops = Vec::with_capacity((knots.len() * 4).min(MAX_NONLINEAR_PROJ_STOPS));

    let total_bins = knots.len().saturating_sub(1);
    for (idx, win) in knots.windows(2).enumerate() {
        let (u_a, u_b) = (win[0], win[1]);
        let du = u_b - u_a;
        if du <= 1e-12 {
            continue;
        }
        let u_mid = 0.5 * (u_a + u_b);
        if let Some(&(_, _, zc)) = collapsed_zones
            .iter()
            .find(|&&(z0, z1, _)| u_mid >= z0 && u_mid <= z1)
        {
            let c = to_out(zc);
            push_dedup_stop(&mut stops, u_a, c);
            push_dedup_stop(&mut stops, u_b, c);
            continue;
        }

        let eps_in = (du * 1e-3).min(1e-7);
        let t_a_in = eval_t_at_u(u_a + eps_in);
        let t_b_in = eval_t_at_u(u_b - eps_in);
        let t_a = resolve_interval_limit(eval_t_at_u(u_a), t_a_in, wraps_unit_circle);
        let t_b = resolve_interval_limit(eval_t_at_u(u_b), t_b_in, wraps_unit_circle);
        let t_mid = eval_t_at_u(u_mid);
        let inc = t_b_in >= t_a_in;
        let c_a = to_out(eval_wrapped_entries_at(
            entries, repeating, t_a, cs, hue, inc,
        ));
        let c_b = to_out(eval_wrapped_entries_at(
            entries, repeating, t_b, cs, hue, !inc,
        ));

        if !polar_non_shorter {
            push_dedup_stop(&mut stops, u_a, c_a);
            push_dedup_stop(&mut stops, u_b, c_b);
            continue;
        }

        // 为尾部保留每区间至少 2 色标，其余配额用于在 `Oklab` 中细分同段大色相弧或跨段均值过渡。
        let remaining_bins = total_bins - idx;
        let reserve = (remaining_bins - 1) * 2 + 2;
        let budget = MAX_NONLINEAR_PROJ_STOPS.saturating_sub(stops.len() + reserve);

        let (shift, period_tol) = period_window_shift(is_rep, first_t, span_all, t_mid);
        let in_period = |tv: f64| {
            !is_rep || (tv - shift >= first_t - period_tol && tv - shift <= last_t + period_tol)
        };
        let map_t = |tv: f64| {
            if is_rep {
                (tv - shift).clamp(first_t, last_t)
            } else {
                tv
            }
        };
        let (tw_a, tw_b, tw_m) = (map_t(t_a), map_t(t_b), map_t(t_mid));
        let ulp_eps = (first_t.abs().max(last_t.abs()).max(tw_m.abs()) * 1e-13).max(1e-15);
        let same_seg = in_period(t_a)
            && in_period(t_b)
            && entries.windows(2).any(|w| {
                let s = w[1].pos - w[0].pos;
                let eps = (s * 1e-5).min(1e-7).max(ulp_eps * 10.0);
                s > 0.0
                    && tw_a >= w[0].pos - eps
                    && tw_a <= w[1].pos + eps
                    && tw_b >= w[0].pos - eps
                    && tw_b <= w[1].pos + eps
                    && tw_m >= w[0].pos - eps
                    && tw_m <= w[1].pos + eps
            });

        push_dedup_stop(&mut stops, u_a, c_a);
        if same_seg && budget >= 1 {
            let sub_steps = (budget.min(6) + 1).max(2);
            for s_idx in 1..sub_steps {
                let u_s = u_a + du * (s_idx as f64 / sub_steps as f64);
                let c_s = to_out(eval_wrapped_entries_at(
                    entries,
                    repeating,
                    eval_t_at_u(u_s),
                    cs,
                    hue,
                    true,
                ));
                push_dedup_stop(&mut stops, u_s, c_s);
            }
        } else if !same_seg && budget >= 1 {
            let avg_srgb = super::gradient_avg::average_1d_interval(
                entries,
                repeating,
                t_a.min(t_b),
                t_a.max(t_b),
                cs,
                hue,
            );
            push_dedup_stop(
                &mut stops,
                u_mid,
                to_out(DynamicColor::from_alpha_color(avg_srgb)),
            );
        }
        push_dedup_stop(&mut stops, u_b, c_b);
    }

    if stops.is_empty() {
        let c = to_out(eval_wrapped_entries_at(
            entries,
            repeating,
            eval_t_at_u(0.5),
            cs,
            hue,
            true,
        ));
        stops.push(ColorStop {
            offset: 0.0,
            color: c,
        });
        stops.push(ColorStop {
            offset: 1.0,
            color: c,
        });
    }
    (stops, out_cs)
}

/// 径向/圆锥单轴亚像素 1D 投影的无损色标构建：返回 `Some((stops, out_cs))`（保证严格覆盖 `[0.0, 1.0]` 且
/// `stops.len() <= MAX_NONLINEAR_PROJ_STOPS`），或在高频重复塌缩 / 保弧预算不足时返回 `None` 交由调用方回退均色。
#[allow(clippy::too_many_arguments)]
pub(super) fn project_nonlinear_stops_1d(
    entries: &[ResolvedEntry],
    repeating: bool,
    cs: ColorSpaceTag,
    hue: HueDirection,
    extra_knots: &[f64],
    exact_overflow: bool,
    wraps_unit_circle: bool,
    periods_on_major: f64,
    collapsed_zones: &[(f64, f64, DynamicColor)],
    eval_t_at_u: &dyn Fn(f64) -> f64,
) -> Option<(Vec<ColorStop>, ColorSpaceTag)> {
    let polar_non_shorter = is_polar_color_space(cs) && !matches!(hue, HueDirection::Shorter);
    // 非 `Shorter` 极坐标每区间硬预留 5 色标（2 端点 + 3 次 `s`-二分细分），归纳保证步长 `<= 90° < 180°`。
    let max_knots = if polar_non_shorter {
        MAX_NONLINEAR_PROJ_STOPS / 5
    } else {
        MAX_NONLINEAR_PROJ_STOPS / 2
    };
    let in_collapsed_interior = |u: f64| {
        collapsed_zones
            .iter()
            .any(|&(z0, z1, _)| u > z0 + 1e-7 && u < z1 - 1e-7)
    };
    let mut exact: Vec<f64> = extra_knots
        .iter()
        .copied()
        .filter(|&u| u.is_finite() && u > 1e-7 && u < 1.0 - 1e-7 && !in_collapsed_interior(u))
        .collect();
    for &(z0, z1, _) in collapsed_zones {
        if z0.is_finite() && z0 > 1e-7 && z0 < 1.0 - 1e-7 {
            exact.push(z0);
        }
        if z1.is_finite() && z1 > 1e-7 && z1 < 1.0 - 1e-7 {
            exact.push(z1);
        }
    }
    crate::sort_util::sort_f64s(&mut exact);
    let mut exact_dedup: Vec<f64> = Vec::with_capacity(exact.len().min(max_knots));
    for u in exact {
        if exact_dedup
            .last()
            .is_none_or(|&prev| (u - prev).abs() > 1e-7)
        {
            exact_dedup.push(u);
        }
    }

    // 极端作者色标表超硬上限时绝不中途截断 `[0, 1]`：多周期重复退回均色，其余走直角 `Oklab`/原空间有界重采样。
    if exact_overflow || exact_dedup.len() + 2 > max_knots {
        if repeating && periods_on_major > 1.0 {
            return None;
        }
        return Some(resample_nonlinear_1d_bounded(
            entries,
            repeating,
            cs,
            hue,
            wraps_unit_circle,
            collapsed_zones,
            &[],
            eval_t_at_u,
        ));
    }

    let mut exact_all = Vec::with_capacity(exact_dedup.len() + 2);
    exact_all.push(0.0);
    exact_all.extend_from_slice(&exact_dedup);
    exact_all.push(1.0);

    let base_steps = if repeating {
        ((periods_on_major.ceil() as usize).saturating_mul(8)).clamp(32, 256)
    } else {
        32
    };
    let mut knots = exact_all.clone();
    if knots.len() < max_knots {
        for k in 1..base_steps {
            if knots.len() >= max_knots {
                break;
            }
            let u = (k as f64) / (base_steps as f64);
            if in_collapsed_interior(u) {
                continue;
            }
            let pos = exact_all.partition_point(|&e| e < u);
            let near_prev = pos > 0 && (u - exact_all[pos - 1]).abs() <= 1e-5;
            let near_next = pos < exact_all.len() && (exact_all[pos] - u).abs() <= 1e-5;
            if !near_prev && !near_next {
                knots.push(u);
            }
        }
    }
    crate::sort_util::sort_f64s(&mut knots);
    let total_intervals = knots.len().saturating_sub(1);
    let min_per_interval = if polar_non_shorter { 5 } else { 2 };
    let base_extra = if polar_non_shorter { 3 } else { 0 };
    let mut stops: Vec<ColorStop> =
        Vec::with_capacity((total_intervals * min_per_interval).min(MAX_NONLINEAR_PROJ_STOPS));
    for (idx, win) in knots.windows(2).enumerate() {
        let u_a = win[0];
        let u_b = win[1];
        let du = u_b - u_a;
        if du <= 1e-9 {
            continue;
        }
        let u_mid = 0.5 * (u_a + u_b);
        if let Some(&(_, _, zc)) = collapsed_zones
            .iter()
            .find(|&&(z0, z1, _)| u_mid >= z0 && u_mid <= z1)
        {
            push_dedup_stop(&mut stops, u_a, zc);
            push_dedup_stop(&mut stops, u_b, zc);
            continue;
        }

        let eps_in = (du * 1e-3).min(1e-7);
        let t_a_in = eval_t_at_u(u_a + eps_in);
        let t_mid = eval_t_at_u(u_mid);
        let t_b_in = eval_t_at_u(u_b - eps_in);
        let t_a = resolve_interval_limit(eval_t_at_u(u_a), t_a_in, wraps_unit_circle);
        let t_b = resolve_interval_limit(eval_t_at_u(u_b), t_b_in, wraps_unit_circle);

        let dt = t_b_in - t_a_in;
        if dt.abs() <= 1e-15 * t_mid.abs().max(1.0) {
            let c = eval_wrapped_entries_at(entries, repeating, t_mid, cs, hue, true);
            push_dedup_stop(&mut stops, u_a, c);
            push_dedup_stop(&mut stops, u_b, c);
            continue;
        }

        let remaining_intervals = total_intervals - idx;
        let reserved_for_tail = (remaining_intervals - 1) * min_per_interval;
        let surplus = MAX_NONLINEAR_PROJ_STOPS
            .saturating_sub(stops.len() + reserved_for_tail + min_per_interval);
        let fair_extra = surplus / remaining_intervals.max(1);
        let mut extra_budget = base_extra
            + if fair_extra >= 5 {
                surplus.min(12)
            } else {
                fair_extra
            };

        let increasing = dt > 0.0;
        let hue_safe = emit_smooth_interval(
            &mut stops,
            entries,
            repeating,
            cs,
            hue,
            u_a,
            u_b,
            t_a,
            t_b,
            t_a_in,
            t_b_in,
            t_mid,
            increasing,
            !increasing,
            &mut extra_budget,
            eval_t_at_u,
        );
        if !hue_safe {
            if repeating && periods_on_major > 32.0 {
                return None;
            }
            return Some(resample_nonlinear_1d_bounded(
                entries,
                repeating,
                cs,
                hue,
                wraps_unit_circle,
                collapsed_zones,
                &exact_dedup,
                eval_t_at_u,
            ));
        }
    }

    if stops.is_empty() {
        return None;
    }
    debug_assert!(
        stops.len() <= MAX_NONLINEAR_PROJ_STOPS
            && (stops.len() == 1
                || (stops[0].offset == 0.0 && stops.last().is_some_and(|s| s.offset == 1.0))),
        "1D projected stops must span [0.0, 1.0] within budget"
    );
    Some((stops, cs))
}

#[cfg(test)]
use super::gradient_avg::{average_1d_interval, average_linear_tile_2d};

#[cfg(test)]
#[path = "tests/gradient_stops_tests.rs"]
mod tests;
