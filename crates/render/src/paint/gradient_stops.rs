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
    if !span.is_finite() || span <= 0.0 {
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
    let last = entries.len() - 1;
    let total_span = (entries[last].pos - entries[0].pos).abs();
    let tie_eps = (total_span * 1e-7).clamp(1e-15, 1e-9);
    if entries.len() == 1 || t < entries[0].pos - tie_eps {
        return entries[0].color;
    }
    if t > entries[last].pos + tie_eps {
        return entries[last].color;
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
                if span > tie_eps {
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
            if span > tie_eps {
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
    if repeating && span > 0.0 && span.is_finite() {
        let rem = (t_raw - first_t).rem_euclid(span);
        let eps = (span * 1e-6).min(1e-7);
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

/// 对非重复色标列在任意连续区间 `[a, b]` 上逐作者段精确积分预乘 sRGB（返回未除以 `b - a` 的积分和）。
///
/// 按每个作者段 `[e0.pos, e1.pos]` 分别裁剪积分：纯色硬切换段与线性 sRGB 段仅 1 次解析求值（零混叠），
/// 非 sRGB / 极坐标 / 非中点提示段按每段 4–8 点中点求积，彻底消除全局均匀采样对窄色带的混叠失真。
fn integrate_non_repeating_1d(
    entries: &[ResolvedEntry],
    a: f64,
    b: f64,
    cs: ColorSpaceTag,
    hue: HueDirection,
) -> [f64; 4] {
    let mut acc = [0.0_f64; 4];
    if b <= a || entries.is_empty() {
        return acc;
    }
    let add_const = |acc: &mut [f64; 4], c: DynamicColor, len: f64| {
        if len <= 0.0 {
            return;
        }
        let p = c.to_alpha_color::<Srgb>().premultiply();
        acc[0] += f64::from(p.components[0]) * len;
        acc[1] += f64::from(p.components[1]) * len;
        acc[2] += f64::from(p.components[2]) * len;
        acc[3] += f64::from(p.components[3]) * len;
    };

    let first = entries[0];
    let last = entries[entries.len() - 1];
    if first.pos > a {
        add_const(&mut acc, first.color, b.min(first.pos) - a);
    }

    let polar_non_shorter = is_polar_color_space(cs) && !matches!(hue, HueDirection::Shorter);
    for win in entries.windows(2) {
        let e0 = win[0];
        let e1 = win[1];
        let seg_span = e1.pos - e0.pos;
        if seg_span <= 0.0 {
            continue;
        }
        let lo_s = e0.pos.max(a);
        let hi_s = e1.pos.min(b);
        let len = hi_s - lo_s;
        if len <= 0.0 {
            continue;
        }
        let h_norm = e1
            .hint_before
            .map(|ha| ((ha - e0.pos) / seg_span).clamp(0.0, 1.0));
        if let Some(h) = h_norm {
            if h <= 1e-4 {
                add_const(&mut acc, e1.color, len);
                continue;
            }
            if h >= 1.0 - 1e-4 {
                add_const(&mut acc, e0.color, len);
                continue;
            }
        }
        let no_missing = e0.color.flags.missing() == Missing::EMPTY
            && e1.color.flags.missing() == Missing::EMPTY;
        if e0.color == e1.color && no_missing {
            add_const(&mut acc, e0.color, len);
            continue;
        }
        let has_non_mid_hint = h_norm.is_some_and(|h| (h - 0.5).abs() > 1e-3);
        // 线性预乘 sRGB 段中点值严格等于整段均值。
        if cs == ColorSpaceTag::Srgb && !has_non_mid_hint && no_missing {
            let mid = eval_segment_at(
                e0.pos,
                e0.color,
                e1.pos,
                e1.color,
                e1.hint_before,
                0.5 * (lo_s + hi_s),
                cs,
                hue,
            );
            add_const(&mut acc, mid, len);
            continue;
        }
        let samples: usize = if polar_non_shorter || has_non_mid_hint {
            8
        } else {
            4
        };
        let step_w = len / (samples as f64);
        let interp = e0.color.interpolate(e1.color, cs, hue);
        for k in 0..samples {
            let t = lo_s + len * ((k as f64 + 0.5) / (samples as f64));
            let x = ((t - e0.pos) / seg_span).clamp(0.0, 1.0);
            let u = eval_hint_progress(x, h_norm);
            add_const(&mut acc, interp.eval(u as f32), step_w);
        }
    }

    if b > last.pos {
        add_const(&mut acc, last.color, b - a.max(last.pos));
    }
    acc
}

/// 在任意一维可见参数区间 `[t_lo, t_hi]` 上做逐作者段精确预乘 sRGB 均色积分。
///
/// 对 `repeating-*` 按完整周期数 `floor((t_hi - t_lo) / span)` 与卷绕尾段余量精确求和，
/// 既保证周期远小于可见跨度时无混叠平均，又保证窄硬切换色带按真实占比零混叠积分。
pub(super) fn average_1d_interval(
    entries: &[ResolvedEntry],
    repeating: bool,
    t_lo: f64,
    t_hi: f64,
    cs: ColorSpaceTag,
    hue: HueDirection,
) -> AlphaColor<Srgb> {
    let total = (t_hi - t_lo).max(0.0);
    if !total.is_finite() || total <= 0.0 {
        return eval_wrapped_entries_at(entries, repeating, t_lo, cs, hue, true)
            .to_alpha_color::<Srgb>();
    }
    let first_t = entries.first().map_or(0.0, |e| e.pos);
    let last_t = entries.last().map_or(1.0, |e| e.pos);
    let span = last_t - first_t;

    let acc = if repeating && span > 0.0 && span.is_finite() {
        let cycles = total / span;
        if cycles >= 1e6 {
            let period = integrate_non_repeating_1d(entries, first_t, last_t, cs, hue);
            return unpremultiply_srgb(
                period[0] / span,
                period[1] / span,
                period[2] / span,
                period[3] / span,
            );
        }
        let full = cycles.floor();
        let len_full = (full * span).min(total);
        let len_rem = (total - len_full).max(0.0);
        let mut sum = [0.0_f64; 4];
        if full >= 1.0 {
            let period = integrate_non_repeating_1d(entries, first_t, last_t, cs, hue);
            for ch in 0..4 {
                sum[ch] += period[ch] * full;
            }
        }
        if len_rem > 0.0 {
            let rem_start = first_t + (t_lo + len_full - first_t).rem_euclid(span);
            let rem_end = rem_start + len_rem;
            if rem_end <= last_t {
                let tail = integrate_non_repeating_1d(entries, rem_start, rem_end, cs, hue);
                for ch in 0..4 {
                    sum[ch] += tail[ch];
                }
            } else {
                let p1 = integrate_non_repeating_1d(entries, rem_start, last_t, cs, hue);
                let p2 = integrate_non_repeating_1d(
                    entries,
                    first_t,
                    (first_t + (rem_end - last_t)).min(last_t),
                    cs,
                    hue,
                );
                for ch in 0..4 {
                    sum[ch] += p1[ch] + p2[ch];
                }
            }
        }
        sum
    } else {
        integrate_non_repeating_1d(entries, t_lo, t_hi, cs, hue)
    };

    unpremultiply_srgb(
        acc[0] / total,
        acc[1] / total,
        acc[2] / total,
        acc[3] / total,
    )
}

/// 在任意方向线性渐变的矩形 tile 上按精确梯形投影概率密度 `w(t)` 逐作者段积分求面积均值，
/// 彻底消除 8×8 网格对斜向窄硬切换色带的混叠失真（轴对齐时退化为 `average_1d_interval`）。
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
    let a = (w * dx).abs() / axis_len;
    let b = (h * dy).abs() / axis_len;
    let p = a.min(b);
    let q = a.max(b);
    let first_t = entries[0].pos;
    let last_t = entries[entries.len() - 1].pos;
    let span = last_t - first_t;
    if p <= 1e-9 || (repeating && span > 0.0 && span.is_finite() && span <= 0.25) {
        return average_1d_interval(entries, repeating, 0.0, 1.0, cs, hue);
    }

    let pdf = |t: f64| -> f64 {
        if t <= 0.0 || t >= 1.0 {
            0.0
        } else if t < p {
            t / (p * q)
        } else if t <= q {
            1.0 / q
        } else {
            (1.0 - t) / (p * q)
        }
    };
    let add_const_w = |acc: &mut [f64; 4], c: DynamicColor, lo: f64, hi: f64| {
        if hi <= lo {
            return;
        }
        let pts = [lo, p, q, hi];
        let mut prev = lo;
        let mut mass = 0.0;
        for &bp in &pts[1..] {
            let cur = bp.clamp(lo, hi);
            if cur > prev {
                mass += 0.5 * (pdf(prev) + pdf(cur)) * (cur - prev);
                prev = cur;
            }
        }
        let pm = c.to_alpha_color::<Srgb>().premultiply();
        for (slot, &comp) in acc.iter_mut().zip(&pm.components) {
            *slot += f64::from(comp) * mass;
        }
    };

    let polar_non_shorter = is_polar_color_space(cs) && !matches!(hue, HueDirection::Shorter);
    let integrate_copy = |acc: &mut [f64; 4], shift: f64, lo_c: f64, hi_c: f64, pads: bool| {
        if hi_c <= lo_c {
            return;
        }
        if pads && first_t + shift > lo_c {
            add_const_w(acc, entries[0].color, lo_c, hi_c.min(first_t + shift));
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
            if let Some(hn) = h_norm {
                if hn <= 1e-4 {
                    add_const_w(acc, e1.color, lo_s, hi_s);
                    continue;
                }
                if hn >= 1.0 - 1e-4 {
                    add_const_w(acc, e0.color, lo_s, hi_s);
                    continue;
                }
            }
            let no_missing = e0.color.flags.missing() == Missing::EMPTY
                && e1.color.flags.missing() == Missing::EMPTY;
            if e0.color == e1.color && no_missing {
                add_const_w(acc, e0.color, lo_s, hi_s);
                continue;
            }
            let has_non_mid_hint = h_norm.is_some_and(|hn| (hn - 0.5).abs() > 1e-3);
            let interp = e0.color.interpolate(e1.color, cs, hue);
            let eval_at = |t_abs: f64| {
                let x = ((t_abs - shift - e0.pos) / seg_span).clamp(0.0, 1.0);
                interp
                    .eval(eval_hint_progress(x, h_norm) as f32)
                    .to_alpha_color::<Srgb>()
                    .premultiply()
            };
            let mut prev = lo_s;
            for bp in [p, q, hi_s] {
                let cur = bp.clamp(lo_s, hi_s);
                if cur <= prev {
                    continue;
                }
                let sub = cur - prev;
                if cs == ColorSpaceTag::Srgb && !has_non_mid_hint && no_missing {
                    let (c0, cm, c1) = (eval_at(prev), eval_at(0.5 * (prev + cur)), eval_at(cur));
                    let (w0, wm, w1) = (pdf(prev), pdf(0.5 * (prev + cur)), pdf(cur));
                    for (ch, slot) in acc.iter_mut().enumerate() {
                        *slot += (w0 * f64::from(c0.components[ch])
                            + 4.0 * wm * f64::from(cm.components[ch])
                            + w1 * f64::from(c1.components[ch]))
                            * (sub / 6.0);
                    }
                } else {
                    let samples = if polar_non_shorter || has_non_mid_hint {
                        8
                    } else {
                        4
                    };
                    let dt = sub / (samples as f64);
                    for k in 0..samples {
                        let tk = prev + dt * (k as f64 + 0.5);
                        let wt = pdf(tk) * dt;
                        let pm = eval_at(tk);
                        for (slot, &comp) in acc.iter_mut().zip(&pm.components) {
                            *slot += f64::from(comp) * wt;
                        }
                    }
                }
                prev = cur;
            }
        }
        if pads && hi_c > last_t + shift {
            add_const_w(
                acc,
                entries[entries.len() - 1].color,
                lo_c.max(last_t + shift),
                hi_c,
            );
        }
    };

    let mut acc = [0.0_f64; 4];
    if repeating && span > 0.0 && span.is_finite() {
        let k_lo = ((-first_t) / span).floor() as i64;
        let k_hi = ((1.0 - first_t) / span).ceil() as i64;
        for k in k_lo..=k_hi {
            let shift = (k as f64) * span;
            let lo_c = (first_t + shift).max(0.0);
            let hi_c = (last_t + shift).min(1.0);
            integrate_copy(&mut acc, shift, lo_c, hi_c, false);
        }
    } else {
        integrate_copy(&mut acc, 0.0, 0.0, 1.0, true);
    }
    unpremultiply_srgb(acc[0], acc[1], acc[2], acc[3])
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

/// 亚像素 1D 投影的精确节点数与输出色标数硬上限。
pub(super) const MAX_NONLINEAR_PROJ_KNOTS: usize = 2048;
pub(super) const MAX_NONLINEAR_PROJ_STOPS: usize = 4096;

/// 解析区间端点的真实参数极限：若 `t_raw` 相对区间内侧 `t_in` 跨圆锥 `0°/360°` 接缝跳变，则返回 `t_in` 同侧极限。
fn resolve_interval_limit(t_raw: f64, t_in: f64, wraps_unit_circle: bool) -> f64 {
    if (t_raw - t_in).abs() <= 1e-3 {
        return t_raw;
    }
    if wraps_unit_circle {
        if t_in > 0.5 && t_raw < 0.5 && (1.0 - t_in) < 0.1 {
            return 1.0;
        }
        if t_in < 0.5 && t_raw > 0.5 && t_in < 0.1 {
            return 0.0;
        }
    }
    t_in
}

/// 在已按所有不连续点切分完毕的平滑区间 `(u_a, u_b)` 上发出无损 `ColorStop` 序列：
/// - 始终使用 `cs + HueDirection::Shorter`（兼容 `t(u)` 递减、极坐标 `longer/increasing/decreasing`
///   与宽色域 `DynamicColor`，无 sRGB 烘焙裁切）；
/// - 仅当 `t_a`、`t_mid`、`t_b` 均落于同一作者段时才进入段内细分，且严格受 `extra_budget` 约束，
///   确保总色标数有界且永不提前截断 `[0, 1]`。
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
    t_mid: f64,
    prefer_right_a: bool,
    prefer_right_b: bool,
    extra_budget: &mut usize,
    eval_t_at_u: &impl Fn(f64) -> f64,
) {
    let push_stop = |stops: &mut Vec<ColorStop>, u: f64, c: DynamicColor| {
        let offset = u.clamp(0.0, 1.0) as f32;
        if stops
            .last()
            .is_some_and(|prev| prev.offset == offset && prev.color == c)
        {
            return;
        }
        stops.push(ColorStop { offset, color: c });
    };

    let c_a = eval_wrapped_entries_at(entries, repeating, t_a, cs, hue, prefer_right_a);
    let c_b = eval_wrapped_entries_at(entries, repeating, t_b, cs, hue, prefer_right_b);

    let first_t = entries[0].pos;
    let last_t = entries[entries.len() - 1].pos;
    let span_all = last_t - first_t;
    let map_t = |t_val: f64, prefer_right: bool| -> f64 {
        if repeating && span_all > 0.0 && span_all.is_finite() {
            let rem = (t_val - first_t).rem_euclid(span_all);
            let eps = (span_all * 1e-6).min(1e-7);
            if rem <= eps || (span_all - rem).abs() <= eps {
                if prefer_right { first_t } else { last_t }
            } else {
                first_t + rem
            }
        } else {
            t_val
        }
    };
    let t_mid_w = map_t(t_mid, true);
    let active_seg = entries.windows(2).find(|w| {
        let s = w[1].pos - w[0].pos;
        s > 0.0 && t_mid_w >= w[0].pos - 1e-9 && t_mid_w <= w[1].pos + 1e-9
    });

    let Some(seg) = active_seg else {
        push_stop(stops, u_a, c_a);
        push_stop(stops, u_b, c_b);
        return;
    };
    let e0 = seg[0];
    let e1 = seg[1];
    let seg_span = e1.pos - e0.pos;
    let tw_a = map_t(t_a, prefer_right_a);
    let tw_b = map_t(t_b, prefer_right_b);
    let same_seg = (t_b - t_a).abs() <= seg_span + 1e-6
        && tw_a >= e0.pos - 1e-7
        && tw_a <= e1.pos + 1e-7
        && tw_b >= e0.pos - 1e-7
        && tw_b <= e1.pos + 1e-7;
    if !same_seg {
        push_stop(stops, u_a, c_a);
        push_stop(stops, u_b, c_b);
        return;
    }

    let h_norm = e1
        .hint_before
        .map(|ha| ((ha - e0.pos) / seg_span).clamp(0.0, 1.0));
    let is_degenerate_hint = h_norm.is_some_and(|h| h <= 1e-4 || h >= 1.0 - 1e-4);
    if is_degenerate_hint || *extra_budget == 0 {
        push_stop(stops, u_a, c_a);
        push_stop(stops, u_b, c_b);
        return;
    }

    let polar_non_shorter = is_polar_color_space(cs) && !matches!(hue, HueDirection::Shorter);
    let polar_shorter = is_polar_color_space(cs) && matches!(hue, HueDirection::Shorter);
    let seg_u = |t_val: f64, prefer_right: bool| -> f64 {
        let tw = map_t(t_val, prefer_right);
        let x = ((tw - e0.pos) / seg_span).clamp(0.0, 1.0);
        eval_hint_progress(x, h_norm)
    };
    let s_a = seg_u(t_a, prefer_right_a);
    let s_b = seg_u(t_b, prefer_right_b);
    let s_mid = seg_u(t_mid, true);
    let polar_step_limit = if polar_non_shorter {
        1.0 / 8.0
    } else if polar_shorter {
        0.5
    } else {
        f64::INFINITY
    };
    let need_any_subdiv =
        (s_b - s_a).abs() > polar_step_limit || (s_mid - 0.5 * (s_a + s_b)).abs() > 0.015;
    if !need_any_subdiv {
        push_stop(stops, u_a, c_a);
        push_stop(stops, u_b, c_b);
        return;
    }

    let interp = e0.color.interpolate(e1.color, cs, hue);

    #[allow(clippy::too_many_arguments)]
    fn subdivide(
        stops: &mut Vec<ColorStop>,
        interp: &vello_gpu::color::Interpolator,
        u0: f64,
        u1: f64,
        s0: f64,
        s1: f64,
        c0: DynamicColor,
        c1: DynamicColor,
        depth: u8,
        polar_step_limit: f64,
        extra_budget: &mut usize,
        eval_t_at_u: &impl Fn(f64) -> f64,
        seg_u: &impl Fn(f64, bool) -> f64,
    ) {
        let um = 0.5 * (u0 + u1);
        let sm = seg_u(eval_t_at_u(um), true);
        let need_polar = (s1 - s0).abs() > polar_step_limit;
        let need_curve = (sm - 0.5 * (s0 + s1)).abs() > 0.015;
        if depth < 4 && *extra_budget > 0 && (need_polar || need_curve) {
            *extra_budget -= 1;
            let cm = interp.eval(sm as f32);
            subdivide(
                stops,
                interp,
                u0,
                um,
                s0,
                sm,
                c0,
                cm,
                depth + 1,
                polar_step_limit,
                extra_budget,
                eval_t_at_u,
                seg_u,
            );
            subdivide(
                stops,
                interp,
                um,
                u1,
                sm,
                s1,
                cm,
                c1,
                depth + 1,
                polar_step_limit,
                extra_budget,
                eval_t_at_u,
                seg_u,
            );
        } else {
            let off0 = u0.clamp(0.0, 1.0) as f32;
            if !stops
                .last()
                .is_some_and(|prev| prev.offset == off0 && prev.color == c0)
            {
                stops.push(ColorStop {
                    offset: off0,
                    color: c0,
                });
            }
            let off1 = u1.clamp(0.0, 1.0) as f32;
            if !stops
                .last()
                .is_some_and(|prev| prev.offset == off1 && prev.color == c1)
            {
                stops.push(ColorStop {
                    offset: off1,
                    color: c1,
                });
            }
        }
    }

    subdivide(
        stops,
        &interp,
        u_a,
        u_b,
        s_a,
        s_b,
        interp.eval(s_a as f32),
        interp.eval(s_b as f32),
        0,
        polar_step_limit,
        extra_budget,
        eval_t_at_u,
        &seg_u,
    );
}

/// 径向/圆锥单轴亚像素 1D 投影的无损色标构建：返回 `Some(stops)`（保证严格覆盖 `[0.0, 1.0]` 且
/// `stops.len() <= MAX_NONLINEAR_PROJ_STOPS`），或在高频重复塌缩时返回 `None` 交由调用方回退均色。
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
    eval_t_at_u: impl Fn(f64) -> f64,
) -> Option<Vec<ColorStop>> {
    let polar_non_shorter = is_polar_color_space(cs) && !matches!(hue, HueDirection::Shorter);
    // 非 `Shorter` 极坐标每区间至少预留 3 个细分点（步长 `<= 90° < 180°`），避免色相弧退化为 `Shorter`。
    let max_knots = if polar_non_shorter {
        MAX_NONLINEAR_PROJ_STOPS / 5
    } else {
        MAX_NONLINEAR_PROJ_STOPS / 2
    };
    let mut exact: Vec<f64> = extra_knots
        .iter()
        .copied()
        .filter(|&u| u.is_finite() && u > 1e-7 && u < 1.0 - 1e-7)
        .collect();
    exact.sort_by(|a, b| a.total_cmp(b));
    let mut exact_dedup: Vec<f64> = Vec::with_capacity(exact.len().min(max_knots));
    for u in exact {
        if exact_dedup
            .last()
            .is_none_or(|&prev| (u - prev).abs() > 1e-7)
        {
            exact_dedup.push(u);
        }
    }

    // 极端作者色标表超硬上限时绝不中途截断 `[0, 1]`：多周期重复退回均色，其余按全区间均匀有界重采样。
    if exact_overflow || exact_dedup.len() + 2 > max_knots {
        if repeating && periods_on_major > 1.0 {
            return None;
        }
        const RESAMPLE_STEPS: usize = 512;
        let mut stops = Vec::with_capacity(RESAMPLE_STEPS + 1);
        for k in 0..=RESAMPLE_STEPS {
            let u = (k as f64) / (RESAMPLE_STEPS as f64);
            let t = if k == 0 {
                resolve_interval_limit(eval_t_at_u(0.0), eval_t_at_u(1e-7), wraps_unit_circle)
            } else if k == RESAMPLE_STEPS {
                resolve_interval_limit(eval_t_at_u(1.0), eval_t_at_u(1.0 - 1e-7), wraps_unit_circle)
            } else {
                eval_t_at_u(u)
            };
            let c = eval_wrapped_entries_at(entries, repeating, t, cs, hue, k < RESAMPLE_STEPS);
            stops.push(ColorStop {
                offset: u as f32,
                color: c,
            });
        }
        return Some(stops);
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
            let pos = exact_all.partition_point(|&e| e < u);
            let near_prev = pos > 0 && (u - exact_all[pos - 1]).abs() <= 1e-5;
            let near_next = pos < exact_all.len() && (exact_all[pos] - u).abs() <= 1e-5;
            if !near_prev && !near_next {
                knots.push(u);
            }
        }
    }
    knots.sort_by(|a, b| a.total_cmp(b));

    let total_intervals = knots.len().saturating_sub(1);
    let mut stops: Vec<ColorStop> =
        Vec::with_capacity((total_intervals * 2).min(MAX_NONLINEAR_PROJ_STOPS));
    for (idx, win) in knots.windows(2).enumerate() {
        let u_a = win[0];
        let u_b = win[1];
        let du = u_b - u_a;
        if du <= 1e-9 {
            continue;
        }
        let eps_in = (du * 1e-3).min(1e-7);
        let t_a_in = eval_t_at_u(u_a + eps_in);
        let t_mid = eval_t_at_u(0.5 * (u_a + u_b));
        let t_b_in = eval_t_at_u(u_b - eps_in);
        let t_a = resolve_interval_limit(eval_t_at_u(u_a), t_a_in, wraps_unit_circle);
        let t_b = resolve_interval_limit(eval_t_at_u(u_b), t_b_in, wraps_unit_circle);

        let dt = t_b_in - t_a_in;
        if dt.abs() <= 1e-12 {
            let c = eval_wrapped_entries_at(entries, repeating, t_mid, cs, hue, true);
            for u in [u_a, u_b] {
                let offset = u.clamp(0.0, 1.0) as f32;
                if !stops
                    .last()
                    .is_some_and(|prev| prev.offset == offset && prev.color == c)
                {
                    stops.push(ColorStop { offset, color: c });
                }
            }
            continue;
        }

        let remaining_intervals = total_intervals - idx;
        let reserved_for_tail = (remaining_intervals - 1) * 2;
        let surplus = MAX_NONLINEAR_PROJ_STOPS.saturating_sub(stops.len() + reserved_for_tail + 2);
        let fair = surplus / remaining_intervals.max(1);
        let mut extra_budget = if fair >= 8 { surplus.min(15) } else { fair };

        let increasing = dt > 0.0;
        emit_smooth_interval(
            &mut stops,
            entries,
            repeating,
            cs,
            hue,
            u_a,
            u_b,
            t_a,
            t_b,
            t_mid,
            increasing,
            !increasing,
            &mut extra_budget,
            &eval_t_at_u,
        );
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
    Some(stops)
}

#[cfg(test)]
#[path = "tests/gradient_stops_tests.rs"]
mod tests;
