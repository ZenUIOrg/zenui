//! CSS Color 4 & 5 全精度颜色求值、`color-mix()` 插值与确定性 RGBA8 量化。
//!
//! 运算期保留原生颜色空间与 `none` 缺失分量语义，使 `oklch()`、`oklab()`、
//! `color-mix(in oklab, ...)` 与相对颜色语法在多层组合时不发生提前截断；
//! 落入 [`ComputedStyle`] 时与 [`crate::theme::oklch`] 共用同一色域映射算法量化为 RGBA8。

use zenui_css::value::{
    ColorMixStop, ColorSpace, CssColor, CssValue, HueInterpolationMethod, ListSeparator, Unit,
};

use crate::theme::oklch::{
    channel_to_byte, decode_srgb_channel, encode_srgb_channel, linear_srgb_to_oklab,
    oklab_to_linear_srgb, oklab_to_rgba8, oklch_to_rgba8,
};

use super::calc_eval::{CalcContext, eval_css_qty};
use super::facts::SystemColorPalette;
use super::types::ColorRgba;
use super::value::CascadeSystemColor;

/// 解析求值后的颜色：既能确定性量化为 RGBA8，也能还原标准 CSS Color 4 序列化串。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum EvaluatedColor {
    /// sRGB `[0..=1]` 通道与 alpha（供 `rgb()`/`rgba()`/hex/命名色/混合结果使用）。
    Srgb { r: f64, g: f64, b: f64, alpha: f64 },
    /// OKLab `(L, a, b, alpha)`。
    Oklab { l: f64, a: f64, b: f64, alpha: f64 },
    /// OKLCH `(L, C, H_deg, alpha)`（`h = None` 表示无彩色 powerless 色相）。
    Oklch {
        l: f64,
        c: f64,
        h: Option<f64>,
        alpha: f64,
    },
    /// CIE Lab `(L, a, b, alpha)`（D50）。
    Lab { l: f64, a: f64, b: f64, alpha: f64 },
    /// CIE LCH `(L, C, H_deg, alpha)`（D50）。
    Lch {
        l: f64,
        c: f64,
        h: Option<f64>,
        alpha: f64,
    },
    /// 显式 CSS Color 4 系统色（在 `forced-colors: active` 下保留系统语义）。
    System(CascadeSystemColor, ColorRgba),
}

impl EvaluatedColor {
    /// 从 RGBA8 构造 sRGB 颜色。
    pub(crate) fn from_rgba8(rgba: ColorRgba) -> Self {
        let [r, g, b, a] = rgba.0;
        Self::Srgb {
            r: f64::from(r) / 255.0,
            g: f64::from(g) / 255.0,
            b: f64::from(b) / 255.0,
            alpha: f64::from(a) / 255.0,
        }
    }

    /// 确定性色域映射并量化为 sRGB RGBA8（与 `theme::Oklch` 共用同一矩阵与二分收敛）。
    pub(crate) fn to_rgba8(self) -> ColorRgba {
        match self {
            Self::Srgb { r, g, b, alpha } => ColorRgba::new(
                channel_to_byte(r),
                channel_to_byte(g),
                channel_to_byte(b),
                channel_to_byte(alpha),
            ),
            Self::Oklab { l, a, b, alpha } => ColorRgba(oklab_to_rgba8(l, a, b, alpha)),
            Self::Oklch { l, c, h, alpha } => {
                ColorRgba(oklch_to_rgba8(l, c, h.unwrap_or(0.0), alpha))
            }
            Self::Lab { l, a, b, alpha } => {
                let (lr, lg, lb) = lab_to_linear_srgb(l, a, b);
                let (ol, oa, ob) = linear_srgb_to_oklab(lr, lg, lb);
                ColorRgba(oklab_to_rgba8(ol, oa, ob, alpha))
            }
            Self::Lch { l, c, h, alpha } => {
                let rad = h.unwrap_or(0.0).to_radians();
                let (lr, lg, lb) = lab_to_linear_srgb(l, c * rad.cos(), c * rad.sin());
                let (ol, oa, ob) = linear_srgb_to_oklab(lr, lg, lb);
                ColorRgba(oklab_to_rgba8(ol, oa, ob, alpha))
            }
            Self::System(_, rgba) => rgba,
        }
    }

    /// 是否为作者显式书写的 CSS Color 4 系统色（供 `forced-colors` 保留检查）。
    pub(crate) const fn is_system(self) -> bool {
        matches!(self, Self::System(_, _))
    }

    /// 若为系统色则返回对应枚举。
    pub(crate) const fn system_kind(self) -> Option<CascadeSystemColor> {
        match self {
            Self::System(s, _) => Some(s),
            _ => None,
        }
    }

    /// Alpha 通道（`0.0..=1.0`）。
    pub(crate) fn alpha(self) -> f64 {
        match self {
            Self::Srgb { alpha, .. }
            | Self::Oklab { alpha, .. }
            | Self::Oklch { alpha, .. }
            | Self::Lab { alpha, .. }
            | Self::Lch { alpha, .. } => alpha.clamp(0.0, 1.0),
            Self::System(_, rgba) => f64::from(rgba.alpha()) / 255.0,
        }
    }

    /// 按浏览器 `getComputedStyle` 惯例格式化为 CSS Color 4 串（供 `ResolveTrace` 与语料核对）。
    pub(crate) fn to_css_string(self) -> String {
        match self {
            Self::Srgb { r, g, b, alpha } => {
                let rb = channel_to_byte(r);
                let gb = channel_to_byte(g);
                let bb = channel_to_byte(b);
                let a = alpha.clamp(0.0, 1.0);
                if (a - 1.0).abs() < 1e-4 {
                    format!("rgb({rb}, {gb}, {bb})")
                } else {
                    format!("rgba({rb}, {gb}, {bb}, {})", fmt_color_float(a))
                }
            }
            Self::Oklch { l, c, h, alpha } => {
                let ls = fmt_color_float(l);
                let cs = fmt_color_float(c);
                let hs = fmt_color_float(h.unwrap_or(0.0));
                let a = alpha.clamp(0.0, 1.0);
                if (a - 1.0).abs() < 1e-4 {
                    format!("oklch({ls} {cs} {hs})")
                } else {
                    format!("oklch({ls} {cs} {hs} / {})", fmt_color_float(a))
                }
            }
            Self::Oklab { l, a, b, alpha } => {
                let ls = fmt_color_float(l);
                let as_ = fmt_color_float(a);
                let bs = fmt_color_float(b);
                let al = alpha.clamp(0.0, 1.0);
                if (al - 1.0).abs() < 1e-4 {
                    format!("oklab({ls} {as_} {bs})")
                } else {
                    format!("oklab({ls} {as_} {bs} / {})", fmt_color_float(al))
                }
            }
            Self::Lab { l, a, b, alpha } => {
                let al = alpha.clamp(0.0, 1.0);
                if (al - 1.0).abs() < 1e-4 {
                    format!(
                        "lab({} {} {})",
                        fmt_color_float(l),
                        fmt_color_float(a),
                        fmt_color_float(b)
                    )
                } else {
                    format!(
                        "lab({} {} {} / {})",
                        fmt_color_float(l),
                        fmt_color_float(a),
                        fmt_color_float(b),
                        fmt_color_float(al)
                    )
                }
            }
            Self::Lch { l, c, h, alpha } => {
                let al = alpha.clamp(0.0, 1.0);
                if (al - 1.0).abs() < 1e-4 {
                    format!(
                        "lch({} {} {})",
                        fmt_color_float(l),
                        fmt_color_float(c),
                        fmt_color_float(h.unwrap_or(0.0))
                    )
                } else {
                    format!(
                        "lch({} {} {} / {})",
                        fmt_color_float(l),
                        fmt_color_float(c),
                        fmt_color_float(h.unwrap_or(0.0)),
                        fmt_color_float(al)
                    )
                }
            }
            Self::System(_, rgba) => Self::from_rgba8(rgba).to_css_string(),
        }
    }
}

fn fmt_color_float(v: f64) -> String {
    let clean = if v.abs() < 1e-7 { 0.0 } else { v };
    let s = format!("{clean:.6}");
    let trimmed = s.trim_end_matches('0').trim_end_matches('.');
    if trimmed == "-0" || trimmed.is_empty() {
        "0".to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// 颜色求值上下文（携带 `currentColor` 解析结果、系统色板与 `calc()` 上下文）。
#[derive(Clone, Copy, Debug)]
pub(crate) struct ColorEvalCtx {
    pub(crate) current_color: EvaluatedColor,
    pub(crate) system_colors: SystemColorPalette,
    pub(crate) calc: CalcContext,
}

/// 将任意 CSS Color 4/5 [`CssValue`] 求值为全精度 [`EvaluatedColor`]。
pub(crate) fn eval_css_color(value: &CssValue, ctx: &ColorEvalCtx) -> Option<EvaluatedColor> {
    match value {
        CssValue::Color(c) => eval_color_ast(c, ctx),
        CssValue::Ident(name) => {
            if name.eq_ignore_ascii_case("currentcolor") {
                return Some(ctx.current_color);
            }
            if let Some(sys) = zenui_css::value::SystemColor::from_css(name) {
                let cs = CascadeSystemColor::from_css(sys);
                return Some(EvaluatedColor::System(cs, ctx.system_colors.get(cs)));
            }
            let idx = zenui_css::value::lookup_named_color_index(name)?;
            let (_, rgba) = zenui_css::value::named_color_by_index(idx)?;
            Some(EvaluatedColor::from_rgba8(ColorRgba(rgba)))
        }
        CssValue::Function { name, args } => eval_color_function(name, args, ctx),
        _ => None,
    }
}

fn eval_color_ast(color: &CssColor, ctx: &ColorEvalCtx) -> Option<EvaluatedColor> {
    match color {
        CssColor::Hex(rgba) => Some(EvaluatedColor::from_rgba8(ColorRgba(*rgba))),
        CssColor::Named { rgba, .. } => Some(EvaluatedColor::from_rgba8(ColorRgba(*rgba))),
        CssColor::CurrentColor => Some(ctx.current_color),
        CssColor::System(sys) => {
            let cs = CascadeSystemColor::from_css(*sys);
            Some(EvaluatedColor::System(cs, ctx.system_colors.get(cs)))
        }
        CssColor::Rgb { r, g, b, alpha } => {
            let rv = eval_channel_01(r, 255.0, ctx)?
                .unwrap_or(0.0)
                .clamp(0.0, 1.0);
            let gv = eval_channel_01(g, 255.0, ctx)?
                .unwrap_or(0.0)
                .clamp(0.0, 1.0);
            let bv = eval_channel_01(b, 255.0, ctx)?
                .unwrap_or(0.0)
                .clamp(0.0, 1.0);
            let av = eval_alpha(alpha.as_deref(), ctx)?;
            Some(EvaluatedColor::Srgb {
                r: rv,
                g: gv,
                b: bv,
                alpha: av,
            })
        }
        CssColor::Hsl { h, s, l, alpha } => {
            let hv = eval_angle_deg(h, ctx)?.unwrap_or(0.0);
            let sv = eval_percent_or_number(s, 100.0, ctx)?
                .unwrap_or(0.0)
                .clamp(0.0, 1.0);
            let lv = eval_percent_or_number(l, 100.0, ctx)?
                .unwrap_or(0.0)
                .clamp(0.0, 1.0);
            let av = eval_alpha(alpha.as_deref(), ctx)?;
            let (r, g, b) = hsl_to_srgb(hv, sv, lv);
            Some(EvaluatedColor::Srgb { r, g, b, alpha: av })
        }
        CssColor::Oklch { l, c, h, alpha } => {
            let lv = eval_percent_or_number(l, 1.0, ctx)?
                .unwrap_or(0.0)
                .clamp(0.0, 1.0);
            let cv = eval_oklch_chroma(c, ctx)?.unwrap_or(0.0).max(0.0);
            let hv = eval_angle_deg(h, ctx)?;
            let av = eval_alpha(alpha.as_deref(), ctx)?;
            Some(EvaluatedColor::Oklch {
                l: lv,
                c: cv,
                h: hv.map(normalize_hue),
                alpha: av,
            })
        }
        CssColor::ColorMix {
            space,
            hue_method,
            left,
            right,
        } => eval_color_mix(*space, *hue_method, left, right, ctx),
    }
}

fn eval_color_function(
    name: &str,
    args: &[CssValue],
    ctx: &ColorEvalCtx,
) -> Option<EvaluatedColor> {
    let flat = flatten_space_args(args);
    match name {
        "oklab" => {
            if flat.len() < 3 {
                return None;
            }
            if matches!(flat.first(), Some(CssValue::Ident(s)) if s.eq_ignore_ascii_case("from")) {
                return eval_relative_oklab(&flat[1..], ctx);
            }
            let (ch, alpha_val) = split_slash_alpha(&flat)?;
            if ch.len() != 3 {
                return None;
            }
            let l = eval_percent_or_number(ch[0], 1.0, ctx)?
                .unwrap_or(0.0)
                .clamp(0.0, 1.0);
            let a = eval_signed_range(ch[1], 0.4, ctx)?.unwrap_or(0.0);
            let b = eval_signed_range(ch[2], 0.4, ctx)?.unwrap_or(0.0);
            let alpha = eval_alpha(alpha_val, ctx)?;
            Some(EvaluatedColor::Oklab { l, a, b, alpha })
        }
        "oklch" => {
            if matches!(flat.first(), Some(CssValue::Ident(s)) if s.eq_ignore_ascii_case("from")) {
                return eval_relative_oklch(&flat[1..], ctx);
            }
            let (ch, alpha_val) = split_slash_alpha(&flat)?;
            if ch.len() != 3 {
                return None;
            }
            let l = eval_percent_or_number(ch[0], 1.0, ctx)?
                .unwrap_or(0.0)
                .clamp(0.0, 1.0);
            let c = eval_oklch_chroma(ch[1], ctx)?.unwrap_or(0.0).max(0.0);
            let h = eval_angle_deg(ch[2], ctx)?;
            let alpha = eval_alpha(alpha_val, ctx)?;
            Some(EvaluatedColor::Oklch {
                l,
                c,
                h: h.map(normalize_hue),
                alpha,
            })
        }
        "lab" => {
            let (ch, alpha_val) = split_slash_alpha(&flat)?;
            if ch.len() != 3 {
                return None;
            }
            let l = eval_percent_or_number(ch[0], 100.0, ctx)?
                .unwrap_or(0.0)
                .clamp(0.0, 100.0);
            let a = eval_signed_range(ch[1], 125.0, ctx)?.unwrap_or(0.0);
            let b = eval_signed_range(ch[2], 125.0, ctx)?.unwrap_or(0.0);
            let alpha = eval_alpha(alpha_val, ctx)?;
            Some(EvaluatedColor::Lab { l, a, b, alpha })
        }
        "lch" => {
            let (ch, alpha_val) = split_slash_alpha(&flat)?;
            if ch.len() != 3 {
                return None;
            }
            let l = eval_percent_or_number(ch[0], 100.0, ctx)?
                .unwrap_or(0.0)
                .clamp(0.0, 100.0);
            let c = eval_percent_or_number(ch[1], 150.0, ctx)?
                .unwrap_or(0.0)
                .max(0.0);
            let h = eval_angle_deg(ch[2], ctx)?;
            let alpha = eval_alpha(alpha_val, ctx)?;
            Some(EvaluatedColor::Lch {
                l,
                c,
                h: h.map(normalize_hue),
                alpha,
            })
        }
        "hwb" => {
            let (ch, alpha_val) = split_slash_alpha(&flat)?;
            if ch.len() != 3 {
                return None;
            }
            let h = eval_angle_deg(ch[0], ctx)?.unwrap_or(0.0);
            let w = eval_percent_or_number(ch[1], 100.0, ctx)?
                .unwrap_or(0.0)
                .clamp(0.0, 1.0);
            let bk = eval_percent_or_number(ch[2], 100.0, ctx)?
                .unwrap_or(0.0)
                .clamp(0.0, 1.0);
            let alpha = eval_alpha(alpha_val, ctx)?;
            let (r, g, b) = hwb_to_srgb(h, w, bk);
            Some(EvaluatedColor::Srgb { r, g, b, alpha })
        }
        "rgb" | "rgba" if matches!(flat.first(), Some(CssValue::Ident(s)) if s.eq_ignore_ascii_case("from")) => {
            eval_relative_rgb(&flat[1..], ctx)
        }
        "color" => {
            let (ch, alpha_val) = split_slash_alpha(&flat)?;
            if ch.len() != 4 {
                return None;
            }
            let CssValue::Ident(space_name) = ch[0] else {
                return None;
            };
            let space = ColorSpace::from_css(space_name)?;
            let c1 = eval_percent_or_number(ch[1], 1.0, ctx)?.unwrap_or(0.0);
            let c2 = eval_percent_or_number(ch[2], 1.0, ctx)?.unwrap_or(0.0);
            let c3 = eval_percent_or_number(ch[3], 1.0, ctx)?.unwrap_or(0.0);
            let alpha = eval_alpha(alpha_val, ctx)?;
            let (lr, lg, lb) = space_to_linear_srgb(space, c1, c2, c3);
            let (ol, oa, ob) = linear_srgb_to_oklab(lr, lg, lb);
            Some(EvaluatedColor::Oklab {
                l: ol,
                a: oa,
                b: ob,
                alpha,
            })
        }
        _ => None,
    }
}

fn eval_relative_rgb(rest: &[&CssValue], ctx: &ColorEvalCtx) -> Option<EvaluatedColor> {
    if rest.len() < 4 {
        return None;
    }
    let origin = eval_css_color(rest[0], ctx)?;
    let (or, og, ob, oa) = to_srgb_tuple(origin);
    let (ch, alpha_val) = split_slash_alpha(&rest[1..])?;
    if ch.len() != 3 {
        return None;
    }
    let resolve_ch = |v: &CssValue, max: f64| -> Option<f64> {
        match v {
            CssValue::Ident(k) if k.eq_ignore_ascii_case("r") => Some(or),
            CssValue::Ident(k) if k.eq_ignore_ascii_case("g") => Some(og),
            CssValue::Ident(k) if k.eq_ignore_ascii_case("b") => Some(ob),
            CssValue::Ident(k) if k.eq_ignore_ascii_case("alpha") => Some(oa),
            other => eval_channel_01(other, max, ctx).map(|o| o.unwrap_or(0.0)),
        }
    };
    let r = resolve_ch(ch[0], 255.0)?.clamp(0.0, 1.0);
    let g = resolve_ch(ch[1], 255.0)?.clamp(0.0, 1.0);
    let b = resolve_ch(ch[2], 255.0)?.clamp(0.0, 1.0);
    let alpha = match alpha_val {
        None => oa,
        Some(CssValue::Ident(k)) if k.eq_ignore_ascii_case("alpha") => oa,
        Some(other) => eval_alpha(Some(other), ctx)?,
    };
    Some(EvaluatedColor::Srgb { r, g, b, alpha })
}

fn eval_relative_oklab(rest: &[&CssValue], ctx: &ColorEvalCtx) -> Option<EvaluatedColor> {
    if rest.len() < 4 {
        return None;
    }
    let origin = eval_css_color(rest[0], ctx)?;
    let (ol, oa, ob, oalpha) = to_oklab_tuple(origin);
    let (ch, alpha_val) = split_slash_alpha(&rest[1..])?;
    if ch.len() != 3 {
        return None;
    }
    let resolve_ok = |v: &CssValue, pct_ref: f64| -> Option<f64> {
        match v {
            CssValue::Ident(k) if k.eq_ignore_ascii_case("l") => Some(ol),
            CssValue::Ident(k) if k.eq_ignore_ascii_case("a") => Some(oa),
            CssValue::Ident(k) if k.eq_ignore_ascii_case("b") => Some(ob),
            other => eval_signed_range(other, pct_ref, ctx).map(|o| o.unwrap_or(0.0)),
        }
    };
    let l = resolve_ok(ch[0], 1.0)?.clamp(0.0, 1.0);
    let a = resolve_ok(ch[1], 0.4)?;
    let b = resolve_ok(ch[2], 0.4)?;
    let alpha = match alpha_val {
        None => oalpha,
        Some(CssValue::Ident(k)) if k.eq_ignore_ascii_case("alpha") => oalpha,
        Some(other) => eval_alpha(Some(other), ctx)?,
    };
    Some(EvaluatedColor::Oklab { l, a, b, alpha })
}

fn eval_relative_oklch(rest: &[&CssValue], ctx: &ColorEvalCtx) -> Option<EvaluatedColor> {
    if rest.len() < 4 {
        return None;
    }
    let origin = eval_css_color(rest[0], ctx)?;
    let (ol, oc, oh, oalpha) = to_oklch_tuple(origin);
    let (ch, alpha_val) = split_slash_alpha(&rest[1..])?;
    if ch.len() != 3 {
        return None;
    }
    let l = match ch[0] {
        CssValue::Ident(k) if k.eq_ignore_ascii_case("l") => ol,
        other => eval_percent_or_number(other, 1.0, ctx)?.unwrap_or(0.0),
    }
    .clamp(0.0, 1.0);
    let c = match ch[1] {
        CssValue::Ident(k) if k.eq_ignore_ascii_case("c") => oc,
        other => eval_oklch_chroma(other, ctx)?.unwrap_or(0.0),
    }
    .max(0.0);
    let h = match ch[2] {
        CssValue::Ident(k) if k.eq_ignore_ascii_case("h") => oh,
        other => eval_angle_deg(other, ctx)?.map(normalize_hue),
    };
    let alpha = match alpha_val {
        None => oalpha,
        Some(CssValue::Ident(k)) if k.eq_ignore_ascii_case("alpha") => oalpha,
        Some(other) => eval_alpha(Some(other), ctx)?,
    };
    Some(EvaluatedColor::Oklch { l, c, h, alpha })
}

/// CSS Color 5 `color-mix()` 求值（预乘 alpha、alpha 倍率、缺失分量继承与极坐标色相插值）。
fn eval_color_mix(
    space: ColorSpace,
    hue_method: Option<HueInterpolationMethod>,
    left: &ColorMixStop,
    right: &ColorMixStop,
    ctx: &ColorEvalCtx,
) -> Option<EvaluatedColor> {
    let c1 = eval_css_color(&left.color, ctx)?;
    let c2 = eval_css_color(&right.color, ctx)?;
    let p1_raw = match &left.percentage {
        Some(v) => Some(eval_mix_percentage(v, ctx)?),
        None => None,
    };
    let p2_raw = match &right.percentage {
        Some(v) => Some(eval_mix_percentage(v, ctx)?),
        None => None,
    };
    // CSS Color 5 百分比归一化规则
    let (p1, p2) = match (p1_raw, p2_raw) {
        (None, None) => (50.0, 50.0),
        (Some(a), None) => (a, 100.0 - a),
        (None, Some(b)) => (100.0 - b, b),
        (Some(a), Some(b)) => (a, b),
    };
    if !(0.0..=100.0).contains(&p1) || !(0.0..=100.0).contains(&p2) {
        return None;
    }
    let sum = p1 + p2;
    if sum <= 0.0 || !sum.is_finite() {
        return None;
    }
    let (w1, w2, alpha_mult) = if sum < 100.0 {
        (p1 / sum, p2 / sum, sum / 100.0)
    } else {
        (p1 / sum, p2 / sum, 1.0)
    };

    let (mut comps1, a1) = to_space_components(c1, space);
    let (mut comps2, a2) = to_space_components(c2, space);

    // 缺失/无力分量在预乘前从另一侧继承（CSS Color 4 插值规则）
    for i in 0..3 {
        match (comps1[i], comps2[i]) {
            (None, Some(v)) => comps1[i] = Some(v),
            (Some(v), None) => comps2[i] = Some(v),
            _ => {}
        }
    }

    let hue_idx = polar_hue_index(space);
    let method = hue_method.unwrap_or(HueInterpolationMethod::Shorter);
    let interp_alpha = (w1 * a1 + w2 * a2).clamp(0.0, 1.0);
    let final_alpha = (interp_alpha * alpha_mult).clamp(0.0, 1.0);

    let mut out = [0.0f64; 3];
    for i in 0..3 {
        let v1 = comps1[i].unwrap_or(0.0);
        let v2 = comps2[i].unwrap_or(0.0);
        if Some(i) == hue_idx {
            // 极坐标色相分量不参与 alpha 预乘，按指定色相插值方向计算。
            out[i] = interpolate_hue(v1, v2, w2, method);
        } else if interp_alpha <= 1e-12 {
            // 两侧均完全透明时退回非预乘插值，避免 0/0 产生 NaN。
            out[i] = w1 * v1 + w2 * v2;
        } else {
            out[i] = (w1 * a1 * v1 + w2 * a2 * v2) / interp_alpha;
        }
    }

    Some(from_space_components(space, out, final_alpha))
}

fn eval_mix_percentage(val: &CssValue, ctx: &ColorEvalCtx) -> Option<f64> {
    match eval_css_qty(val, &ctx.calc)? {
        super::calc_eval::EvalQty::Percent(p) if p.is_finite() => Some(p),
        _ => None,
    }
}

fn polar_hue_index(space: ColorSpace) -> Option<usize> {
    match space {
        ColorSpace::Oklch | ColorSpace::Lch => Some(2),
        ColorSpace::Hsl | ColorSpace::Hwb => Some(0),
        _ => None,
    }
}

fn normalize_hue(deg: f64) -> f64 {
    let m = deg.rem_euclid(360.0);
    if (m - 360.0).abs() < 1e-9 || m.abs() < 1e-9 {
        0.0
    } else {
        m
    }
}

fn interpolate_hue(h1: f64, h2: f64, t: f64, method: HueInterpolationMethod) -> f64 {
    let mut a = normalize_hue(h1);
    let mut b = normalize_hue(h2);
    let diff = b - a;
    match method {
        HueInterpolationMethod::Shorter => {
            if diff > 180.0 {
                a += 360.0;
            } else if diff < -180.0 {
                b += 360.0;
            }
        }
        HueInterpolationMethod::Longer => {
            if diff > 0.0 && diff < 180.0 {
                a += 360.0;
            } else if diff > -180.0 && diff <= 0.0 {
                b += 360.0;
            }
        }
        HueInterpolationMethod::Increasing => {
            if b < a {
                b += 360.0;
            }
        }
        HueInterpolationMethod::Decreasing => {
            if a < b {
                a += 360.0;
            }
        }
    }
    normalize_hue(a + (b - a) * t)
}

fn to_space_components(c: EvaluatedColor, space: ColorSpace) -> ([Option<f64>; 3], f64) {
    let a = c.alpha();
    match space {
        ColorSpace::Srgb => {
            let (r, g, b, _) = to_srgb_tuple(c);
            ([Some(r), Some(g), Some(b)], a)
        }
        ColorSpace::SrgbLinear => {
            let (r, g, b) = to_linear_srgb_tuple(c);
            ([Some(r), Some(g), Some(b)], a)
        }
        ColorSpace::Oklab => {
            let (l, oa, ob, _) = to_oklab_tuple(c);
            ([Some(l), Some(oa), Some(ob)], a)
        }
        ColorSpace::Oklch => {
            let (l, ch, h, _) = to_oklch_tuple(c);
            ([Some(l), Some(ch), h], a)
        }
        ColorSpace::Lab => {
            let (l, la, lb) = to_lab_tuple(c);
            ([Some(l), Some(la), Some(lb)], a)
        }
        ColorSpace::Lch => {
            let (l, la, lb) = to_lab_tuple(c);
            let ch = la.hypot(lb);
            let h = if ch < 1e-6 {
                None
            } else {
                Some(normalize_hue(lb.atan2(la).to_degrees()))
            };
            ([Some(l), Some(ch), h], a)
        }
        ColorSpace::Hsl => {
            let (r, g, b, _) = to_srgb_tuple(c);
            let (h, s, l) = srgb_to_hsl(r, g, b);
            ([h, Some(s), Some(l)], a)
        }
        ColorSpace::Hwb => {
            let (r, g, b, _) = to_srgb_tuple(c);
            let (h, w, bk) = srgb_to_hwb(r, g, b);
            ([h, Some(w), Some(bk)], a)
        }
        ColorSpace::DisplayP3
        | ColorSpace::A98Rgb
        | ColorSpace::ProphotoRgb
        | ColorSpace::Rec2020
        | ColorSpace::Xyz
        | ColorSpace::XyzD50
        | ColorSpace::XyzD65 => {
            let (lr, lg, lb) = to_linear_srgb_tuple(c);
            let (c1, c2, c3) = linear_srgb_to_space(space, lr, lg, lb);
            ([Some(c1), Some(c2), Some(c3)], a)
        }
    }
}

fn from_space_components(space: ColorSpace, c: [f64; 3], alpha: f64) -> EvaluatedColor {
    match space {
        ColorSpace::Srgb => EvaluatedColor::Srgb {
            r: c[0].clamp(0.0, 1.0),
            g: c[1].clamp(0.0, 1.0),
            b: c[2].clamp(0.0, 1.0),
            alpha,
        },
        ColorSpace::SrgbLinear => EvaluatedColor::Srgb {
            r: encode_srgb_channel(c[0]).clamp(0.0, 1.0),
            g: encode_srgb_channel(c[1]).clamp(0.0, 1.0),
            b: encode_srgb_channel(c[2]).clamp(0.0, 1.0),
            alpha,
        },
        ColorSpace::Oklab => EvaluatedColor::Oklab {
            l: c[0],
            a: c[1],
            b: c[2],
            alpha,
        },
        ColorSpace::Oklch => EvaluatedColor::Oklch {
            l: c[0],
            c: c[1].max(0.0),
            h: Some(normalize_hue(c[2])),
            alpha,
        },
        ColorSpace::Lab => EvaluatedColor::Lab {
            l: c[0],
            a: c[1],
            b: c[2],
            alpha,
        },
        ColorSpace::Lch => EvaluatedColor::Lch {
            l: c[0],
            c: c[1].max(0.0),
            h: Some(normalize_hue(c[2])),
            alpha,
        },
        ColorSpace::Hsl => {
            let (r, g, b) = hsl_to_srgb(c[0], c[1].clamp(0.0, 1.0), c[2].clamp(0.0, 1.0));
            EvaluatedColor::Srgb { r, g, b, alpha }
        }
        ColorSpace::Hwb => {
            let (r, g, b) = hwb_to_srgb(c[0], c[1].clamp(0.0, 1.0), c[2].clamp(0.0, 1.0));
            EvaluatedColor::Srgb { r, g, b, alpha }
        }
        _ => {
            let (lr, lg, lb) = space_to_linear_srgb(space, c[0], c[1], c[2]);
            let (ol, oa, ob) = linear_srgb_to_oklab(lr, lg, lb);
            EvaluatedColor::Oklab {
                l: ol,
                a: oa,
                b: ob,
                alpha,
            }
        }
    }
}

fn to_linear_srgb_tuple(c: EvaluatedColor) -> (f64, f64, f64) {
    match c {
        EvaluatedColor::Srgb { r, g, b, .. } => (
            decode_srgb_channel(r),
            decode_srgb_channel(g),
            decode_srgb_channel(b),
        ),
        EvaluatedColor::Oklab { l, a, b, .. } => oklab_to_linear_srgb(l, a, b),
        EvaluatedColor::Oklch { l, c, h, .. } => {
            let rad = h.unwrap_or(0.0).to_radians();
            oklab_to_linear_srgb(l, c * rad.cos(), c * rad.sin())
        }
        EvaluatedColor::Lab { l, a, b, .. } => lab_to_linear_srgb(l, a, b),
        EvaluatedColor::Lch { l, c, h, .. } => {
            let rad = h.unwrap_or(0.0).to_radians();
            lab_to_linear_srgb(l, c * rad.cos(), c * rad.sin())
        }
        EvaluatedColor::System(_, rgba) => {
            let [r, g, b, _] = rgba.0;
            (
                decode_srgb_channel(f64::from(r) / 255.0),
                decode_srgb_channel(f64::from(g) / 255.0),
                decode_srgb_channel(f64::from(b) / 255.0),
            )
        }
    }
}

fn to_srgb_tuple(c: EvaluatedColor) -> (f64, f64, f64, f64) {
    match c {
        EvaluatedColor::Srgb { r, g, b, alpha } => (r, g, b, alpha),
        EvaluatedColor::System(_, rgba) => (
            f64::from(rgba.0[0]) / 255.0,
            f64::from(rgba.0[1]) / 255.0,
            f64::from(rgba.0[2]) / 255.0,
            f64::from(rgba.0[3]) / 255.0,
        ),
        other => {
            let (lr, lg, lb) = to_linear_srgb_tuple(other);
            (
                encode_srgb_channel(lr),
                encode_srgb_channel(lg),
                encode_srgb_channel(lb),
                other.alpha(),
            )
        }
    }
}

fn to_oklab_tuple(c: EvaluatedColor) -> (f64, f64, f64, f64) {
    match c {
        EvaluatedColor::Oklab { l, a, b, alpha } => (l, a, b, alpha),
        EvaluatedColor::Oklch { l, c, h, alpha } => {
            let rad = h.unwrap_or(0.0).to_radians();
            (l, c * rad.cos(), c * rad.sin(), alpha)
        }
        other => {
            let (lr, lg, lb) = to_linear_srgb_tuple(other);
            let (l, a, b) = linear_srgb_to_oklab(lr, lg, lb);
            (l, a, b, other.alpha())
        }
    }
}

fn to_oklch_tuple(c: EvaluatedColor) -> (f64, f64, Option<f64>, f64) {
    match c {
        EvaluatedColor::Oklch { l, c, h, alpha } => {
            let hue = if c < 1e-6 { None } else { h };
            (l, c, hue, alpha)
        }
        other => {
            let (l, a, b, alpha) = to_oklab_tuple(other);
            let ch = a.hypot(b);
            let h = if ch < 1e-6 {
                None
            } else {
                Some(normalize_hue(b.atan2(a).to_degrees()))
            };
            (l, ch, h, alpha)
        }
    }
}

fn to_lab_tuple(c: EvaluatedColor) -> (f64, f64, f64) {
    match c {
        EvaluatedColor::Lab { l, a, b, .. } => (l, a, b),
        EvaluatedColor::Lch { l, c, h, .. } => {
            let rad = h.unwrap_or(0.0).to_radians();
            (l, c * rad.cos(), c * rad.sin())
        }
        other => {
            let (lr, lg, lb) = to_linear_srgb_tuple(other);
            linear_srgb_to_lab(lr, lg, lb)
        }
    }
}

fn linear_srgb_to_xyz_d65(r: f64, g: f64, b: f64) -> (f64, f64, f64) {
    (
        0.4123907992659595 * r + 0.357584339383878 * g + 0.1804807884018343 * b,
        0.21263900587151036 * r + 0.715168678767756 * g + 0.07219231536073371 * b,
        0.01933081871559185 * r + 0.11919477979462599 * g + 0.9505321522496607 * b,
    )
}

fn xyz_d65_to_linear_srgb(x: f64, y: f64, z: f64) -> (f64, f64, f64) {
    (
        3.2409699419045213 * x - 1.5373831775700935 * y - 0.4986107602930033 * z,
        -0.9692436362808798 * x + 1.8759675015077206 * y + 0.04155505740717561 * z,
        0.05563007969699361 * x - 0.20397695888897657 * y + 1.0569715142428786 * z,
    )
}

fn xyz_d65_to_d50(x: f64, y: f64, z: f64) -> (f64, f64, f64) {
    (
        1.0479298208405488 * x + 0.022946793341019088 * y - 0.05019222954313557 * z,
        0.029627815688159344 * x + 0.990434484573249 * y - 0.01707382502938514 * z,
        -0.009243058152591178 * x + 0.015055144896577895 * y + 0.7518742899580008 * z,
    )
}

fn xyz_d50_to_d65(x: f64, y: f64, z: f64) -> (f64, f64, f64) {
    (
        0.9554734527042182 * x - 0.023098536874261423 * y + 0.0632593086610217 * z,
        -0.028369706963208136 * x + 1.0099954580058226 * y + 0.021041398966943008 * z,
        0.012314001688319899 * x - 0.020507696433477912 * y + 1.3303659366080753 * z,
    )
}

fn linear_srgb_to_lab(r: f64, g: f64, b: f64) -> (f64, f64, f64) {
    let (xd65, yd65, zd65) = linear_srgb_to_xyz_d65(r, g, b);
    let (x, y, z) = xyz_d65_to_d50(xd65, yd65, zd65);
    const D50: (f64, f64, f64) = (0.3457 / 0.3585, 1.0, (1.0 - 0.3457 - 0.3585) / 0.3585);
    let f = |t: f64| -> f64 {
        const E: f64 = 216.0 / 24389.0;
        const K: f64 = 24389.0 / 27.0;
        if t > E {
            t.cbrt()
        } else {
            (K * t + 16.0) / 116.0
        }
    };
    let fx = f(x / D50.0);
    let fy = f(y / D50.1);
    let fz = f(z / D50.2);
    (116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz))
}

fn lab_to_linear_srgb(l: f64, a: f64, b: f64) -> (f64, f64, f64) {
    const E: f64 = 216.0 / 24389.0;
    const K: f64 = 24389.0 / 27.0;
    const D50: (f64, f64, f64) = (0.3457 / 0.3585, 1.0, (1.0 - 0.3457 - 0.3585) / 0.3585);
    let f1 = (l + 16.0) / 116.0;
    let f0 = a / 500.0 + f1;
    let f2 = f1 - b / 200.0;
    let x = if f0.powi(3) > E {
        f0.powi(3)
    } else {
        (116.0 * f0 - 16.0) / K
    } * D50.0;
    let y = if l > K * E {
        ((l + 16.0) / 116.0).powi(3)
    } else {
        l / K
    } * D50.1;
    let z = if f2.powi(3) > E {
        f2.powi(3)
    } else {
        (116.0 * f2 - 16.0) / K
    } * D50.2;
    let (xd65, yd65, zd65) = xyz_d50_to_d65(x, y, z);
    xyz_d65_to_linear_srgb(xd65, yd65, zd65)
}

fn linear_srgb_to_space(space: ColorSpace, r: f64, g: f64, b: f64) -> (f64, f64, f64) {
    let (x, y, z) = linear_srgb_to_xyz_d65(r, g, b);
    match space {
        ColorSpace::Xyz | ColorSpace::XyzD65 => (x, y, z),
        ColorSpace::XyzD50 => xyz_d65_to_d50(x, y, z),
        ColorSpace::DisplayP3 => {
            let pr = 2.493496911941425 * x - 0.9313836179191239 * y - 0.40271078445071684 * z;
            let pg = -0.8294889695615747 * x + 1.9103667568403185 * y + 0.03354242343892891 * z;
            let pb = 0.03584583024378447 * x - 0.07617238926804182 * y + 0.9568845240076872 * z;
            (
                encode_srgb_channel(pr),
                encode_srgb_channel(pg),
                encode_srgb_channel(pb),
            )
        }
        _ => (r, g, b),
    }
}

fn space_to_linear_srgb(space: ColorSpace, c1: f64, c2: f64, c3: f64) -> (f64, f64, f64) {
    match space {
        ColorSpace::Srgb => (
            decode_srgb_channel(c1),
            decode_srgb_channel(c2),
            decode_srgb_channel(c3),
        ),
        ColorSpace::SrgbLinear => (c1, c2, c3),
        ColorSpace::Xyz | ColorSpace::XyzD65 => xyz_d65_to_linear_srgb(c1, c2, c3),
        ColorSpace::XyzD50 => {
            let (xd, yd, zd) = xyz_d50_to_d65(c1, c2, c3);
            xyz_d65_to_linear_srgb(xd, yd, zd)
        }
        ColorSpace::DisplayP3 => {
            let r = decode_srgb_channel(c1);
            let g = decode_srgb_channel(c2);
            let b = decode_srgb_channel(c3);
            let x = 0.4865709486482162 * r + 0.26566769316909306 * g + 0.1982172852343625 * b;
            let y = 0.2289745640697488 * r + 0.6917385218365064 * g + 0.079286914093745 * b;
            let z = 0.0 * r + 0.04511338185890264 * g + 1.043944368900976 * b;
            xyz_d65_to_linear_srgb(x, y, z)
        }
        _ => (c1, c2, c3),
    }
}

fn hsl_to_srgb(h: f64, s: f64, l: f64) -> (f64, f64, f64) {
    let h = normalize_hue(h);
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c / 2.0;
    let (r1, g1, b1) = if h < 60.0 {
        (c, x, 0.0)
    } else if h < 120.0 {
        (x, c, 0.0)
    } else if h < 180.0 {
        (0.0, c, x)
    } else if h < 240.0 {
        (0.0, x, c)
    } else if h < 300.0 {
        (x, 0.0, c)
    } else {
        (c, 0.0, x)
    };
    (r1 + m, g1 + m, b1 + m)
}

fn srgb_to_hsl(r: f64, g: f64, b: f64) -> (Option<f64>, f64, f64) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    let d = max - min;
    if d.abs() < 1e-9 {
        return (None, 0.0, l);
    }
    let s = d / (1.0 - (2.0 * l - 1.0).abs());
    let h = if (max - r).abs() < 1e-9 {
        60.0 * (((g - b) / d) % 6.0)
    } else if (max - g).abs() < 1e-9 {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    (Some(normalize_hue(h)), s, l)
}

fn hwb_to_srgb(h: f64, w: f64, bk: f64) -> (f64, f64, f64) {
    if w + bk >= 1.0 {
        let gray = w / (w + bk);
        return (gray, gray, gray);
    }
    let (r, g, b) = hsl_to_srgb(h, 1.0, 0.5);
    let factor = 1.0 - w - bk;
    (r * factor + w, g * factor + w, b * factor + w)
}

fn srgb_to_hwb(r: f64, g: f64, b: f64) -> (Option<f64>, f64, f64) {
    let (h, _, _) = srgb_to_hsl(r, g, b);
    let w = r.min(g).min(b);
    let bk = 1.0 - r.max(g).max(b);
    let hue = if w + bk >= 1.0 - 1e-9 { None } else { h };
    (hue, w, bk)
}

fn eval_channel_01(val: &CssValue, max_num: f64, ctx: &ColorEvalCtx) -> Option<Option<f64>> {
    if matches!(val, CssValue::Ident(s) if s.eq_ignore_ascii_case("none")) {
        return Some(None);
    }
    match eval_css_qty(val, &ctx.calc)? {
        super::calc_eval::EvalQty::Number(n) => Some(Some(n / max_num)),
        super::calc_eval::EvalQty::Percent(p) => Some(Some(p / 100.0)),
        _ => None,
    }
}

fn eval_percent_or_number(
    val: &CssValue,
    percent_100: f64,
    ctx: &ColorEvalCtx,
) -> Option<Option<f64>> {
    if matches!(val, CssValue::Ident(s) if s.eq_ignore_ascii_case("none")) {
        return Some(None);
    }
    match eval_css_qty(val, &ctx.calc)? {
        super::calc_eval::EvalQty::Number(n) => Some(Some(n)),
        super::calc_eval::EvalQty::Percent(p) => Some(Some(p * percent_100 / 100.0)),
        _ => None,
    }
}

fn eval_oklch_chroma(val: &CssValue, ctx: &ColorEvalCtx) -> Option<Option<f64>> {
    if matches!(val, CssValue::Ident(s) if s.eq_ignore_ascii_case("none")) {
        return Some(None);
    }
    match eval_css_qty(val, &ctx.calc)? {
        super::calc_eval::EvalQty::Number(n) => Some(Some(n)),
        super::calc_eval::EvalQty::Percent(p) => Some(Some(p * 0.4 / 100.0)),
        _ => None,
    }
}

fn eval_signed_range(val: &CssValue, ref_100: f64, ctx: &ColorEvalCtx) -> Option<Option<f64>> {
    eval_percent_or_number(val, ref_100, ctx)
}

fn eval_angle_deg(val: &CssValue, ctx: &ColorEvalCtx) -> Option<Option<f64>> {
    if matches!(val, CssValue::Ident(s) if s.eq_ignore_ascii_case("none")) {
        return Some(None);
    }
    match val {
        CssValue::Dimension {
            value,
            unit: Unit::Deg,
        } => Some(Some(*value)),
        CssValue::Dimension {
            value,
            unit: Unit::Rad,
        } => Some(Some(value.to_degrees())),
        CssValue::Dimension {
            value,
            unit: Unit::Turn,
        } => Some(Some(value * 360.0)),
        CssValue::Dimension {
            value,
            unit: Unit::Grad,
        } => Some(Some(value * 0.9)),
        _ => match eval_css_qty(val, &ctx.calc)? {
            super::calc_eval::EvalQty::Number(n) => Some(Some(n)),
            super::calc_eval::EvalQty::Deg(d) => Some(Some(d)),
            _ => None,
        },
    }
}

fn eval_alpha(val: Option<&CssValue>, ctx: &ColorEvalCtx) -> Option<f64> {
    let Some(v) = val else {
        return Some(1.0);
    };
    if matches!(v, CssValue::Ident(s) if s.eq_ignore_ascii_case("none")) {
        return Some(0.0);
    }
    match eval_css_qty(v, &ctx.calc)? {
        super::calc_eval::EvalQty::Number(n) => Some(n.clamp(0.0, 1.0)),
        super::calc_eval::EvalQty::Percent(p) => Some((p / 100.0).clamp(0.0, 1.0)),
        _ => None,
    }
}

fn flatten_space_args(args: &[CssValue]) -> Vec<&CssValue> {
    let mut out = Vec::new();
    for a in args {
        if let CssValue::List {
            separator: ListSeparator::Space,
            items,
        } = a
        {
            for item in items {
                out.push(item);
            }
        } else {
            out.push(a);
        }
    }
    out
}

fn split_slash_alpha<'a>(
    items: &[&'a CssValue],
) -> Option<(Vec<&'a CssValue>, Option<&'a CssValue>)> {
    if let Some(pos) = items.iter().position(|v| matches!(v, CssValue::Delim('/'))) {
        if pos + 2 != items.len() {
            return None;
        }
        Some((items[..pos].to_vec(), Some(items[pos + 1])))
    } else {
        Some((items.to_vec(), None))
    }
}
