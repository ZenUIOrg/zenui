//! CSS 渐变色标解析、宽色域无损插值物化与几何感知均色积分。
//!
//! 职责：
//! - 按 CSS Images 4 规则解析作者色标与过渡提示（[`ResolvedEntry`]），保留原始段结构；
//! - 将任意色空间/色相方向（含极坐标 `hsl`/`hwb`/`lch`/`oklch` 的 `longer`/`increasing`/`decreasing`
//!   以及极端过渡提示）无损物化为 `vello_gpu` `ColorStops`：极坐标非 `shorter` 方向按 `<= 45°`
//!   步长在原色空间 `cs` 细分并降级为 `(cs, HueDirection::Shorter)`，彻底消除 sRGB 烘焙色域裁切、
//!   反向弧反转与外延 360° 彩虹伪影；
//! - 提供一维任意可见区间积分 [`average_1d_interval`] 与二维分层采样 [`average_2d_grid`]，
//!   供亚像素无缝平铺与 Nyquist 均色回退按真实可见域求值。

use vello_gpu::color::{
    AlphaColor, ColorSpaceTag, DynamicColor, Flags, HueDirection, Missing, Srgb,
};
use vello_gpu::peniko::{ColorStop, ColorStops};
use zenui_style::cascade::{
    GradientColorSpace, GradientHueDirection, GradientStopColor, GradientStopItem, GradientStopPos,
};

use super::{color, with_opacity};

/// 经 CSS Images 4 默认首末补齐、前向单调夹紧与线性补齐后的作者色标项（未预展开过渡提示）。
#[derive(Clone, Copy)]
pub(super) struct ResolvedEntry {
    pub(super) pos: f64,
    pub(super) color: DynamicColor,
    /// 位于上一色标与本色标之间的规范化过渡提示绝对位置（已夹紧至 `[prev.pos, self.pos]`）。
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
                f64::from(lp.resolve_px(1.0))
            } else {
                f64::from(lp.resolve_px(axis_len as f32)) / axis_len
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
        if h <= 1e-4 {
            return 1.0;
        }
        if h >= 1.0 - 1e-4 {
            return 0.0;
        }
        if (h - 0.5).abs() > 1e-3 {
            let exp = (0.5_f64).ln() / h.ln();
            return x.powf(exp).clamp(0.0, 1.0);
        }
    }
    x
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
    if span <= 1e-9 {
        return c1;
    }
    let x = ((t - p0) / span).clamp(0.0, 1.0);
    let h_norm = hint_abs.map(|ha| ((ha - p0) / span).clamp(0.0, 1.0));
    if let Some(h) = h_norm {
        if h <= 1e-4 {
            return c1;
        }
        if h >= 1.0 - 1e-4 {
            return c0;
        }
    }
    let u = eval_hint_progress(x, h_norm);
    c0.interpolate(c1, cs, hue).eval(u as f32)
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
    if entries.len() == 1 || t < entries[0].pos - 1e-9 {
        return entries[0].color;
    }
    let last = entries.len() - 1;
    if t > entries[last].pos + 1e-9 {
        return entries[last].color;
    }
    let mut tie_first = None;
    let mut tie_last = None;
    for (idx, e) in entries.iter().enumerate() {
        if (e.pos - t).abs() <= 1e-9 {
            tie_first.get_or_insert(idx);
            tie_last = Some(idx);
        }
    }
    if let (Some(first_idx), Some(last_idx)) = (tie_first, tie_last) {
        if prefer_right_on_tie {
            if last_idx + 1 < entries.len() {
                let next = entries[last_idx + 1];
                let span = next.pos - entries[last_idx].pos;
                if span > 1e-9 {
                    if let Some(ha) = next.hint_before
                        && ((ha - entries[last_idx].pos) / span).clamp(0.0, 1.0) <= 1e-4
                    {
                        return next.color;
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
            return entries[last_idx].color;
        }
        if first_idx > 0 {
            let prev = entries[first_idx - 1];
            let span = entries[first_idx].pos - prev.pos;
            if span > 1e-9 {
                if let Some(ha) = entries[first_idx].hint_before
                    && ((ha - prev.pos) / span).clamp(0.0, 1.0) >= 1.0 - 1e-4
                {
                    return prev.color;
                }
                if entries[first_idx].color.flags.missing() != Missing::EMPTY {
                    return prev
                        .color
                        .interpolate(entries[first_idx].color, cs, hue)
                        .eval(1.0);
                }
            }
        }
        return entries[first_idx].color;
    }
    for win in entries.windows(2) {
        let e0 = win[0];
        let e1 = win[1];
        if t >= e0.pos && t <= e1.pos {
            if e1.pos - e0.pos <= 1e-9 {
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
    entries[last].color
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
    if repeating && span > 1e-6 {
        let rem = (t_raw - first_t).rem_euclid(span);
        if rem <= 1e-7 || (span - rem).abs() <= 1e-7 {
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
    let span_all = (hi - lo).max(1e-9);
    let lower_polar = is_polar_color_space(cs) && !matches!(hue, HueDirection::Shorter);
    let out_hue = if lower_polar {
        HueDirection::Shorter
    } else {
        hue
    };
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

    // 左外延纯色区（`first.pos > lo`），或 `lo` 处存在 `none` 缺失分量 / 退化 `0%` 提示需保留左外延色时显式输出首色标。
    let need_left_pad_stop = preserve_left_outer
        && (first.pos - lo).abs() <= 1e-9
        && entries.len() >= 2
        && (entries[1].pos - first.pos) > 1e-9
        && (first.color.flags.missing() != Missing::EMPTY
            || entries[1].hint_before.is_some_and(|ha| {
                ((ha - first.pos) / (entries[1].pos - first.pos)).clamp(0.0, 1.0) <= 1e-4
            }));
    if first.pos > lo + 1e-9 {
        push_stop(&mut out, lo, first.color);
        push_stop(&mut out, first.pos.min(hi), first.color);
    } else if need_left_pad_stop {
        push_stop(&mut out, lo, first.color);
    }

    for win in entries.windows(2) {
        let e0 = win[0];
        let e1 = win[1];
        if e1.pos < lo - 1e-9 || e0.pos > hi + 1e-9 {
            continue;
        }
        let seg_span = e1.pos - e0.pos;
        if seg_span <= 1e-9 {
            let p = e0.pos;
            if (p > lo + 1e-9 && p < hi - 1e-9)
                || (preserve_left_outer && (p - lo).abs() <= 1e-9)
                || (preserve_right_outer && (p - hi).abs() <= 1e-9)
            {
                push_stop(&mut out, p, e0.color);
                push_stop(&mut out, p, e1.color);
            }
            continue;
        }
        let a = e0.pos.max(lo);
        let b = e1.pos.min(hi);
        if b <= a + 1e-12 {
            continue;
        }
        let h_norm = e1
            .hint_before
            .map(|ha| ((ha - e0.pos) / seg_span).clamp(0.0, 1.0));
        if let Some(h) = h_norm {
            if h <= 1e-4 {
                push_stop(&mut out, a, e1.color);
                push_stop(&mut out, b, e1.color);
                continue;
            }
            if h >= 1.0 - 1e-4 {
                push_stop(&mut out, a, e0.color);
                push_stop(&mut out, b, e0.color);
                continue;
            }
        }

        let x_a = ((a - e0.pos) / seg_span).clamp(0.0, 1.0);
        let x_b = ((b - e0.pos) / seg_span).clamp(0.0, 1.0);
        let has_non_mid_hint = h_norm.is_some_and(|h| (h - 0.5).abs() > 1e-3);

        // 常见快路径：非降级极坐标、无非中点提示且未裁剪端点，直接保留原色标零额外节点。
        if !lower_polar && !has_non_mid_hint && x_a <= 1e-12 && x_b >= 1.0 - 1e-12 {
            push_stop(&mut out, e0.pos, e0.color);
            push_stop(&mut out, e1.pos, e1.color);
            continue;
        }

        let interp = e0.color.interpolate(e1.color, cs, hue);
        let mut xs: Vec<f64> = Vec::with_capacity(20);
        xs.push(x_a);
        if let Some(h) = h_norm.filter(|&h| (h - 0.5).abs() > 1e-3) {
            // 沿输出插值进度 `u = k / 16` 反求 `x = u^(ln(h) / ln(0.5))`（`k = 8` 精确命中 `x = h`），
            // 并叠加粗网格 `0.25/0.5/0.75` 钉住平坦尾部，同时自动满足极坐标 `|Δh| <= 22.5°`。
            let inv_exp = h.ln() / (0.5_f64).ln();
            for k in 1..16 {
                let u = f64::from(k) / 16.0;
                let x = u.powf(inv_exp);
                if x > x_a + 1e-9 && x < x_b - 1e-9 {
                    xs.push(x);
                }
            }
            for x_coarse in [0.25, 0.5, 0.75] {
                if x_coarse > x_a + 1e-9 && x_coarse < x_b - 1e-9 {
                    xs.push(x_coarse);
                }
            }
        } else if lower_polar {
            // 8 步细分保证每步 `|Δh| <= 360° / 8 = 45° < 180°`，在 `HueDirection::Shorter` 下精确保弧。
            let steps = (((x_b - x_a) * 8.0).ceil() as usize).max(1);
            for k in 1..steps {
                let x = x_a + (x_b - x_a) * (k as f64 / steps as f64);
                if x > x_a + 1e-9 && x < x_b - 1e-9 {
                    xs.push(x);
                }
            }
        }
        xs.push(x_b);
        xs.sort_by(|lhs, rhs| lhs.total_cmp(rhs));

        let mut prev_x = -1.0_f64;
        for x in xs {
            if (x - prev_x).abs() <= 1e-9 {
                continue;
            }
            prev_x = x;
            let u = eval_hint_progress(x, h_norm);
            let c = interp.eval(u as f32);
            push_stop(&mut out, e0.pos + seg_span * x, c);
        }
    }

    // 右外延纯色区（`last.pos < hi`），或 `hi` 处存在 `none` 缺失分量 / 退化 `100%` 提示需保留右外延色时显式输出末色标。
    let need_right_pad_stop = preserve_right_outer
        && (last.pos - hi).abs() <= 1e-9
        && entries.len() >= 2
        && (last.pos - entries[entries.len() - 2].pos) > 1e-9
        && (last.color.flags.missing() != Missing::EMPTY
            || last.hint_before.is_some_and(|ha| {
                let prev_pos = entries[entries.len() - 2].pos;
                ((ha - prev_pos) / (last.pos - prev_pos)).clamp(0.0, 1.0) >= 1.0 - 1e-4
            }));
    if last.pos < hi - 1e-9 {
        push_stop(&mut out, last.pos.max(lo), last.color);
        push_stop(&mut out, hi, last.color);
    } else if need_right_pad_stop {
        push_stop(&mut out, hi, last.color);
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

/// 在任意一维可见参数区间 `[t_lo, t_hi]` 上做预乘 sRGB 均色积分。
///
/// 对 `repeating-*` 按完整周期数 `floor((t_hi - t_lo) / span)` 与尾段余量加权合成，
/// 既保证周期远小于可见跨度时无混叠平均，又保证周期大于可见跨度时只采样真实可见区间。
pub(super) fn average_1d_interval(
    entries: &[ResolvedEntry],
    repeating: bool,
    t_lo: f64,
    t_hi: f64,
    cs: ColorSpaceTag,
    hue: HueDirection,
) -> AlphaColor<Srgb> {
    const N: usize = 16;
    let total = (t_hi - t_lo).max(0.0);
    if total <= 1e-9 {
        return eval_wrapped_entries_at(entries, repeating, t_lo, cs, hue, true)
            .to_alpha_color::<Srgb>();
    }
    let first_t = entries.first().map_or(0.0, |e| e.pos);
    let last_t = entries.last().map_or(1.0, |e| e.pos);
    let span = last_t - first_t;

    let mut pr = 0.0_f64;
    let mut pg = 0.0_f64;
    let mut pb = 0.0_f64;
    let mut pa = 0.0_f64;

    let mut sample_interval = |weight: f64, sample_t: &dyn Fn(usize) -> f64| {
        if weight <= 1e-9 {
            return;
        }
        let step_w = weight / (N as f64);
        for i in 0..N {
            let t = sample_t(i);
            let c = eval_entries_at(entries, t, cs, hue, true)
                .to_alpha_color::<Srgb>()
                .premultiply();
            pr += f64::from(c.components[0]) * step_w;
            pg += f64::from(c.components[1]) * step_w;
            pb += f64::from(c.components[2]) * step_w;
            pa += f64::from(c.components[3]) * step_w;
        }
    };

    if repeating && span > 1e-6 {
        let full = (total / span).floor();
        let len_full = (full * span).min(total);
        let len_rem = (total - len_full).max(0.0);
        sample_interval(len_full / total, &|i| {
            first_t + span * ((i as f64 + 0.5) / (N as f64))
        });
        let rem_start = t_lo + len_full;
        sample_interval(len_rem / total, &|i| {
            let t = rem_start + len_rem * ((i as f64 + 0.5) / (N as f64));
            first_t + (t - first_t).rem_euclid(span)
        });
    } else {
        sample_interval(1.0, &|i| t_lo + total * ((i as f64 + 0.5) / (N as f64)));
    }

    unpremultiply_srgb(pr, pg, pb, pa)
}

/// 在二维亚像素 tile `[0, 1] × [0, 1]` 上按 8×8 分层中点网格求预乘 sRGB 面积均值。
pub(super) fn average_2d_grid(
    entries: &[ResolvedEntry],
    repeating: bool,
    cs: ColorSpaceTag,
    hue: HueDirection,
    eval_t: impl Fn(f64, f64) -> f64,
) -> AlphaColor<Srgb> {
    const GRID: usize = 8;
    let step_w = 1.0 / ((GRID * GRID) as f64);
    let mut pr = 0.0_f64;
    let mut pg = 0.0_f64;
    let mut pb = 0.0_f64;
    let mut pa = 0.0_f64;
    for gy in 0..GRID {
        let v = (gy as f64 + 0.5) / (GRID as f64);
        for gx in 0..GRID {
            let u = (gx as f64 + 0.5) / (GRID as f64);
            let t = eval_t(u, v);
            let c = eval_wrapped_entries_at(entries, repeating, t, cs, hue, true)
                .to_alpha_color::<Srgb>()
                .premultiply();
            pr += f64::from(c.components[0]) * step_w;
            pg += f64::from(c.components[1]) * step_w;
            pb += f64::from(c.components[2]) * step_w;
            pa += f64::from(c.components[3]) * step_w;
        }
    }
    unpremultiply_srgb(pr, pg, pb, pa)
}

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

fn unpremultiply_srgb(pr: f64, pg: f64, pb: f64, pa: f64) -> AlphaColor<Srgb> {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn srgb(r: f32, g: f32, b: f32) -> DynamicColor {
        DynamicColor::from_alpha_color(AlphaColor::<Srgb>::new([r, g, b, 1.0]))
    }

    fn p3(r: f32, g: f32, b: f32) -> DynamicColor {
        DynamicColor {
            cs: ColorSpaceTag::DisplayP3,
            flags: Flags::from_missing(Missing::EMPTY),
            components: [r, g, b, 1.0],
        }
    }

    #[test]
    fn polar_longer_lowers_losslessly_in_declared_color_space_without_srgb_clamping() {
        let entries = vec![
            ResolvedEntry {
                pos: 0.0,
                color: p3(1.0, 0.0, 0.0),
                hint_before: None,
            },
            ResolvedEntry {
                pos: 1.0,
                color: p3(0.0, 1.0, 0.0),
                hint_before: None,
            },
        ];
        let (stops, cs, hue) = materialize_stops_for_range(
            &entries,
            0.0,
            1.0,
            ColorSpaceTag::Oklch,
            HueDirection::Longer,
            true,
            true,
        );
        assert_eq!(cs, ColorSpaceTag::Oklch);
        assert_eq!(hue, HueDirection::Shorter);
        assert!(stops.len() >= 9, "expected >= 9 stops, got {}", stops.len());
        // Every stop stays in Oklch (no sRGB gamut clipping) and consecutive hues step <= 45deg.
        for stop in stops.iter() {
            assert_eq!(stop.color.cs, ColorSpaceTag::Oklch);
        }
        // Out-of-sRGB DisplayP3 green preserves higher Oklch chroma than sRGB #00ff00 (~0.295).
        let srgb_green_c = srgb(0.0, 1.0, 0.0).convert(ColorSpaceTag::Oklch).components[1];
        let last_c = stops.last().expect("last").color.components[1];
        assert!(
            last_c > srgb_green_c + 0.02,
            "DisplayP3 chroma {last_c} should exceed sRGB green chroma {srgb_green_c}"
        );
        for win in stops.windows(2) {
            let dh = (win[1].color.components[2] - win[0].color.components[2]).abs();
            assert!(dh <= 46.0, "step hue delta {dh} exceeded 45deg");
        }
    }

    #[test]
    fn extreme_color_hint_hits_exact_midpoint_at_1_percent() {
        let entries = vec![
            ResolvedEntry {
                pos: 0.0,
                color: srgb(1.0, 0.0, 0.0),
                hint_before: None,
            },
            ResolvedEntry {
                pos: 1.0,
                color: srgb(0.0, 0.0, 1.0),
                hint_before: Some(0.01),
            },
        ];
        let (stops, _, _) = materialize_stops_for_range(
            &entries,
            0.0,
            1.0,
            ColorSpaceTag::Srgb,
            HueDirection::Shorter,
            true,
            true,
        );
        let at_hint = stops
            .iter()
            .find(|s| (s.offset - 0.01).abs() < 1e-4)
            .expect("exact hint midpoint stop at offset 0.01");
        assert!(
            (at_hint.color.components[0] - 0.5).abs() < 0.02
                && (at_hint.color.components[2] - 0.5).abs() < 0.02,
            "expected ~0.5 purple at 1% hint, got {:?}",
            at_hint.color.components
        );
    }

    #[test]
    fn average_1d_interval_respects_actual_visible_domain_for_small_and_large_spans() {
        let entries = vec![
            ResolvedEntry {
                pos: 0.0,
                color: srgb(1.0, 0.0, 0.0),
                hint_before: None,
            },
            ResolvedEntry {
                pos: 1.0,
                color: srgb(1.0, 0.0, 0.0),
                hint_before: None,
            },
            ResolvedEntry {
                pos: 1.0,
                color: srgb(0.0, 0.0, 1.0),
                hint_before: None,
            },
            ResolvedEntry {
                pos: 2.0,
                color: srgb(0.0, 0.0, 1.0),
                hint_before: None,
            },
        ];
        // Visible [0, 16.97] covers ~8.5 red/blue periods -> ~50/50 purple.
        let multi = average_1d_interval(
            &entries,
            true,
            0.0,
            16.97,
            ColorSpaceTag::Srgb,
            HueDirection::Shorter,
        );
        assert!(
            (multi.components[0] - 0.5).abs() < 0.08 && (multi.components[2] - 0.5).abs() < 0.08,
            "expected balanced purple over [0, 16.97], got {:?}",
            multi.components
        );

        // Visible [0, 1] with span = 2.0 stays strictly inside red half -> 100% red.
        let red_only = average_1d_interval(
            &entries,
            true,
            0.0,
            1.0,
            ColorSpaceTag::Srgb,
            HueDirection::Shorter,
        );
        assert!(
            red_only.components[0] > 0.99 && red_only.components[2] < 0.01,
            "expected pure red over [0, 1], got {:?}",
            red_only.components
        );
    }
}
