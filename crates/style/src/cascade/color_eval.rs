//! CSS Color 4 & 5 颜色解析求值、`light-dark()`、全相对色与 `color-mix()` 插值。
//!
//! 颜色空间转换矩阵、缺失分量（`none`）继承与格式化均委托给 [`super::color_spaces`]；
//! 本模块负责把 `zenui_css` 颜色 AST / 函数求值为全精度 [`EvaluatedColor`]。

use zenui_css_value_parse::value::{
    ColorMixStop, ColorSpace, CssColor, CssValue, HueInterpolationMethod, ListSeparator, Unit,
};

use super::calc_eval::{CalcContext, EvalQty, eval_calc_expr, eval_css_qty};
pub(crate) use super::color_spaces::{EvalColorSpace, EvaluatedColor, color_space_css_name};
use super::color_spaces::{
    from_space_components, hsl_to_srgb, hwb_to_srgb, interpolate_hue, normalize_hue,
    sanitize_bounded, sanitize_nan, sanitize_non_neg, to_space_components,
};
use super::facts::SystemColorPalette;
use super::resolve_current_color::parse_rel_math_ast;
use super::types::{ColorRgba, ColorSchemePref};
use super::value::CascadeSystemColor;

/// 颜色求值上下文（携带 `currentColor` 解析结果、生效配色方案、系统色板与 `calc()` 上下文）。
#[derive(Clone, Copy, Debug)]
pub(crate) struct ColorEvalCtx {
    pub(crate) current_color: EvaluatedColor,
    pub(crate) system_colors: SystemColorPalette,
    pub(crate) used_color_scheme: ColorSchemePref,
    pub(crate) calc: CalcContext,
}

/// 将任意 CSS Color 4/5 [`CssValue`] 求值为全精度 [`EvaluatedColor`]。
pub(crate) fn eval_css_color(value: &CssValue, ctx: &ColorEvalCtx) -> Option<EvaluatedColor> {
    eval_css_color_depth(value, ctx, 0)
}

fn eval_css_color_depth(
    value: &CssValue,
    ctx: &ColorEvalCtx,
    depth: usize,
) -> Option<EvaluatedColor> {
    if depth > zenui_css_value_parse::value::MAX_VALUE_DEPTH {
        return None;
    }
    match value {
        CssValue::Color(c) => eval_color_ast_depth(c, ctx, depth),
        CssValue::Ident(name) => {
            if name.eq_ignore_ascii_case("currentcolor") {
                return Some(ctx.current_color);
            }
            if let Some(sys) = zenui_css_value_parse::value::SystemColor::from_css(name) {
                let cs = CascadeSystemColor::from_css(sys);
                return Some(EvaluatedColor::System(cs, ctx.system_colors.get(cs)));
            }
            let idx = zenui_css_value_parse::value::lookup_named_color_index(name)?;
            let (_, rgba) = zenui_css_value_parse::value::named_color_by_index(idx)?;
            Some(EvaluatedColor::from_rgba8(ColorRgba(rgba)))
        }
        CssValue::Function { name, args } => eval_color_function_depth(name, args, ctx, depth),
        _ => None,
    }
}

fn eval_color_ast_depth(
    color: &CssColor,
    ctx: &ColorEvalCtx,
    depth: usize,
) -> Option<EvaluatedColor> {
    match color {
        CssColor::Hex(rgba) => Some(EvaluatedColor::from_rgba8(ColorRgba(*rgba))),
        CssColor::Named { rgba, .. } => Some(EvaluatedColor::from_rgba8(ColorRgba(*rgba))),
        CssColor::CurrentColor(_) => Some(ctx.current_color),
        CssColor::System { color: sys, .. } => {
            let cs = CascadeSystemColor::from_css(*sys);
            Some(EvaluatedColor::System(cs, ctx.system_colors.get(cs)))
        }
        CssColor::WebkitLink { active, .. } => {
            let is_dark = ctx.used_color_scheme == ColorSchemePref::Dark;
            let rgba = match (*active, is_dark) {
                (false, false) => ColorRgba::new(0, 0, 238, 255),
                (false, true) => ColorRgba::new(158, 158, 255, 255),
                (true, false) => ColorRgba::new(255, 0, 0, 255),
                (true, true) => ColorRgba::new(255, 158, 158, 255),
            };
            Some(EvaluatedColor::from_rgba8(rgba))
        }
        CssColor::Rgb { r, g, b, alpha } => {
            let rv = eval_channel_01(r, 255.0, ctx)?.map(|v| sanitize_bounded(v, 0.0, 1.0));
            let gv = eval_channel_01(g, 255.0, ctx)?.map(|v| sanitize_bounded(v, 0.0, 1.0));
            let bv = eval_channel_01(b, 255.0, ctx)?.map(|v| sanitize_bounded(v, 0.0, 1.0));
            let av = eval_alpha_opt(alpha.as_deref(), ctx)?;
            let has_none = rv.is_none() || gv.is_none() || bv.is_none() || av.is_none();
            Some(EvaluatedColor::Color {
                space: if has_none {
                    EvalColorSpace::Srgb
                } else {
                    EvalColorSpace::LegacySrgb
                },
                channels: [rv, gv, bv],
                alpha: av,
            })
        }
        CssColor::Hsl {
            h,
            s,
            l,
            alpha,
            legacy_comma,
        } => {
            let hv = eval_angle_deg(h, ctx)?.map(normalize_hue);
            // CSS Color 4：传统逗号 `hsl(h, s%, l%)` 将 S/L 钳制在 `[0%, 100%]`；
            // 现代空白 `hsl(h s l)` 仅钳制下限 `>= 0%`，允许超出 `100%` 参与转换、混合与相对色求值，
            // 与 Chrome 158 `<style>` 样式表和 HTML `style=""` 解析路径一致（不复刻 Blink
            // `CSSParserFastPaths` 在 `el.style`/`canvas` 上对字面百分比误钳制 `100%` 的历史差异）。
            let clamp_sl = |v: f64| {
                if *legacy_comma {
                    sanitize_bounded(v, 0.0, 100.0)
                } else {
                    sanitize_non_neg(v)
                }
            };
            let sv = eval_percent_or_number(s, 100.0, ctx)?.map(clamp_sl);
            let lv = eval_percent_or_number(l, 100.0, ctx)?.map(clamp_sl);
            let av = eval_alpha_opt(alpha.as_deref(), ctx)?;
            Some(EvaluatedColor::Color {
                space: EvalColorSpace::Hsl,
                channels: [hv, sv, lv],
                alpha: av,
            })
        }
        CssColor::Oklch { l, c, h, alpha } => {
            let lv = eval_percent_or_number(l, 1.0, ctx)?.map(|v| sanitize_bounded(v, 0.0, 1.0));
            let cv = eval_oklch_chroma(c, ctx)?.map(sanitize_non_neg);
            let hv = eval_angle_deg(h, ctx)?.map(normalize_hue);
            let av = eval_alpha_opt(alpha.as_deref(), ctx)?;
            Some(EvaluatedColor::Color {
                space: EvalColorSpace::Oklch,
                channels: [lv, cv, hv],
                alpha: av,
            })
        }
        CssColor::ColorMix {
            space,
            hue_method,
            left,
            right,
        } => eval_color_mix_depth(*space, *hue_method, left, right, ctx, depth + 1),
    }
}

fn eval_color_function_depth(
    name: &str,
    args: &[CssValue],
    ctx: &ColorEvalCtx,
    depth: usize,
) -> Option<EvaluatedColor> {
    if name.eq_ignore_ascii_case("light-dark") {
        return eval_light_dark_depth(args, ctx, depth + 1);
    }
    // CSS Color 4/5 颜色函数（`oklab`/`oklch`/`lab`/`lch`/`hwb`/`color` 及全部相对 `from ...` 语法）
    // 仅允许空格分隔参数，严格拒绝顶层逗号分隔参数。
    if args.len() != 1 {
        return None;
    }
    let flat = flatten_space_args(args);
    let is_relative =
        matches!(flat.first(), Some(CssValue::Ident(s)) if s.eq_ignore_ascii_case("from"));

    let fn_lower = name.to_ascii_lowercase();
    if is_relative && let Some((kind, ch_start)) = parse_relative_color_kind(&fn_lower, &flat[1..])
    {
        return eval_relative_color_depth(kind, &flat[1..], ch_start, ctx, depth + 1);
    }

    match fn_lower.as_str() {
        "oklab" => {
            let (ch, alpha_val) = split_slash_alpha(&flat)?;
            if ch.len() != 3 {
                return None;
            }
            let l = eval_percent_or_number(ch[0], 1.0, ctx)?.map(|v| sanitize_bounded(v, 0.0, 1.0));
            let a = eval_percent_or_number(ch[1], 0.4, ctx)?.map(sanitize_nan);
            let b = eval_percent_or_number(ch[2], 0.4, ctx)?.map(sanitize_nan);
            let alpha = eval_alpha_opt(alpha_val, ctx)?;
            Some(EvaluatedColor::Color {
                space: EvalColorSpace::Oklab,
                channels: [l, a, b],
                alpha,
            })
        }
        "oklch" => {
            let (ch, alpha_val) = split_slash_alpha(&flat)?;
            if ch.len() != 3 {
                return None;
            }
            let l = eval_percent_or_number(ch[0], 1.0, ctx)?.map(|v| sanitize_bounded(v, 0.0, 1.0));
            let c = eval_oklch_chroma(ch[1], ctx)?.map(sanitize_non_neg);
            let h = eval_angle_deg(ch[2], ctx)?.map(normalize_hue);
            let alpha = eval_alpha_opt(alpha_val, ctx)?;
            Some(EvaluatedColor::Color {
                space: EvalColorSpace::Oklch,
                channels: [l, c, h],
                alpha,
            })
        }
        "lab" => {
            let (ch, alpha_val) = split_slash_alpha(&flat)?;
            if ch.len() != 3 {
                return None;
            }
            let l =
                eval_percent_or_number(ch[0], 100.0, ctx)?.map(|v| sanitize_bounded(v, 0.0, 100.0));
            let a = eval_percent_or_number(ch[1], 125.0, ctx)?.map(sanitize_nan);
            let b = eval_percent_or_number(ch[2], 125.0, ctx)?.map(sanitize_nan);
            let alpha = eval_alpha_opt(alpha_val, ctx)?;
            Some(EvaluatedColor::Color {
                space: EvalColorSpace::Lab,
                channels: [l, a, b],
                alpha,
            })
        }
        "lch" => {
            let (ch, alpha_val) = split_slash_alpha(&flat)?;
            if ch.len() != 3 {
                return None;
            }
            let l =
                eval_percent_or_number(ch[0], 100.0, ctx)?.map(|v| sanitize_bounded(v, 0.0, 100.0));
            let c = eval_percent_or_number(ch[1], 150.0, ctx)?.map(sanitize_non_neg);
            let h = eval_angle_deg(ch[2], ctx)?.map(normalize_hue);
            let alpha = eval_alpha_opt(alpha_val, ctx)?;
            Some(EvaluatedColor::Color {
                space: EvalColorSpace::Lch,
                channels: [l, c, h],
                alpha,
            })
        }
        "hwb" => {
            let (ch, alpha_val) = split_slash_alpha(&flat)?;
            if ch.len() != 3 {
                return None;
            }
            let h = eval_angle_deg(ch[0], ctx)?.map(normalize_hue);
            // CSS Color 4：非相对 `hwb()` 仅钳制负白度/黑度至 `0%`，不提前上限截断至 `100%`，
            // 以保留 `W + B >= 100%` 时的精确比例 `W / (W + B)` 与含 `none` 通道时的字面值。
            let w = eval_percent_or_number(ch[1], 100.0, ctx)?.map(sanitize_non_neg);
            let bk = eval_percent_or_number(ch[2], 100.0, ctx)?.map(sanitize_non_neg);
            let alpha = eval_alpha_opt(alpha_val, ctx)?;
            Some(EvaluatedColor::Color {
                space: EvalColorSpace::Hwb,
                channels: [h, w, bk],
                alpha,
            })
        }
        "color" => {
            let (ch, alpha_val) = split_slash_alpha(&flat)?;
            if ch.len() != 4 {
                return None;
            }
            let CssValue::Ident(space_name) = ch[0] else {
                return None;
            };
            let space = parse_color_fn_space(space_name)?;
            let c1 = eval_percent_or_number(ch[1], 1.0, ctx)?.map(sanitize_nan);
            let c2 = eval_percent_or_number(ch[2], 1.0, ctx)?.map(sanitize_nan);
            let c3 = eval_percent_or_number(ch[3], 1.0, ctx)?.map(sanitize_nan);
            let alpha = eval_alpha_opt(alpha_val, ctx)?;
            Some(EvaluatedColor::Color {
                space: EvalColorSpace::from_css_space(space),
                channels: [c1, c2, c3],
                alpha,
            })
        }
        _ => None,
    }
}

fn parse_color_fn_space(name: &str) -> Option<ColorSpace> {
    let space = ColorSpace::from_css(name)?;
    match space {
        ColorSpace::Srgb
        | ColorSpace::SrgbLinear
        | ColorSpace::DisplayP3
        | ColorSpace::A98Rgb
        | ColorSpace::ProphotoRgb
        | ColorSpace::Rec2020
        | ColorSpace::Xyz
        | ColorSpace::XyzD50
        | ColorSpace::XyzD65 => Some(space),
        _ => None,
    }
}

/// CSS Color 5 `light-dark(<color>, <color>)`：双分支都必须合法，按生效 `color-scheme` 取值。
fn eval_light_dark_depth(
    args: &[CssValue],
    ctx: &ColorEvalCtx,
    depth: usize,
) -> Option<EvaluatedColor> {
    let pair: Vec<&CssValue> = match args {
        [
            CssValue::List {
                separator: ListSeparator::Comma,
                items,
            },
        ] => items.iter().collect(),
        _ => args.iter().collect(),
    };
    if pair.len() != 2 {
        return None;
    }
    let light = eval_css_color_depth(pair[0], ctx, depth)?;
    let dark = eval_css_color_depth(pair[1], ctx, depth)?;
    Some(match ctx.used_color_scheme {
        ColorSchemePref::Light => light,
        ColorSchemePref::Dark => dark,
    })
}

/// 相对色原点通道槽位（含 `alpha`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum RelChannelSlot {
    C0,
    C1,
    C2,
    Alpha,
}

/// 相对色目标函数与色彩空间分类。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum RelativeColorKind {
    Rgb,
    Hsl,
    Hwb,
    Oklab,
    Oklch,
    Lab,
    Lch,
    ColorFn(ColorSpace),
}

/// 相对色各通道的原点空间、通道名、百分比参考值与角度标记。
#[derive(Clone, Copy, Debug)]
pub(crate) struct RelSpaceSpec {
    pub(crate) origin_space: ColorSpace,
    pub(crate) names: [&'static str; 3],
    pub(crate) pct_refs: [f64; 3],
    pub(crate) as_angle: [bool; 3],
    pub(crate) scale_origin_255: bool,
}

pub(crate) fn rel_space_spec(kind: RelativeColorKind) -> RelSpaceSpec {
    match kind {
        RelativeColorKind::Rgb => RelSpaceSpec {
            origin_space: ColorSpace::Srgb,
            names: ["r", "g", "b"],
            pct_refs: [255.0, 255.0, 255.0],
            as_angle: [false, false, false],
            scale_origin_255: true,
        },
        RelativeColorKind::Hsl => RelSpaceSpec {
            origin_space: ColorSpace::Hsl,
            names: ["h", "s", "l"],
            pct_refs: [360.0, 100.0, 100.0],
            as_angle: [true, false, false],
            scale_origin_255: false,
        },
        RelativeColorKind::Hwb => RelSpaceSpec {
            origin_space: ColorSpace::Hwb,
            names: ["h", "w", "b"],
            pct_refs: [360.0, 100.0, 100.0],
            as_angle: [true, false, false],
            scale_origin_255: false,
        },
        RelativeColorKind::Oklab => RelSpaceSpec {
            origin_space: ColorSpace::Oklab,
            names: ["l", "a", "b"],
            pct_refs: [1.0, 0.4, 0.4],
            as_angle: [false, false, false],
            scale_origin_255: false,
        },
        RelativeColorKind::Oklch => RelSpaceSpec {
            origin_space: ColorSpace::Oklch,
            names: ["l", "c", "h"],
            pct_refs: [1.0, 0.4, 360.0],
            as_angle: [false, false, true],
            scale_origin_255: false,
        },
        RelativeColorKind::Lab => RelSpaceSpec {
            origin_space: ColorSpace::Lab,
            names: ["l", "a", "b"],
            pct_refs: [100.0, 125.0, 125.0],
            as_angle: [false, false, false],
            scale_origin_255: false,
        },
        RelativeColorKind::Lch => RelSpaceSpec {
            origin_space: ColorSpace::Lch,
            names: ["l", "c", "h"],
            pct_refs: [100.0, 150.0, 360.0],
            as_angle: [false, false, true],
            scale_origin_255: false,
        },
        RelativeColorKind::ColorFn(space) => {
            let names = match space {
                ColorSpace::Xyz | ColorSpace::XyzD50 | ColorSpace::XyzD65 => ["x", "y", "z"],
                _ => ["r", "g", "b"],
            };
            RelSpaceSpec {
                origin_space: space,
                names,
                pct_refs: [1.0, 1.0, 1.0],
                as_angle: [false, false, false],
                scale_origin_255: false,
            }
        }
    }
}

/// 解析相对色函数名与 `from <origin> [<space>]` 参数，返回目标分类及通道实参起始偏移。
pub(crate) fn parse_relative_color_kind(
    fn_lower: &str,
    rest: &[&CssValue],
) -> Option<(RelativeColorKind, usize)> {
    match fn_lower {
        "rgb" | "rgba" if rest.len() >= 4 => Some((RelativeColorKind::Rgb, 1)),
        "hsl" | "hsla" if rest.len() >= 4 => Some((RelativeColorKind::Hsl, 1)),
        "hwb" if rest.len() >= 4 => Some((RelativeColorKind::Hwb, 1)),
        "oklab" if rest.len() >= 4 => Some((RelativeColorKind::Oklab, 1)),
        "oklch" if rest.len() >= 4 => Some((RelativeColorKind::Oklch, 1)),
        "lab" if rest.len() >= 4 => Some((RelativeColorKind::Lab, 1)),
        "lch" if rest.len() >= 4 => Some((RelativeColorKind::Lch, 1)),
        "color" if rest.len() >= 5 => {
            let CssValue::Ident(space_name) = rest[1] else {
                return None;
            };
            Some((
                RelativeColorKind::ColorFn(parse_color_fn_space(space_name)?),
                2,
            ))
        }
        _ => None,
    }
}

/// 将原点颜色提取为相对色通道绑定值与 alpha（统一处理 `rgb()` 的 `0..255` 尺度）。
pub(crate) fn extract_rel_origin_bindings(
    kind: RelativeColorKind,
    origin: EvaluatedColor,
) -> ([Option<f64>; 3], Option<f64>) {
    let spec = rel_space_spec(kind);
    let (comps, oalpha) = to_space_components(origin, spec.origin_space);
    let vals = if spec.scale_origin_255 {
        [
            comps[0].map(|v| v * 255.0),
            comps[1].map(|v| v * 255.0),
            comps[2].map(|v| v * 255.0),
        ]
    } else {
        comps
    };
    (vals, oalpha)
}

/// 查找相对色通道标识符对应的槽位（支持 `alpha` 与目标空间三通道名）。
pub(crate) fn lookup_rel_channel_slot(ident: &str, names: [&str; 3]) -> Option<RelChannelSlot> {
    if ident.eq_ignore_ascii_case("alpha") {
        return Some(RelChannelSlot::Alpha);
    }
    if ident.eq_ignore_ascii_case(names[0]) {
        return Some(RelChannelSlot::C0);
    }
    if ident.eq_ignore_ascii_case(names[1]) {
        return Some(RelChannelSlot::C1);
    }
    if ident.eq_ignore_ascii_case(names[2]) {
        return Some(RelChannelSlot::C2);
    }
    None
}

/// 求值不含通道关键字的相对色静态通道表达式（供级联与预编译共享）。
pub(crate) fn eval_rel_channel_static(
    val: &CssValue,
    pct_ref: f64,
    as_angle: bool,
    ctx: &ColorEvalCtx,
) -> Option<Option<f64>> {
    if let CssValue::Calc(expr) = val {
        let qty = eval_calc_expr(expr, &ctx.calc)?;
        return match qty {
            EvalQty::Number(n) => Some(Some(n)),
            EvalQty::Percent(p) if !as_angle => Some(Some(p * pct_ref / 100.0)),
            EvalQty::Deg(d) if as_angle => Some(Some(d)),
            _ => None,
        };
    }
    if as_angle {
        eval_angle_deg(val, ctx)
    } else {
        eval_percent_or_number(val, pct_ref, ctx)
    }
}

/// 相对色通道环境（用于解析通道标识符与 `calc(h + 120)` 等含通道变量的算式）。
struct RelBindings<'a> {
    names: [&'a str; 3],
    vals: [Option<f64>; 3],
    alpha: Option<f64>,
}

impl RelBindings<'_> {
    fn lookup_ident(&self, ident: &str) -> Option<Option<f64>> {
        let slot = lookup_rel_channel_slot(ident, self.names)?;
        Some(match slot {
            RelChannelSlot::C0 => self.vals[0],
            RelChannelSlot::C1 => self.vals[1],
            RelChannelSlot::C2 => self.vals[2],
            RelChannelSlot::Alpha => self.alpha,
        })
    }

    fn eval_channel(
        &self,
        val: &CssValue,
        pct_ref: f64,
        as_angle: bool,
        ctx: &ColorEvalCtx,
    ) -> Option<Option<f64>> {
        if matches!(val, CssValue::Ident(s) if s.eq_ignore_ascii_case("none")) {
            return Some(None);
        }
        if let CssValue::Ident(ident) = val {
            return self.lookup_ident(ident);
        }
        if let CssValue::Function { name, args } = val
            && is_css_math_fn(name)
        {
            return parse_rel_math_ast(name, args, self.names, 0)?
                .eval_with_bindings(self.vals, self.alpha, pct_ref, as_angle, &ctx.calc)
                .map(Some);
        }
        eval_rel_channel_static(val, pct_ref, as_angle, ctx)
    }

    fn eval_alpha(&self, alpha_val: Option<&CssValue>, ctx: &ColorEvalCtx) -> Option<Option<f64>> {
        let Some(v) = alpha_val else {
            return Some(self.alpha);
        };
        if matches!(v, CssValue::Ident(s) if s.eq_ignore_ascii_case("none")) {
            return Some(None);
        }
        if let CssValue::Ident(ident) = v {
            return self
                .lookup_ident(ident)
                .map(|o| o.map(|a| sanitize_bounded(a, 0.0, 1.0)));
        }
        self.eval_channel(v, 1.0, false, ctx)
            .map(|o| o.map(|a| sanitize_bounded(a, 0.0, 1.0)))
    }
}

pub(crate) fn is_css_math_fn(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "calc"
            | "min"
            | "max"
            | "clamp"
            | "round"
            | "mod"
            | "rem"
            | "sin"
            | "cos"
            | "tan"
            | "asin"
            | "acos"
            | "atan"
            | "atan2"
            | "pow"
            | "sqrt"
            | "hypot"
            | "log"
            | "exp"
            | "abs"
            | "sign"
    )
}

/// 将已求值的相对色三通道与 alpha 组装为目标 [`EvaluatedColor`]（级联与预编译共用单一真相源）。
pub(crate) fn finish_relative_color(
    kind: RelativeColorKind,
    raw: [Option<f64>; 3],
    alpha: Option<f64>,
) -> EvaluatedColor {
    match kind {
        // CSS Color 5: 相对 `rgb()` 允许超 sRGB 色域浮点通道，不钳制到 `[0, 1]`（仅将 `NaN` 归一为 `0`）。
        RelativeColorKind::Rgb => EvaluatedColor::Color {
            space: EvalColorSpace::Srgb,
            channels: [
                raw[0].map(|v| sanitize_nan(v) / 255.0),
                raw[1].map(|v| sanitize_nan(v) / 255.0),
                raw[2].map(|v| sanitize_nan(v) / 255.0),
            ],
            alpha,
        },
        // CSS Color 5: 相对 `hsl()` 保留超 sRGB 宽色域通道（不钳制 `s`/`l` 到 `[0, 100]`，仅将 `NaN` 归一为 `0`）。
        RelativeColorKind::Hsl => {
            let h = raw[0].map(normalize_hue);
            let s = raw[1].map(sanitize_nan);
            let l = raw[2].map(sanitize_nan);
            if h.is_none() || s.is_none() || l.is_none() || alpha.is_none() {
                return EvaluatedColor::Color {
                    space: EvalColorSpace::Hsl,
                    channels: [h, s, l],
                    alpha,
                };
            }
            let (r, g, b) = hsl_to_srgb(
                h.unwrap_or(0.0),
                s.unwrap_or(0.0) / 100.0,
                l.unwrap_or(0.0) / 100.0,
            );
            EvaluatedColor::Color {
                space: EvalColorSpace::Srgb,
                channels: [Some(r), Some(g), Some(b)],
                alpha,
            }
        }
        // CSS Color 5: 相对 `hwb()` 保留超 sRGB 宽色域通道（不钳制 `w`/`b` 到 `[0, 100]`，仅将 `NaN` 归一为 `0`）。
        RelativeColorKind::Hwb => {
            let h = raw[0].map(normalize_hue);
            let w = raw[1].map(sanitize_nan);
            let bk = raw[2].map(sanitize_nan);
            if h.is_none() || w.is_none() || bk.is_none() || alpha.is_none() {
                return EvaluatedColor::Color {
                    space: EvalColorSpace::Hwb,
                    channels: [h, w, bk],
                    alpha,
                };
            }
            let (r, g, b) = hwb_to_srgb(
                h.unwrap_or(0.0),
                w.unwrap_or(0.0) / 100.0,
                bk.unwrap_or(0.0) / 100.0,
            );
            EvaluatedColor::Color {
                space: EvalColorSpace::Srgb,
                channels: [Some(r), Some(g), Some(b)],
                alpha,
            }
        }
        RelativeColorKind::Oklab => EvaluatedColor::Color {
            space: EvalColorSpace::Oklab,
            channels: [
                raw[0].map(|v| sanitize_bounded(v, 0.0, 1.0)),
                raw[1].map(sanitize_nan),
                raw[2].map(sanitize_nan),
            ],
            alpha,
        },
        RelativeColorKind::Oklch => EvaluatedColor::Color {
            space: EvalColorSpace::Oklch,
            channels: [
                raw[0].map(|v| sanitize_bounded(v, 0.0, 1.0)),
                raw[1].map(sanitize_non_neg),
                raw[2].map(normalize_hue),
            ],
            alpha,
        },
        RelativeColorKind::Lab => EvaluatedColor::Color {
            space: EvalColorSpace::Lab,
            channels: [
                raw[0].map(|v| sanitize_bounded(v, 0.0, 100.0)),
                raw[1].map(sanitize_nan),
                raw[2].map(sanitize_nan),
            ],
            alpha,
        },
        RelativeColorKind::Lch => EvaluatedColor::Color {
            space: EvalColorSpace::Lch,
            channels: [
                raw[0].map(|v| sanitize_bounded(v, 0.0, 100.0)),
                raw[1].map(sanitize_non_neg),
                raw[2].map(normalize_hue),
            ],
            alpha,
        },
        RelativeColorKind::ColorFn(space) => EvaluatedColor::Color {
            space: EvalColorSpace::from_css_space(space),
            channels: [
                raw[0].map(sanitize_nan),
                raw[1].map(sanitize_nan),
                raw[2].map(sanitize_nan),
            ],
            alpha,
        },
    }
}

fn eval_relative_color_depth(
    kind: RelativeColorKind,
    rest: &[&CssValue],
    ch_start: usize,
    ctx: &ColorEvalCtx,
    depth: usize,
) -> Option<EvaluatedColor> {
    let origin = eval_css_color_depth(rest[0], ctx, depth)?;
    let spec = rel_space_spec(kind);
    let (vals, oalpha) = extract_rel_origin_bindings(kind, origin);
    let bindings = RelBindings {
        names: spec.names,
        vals,
        alpha: oalpha,
    };
    let (ch, alpha_val) = split_slash_alpha(&rest[ch_start..])?;
    if ch.len() != 3 {
        return None;
    }
    let raw = [
        bindings.eval_channel(ch[0], spec.pct_refs[0], spec.as_angle[0], ctx)?,
        bindings.eval_channel(ch[1], spec.pct_refs[1], spec.as_angle[1], ctx)?,
        bindings.eval_channel(ch[2], spec.pct_refs[2], spec.as_angle[2], ctx)?,
    ];
    let alpha = bindings.eval_alpha(alpha_val, ctx)?;
    Some(finish_relative_color(kind, raw, alpha))
}

/// CSS Color 5 `color-mix()` 求值（预乘 alpha、alpha 倍率、全分量及 alpha 缺失继承与极坐标色相插值）。
fn eval_color_mix_depth(
    space: ColorSpace,
    hue_method: Option<HueInterpolationMethod>,
    left: &ColorMixStop,
    right: &ColorMixStop,
    ctx: &ColorEvalCtx,
    depth: usize,
) -> Option<EvaluatedColor> {
    let c1 = eval_css_color_depth(&left.color, ctx, depth)?;
    let c2 = eval_css_color_depth(&right.color, ctx, depth)?;
    let p1_raw = match &left.percentage {
        Some(v) => Some(eval_mix_percentage(v, ctx)?),
        None => None,
    };
    let p2_raw = match &right.percentage {
        Some(v) => Some(eval_mix_percentage(v, ctx)?),
        None => None,
    };
    mix_evaluated_colors(space, hue_method, c1, p1_raw, c2, p2_raw)
}

/// 两个已求值颜色的 CSS Color 5 `color-mix()` 混合（级联与预编译共用单一真相源）。
pub(crate) fn mix_evaluated_colors(
    space: ColorSpace,
    hue_method: Option<HueInterpolationMethod>,
    c1: EvaluatedColor,
    p1_raw: Option<f64>,
    c2: EvaluatedColor,
    p2_raw: Option<f64>,
) -> Option<EvaluatedColor> {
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
    if !sum.is_finite() || sum < 0.0 {
        return None;
    }
    let (w1, w2, alpha_mult) = if sum == 0.0 {
        // CSS Color 5: 双方均为 `0%` 时按 50/50 混合通道且 alpha 倍率为 `0`。
        (0.5, 0.5, 0.0)
    } else if sum < 100.0 {
        (p1 / sum, p2 / sum, sum / 100.0)
    } else {
        (p1 / sum, p2 / sum, 1.0)
    };

    let (mut comps1, a1_opt) = to_space_components(c1, space);
    let (mut comps2, a2_opt) = to_space_components(c2, space);

    // CSS Color 4 插值规则：缺失分量在预乘前从另一侧继承；双侧均缺失则输出保留 `None`。
    let mut both_missing = [false; 3];
    for i in 0..3 {
        match (comps1[i], comps2[i]) {
            (None, Some(v)) => comps1[i] = Some(v),
            (Some(v), None) => comps2[i] = Some(v),
            (None, None) => both_missing[i] = true,
            (Some(_), Some(_)) => {}
        }
    }

    let (a1, a2, alpha_both_missing) = match (a1_opt, a2_opt) {
        (Some(x), Some(y)) => (x, y, false),
        (Some(x), None) => (x, x, false),
        (None, Some(y)) => (y, y, false),
        (None, None) => (1.0, 1.0, true),
    };

    let hue_idx = polar_hue_index(space);
    let method = hue_method.unwrap_or(HueInterpolationMethod::Shorter);
    let interp_alpha = (w1 * a1 + w2 * a2).clamp(0.0, 1.0);
    let final_alpha = if alpha_both_missing {
        None
    } else {
        Some((interp_alpha * alpha_mult).clamp(0.0, 1.0))
    };

    let (p1_eff, p2_eff) = if sum == 0.0 { (0.5, 0.5) } else { (p1, p2) };
    let mut out = [None; 3];
    for i in 0..3 {
        if both_missing[i] {
            out[i] = None;
            continue;
        }
        let v1 = comps1[i].unwrap_or(0.0);
        let v2 = comps2[i].unwrap_or(0.0);
        let val = if Some(i) == hue_idx {
            interpolate_hue(v1, v2, w2, method)
        } else if space == ColorSpace::Srgb {
            // sRGB 在 255 尺度按未归一化权重做精确有理插值，避免 `18/255` 等分数双舍入导致中点 `.5` 下偏 1 字节。
            let b1 = v1 * 255.0;
            let b2 = v2 * 255.0;
            if alpha_both_missing {
                ((p1_eff * b1 + p2_eff * b2) / (p1_eff + p2_eff)) / 255.0
            } else {
                let denom = p1_eff * a1 + p2_eff * a2;
                if denom <= 1e-12 {
                    0.0
                } else {
                    ((p1_eff * a1 * b1 + p2_eff * a2 * b2) / denom) / 255.0
                }
            }
        } else if alpha_both_missing {
            w1 * v1 + w2 * v2
        } else if interp_alpha <= 1e-12 {
            0.0
        } else {
            (w1 * a1 * v1 + w2 * a2 * v2) / interp_alpha
        };
        out[i] = Some(val);
    }

    Some(from_space_components(space, out, final_alpha))
}

pub(crate) fn eval_mix_percentage(val: &CssValue, ctx: &ColorEvalCtx) -> Option<f64> {
    match val {
        CssValue::Percentage(p) => (p.is_finite() && (0.0..=100.0).contains(p)).then_some(*p),
        CssValue::Calc(_) => match eval_css_qty(val, &ctx.calc)? {
            EvalQty::Percent(p) => Some(super::calc_eval::css_clamp_f64(p, 0.0, 100.0)),
            _ => None,
        },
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

fn eval_channel_01(val: &CssValue, max_num: f64, ctx: &ColorEvalCtx) -> Option<Option<f64>> {
    if matches!(val, CssValue::Ident(s) if s.eq_ignore_ascii_case("none")) {
        return Some(None);
    }
    match eval_css_qty(val, &ctx.calc)? {
        EvalQty::Number(n) => Some(Some(n / max_num)),
        EvalQty::Percent(p) => Some(Some(p / 100.0)),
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
        EvalQty::Number(n) => Some(Some(n)),
        EvalQty::Percent(p) => Some(Some(p * percent_100 / 100.0)),
        _ => None,
    }
}

fn eval_oklch_chroma(val: &CssValue, ctx: &ColorEvalCtx) -> Option<Option<f64>> {
    if matches!(val, CssValue::Ident(s) if s.eq_ignore_ascii_case("none")) {
        return Some(None);
    }
    match eval_css_qty(val, &ctx.calc)? {
        EvalQty::Number(n) => Some(Some(n)),
        EvalQty::Percent(p) => Some(Some(p * 0.4 / 100.0)),
        _ => None,
    }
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
            EvalQty::Number(n) => Some(Some(n)),
            EvalQty::Deg(d) => Some(Some(d)),
            _ => None,
        },
    }
}

fn eval_alpha_opt(val: Option<&CssValue>, ctx: &ColorEvalCtx) -> Option<Option<f64>> {
    let Some(v) = val else {
        return Some(Some(1.0));
    };
    if matches!(v, CssValue::Ident(s) if s.eq_ignore_ascii_case("none")) {
        return Some(None);
    }
    match eval_css_qty(v, &ctx.calc)? {
        EvalQty::Number(n) => Some(Some(sanitize_bounded(n, 0.0, 1.0))),
        EvalQty::Percent(p) => Some(Some(sanitize_bounded(p / 100.0, 0.0, 1.0))),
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

pub(crate) fn split_slash_alpha<'a>(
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

/// 按 CSS Color 4 传统 sRGB 8-bit alpha 序列化规则格式化 `rgb(...)` / `rgba(...)`：
/// 将 alpha 量化为 `0..=255` 字节，优先输出可无损往返该字节的 2 位小数，否则输出 3 位小数并去除尾部零。
pub(crate) fn format_legacy_srgb(rb: u8, gb: u8, bb: u8, alpha: f64) -> String {
    let ab = u32::from(crate::theme::oklch::channel_to_byte(sanitize_bounded(
        alpha, 0.0, 1.0,
    )));
    if ab == 255 {
        return format!("rgb({rb}, {gb}, {bb})");
    }
    if ab == 0 {
        return format!("rgba({rb}, {gb}, {bb}, 0)");
    }
    let p2 = (ab * 100 + 127) / 255;
    if (p2 * 255 + 50) / 100 == ab {
        let frac = format!("{p2:02}");
        let trimmed = frac.trim_end_matches('0');
        format!("rgba({rb}, {gb}, {bb}, 0.{trimmed})")
    } else {
        let p3 = (ab * 1000 + 127) / 255;
        let frac = format!("{p3:03}");
        let trimmed = frac.trim_end_matches('0');
        format!("rgba({rb}, {gb}, {bb}, 0.{trimmed})")
    }
}

#[inline]
fn legacy_f32_channel_to_u8(c: f32) -> u8 {
    let clamped = if c.is_nan() { 0.0 } else { c.clamp(0.0, 1.0) };
    ((clamped + 1e-7_f32) * 255.0_f32 + 0.5_f32).floor() as u8
}

#[inline]
fn legacy_hsl_f32(h: f32, s: f32, l: f32) -> (f32, f32, f32) {
    let eval = |n: f32| -> f32 {
        let k = (n + h / 30.0_f32) % 12.0_f32;
        let a = s * l.min(1.0_f32 - l);
        let u = (k - 3.0_f32).min(9.0_f32 - k).clamp(-1.0_f32, 1.0_f32);
        l - a * u
    };
    (eval(0.0), eval(8.0), eval(4.0))
}

/// 有限非 `none` 传统 `hsl()` 到 8-bit sRGB 的单精度量化路径（精确对齐 Blink CSS 计算值舍入）。
pub(crate) fn hsl_to_legacy_srgb_bytes(h: f64, s_pct: f64, l_pct: f64) -> Option<(u8, u8, u8)> {
    if !h.is_finite() || !s_pct.is_finite() || !l_pct.is_finite() {
        return None;
    }
    let hf = normalize_hue(h) as f32;
    let sf = (s_pct / 100.0) as f32;
    let lf = (l_pct / 100.0) as f32;
    if !hf.is_finite() || !sf.is_finite() || !lf.is_finite() {
        return None;
    }
    let (r, g, b) = legacy_hsl_f32(hf, sf, lf);
    if !r.is_finite() || !g.is_finite() || !b.is_finite() {
        return None;
    }
    Some((
        legacy_f32_channel_to_u8(r),
        legacy_f32_channel_to_u8(g),
        legacy_f32_channel_to_u8(b),
    ))
}

/// 有限非 `none` 传统 `hwb()` 到 8-bit sRGB 的单精度量化路径（精确对齐 Blink CSS 计算值舍入）。
pub(crate) fn hwb_to_legacy_srgb_bytes(h: f64, w_pct: f64, b_pct: f64) -> Option<(u8, u8, u8)> {
    if !h.is_finite() || !w_pct.is_finite() || !b_pct.is_finite() {
        return None;
    }
    let hf = normalize_hue(h) as f32;
    let wf = (w_pct / 100.0) as f32;
    let bf = (b_pct / 100.0) as f32;
    if !hf.is_finite() || !wf.is_finite() || !bf.is_finite() {
        return None;
    }
    let sum = wf + bf;
    if !sum.is_finite() {
        return None;
    }
    let (r, g, b) = if sum >= 1.0_f32 {
        let gray = wf / sum;
        (gray, gray, gray)
    } else {
        let (hr, hg, hb) = legacy_hsl_f32(hf, 1.0_f32, 0.5_f32);
        let t = 1.0_f32 - sum;
        (hr * t + wf, hg * t + wf, hb * t + wf)
    };
    if !r.is_finite() || !g.is_finite() || !b.is_finite() {
        return None;
    }
    Some((
        legacy_f32_channel_to_u8(r),
        legacy_f32_channel_to_u8(g),
        legacy_f32_channel_to_u8(b),
    ))
}
