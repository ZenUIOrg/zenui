//! CSS Color 4/5 颜色空间矩阵、色域映射、缺失分量（`none`）继承与规范序列化。
//!
//! 统一通过 XYZ-D65（及 Bradford D50/D65 色适应）实现 `srgb`、`srgb-linear`、`display-p3`、
//! `a98-rgb`、`prophoto-rgb`、`rec2020`、`xyz-d50`、`xyz-d65`、`lab`、`lch`、`oklab`、`oklch`、
//! `hsl` 与 `hwb` 之间的全精度转换，并在转换与插值期间严格遵循 CSS Color 4 同类缺失分量传递。

use zenui_css_value_parse::value::{ColorSpace, HueInterpolationMethod};

use crate::theme::oklch::{
    channel_to_byte, decode_srgb_channel, encode_srgb_channel, linear_srgb_to_oklab,
    oklab_to_linear_srgb,
};

use super::types::{ColorRgba, MathF64};
use super::value::CascadeSystemColor;

/// 内部全精度颜色空间标签。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum EvalColorSpace {
    /// 传统 sRGB（hex/命名色/无 `none` 的 `rgb()`/`hsl()`/`hwb()`），序列化为 `rgb(...)`/`rgba(...)`。
    LegacySrgb,
    /// CSS Color 4 `color(srgb ...)`（含 `none` 分量、相对色或 `color-mix(in srgb, ...)` 结果）。
    Srgb,
    /// `color(srgb-linear ...)`
    SrgbLinear,
    /// `color(display-p3 ...)`
    DisplayP3,
    /// `color(a98-rgb ...)`
    A98Rgb,
    /// `color(prophoto-rgb ...)`
    ProphotoRgb,
    /// `color(rec2020 ...)`
    Rec2020,
    /// `color(xyz-d50 ...)`
    XyzD50,
    /// `color(xyz-d65 ...)`
    XyzD65,
    /// `oklab(...)`
    Oklab,
    /// `oklch(...)`
    Oklch,
    /// `lab(...)`
    Lab,
    /// `lch(...)`
    Lch,
    /// `hsl(...)`（保留缺失分量 `none`，无 `none` 时对外按传统 sRGB 序列化）。
    Hsl,
    /// `hwb(...)`（保留缺失分量 `none`，无 `none` 时对外按传统 sRGB 序列化）。
    Hwb,
}

impl EvalColorSpace {
    /// 转为 CSS `color(<space> ...)` 或插值空间名（规范短横线写法）。
    pub(crate) const fn color_fn_name(self) -> Option<&'static str> {
        match self {
            Self::Srgb => Some("srgb"),
            Self::SrgbLinear => Some("srgb-linear"),
            Self::DisplayP3 => Some("display-p3"),
            Self::A98Rgb => Some("a98-rgb"),
            Self::ProphotoRgb => Some("prophoto-rgb"),
            Self::Rec2020 => Some("rec2020"),
            Self::XyzD50 => Some("xyz-d50"),
            Self::XyzD65 => Some("xyz-d65"),
            _ => None,
        }
    }

    /// 从 CSS `ColorSpace` 映射到 `EvalColorSpace`。
    pub(crate) const fn from_css_space(space: ColorSpace) -> Self {
        match space {
            ColorSpace::Srgb => Self::Srgb,
            ColorSpace::SrgbLinear => Self::SrgbLinear,
            ColorSpace::DisplayP3 => Self::DisplayP3,
            ColorSpace::A98Rgb => Self::A98Rgb,
            ColorSpace::ProphotoRgb => Self::ProphotoRgb,
            ColorSpace::Rec2020 => Self::Rec2020,
            ColorSpace::Xyz | ColorSpace::XyzD65 => Self::XyzD65,
            ColorSpace::XyzD50 => Self::XyzD50,
            ColorSpace::Oklab => Self::Oklab,
            ColorSpace::Oklch => Self::Oklch,
            ColorSpace::Lab => Self::Lab,
            ColorSpace::Lch => Self::Lch,
            ColorSpace::Hsl => Self::Hsl,
            ColorSpace::Hwb => Self::Hwb,
        }
    }
}

/// 确定性全精度颜色快照（`Copy + Eq + Hash`，供 `ComputedStyle` 与 `Inherited` 无损传递 `currentColor`
/// 及相对色基准，避免经显示字符串回解析造成微小分量丢失）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ExactColor {
    Color {
        space: EvalColorSpace,
        channels: [Option<MathF64>; 3],
        alpha: Option<MathF64>,
    },
    System(CascadeSystemColor, ColorRgba),
}

impl ExactColor {
    pub(crate) fn to_evaluated(self) -> EvaluatedColor {
        match self {
            Self::Color {
                space,
                channels,
                alpha,
            } => EvaluatedColor::Color {
                space,
                channels: [
                    channels[0].map(MathF64::to_f64),
                    channels[1].map(MathF64::to_f64),
                    channels[2].map(MathF64::to_f64),
                ],
                alpha: alpha.map(MathF64::to_f64),
            },
            Self::System(sys, rgba) => EvaluatedColor::System(sys, rgba),
        }
    }
}

/// 解析求值后的全精度颜色（保留原始空间与 `none` 缺失分量语义）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum EvaluatedColor {
    /// 指定颜色空间内的三通道与 alpha（`None` 表示 CSS Color 4 `none` 缺失/无力分量）。
    Color {
        space: EvalColorSpace,
        channels: [Option<f64>; 3],
        alpha: Option<f64>,
    },
    /// 显式 CSS Color 4 系统色（在 `forced-colors: active` 下保留系统语义）。
    System(CascadeSystemColor, ColorRgba),
}

impl EvaluatedColor {
    /// 从 RGBA8 构造传统 sRGB 颜色。
    pub(crate) fn from_rgba8(rgba: ColorRgba) -> Self {
        let [r, g, b, a] = rgba.0;
        Self::Color {
            space: EvalColorSpace::LegacySrgb,
            channels: [
                Some(f64::from(r) / 255.0),
                Some(f64::from(g) / 255.0),
                Some(f64::from(b) / 255.0),
            ],
            alpha: Some(f64::from(a) / 255.0),
        }
    }

    /// 确定性色域映射并量化为 sRGB RGBA8（缺失分量与缺失 alpha 在绘制边界按 `0` 处理）。
    pub(crate) fn to_rgba8(self) -> ColorRgba {
        match self {
            Self::System(_, rgba) => rgba,
            Self::Color {
                space,
                channels,
                alpha,
            } => {
                let a = sanitize_bounded(alpha.unwrap_or(0.0), 0.0, 1.0);
                let c0 = channels[0].unwrap_or(0.0);
                let c1 = channels[1].unwrap_or(0.0);
                let c2 = channels[2].unwrap_or(0.0);
                match space {
                    EvalColorSpace::LegacySrgb | EvalColorSpace::Srgb => ColorRgba::new(
                        channel_to_byte(c0),
                        channel_to_byte(c1),
                        channel_to_byte(c2),
                        channel_to_byte(a),
                    ),
                    EvalColorSpace::Hsl => {
                        let (rb, gb, bb) = if channels.iter().all(Option::is_some)
                            && let Some(bytes) =
                                super::color_eval::hsl_to_legacy_srgb_bytes(c0, c1, c2)
                        {
                            bytes
                        } else {
                            let (r, g, b) = hsl_to_srgb(c0, c1 / 100.0, c2 / 100.0);
                            (channel_to_byte(r), channel_to_byte(g), channel_to_byte(b))
                        };
                        ColorRgba::new(rb, gb, bb, channel_to_byte(a))
                    }
                    EvalColorSpace::Hwb => {
                        let (rb, gb, bb) = if channels.iter().all(Option::is_some)
                            && let Some(bytes) =
                                super::color_eval::hwb_to_legacy_srgb_bytes(c0, c1, c2)
                        {
                            bytes
                        } else {
                            let (r, g, b) = hwb_to_srgb(c0, c1 / 100.0, c2 / 100.0);
                            (channel_to_byte(r), channel_to_byte(g), channel_to_byte(b))
                        };
                        ColorRgba::new(rb, gb, bb, channel_to_byte(a))
                    }
                    _ => {
                        let (lr, lg, lb) = to_linear_srgb_tuple(self);
                        ColorRgba::new(
                            channel_to_byte(encode_srgb_channel(lr.clamp(0.0, 1.0))),
                            channel_to_byte(encode_srgb_channel(lg.clamp(0.0, 1.0))),
                            channel_to_byte(encode_srgb_channel(lb.clamp(0.0, 1.0))),
                            channel_to_byte(a),
                        )
                    }
                }
            }
        }
    }

    /// 转为可放入 `ComputedStyle` / `Inherited` 的无损全精度快照。
    pub(crate) fn to_exact(self) -> ExactColor {
        match self {
            Self::Color {
                space,
                channels,
                alpha,
            } => ExactColor::Color {
                space,
                channels: [
                    channels[0].map(MathF64::from_f64),
                    channels[1].map(MathF64::from_f64),
                    channels[2].map(MathF64::from_f64),
                ],
                alpha: alpha.map(MathF64::from_f64),
            },
            Self::System(sys, rgba) => ExactColor::System(sys, rgba),
        }
    }

    /// 是否按传统 sRGB 语法序列化（供 CSS Images 4 渐变默认插值空间判定：`in srgb` vs `in oklab`）。
    pub(crate) fn is_legacy_srgb_serialization(self) -> bool {
        match self {
            Self::System(_, _) => true,
            Self::Color {
                space: EvalColorSpace::LegacySrgb,
                ..
            } => true,
            Self::Color {
                space: EvalColorSpace::Hsl | EvalColorSpace::Hwb,
                channels,
                alpha,
            } => channels.iter().all(Option::is_some) && alpha.is_some(),
            Self::Color { .. } => false,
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

    /// Alpha 通道（保留 `None` 缺失语义）。
    pub(crate) fn alpha_opt(self) -> Option<f64> {
        match self {
            Self::Color { alpha, .. } => alpha.map(|a| sanitize_bounded(a, 0.0, 1.0)),
            Self::System(_, rgba) => Some(f64::from(rgba.alpha()) / 255.0),
        }
    }

    /// 是否需要经 `color_css` 保留高精度/非传统 sRGB 文本以供继承。
    pub(crate) fn needs_exact_css_text(self) -> bool {
        match self {
            Self::System(_, _) => false,
            Self::Color {
                space: EvalColorSpace::LegacySrgb,
                ..
            } => false,
            Self::Color {
                space: EvalColorSpace::Hsl | EvalColorSpace::Hwb,
                channels,
                alpha,
            } => channels.iter().any(Option::is_none) || alpha.is_none(),
            Self::Color { .. } => true,
        }
    }

    /// 按浏览器 `getComputedStyle` 惯例格式化为 CSS Color 4 串。
    pub(crate) fn to_css_string(self) -> String {
        match self {
            Self::System(_, rgba) => Self::from_rgba8(rgba).to_css_string(),
            Self::Color {
                space: EvalColorSpace::LegacySrgb,
                channels,
                alpha,
            } => {
                let rb = channel_to_byte(channels[0].unwrap_or(0.0));
                let gb = channel_to_byte(channels[1].unwrap_or(0.0));
                let bb = channel_to_byte(channels[2].unwrap_or(0.0));
                super::color_eval::format_legacy_srgb(rb, gb, bb, alpha.unwrap_or(0.0))
            }
            Self::Color {
                space: EvalColorSpace::Hsl | EvalColorSpace::Hwb,
                channels,
                alpha,
            } => {
                let has_none = channels.iter().any(Option::is_none) || alpha.is_none();
                if !has_none {
                    let (c0, c1, c2) = (
                        channels[0].unwrap_or(0.0),
                        channels[1].unwrap_or(0.0),
                        channels[2].unwrap_or(0.0),
                    );
                    let bytes = match self {
                        Self::Color {
                            space: EvalColorSpace::Hsl,
                            ..
                        } => super::color_eval::hsl_to_legacy_srgb_bytes(c0, c1, c2),
                        _ => super::color_eval::hwb_to_legacy_srgb_bytes(c0, c1, c2),
                    };
                    let (rb, gb, bb) = bytes.unwrap_or_else(|| {
                        let (r, g, b) = to_srgb_rgb(self);
                        (channel_to_byte(r), channel_to_byte(g), channel_to_byte(b))
                    });
                    return super::color_eval::format_legacy_srgb(rb, gb, bb, alpha.unwrap_or(0.0));
                }
                let fn_name = match self {
                    Self::Color {
                        space: EvalColorSpace::Hsl,
                        ..
                    } => "hsl",
                    _ => "hwb",
                };
                let c0 = fmt_opt_channel(channels[0]);
                let c1 = fmt_opt_pct_channel(channels[1]);
                let c2 = fmt_opt_pct_channel(channels[2]);
                let alpha_suffix = match alpha {
                    None => " / none".to_owned(),
                    Some(a) => {
                        let a = a.clamp(0.0, 1.0);
                        if (a - 1.0).abs() < 1e-12 {
                            String::new()
                        } else {
                            format!(" / {}", fmt_color_float(a))
                        }
                    }
                };
                format!("{fn_name}({c0} {c1} {c2}{alpha_suffix})")
            }
            Self::Color {
                space,
                channels,
                alpha,
            } => {
                let c0 = fmt_opt_channel(channels[0]);
                let c1 = fmt_opt_channel(channels[1]);
                let c2 = fmt_opt_channel(channels[2]);
                let alpha_suffix = match alpha {
                    None => " / none".to_owned(),
                    Some(a) => {
                        let a = a.clamp(0.0, 1.0);
                        if (a - 1.0).abs() < 1e-12 {
                            String::new()
                        } else {
                            format!(" / {}", fmt_color_float(a))
                        }
                    }
                };
                if let Some(name) = space.color_fn_name() {
                    format!("color({name} {c0} {c1} {c2}{alpha_suffix})")
                } else {
                    let fn_name = match space {
                        EvalColorSpace::Oklab => "oklab",
                        EvalColorSpace::Oklch => "oklch",
                        EvalColorSpace::Lab => "lab",
                        EvalColorSpace::Lch => "lch",
                        _ => unreachable!(),
                    };
                    format!("{fn_name}({c0} {c1} {c2}{alpha_suffix})")
                }
            }
        }
    }
}

fn fmt_opt_channel(v: Option<f64>) -> String {
    match v {
        Some(x) => fmt_color_float(x),
        None => "none".to_owned(),
    }
}

fn fmt_opt_pct_channel(v: Option<f64>) -> String {
    match v {
        Some(x) if x.is_infinite() => {
            if x.is_sign_positive() {
                "calc(infinity * 1%)".to_owned()
            } else {
                "calc(-infinity * 1%)".to_owned()
            }
        }
        Some(x) => format!("{}%", fmt_color_float(x)),
        None => "none".to_owned(),
    }
}

pub(crate) fn sanitize_nan(v: f64) -> f64 {
    if v.is_nan() { 0.0 } else { v }
}

pub(crate) fn sanitize_bounded(v: f64, lo: f64, hi: f64) -> f64 {
    if v.is_nan() {
        0.0_f64.clamp(lo, hi)
    } else {
        v.clamp(lo, hi)
    }
}

pub(crate) fn sanitize_non_neg(v: f64) -> f64 {
    if v.is_nan() { 0.0 } else { v.max(0.0) }
}

pub(crate) fn fmt_color_float(v: f64) -> String {
    if v.is_nan() || v == 0.0 {
        return "0".to_owned();
    }
    if v.is_infinite() {
        return if v.is_sign_positive() {
            "calc(infinity)".to_owned()
        } else {
            "calc(-infinity)".to_owned()
        };
    }
    let sign = if v.is_sign_negative() { "-" } else { "" };
    let abs = v.abs();
    let sci = format!("{abs:.5e}");
    let Some((mant_str, exp_str)) = sci.split_once('e') else {
        return "0".to_owned();
    };
    let exp: i32 = exp_str.parse().unwrap_or(0);
    if !(-6..6).contains(&exp) {
        return format!("{sign}{mant_str}e{exp:+}");
    }
    let digits: String = mant_str.chars().filter(|&c| c != '.').collect();
    let trimmed = digits.trim_end_matches('0');
    if exp < 0 {
        let zeros = (-exp - 1) as usize;
        format!("{sign}0.{}{trimmed}", "0".repeat(zeros))
    } else {
        let int_len = (exp + 1) as usize;
        if trimmed.len() <= int_len {
            format!("{sign}{trimmed}{}", "0".repeat(int_len - trimmed.len()))
        } else {
            format!("{sign}{}.{}", &trimmed[..int_len], &trimmed[int_len..])
        }
    }
}

/// 返回 `ColorSpace` 的标准 CSS 关键字名称（含连字符）。
pub(crate) const fn color_space_css_name(space: ColorSpace) -> &'static str {
    match space {
        ColorSpace::Srgb => "srgb",
        ColorSpace::SrgbLinear => "srgb-linear",
        ColorSpace::DisplayP3 => "display-p3",
        ColorSpace::A98Rgb => "a98-rgb",
        ColorSpace::ProphotoRgb => "prophoto-rgb",
        ColorSpace::Rec2020 => "rec2020",
        ColorSpace::Xyz => "xyz-d65",
        ColorSpace::XyzD50 => "xyz-d50",
        ColorSpace::XyzD65 => "xyz-d65",
        ColorSpace::Lab => "lab",
        ColorSpace::Lch => "lch",
        ColorSpace::Oklab => "oklab",
        ColorSpace::Oklch => "oklch",
        ColorSpace::Hsl => "hsl",
        ColorSpace::Hwb => "hwb",
    }
}

pub(crate) fn normalize_hue(deg: f64) -> f64 {
    if !deg.is_finite() {
        return 0.0;
    }
    let m = deg.rem_euclid(360.0);
    if (m - 360.0).abs() < 1e-9 || m.abs() < 1e-9 {
        0.0
    } else {
        m
    }
}

pub(crate) fn interpolate_hue(h1: f64, h2: f64, t: f64, method: HueInterpolationMethod) -> f64 {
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

/// 同类缺失分量类别（CSS Color 4 插值/转换缺失分量继承表）。
#[derive(Clone, Copy, PartialEq, Eq)]
enum AnalogousKind {
    Red,
    Green,
    Blue,
    Lightness,
    Colorfulness,
    Hue,
    OpponentA,
    OpponentB,
}

fn channel_analogous_kind(space: EvalColorSpace, idx: usize) -> Option<AnalogousKind> {
    match (space, idx) {
        (
            EvalColorSpace::LegacySrgb
            | EvalColorSpace::Srgb
            | EvalColorSpace::SrgbLinear
            | EvalColorSpace::DisplayP3
            | EvalColorSpace::A98Rgb
            | EvalColorSpace::ProphotoRgb
            | EvalColorSpace::Rec2020
            | EvalColorSpace::XyzD50
            | EvalColorSpace::XyzD65,
            0,
        ) => Some(AnalogousKind::Red),
        (
            EvalColorSpace::LegacySrgb
            | EvalColorSpace::Srgb
            | EvalColorSpace::SrgbLinear
            | EvalColorSpace::DisplayP3
            | EvalColorSpace::A98Rgb
            | EvalColorSpace::ProphotoRgb
            | EvalColorSpace::Rec2020
            | EvalColorSpace::XyzD50
            | EvalColorSpace::XyzD65,
            1,
        ) => Some(AnalogousKind::Green),
        (
            EvalColorSpace::LegacySrgb
            | EvalColorSpace::Srgb
            | EvalColorSpace::SrgbLinear
            | EvalColorSpace::DisplayP3
            | EvalColorSpace::A98Rgb
            | EvalColorSpace::ProphotoRgb
            | EvalColorSpace::Rec2020
            | EvalColorSpace::XyzD50
            | EvalColorSpace::XyzD65,
            2,
        ) => Some(AnalogousKind::Blue),
        (
            EvalColorSpace::Oklab
            | EvalColorSpace::Oklch
            | EvalColorSpace::Lab
            | EvalColorSpace::Lch,
            0,
        ) => Some(AnalogousKind::Lightness),
        (EvalColorSpace::Oklab | EvalColorSpace::Lab, 1) => Some(AnalogousKind::OpponentA),
        (EvalColorSpace::Oklab | EvalColorSpace::Lab, 2) => Some(AnalogousKind::OpponentB),
        (EvalColorSpace::Oklch | EvalColorSpace::Lch, 1) => Some(AnalogousKind::Colorfulness),
        (EvalColorSpace::Oklch | EvalColorSpace::Lch, 2) => Some(AnalogousKind::Hue),
        (EvalColorSpace::Hsl | EvalColorSpace::Hwb, 0) => Some(AnalogousKind::Hue),
        (EvalColorSpace::Hsl, 1) => Some(AnalogousKind::Colorfulness),
        (EvalColorSpace::Hsl, 2) => Some(AnalogousKind::Lightness),
        // CSS Color 4: `hwb()` 白度/黑度（通道 1/2）不存在同类映射，必须显式返回 `None`。
        (EvalColorSpace::Hwb, _) => None,
        _ => None,
    }
}

fn css_space_analogous_kind(space: ColorSpace, idx: usize) -> Option<AnalogousKind> {
    channel_analogous_kind(EvalColorSpace::from_css_space(space), idx)
}

/// 将任意 [`EvaluatedColor`] 转换到指定插值/相对色 [`ColorSpace`]，并保留缺失/无力分量。
pub(crate) fn to_space_components(
    c: EvaluatedColor,
    target: ColorSpace,
) -> ([Option<f64>; 3], Option<f64>) {
    let alpha = c.alpha_opt();
    // 同空间直接返回（无转换精度损失，完整保留所有显式分量与 `None`；不因同空间零彩度抹除作者显式色相）。
    if let EvaluatedColor::Color {
        space, channels, ..
    } = c
    {
        let same = matches!(
            (space, target),
            (
                EvalColorSpace::LegacySrgb | EvalColorSpace::Srgb,
                ColorSpace::Srgb
            ) | (EvalColorSpace::SrgbLinear, ColorSpace::SrgbLinear)
                | (EvalColorSpace::DisplayP3, ColorSpace::DisplayP3)
                | (EvalColorSpace::A98Rgb, ColorSpace::A98Rgb)
                | (EvalColorSpace::ProphotoRgb, ColorSpace::ProphotoRgb)
                | (EvalColorSpace::Rec2020, ColorSpace::Rec2020)
                | (EvalColorSpace::XyzD50, ColorSpace::XyzD50)
                | (EvalColorSpace::XyzD65, ColorSpace::Xyz | ColorSpace::XyzD65)
                | (EvalColorSpace::Oklab, ColorSpace::Oklab)
                | (EvalColorSpace::Oklch, ColorSpace::Oklch)
                | (EvalColorSpace::Lab, ColorSpace::Lab)
                | (EvalColorSpace::Lch, ColorSpace::Lch)
                | (EvalColorSpace::Hsl, ColorSpace::Hsl)
                | (EvalColorSpace::Hwb, ColorSpace::Hwb)
        );
        if same {
            return (channels, alpha);
        }
        if channels.iter().all(Option::is_none) {
            return ([None, None, None], alpha);
        }
    }

    // 记录源空间中的缺失同类分量类别，转换后回填。
    let mut missing_kinds: [Option<AnalogousKind>; 3] = [None; 3];
    if let EvaluatedColor::Color {
        space, channels, ..
    } = c
    {
        for (i, ch) in channels.iter().enumerate() {
            if ch.is_none() {
                missing_kinds[i] = channel_analogous_kind(space, i);
            }
        }
    }

    let mut out: [Option<f64>; 3] = match target {
        ColorSpace::Srgb => {
            let (r, g, b) = to_srgb_rgb(c);
            [Some(r), Some(g), Some(b)]
        }
        ColorSpace::SrgbLinear => {
            let (r, g, b) = to_linear_srgb_tuple(c);
            [Some(r), Some(g), Some(b)]
        }
        ColorSpace::Oklab => {
            let (l, oa, ob) = to_oklab_xyz(c);
            [Some(l), Some(oa), Some(ob)]
        }
        ColorSpace::Oklch => {
            let (l, oa, ob) = to_oklab_xyz(c);
            let ch = oa.hypot(ob);
            // 按 W3C CSS Color 4 参考阈值（`4e-6`）在双精度路径保留真实低彩度色相
            //（而非 Blink 为 `f32` 噪声放宽的 `0.02`），同时可靠将纯白/中性灰（`~3.7e-8`）色相置 `none` 且保留原 `C`。
            let h = if ch <= 4e-6 {
                None
            } else {
                Some(normalize_hue(ob.atan2(oa).to_degrees()))
            };
            [Some(l), Some(ch), h]
        }
        ColorSpace::Lab => {
            let (l, la, lb) = to_lab_xyz(c);
            [Some(l), Some(la), Some(lb)]
        }
        ColorSpace::Lch => {
            let (l, la, lb) = to_lab_xyz(c);
            let ch = la.hypot(lb);
            // Bradford D65->D50 双精度残差在纯白处约 `1.03e-5`；阈值 `1e-4` 留足安全裕度并保留低彩度色相。
            let h = if ch <= 1e-4 {
                None
            } else {
                Some(normalize_hue(lb.atan2(la).to_degrees()))
            };
            [Some(l), Some(ch), h]
        }
        ColorSpace::Hsl => {
            let (r, g, b) = to_srgb_rgb(c);
            let (h, s, l) = srgb_to_hsl(r, g, b);
            [h, Some(s * 100.0), Some(l * 100.0)]
        }
        ColorSpace::Hwb => {
            let (r, g, b) = to_srgb_rgb(c);
            let (h, w, bk) = srgb_to_hwb(r, g, b);
            [h, Some(w * 100.0), Some(bk * 100.0)]
        }
        ColorSpace::DisplayP3
        | ColorSpace::A98Rgb
        | ColorSpace::ProphotoRgb
        | ColorSpace::Rec2020
        | ColorSpace::Xyz
        | ColorSpace::XyzD50
        | ColorSpace::XyzD65 => {
            let (x, y, z) = to_xyz_d65_tuple(c);
            let (c1, c2, c3) = xyz_d65_to_space(target, x, y, z);
            [Some(c1), Some(c2), Some(c3)]
        }
    };

    for (i, slot) in out.iter_mut().enumerate() {
        if let Some(kind) = css_space_analogous_kind(target, i)
            && missing_kinds.contains(&Some(kind))
        {
            *slot = None;
        }
    }

    // CSS Color 4：在 Lab/LCH/OKLab/OKLCH 之间转换时，若源色两个色度/对立轴分量同时为 `none`，
    // 目标空间对应的两个色度/对立轴分量均保持 `none`（避免伪造 `0` 色度污染 `color-mix()` 与相对色）。
    if let EvaluatedColor::Color {
        space, channels, ..
    } = c
        && matches!(
            space,
            EvalColorSpace::Oklab
                | EvalColorSpace::Lab
                | EvalColorSpace::Oklch
                | EvalColorSpace::Lch
        )
        && matches!(
            target,
            ColorSpace::Oklab | ColorSpace::Lab | ColorSpace::Oklch | ColorSpace::Lch
        )
        && channels[1].is_none()
        && channels[2].is_none()
    {
        out[1] = None;
        out[2] = None;
    }

    (out, alpha)
}

/// 将插值后的分量回装为 [`EvaluatedColor`]（保留 `None` 缺失分量与宽色域原生空间）。
pub(crate) fn from_space_components(
    space: ColorSpace,
    c: [Option<f64>; 3],
    alpha: Option<f64>,
) -> EvaluatedColor {
    match space {
        ColorSpace::Hsl => {
            if c.iter().any(Option::is_none) || alpha.is_none() {
                return EvaluatedColor::Color {
                    space: EvalColorSpace::Hsl,
                    channels: [c[0].map(normalize_hue), c[1], c[2]],
                    alpha,
                };
            }
            let (r, g, b) = hsl_to_srgb(
                c[0].unwrap_or(0.0),
                c[1].unwrap_or(0.0) / 100.0,
                c[2].unwrap_or(0.0) / 100.0,
            );
            EvaluatedColor::Color {
                space: EvalColorSpace::Srgb,
                channels: [Some(r), Some(g), Some(b)],
                alpha,
            }
        }
        ColorSpace::Hwb => {
            if c.iter().any(Option::is_none) || alpha.is_none() {
                return EvaluatedColor::Color {
                    space: EvalColorSpace::Hwb,
                    channels: [c[0].map(normalize_hue), c[1], c[2]],
                    alpha,
                };
            }
            let (r, g, b) = hwb_to_srgb(
                c[0].unwrap_or(0.0),
                c[1].unwrap_or(0.0) / 100.0,
                c[2].unwrap_or(0.0) / 100.0,
            );
            EvaluatedColor::Color {
                space: EvalColorSpace::Srgb,
                channels: [Some(r), Some(g), Some(b)],
                alpha,
            }
        }
        ColorSpace::Oklch | ColorSpace::Lch => EvaluatedColor::Color {
            space: EvalColorSpace::from_css_space(space),
            channels: [c[0], c[1].map(sanitize_non_neg), c[2].map(normalize_hue)],
            alpha,
        },
        _ => EvaluatedColor::Color {
            space: EvalColorSpace::from_css_space(space),
            channels: c,
            alpha,
        },
    }
}

pub(crate) fn to_xyz_d65_tuple(c: EvaluatedColor) -> (f64, f64, f64) {
    match c {
        EvaluatedColor::System(_, rgba) => {
            let [r, g, b, _] = rgba.0;
            linear_srgb_to_xyz_d65(
                decode_srgb_channel(f64::from(r) / 255.0),
                decode_srgb_channel(f64::from(g) / 255.0),
                decode_srgb_channel(f64::from(b) / 255.0),
            )
        }
        EvaluatedColor::Color {
            space, channels, ..
        } => {
            let c0 = channels[0].unwrap_or(0.0);
            let c1 = channels[1].unwrap_or(0.0);
            let c2 = channels[2].unwrap_or(0.0);
            match space {
                EvalColorSpace::LegacySrgb | EvalColorSpace::Srgb => linear_srgb_to_xyz_d65(
                    decode_srgb_channel(c0),
                    decode_srgb_channel(c1),
                    decode_srgb_channel(c2),
                ),
                EvalColorSpace::Hsl => {
                    let (r, g, b) = hsl_to_srgb(c0, c1 / 100.0, c2 / 100.0);
                    linear_srgb_to_xyz_d65(
                        decode_srgb_channel(r),
                        decode_srgb_channel(g),
                        decode_srgb_channel(b),
                    )
                }
                EvalColorSpace::Hwb => {
                    let (r, g, b) = hwb_to_srgb(c0, c1 / 100.0, c2 / 100.0);
                    linear_srgb_to_xyz_d65(
                        decode_srgb_channel(r),
                        decode_srgb_channel(g),
                        decode_srgb_channel(b),
                    )
                }
                EvalColorSpace::SrgbLinear => linear_srgb_to_xyz_d65(c0, c1, c2),
                EvalColorSpace::XyzD65 => (c0, c1, c2),
                EvalColorSpace::XyzD50 => xyz_d50_to_d65(c0, c1, c2),
                EvalColorSpace::DisplayP3 => {
                    let r = decode_srgb_channel(c0);
                    let g = decode_srgb_channel(c1);
                    let b = decode_srgb_channel(c2);
                    (
                        0.4865709486482162 * r + 0.26566769316909306 * g + 0.1982172852343625 * b,
                        0.2289745640697488 * r + 0.6917385218365064 * g + 0.079286914093745 * b,
                        0.04511338185890264 * g + 1.043944368900976 * b,
                    )
                }
                EvalColorSpace::A98Rgb => {
                    let r = decode_a98(c0);
                    let g = decode_a98(c1);
                    let b = decode_a98(c2);
                    (
                        0.5766690429101305 * r + 0.1855582379065463 * g + 0.1882286462349947 * b,
                        0.29734497525053605 * r + 0.6273635662554661 * g + 0.07529145849399788 * b,
                        0.02703136138641234 * r + 0.07068885253582723 * g + 0.9913375368376388 * b,
                    )
                }
                EvalColorSpace::ProphotoRgb => {
                    let r = decode_prophoto(c0);
                    let g = decode_prophoto(c1);
                    let b = decode_prophoto(c2);
                    let xd50 =
                        0.7977604896723027 * r + 0.13518583717574031 * g + 0.0313493495815248 * b;
                    let yd50 = 0.2880711282292934 * r
                        + 0.7118432178101014 * g
                        + 0.00008565396060525902 * b;
                    let zd50 = 0.8251046025104601 * b;
                    xyz_d50_to_d65(xd50, yd50, zd50)
                }
                EvalColorSpace::Rec2020 => {
                    let r = decode_rec2020(c0);
                    let g = decode_rec2020(c1);
                    let b = decode_rec2020(c2);
                    (
                        0.6369580483012914 * r + 0.14461690358620832 * g + 0.1688809751641721 * b,
                        0.2627002120112671 * r + 0.6779980715188708 * g + 0.05930171646986196 * b,
                        0.028072693049087428 * g + 1.060985057710791 * b,
                    )
                }
                EvalColorSpace::Oklab => {
                    let (lr, lg, lb) = oklab_to_linear_srgb(c0, c1, c2);
                    linear_srgb_to_xyz_d65(lr, lg, lb)
                }
                EvalColorSpace::Oklch => {
                    let (a, b) = polar_ab(c1, c2);
                    let (lr, lg, lb) = oklab_to_linear_srgb(c0, a, b);
                    linear_srgb_to_xyz_d65(lr, lg, lb)
                }
                EvalColorSpace::Lab => lab_to_xyz_d65(c0, c1, c2),
                EvalColorSpace::Lch => {
                    let (a, b) = polar_ab(c1, c2);
                    lab_to_xyz_d65(c0, a, b)
                }
            }
        }
    }
}

pub(crate) fn to_linear_srgb_tuple(c: EvaluatedColor) -> (f64, f64, f64) {
    match c {
        EvaluatedColor::Color {
            space: EvalColorSpace::LegacySrgb | EvalColorSpace::Srgb,
            channels,
            ..
        } => (
            decode_srgb_channel(channels[0].unwrap_or(0.0)),
            decode_srgb_channel(channels[1].unwrap_or(0.0)),
            decode_srgb_channel(channels[2].unwrap_or(0.0)),
        ),
        EvaluatedColor::Color {
            space: EvalColorSpace::Hsl | EvalColorSpace::Hwb,
            ..
        } => {
            let (r, g, b) = to_srgb_rgb(c);
            (
                decode_srgb_channel(r),
                decode_srgb_channel(g),
                decode_srgb_channel(b),
            )
        }
        EvaluatedColor::Color {
            space: EvalColorSpace::SrgbLinear,
            channels,
            ..
        } => (
            channels[0].unwrap_or(0.0),
            channels[1].unwrap_or(0.0),
            channels[2].unwrap_or(0.0),
        ),
        EvaluatedColor::Color {
            space: EvalColorSpace::Oklab,
            channels,
            ..
        } => oklab_to_linear_srgb(
            channels[0].unwrap_or(0.0),
            channels[1].unwrap_or(0.0),
            channels[2].unwrap_or(0.0),
        ),
        EvaluatedColor::Color {
            space: EvalColorSpace::Oklch,
            channels,
            ..
        } => {
            let l = channels[0].unwrap_or(0.0);
            let (a, b) = polar_ab(channels[1].unwrap_or(0.0), channels[2].unwrap_or(0.0));
            oklab_to_linear_srgb(l, a, b)
        }
        other => {
            let (x, y, z) = to_xyz_d65_tuple(other);
            xyz_d65_to_linear_srgb(x, y, z)
        }
    }
}

pub(crate) fn to_srgb_rgb(c: EvaluatedColor) -> (f64, f64, f64) {
    match c {
        EvaluatedColor::Color {
            space: EvalColorSpace::LegacySrgb | EvalColorSpace::Srgb,
            channels,
            ..
        } => (
            channels[0].unwrap_or(0.0),
            channels[1].unwrap_or(0.0),
            channels[2].unwrap_or(0.0),
        ),
        EvaluatedColor::Color {
            space: EvalColorSpace::Hsl,
            channels,
            ..
        } => hsl_to_srgb(
            channels[0].unwrap_or(0.0),
            channels[1].unwrap_or(0.0) / 100.0,
            channels[2].unwrap_or(0.0) / 100.0,
        ),
        EvaluatedColor::Color {
            space: EvalColorSpace::Hwb,
            channels,
            ..
        } => hwb_to_srgb(
            channels[0].unwrap_or(0.0),
            channels[1].unwrap_or(0.0) / 100.0,
            channels[2].unwrap_or(0.0) / 100.0,
        ),
        EvaluatedColor::System(_, rgba) => (
            f64::from(rgba.0[0]) / 255.0,
            f64::from(rgba.0[1]) / 255.0,
            f64::from(rgba.0[2]) / 255.0,
        ),
        other => {
            let (lr, lg, lb) = to_linear_srgb_tuple(other);
            (
                encode_srgb_channel(lr),
                encode_srgb_channel(lg),
                encode_srgb_channel(lb),
            )
        }
    }
}

fn to_oklab_xyz(c: EvaluatedColor) -> (f64, f64, f64) {
    match c {
        EvaluatedColor::Color {
            space: EvalColorSpace::Oklab,
            channels,
            ..
        } => (
            channels[0].unwrap_or(0.0),
            channels[1].unwrap_or(0.0),
            channels[2].unwrap_or(0.0),
        ),
        EvaluatedColor::Color {
            space: EvalColorSpace::Oklch,
            channels,
            ..
        } => {
            let l = channels[0].unwrap_or(0.0);
            let (a, b) = polar_ab(channels[1].unwrap_or(0.0), channels[2].unwrap_or(0.0));
            (l, a, b)
        }
        other => {
            let (lr, lg, lb) = to_linear_srgb_tuple(other);
            linear_srgb_to_oklab(lr, lg, lb)
        }
    }
}

fn to_lab_xyz(c: EvaluatedColor) -> (f64, f64, f64) {
    match c {
        EvaluatedColor::Color {
            space: EvalColorSpace::Lab,
            channels,
            ..
        } => (
            channels[0].unwrap_or(0.0),
            channels[1].unwrap_or(0.0),
            channels[2].unwrap_or(0.0),
        ),
        EvaluatedColor::Color {
            space: EvalColorSpace::Lch,
            channels,
            ..
        } => {
            let l = channels[0].unwrap_or(0.0);
            let (a, b) = polar_ab(channels[1].unwrap_or(0.0), channels[2].unwrap_or(0.0));
            (l, a, b)
        }
        other => {
            let (x, y, z) = to_xyz_d65_tuple(other);
            xyz_d65_to_lab(x, y, z)
        }
    }
}

pub(crate) fn xyz_d65_to_space(space: ColorSpace, x: f64, y: f64, z: f64) -> (f64, f64, f64) {
    match space {
        ColorSpace::Xyz | ColorSpace::XyzD65 => (x, y, z),
        ColorSpace::XyzD50 => xyz_d65_to_d50(x, y, z),
        ColorSpace::SrgbLinear => xyz_d65_to_linear_srgb(x, y, z),
        ColorSpace::Srgb => {
            let (lr, lg, lb) = xyz_d65_to_linear_srgb(x, y, z);
            (
                encode_srgb_channel(lr),
                encode_srgb_channel(lg),
                encode_srgb_channel(lb),
            )
        }
        ColorSpace::DisplayP3 => {
            let pr = 2.493496911941425 * x - 0.9313836179191239 * y - 0.40271078445071684 * z;
            let pg = -0.8294889695615747 * x + 1.7626640603183459 * y + 0.023624685841943584 * z;
            let pb = 0.03584583024378447 * x - 0.07617238926804182 * y + 0.9568845240076872 * z;
            (
                encode_srgb_channel(pr),
                encode_srgb_channel(pg),
                encode_srgb_channel(pb),
            )
        }
        ColorSpace::A98Rgb => {
            let ar = 2.0415879038107465 * x - 0.5650069742788596 * y - 0.34473135077832956 * z;
            let ag = -0.9692436362808795 * x + 1.8759675015077202 * y + 0.04155505740717557 * z;
            let ab = 0.013444280632031142 * x - 0.11836239223101838 * y + 1.0151749943912054 * z;
            (encode_a98(ar), encode_a98(ag), encode_a98(ab))
        }
        ColorSpace::ProphotoRgb => {
            let (xd50, yd50, zd50) = xyz_d65_to_d50(x, y, z);
            let pr =
                1.3457989731028281 * xd50 - 0.25558010007997534 * yd50 - 0.05110628506753401 * zd50;
            let pg =
                -0.5446224939028347 * xd50 + 1.5082327413132781 * yd50 + 0.02053603239147973 * zd50;
            let pb = 1.2119675456389454 * zd50;
            (
                encode_prophoto(pr),
                encode_prophoto(pg),
                encode_prophoto(pb),
            )
        }
        ColorSpace::Rec2020 => {
            let rr = 1.7166511879712674 * x - 0.35567078377639233 * y - 0.25336628137365974 * z;
            let rg = -0.6666843518324892 * x + 1.6164812366349395 * y + 0.01576854581391113 * z;
            let rb = 0.017639857445310783 * x - 0.042770613257808524 * y + 0.9421031212354738 * z;
            (encode_rec2020(rr), encode_rec2020(rg), encode_rec2020(rb))
        }
        _ => xyz_d65_to_linear_srgb(x, y, z),
    }
}

fn decode_a98(v: f64) -> f64 {
    v.signum() * v.abs().powf(563.0 / 256.0)
}

fn encode_a98(v: f64) -> f64 {
    v.signum() * v.abs().powf(256.0 / 563.0)
}

fn decode_prophoto(v: f64) -> f64 {
    let av = v.abs();
    if av <= 16.0 / 512.0 {
        v / 16.0
    } else {
        v.signum() * av.powf(1.8)
    }
}

fn encode_prophoto(v: f64) -> f64 {
    let av = v.abs();
    if av >= 1.0 / 512.0 {
        v.signum() * av.powf(1.0 / 1.8)
    } else {
        16.0 * v
    }
}

const REC2020_ALPHA: f64 = 1.09929682680944;
const REC2020_BETA: f64 = 0.018053968510807;

fn decode_rec2020(v: f64) -> f64 {
    let av = v.abs();
    if av < REC2020_BETA * 4.5 {
        v / 4.5
    } else {
        v.signum() * ((av + REC2020_ALPHA - 1.0) / REC2020_ALPHA).powf(1.0 / 0.45)
    }
}

fn encode_rec2020(v: f64) -> f64 {
    let av = v.abs();
    if av > REC2020_BETA {
        v.signum() * (REC2020_ALPHA * av.powf(0.45) - (REC2020_ALPHA - 1.0))
    } else {
        4.5 * v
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

fn xyz_d65_to_lab(xd65: f64, yd65: f64, zd65: f64) -> (f64, f64, f64) {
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

fn lab_to_xyz_d65(l: f64, a: f64, b: f64) -> (f64, f64, f64) {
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
    xyz_d50_to_d65(x, y, z)
}

fn polar_ab(c: f64, h_deg: f64) -> (f64, f64) {
    let c = sanitize_nan(c);
    let h = normalize_hue(h_deg);
    let (sin, cos) = if h == 0.0 {
        (0.0, 1.0)
    } else if h == 90.0 {
        (1.0, 0.0)
    } else if h == 180.0 {
        (0.0, -1.0)
    } else if h == 270.0 {
        (-1.0, 0.0)
    } else {
        h.to_radians().sin_cos()
    };
    let a = if c == 0.0 || cos == 0.0 { 0.0 } else { c * cos };
    let b = if c == 0.0 || sin == 0.0 { 0.0 } else { c * sin };
    (a, b)
}

fn non_finite_srgb_hue(r: f64, g: f64, b: f64) -> Option<f64> {
    let norm = |v: f64| -> f64 {
        if v == f64::INFINITY {
            1.0
        } else if v == f64::NEG_INFINITY {
            -1.0
        } else {
            0.0
        }
    };
    let (sr, sg, sb) = (norm(r), norm(g), norm(b));
    let smax = sr.max(sg).max(sb);
    let smin = sr.min(sg).min(sb);
    let sd = smax - smin;
    if sd.abs() < 1e-9 {
        return None;
    }
    let h = if (smax - sr).abs() < 1e-9 {
        60.0 * (((sg - sb) / sd) % 6.0)
    } else if (smax - sg).abs() < 1e-9 {
        60.0 * ((sb - sr) / sd + 2.0)
    } else {
        60.0 * ((sr - sg) / sd + 4.0)
    };
    Some(normalize_hue(h))
}

pub(crate) fn hsl_to_srgb(h: f64, s: f64, l: f64) -> (f64, f64, f64) {
    let h = normalize_hue(h);
    let s = sanitize_nan(s);
    let l = sanitize_nan(l);
    // CSS Color 4 `f(n) = l - s * min(l, 1 - l) * u_n`；以角度域 `(n * 30 + h) mod 360`
    // 规避 `h / 30.0` 舍入抵消，并按非有限/极点分支杜绝 `0 * inf` 与 `inf - inf` 产生 `NaN`。
    let eval_channel = |n: f64| -> f64 {
        let ang = (n * 30.0 + h).rem_euclid(360.0);
        let u = ((ang - 90.0) / 30.0)
            .min((270.0 - ang) / 30.0)
            .clamp(-1.0, 1.0);
        if l.is_infinite() {
            if s.is_infinite() {
                if u == 0.0 {
                    l
                } else if s.is_sign_positive() == (u > 0.0) {
                    f64::INFINITY
                } else {
                    f64::NEG_INFINITY
                }
            } else if l.is_sign_positive() {
                let coeff = 1.0 + s * u;
                if coeff > 0.0 {
                    f64::INFINITY
                } else if coeff < 0.0 {
                    f64::NEG_INFINITY
                } else {
                    -s * u
                }
            } else {
                let coeff = 1.0 - s * u;
                if coeff > 0.0 {
                    f64::NEG_INFINITY
                } else if coeff < 0.0 {
                    f64::INFINITY
                } else {
                    0.0
                }
            }
        } else if s.is_infinite() {
            let d = l.min(1.0 - l);
            if d == 0.0 || u == 0.0 {
                l
            } else {
                let a_pos = s.is_sign_positive() == (d > 0.0);
                if a_pos == (u < 0.0) {
                    f64::INFINITY
                } else {
                    f64::NEG_INFINITY
                }
            }
        } else {
            let d = l.min(1.0 - l);
            if d == 0.0 || s == 0.0 || u == 0.0 {
                l
            } else {
                let a = s * d;
                if a.is_infinite() {
                    if a.is_sign_positive() == (u < 0.0) {
                        f64::INFINITY
                    } else {
                        f64::NEG_INFINITY
                    }
                } else {
                    l - a * u
                }
            }
        }
    };
    (eval_channel(0.0), eval_channel(8.0), eval_channel(4.0))
}

pub(crate) fn srgb_to_hsl(r: f64, g: f64, b: f64) -> (Option<f64>, f64, f64) {
    let (r, g, b) = (sanitize_nan(r), sanitize_nan(g), sanitize_nan(b));
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    if !max.is_finite() || !min.is_finite() {
        if max == min {
            return (None, 0.0, max);
        }
        if max == f64::INFINITY && min == f64::NEG_INFINITY {
            return (non_finite_srgb_hue(r, g, b), f64::INFINITY, 0.5);
        }
        let l = if max.is_infinite() { max } else { min };
        return (None, 0.0, l);
    }
    let l = max * 0.5 + min * 0.5;
    let d = max - min;
    if d.abs() < 1e-9 || l.abs() < 1e-9 || (l - 1.0).abs() < 1e-9 {
        return (None, 0.0, l);
    }
    let (scale, d_scaled) = if d.is_infinite() {
        (0.5, max * 0.5 - min * 0.5)
    } else {
        (1.0, d)
    };
    let mut h = if (max - r).abs() < 1e-9 {
        60.0 * (((g * scale - b * scale) / d_scaled) % 6.0)
    } else if (max - g).abs() < 1e-9 {
        60.0 * ((b * scale - r * scale) / d_scaled + 2.0)
    } else {
        60.0 * ((r * scale - g * scale) / d_scaled + 4.0)
    };
    let mut s = (max - l) / l.min(1.0 - l);
    if s < 0.0 {
        s = -s;
        h += 180.0;
    }
    (Some(normalize_hue(h)), s, l)
}

// CSS Color 4 `hwb()` 转换：对 `+infinity` 采用极限灰度（`1.0`/`0.0`/`0.5`），
// 对齐相对色 `hwb(from ...)` 与 `1e400%` 溢出行为，杜绝向计算值泄漏非法 CSS `rgb(NaN, NaN, NaN)`。
pub(crate) fn hwb_to_srgb(h: f64, w: f64, bk: f64) -> (f64, f64, f64) {
    let w = sanitize_nan(w);
    let bk = sanitize_nan(bk);
    if w == f64::INFINITY || bk == f64::INFINITY {
        let gray = match (w == f64::INFINITY, bk == f64::INFINITY) {
            (true, true) => 0.5,
            (true, false) if bk == f64::NEG_INFINITY => f64::INFINITY,
            (true, false) => 1.0,
            (false, true) if w == f64::NEG_INFINITY => f64::NEG_INFINITY,
            (false, true) => 0.0,
            (false, false) => unreachable!(),
        };
        return (gray, gray, gray);
    }
    if w + bk >= 1.0 {
        let gray = if (w + bk).is_infinite() {
            (w * 0.5) / (w * 0.5 + bk * 0.5)
        } else {
            w / (w + bk)
        };
        return (gray, gray, gray);
    }
    let (r, g, b) = hsl_to_srgb(h, 1.0, 0.5);
    let blend = |c: f64| -> f64 {
        if c == 0.0 {
            w
        } else if c == 1.0 {
            1.0 - bk
        } else if w == f64::NEG_INFINITY && bk == f64::NEG_INFINITY {
            if c > 0.5 {
                f64::INFINITY
            } else if c < 0.5 {
                f64::NEG_INFINITY
            } else {
                0.5
            }
        } else {
            c * (1.0 - bk) + (1.0 - c) * w
        }
    };
    (blend(r), blend(g), blend(b))
}

pub(crate) fn srgb_to_hwb(r: f64, g: f64, b: f64) -> (Option<f64>, f64, f64) {
    let (r, g, b) = (sanitize_nan(r), sanitize_nan(g), sanitize_nan(b));
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let w = min;
    let bk = 1.0 - max;
    if !max.is_finite() || !min.is_finite() {
        if max == f64::INFINITY && min == f64::NEG_INFINITY {
            return (
                non_finite_srgb_hue(r, g, b),
                f64::NEG_INFINITY,
                f64::NEG_INFINITY,
            );
        }
        return (None, w, bk);
    }
    let d = max - min;
    if d.abs() < 1e-9 || w + bk >= 1.0 - 1e-9 {
        return (None, w, bk);
    }
    let (scale, d_scaled) = if d.is_infinite() {
        (0.5, max * 0.5 - min * 0.5)
    } else {
        (1.0, d)
    };
    let h = if (max - r).abs() < 1e-9 {
        60.0 * (((g * scale - b * scale) / d_scaled) % 6.0)
    } else if (max - g).abs() < 1e-9 {
        60.0 * ((b * scale - r * scale) / d_scaled + 2.0)
    } else {
        60.0 * ((r * scale - g * scale) / d_scaled + 4.0)
    };
    (Some(normalize_hue(h)), w, bk)
}
