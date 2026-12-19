//! `currentColor` 符号继承模板构造与规范序列化辅助。
//!
//! 按 CSS Color 4 / Backgrounds 3 / Text Decoration 3：在非 `color` 属性及已注册 `<color>`
//! 自定义属性上，`currentColor`（含省略阴影色、`color-mix(..., currentColor, ...)`、
//! 相对色 `rgb(from currentColor ...)`、`light-dark()` 折叠后的 `currentColor` 分支、
//! 渐变色标与 `drop-shadow()`）在计算值层保留符号引用，直至后代元素消费时按其自身 `color` 求值；
//! 而长度单位（如 `em`）与 `light-dark()` 配色方案分支在声明元素处即已锁定。

use std::hash::{Hash, Hasher};
use std::sync::Arc;

use zenui_css::parser::parse_inline_style;
use zenui_css::value::{
    CalcExpr, CalcMathArg, ColorMixStop, CssColor, CssValue, HueInterpolationMethod, ListSeparator,
    Unit,
};

use super::calc_eval::{CalcContext, EvalQty, eval_css_qty, format_calc_number, format_css_number};
use super::color_eval::{
    ColorEvalCtx, EvaluatedColor, color_space_css_name, eval_css_color, eval_mix_percentage,
};
use super::color_spaces::EvalColorSpace;
use super::property::StandardProperty;
use super::shorthand::serialize_css_value_raw;
use super::types::{ColorRgba, ColorSchemePref};

/// 预编译的单个 `<color>` 符号 `currentColor` 表达式（在 `Resolve` 阶段冻结 `light-dark()`、系统色与相对长度）。
///
/// 不对外暴露底层 `zenui_css` AST，绘制阶段可直接按目标前景色零解析、零字符串分配求值。
#[derive(Clone, Debug)]
pub struct CompiledCurrentColorExpr {
    css_text: Arc<str>,
    ast: Arc<CssValue>,
}

impl PartialEq for CompiledCurrentColorExpr {
    fn eq(&self, other: &Self) -> bool {
        self.css_text == other.css_text
    }
}

impl Eq for CompiledCurrentColorExpr {}

impl Hash for CompiledCurrentColorExpr {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.css_text.hash(state);
    }
}

impl CompiledCurrentColorExpr {
    /// 构造直接符号 `currentColor` 预编译表达式（零解析、零回退）。
    #[must_use]
    pub fn direct_current_color() -> Self {
        Self {
            css_text: Arc::from("currentcolor"),
            ast: Arc::new(CssValue::Color(CssColor::CurrentColor(None))),
        }
    }

    /// 返回规范化后的 CSS 模板串。
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.css_text
    }

    pub(crate) fn ast_value(&self) -> &CssValue {
        &self.ast
    }

    /// 用给定的 `currentColor` RGBA8 值直接求值预编译颜色 AST（零词法/语法解析、零字符串分配）。
    #[must_use]
    pub fn eval(&self, current_color: ColorRgba) -> Option<ColorRgba> {
        if self.css_text.as_ref() == "currentcolor" {
            return Some(current_color);
        }
        let ctx = ColorEvalCtx {
            current_color: EvaluatedColor::from_rgba8(current_color),
            system_colors: super::facts::SystemColorPalette::light(),
            used_color_scheme: ColorSchemePref::Light,
            calc: super::decl_validate::dummy_calc_ctx(),
        };
        Some(eval_css_color(&self.ast, &ctx)?.to_rgba8())
    }
}

/// 内部保存的 `currentColor` 模板：单色属性保留预编译 AST，复合属性（阴影/渐变/滚动条色）保留规范串。
#[derive(Clone, Debug)]
pub(crate) enum CurrentColorTemplate {
    CompiledColor(CompiledCurrentColorExpr),
    CompoundExpr(Arc<str>),
}

impl CurrentColorTemplate {
    pub(crate) fn as_str(&self) -> &str {
        match self {
            Self::CompiledColor(expr) => expr.as_str(),
            Self::CompoundExpr(s) => s.as_ref(),
        }
    }

    pub(crate) fn as_compiled_color(&self) -> Option<&CompiledCurrentColorExpr> {
        match self {
            Self::CompiledColor(expr) => Some(expr),
            Self::CompoundExpr(_) => None,
        }
    }
}

impl PartialEq for CurrentColorTemplate {
    fn eq(&self, other: &Self) -> bool {
        self.as_str() == other.as_str()
    }
}

impl Eq for CurrentColorTemplate {}

impl Hash for CurrentColorTemplate {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_str().hash(state);
    }
}

/// 检查 CSS 值 AST 中是否引用了 `currentColor`。
pub(crate) fn css_value_contains_current_color(val: &CssValue) -> bool {
    match val {
        CssValue::Color(CssColor::CurrentColor(_)) => true,
        CssValue::Ident(s) => s.eq_ignore_ascii_case("currentcolor"),
        CssValue::Color(CssColor::Rgb { r, g, b, alpha }) => {
            css_value_contains_current_color(r)
                || css_value_contains_current_color(g)
                || css_value_contains_current_color(b)
                || alpha
                    .as_deref()
                    .is_some_and(css_value_contains_current_color)
        }
        CssValue::Color(CssColor::Hsl { h, s, l, alpha, .. }) => {
            css_value_contains_current_color(h)
                || css_value_contains_current_color(s)
                || css_value_contains_current_color(l)
                || alpha
                    .as_deref()
                    .is_some_and(css_value_contains_current_color)
        }
        CssValue::Color(CssColor::Oklch { l, c, h, alpha }) => {
            css_value_contains_current_color(l)
                || css_value_contains_current_color(c)
                || css_value_contains_current_color(h)
                || alpha
                    .as_deref()
                    .is_some_and(css_value_contains_current_color)
        }
        CssValue::Color(CssColor::ColorMix { left, right, .. }) => {
            css_value_contains_current_color(&left.color)
                || css_value_contains_current_color(&right.color)
        }
        CssValue::Function { args, .. } | CssValue::List { items: args, .. } => {
            args.iter().any(css_value_contains_current_color)
        }
        CssValue::ParenBlock(inner) | CssValue::BracketBlock(inner) => {
            css_value_contains_current_color(inner)
        }
        _ => false,
    }
}

/// 递归折叠颜色 AST 中的全部 `light-dark(a, b)` 为生效配色方案分支（同时校验双分支合法），
/// 使 `color-mix(in srgb, light-dark(white, black) 50%, currentColor)` 在保留 `currentcolor`
/// 的同时于声明元素处锁定 `light-dark()` 结果。
pub(crate) fn collapse_light_dark_ast(
    val: &CssValue,
    color_ctx: &ColorEvalCtx,
) -> Option<CssValue> {
    match val {
        CssValue::Function { name, args } if name.eq_ignore_ascii_case("light-dark") => {
            let pair: Vec<&CssValue> = match args.as_slice() {
                [
                    CssValue::List {
                        separator: ListSeparator::Comma,
                        items,
                    },
                ] => items.iter().collect(),
                other => other.iter().collect(),
            };
            if pair.len() != 2 {
                return None;
            }
            eval_css_color(pair[0], color_ctx)?;
            eval_css_color(pair[1], color_ctx)?;
            let chosen = match color_ctx.used_color_scheme {
                ColorSchemePref::Light => pair[0],
                ColorSchemePref::Dark => pair[1],
            };
            collapse_light_dark_ast(chosen, color_ctx)
        }
        CssValue::Color(CssColor::ColorMix {
            space,
            hue_method,
            left,
            right,
        }) => Some(CssValue::Color(CssColor::ColorMix {
            space: *space,
            hue_method: *hue_method,
            left: Box::new(ColorMixStop {
                color: collapse_light_dark_ast(&left.color, color_ctx)?,
                percentage: left.percentage.clone(),
            }),
            right: Box::new(ColorMixStop {
                color: collapse_light_dark_ast(&right.color, color_ctx)?,
                percentage: right.percentage.clone(),
            }),
        })),
        CssValue::Function { name, args } => {
            let mut next = Vec::with_capacity(args.len());
            for a in args {
                next.push(collapse_light_dark_ast(a, color_ctx)?);
            }
            Some(CssValue::Function {
                name: name.clone(),
                args: next,
            })
        }
        CssValue::List { separator, items } => {
            let mut next = Vec::with_capacity(items.len());
            for item in items {
                next.push(collapse_light_dark_ast(item, color_ctx)?);
            }
            Some(CssValue::List {
                separator: *separator,
                items: next,
            })
        }
        CssValue::ParenBlock(inner) => Some(CssValue::ParenBlock(Box::new(
            collapse_light_dark_ast(inner, color_ctx)?,
        ))),
        CssValue::BracketBlock(inner) => Some(CssValue::BracketBlock(Box::new(
            collapse_light_dark_ast(inner, color_ctx)?,
        ))),
        other => Some(other.clone()),
    }
}

/// 将已折叠 `light-dark()` 的颜色 AST 格式化为保留 `currentcolor` 符号引用的规范 CSS 串。
pub(crate) fn format_color_preserving_current_color(
    val: &CssValue,
    color_ctx: &ColorEvalCtx,
) -> Option<String> {
    if !css_value_contains_current_color(val) {
        return Some(eval_css_color(val, color_ctx)?.to_css_string());
    }
    match val {
        CssValue::Color(CssColor::CurrentColor(_)) => Some("currentcolor".to_owned()),
        CssValue::Ident(s) if s.eq_ignore_ascii_case("currentcolor") => {
            Some("currentcolor".to_owned())
        }
        CssValue::Color(CssColor::ColorMix {
            space,
            hue_method,
            left,
            right,
        }) => {
            let space_name = color_space_css_name(*space);
            let hue_suffix = match hue_method {
                None | Some(HueInterpolationMethod::Shorter) => "",
                Some(HueInterpolationMethod::Longer) => " longer hue",
                Some(HueInterpolationMethod::Increasing) => " increasing hue",
                Some(HueInterpolationMethod::Decreasing) => " decreasing hue",
            };
            let eval_clamped_pct = |pct: &CssValue| -> Option<f64> {
                let p = match eval_css_qty(pct, &color_ctx.calc)? {
                    EvalQty::Percent(v) => v,
                    _ => return None,
                };
                if p.is_nan() || p <= 0.0 {
                    Some(0.0)
                } else if p >= 100.0 {
                    Some(100.0)
                } else {
                    Some(p)
                }
            };
            let l_color = format_color_preserving_current_color(&left.color, color_ctx)?;
            let r_color = format_color_preserving_current_color(&right.color, color_ctx)?;
            let p1 = match left.percentage.as_ref() {
                Some(pct) => Some(eval_clamped_pct(pct)?),
                None => None,
            };
            let p2 = match right.percentage.as_ref() {
                Some(pct) => Some(eval_clamped_pct(pct)?),
                None => None,
            };
            let norm_pcts: Option<(f64, f64)> = match (p1, p2) {
                (None, None) => None,
                (Some(a), None) => Some((a, (100.0 - a).clamp(0.0, 100.0))),
                (None, Some(b)) => Some(((100.0 - b).clamp(0.0, 100.0), b)),
                (Some(a), Some(b)) => {
                    let sum = a + b;
                    if sum > 100.0 {
                        Some((a * 100.0 / sum, b * 100.0 / sum))
                    } else {
                        Some((a, b))
                    }
                }
            };
            let (l_str, r_str) = match norm_pcts {
                Some((a, b)) if (a - 50.0).abs() < 1e-9 && (b - 50.0).abs() < 1e-9 => {
                    (l_color, r_color)
                }
                Some((a, b)) => (
                    format!("{l_color} {}%", format_css_number(a)),
                    format!("{r_color} {}%", format_css_number(b)),
                ),
                None => (l_color, r_color),
            };
            Some(format!(
                "color-mix(in {space_name}{hue_suffix}, {l_str}, {r_str})"
            ))
        }
        CssValue::Function { name, args } if args.len() == 1 => {
            let lower = name.to_ascii_lowercase();
            let is_rel_fn = matches!(
                lower.as_str(),
                "rgb"
                    | "rgba"
                    | "hsl"
                    | "hsla"
                    | "hwb"
                    | "lab"
                    | "lch"
                    | "oklab"
                    | "oklch"
                    | "color"
            );
            let flat = flatten_space_values(args);
            if is_rel_fn
                && flat.len() >= 2
                && matches!(flat[0], CssValue::Ident(s) if s.eq_ignore_ascii_case("from"))
            {
                let canon_fn = match lower.as_str() {
                    "rgba" => "rgb",
                    "hsla" => "hsl",
                    other => other,
                };
                let origin = format_color_preserving_current_color(flat[1], color_ctx)?;
                let mut rest = Vec::with_capacity(flat.len().saturating_sub(2));
                for (idx, item) in flat[2..].iter().enumerate() {
                    if idx == 0
                        && canon_fn == "color"
                        && let CssValue::Ident(sp) = item
                    {
                        let sp_lower = sp.to_ascii_lowercase();
                        let canon_sp = if sp_lower == "xyz" {
                            "xyz-d65".to_owned()
                        } else {
                            sp_lower
                        };
                        rest.push(canon_sp);
                    } else {
                        rest.push(format_rel_channel_locking_lengths(item, &color_ctx.calc));
                    }
                }
                return Some(format!("{canon_fn}(from {origin} {})", rest.join(" ")));
            }
            Some(serialize_css_value_raw(val))
        }
        _ => Some(serialize_css_value_raw(val)),
    }
}

fn flatten_space_values(vals: &[CssValue]) -> Vec<&CssValue> {
    let mut out = Vec::new();
    for v in vals {
        match v {
            CssValue::List {
                separator: ListSeparator::Space,
                items,
            } => out.extend(flatten_space_values(items)),
            other => out.push(other),
        }
    }
    out
}

fn format_exact_f64_for_calc(n: f64) -> String {
    if !n.is_finite() {
        format_calc_number(n)
    } else if n == 0.0 {
        "0".to_owned()
    } else {
        format!("{n}")
    }
}

fn format_unit_suffix(unit: &Unit) -> &str {
    match unit {
        Unit::Px => "px",
        Unit::Pt => "pt",
        Unit::Rem => "rem",
        Unit::Em => "em",
        Unit::Vw => "vw",
        Unit::Vh => "vh",
        Unit::Dvw => "dvw",
        Unit::Dvh => "dvh",
        Unit::Svw => "svw",
        Unit::Svh => "svh",
        Unit::Lvw => "lvw",
        Unit::Lvh => "lvh",
        Unit::Ch => "ch",
        Unit::Ex => "ex",
        Unit::Cap => "cap",
        Unit::Ic => "ic",
        Unit::Lh => "lh",
        Unit::Rlh => "rlh",
        Unit::Cqw => "cqw",
        Unit::Cqh => "cqh",
        Unit::Cqi => "cqi",
        Unit::Cqb => "cqb",
        Unit::Cqmin => "cqmin",
        Unit::Cqmax => "cqmax",
        Unit::Fr => "fr",
        Unit::Deg => "deg",
        Unit::Rad => "rad",
        Unit::Grad => "grad",
        Unit::Turn => "turn",
        Unit::Ms => "ms",
        Unit::S => "s",
        Unit::Other(s) => s.as_str(),
    }
}

fn format_dim_locking_lengths(
    value: f64,
    unit: &Unit,
    calc: &CalcContext,
    in_calc: bool,
) -> String {
    if let Some(EvalQty::Px(px)) = eval_css_qty(
        &CssValue::Dimension {
            value,
            unit: unit.clone(),
        },
        calc,
    ) {
        return if px.is_finite() {
            format!("{}px", format_exact_f64_for_calc(px))
        } else if in_calc {
            format!("({} * 1px)", format_calc_number(px))
        } else {
            format!("calc({} * 1px)", format_calc_number(px))
        };
    }
    let suffix = format_unit_suffix(unit);
    if value.is_finite() {
        format!("{}{suffix}", format_exact_f64_for_calc(value))
    } else if in_calc {
        format!("({} * 1{suffix})", format_calc_number(value))
    } else {
        format!("calc({} * 1{suffix})", format_calc_number(value))
    }
}

fn format_calc_locking_lengths(expr: &CalcExpr, calc: &CalcContext) -> String {
    match expr {
        CalcExpr::Number(n) => format_exact_f64_for_calc(*n),
        CalcExpr::Const(c) => format_exact_f64_for_calc(c.value()),
        CalcExpr::Percentage(p) => {
            if p.is_finite() {
                format!("{}%", format_exact_f64_for_calc(*p))
            } else {
                format!("({} * 1%)", format_calc_number(*p))
            }
        }
        CalcExpr::Dimension { value, unit } => format_dim_locking_lengths(*value, unit, calc, true),
        CalcExpr::Neg(inner) => format!("(-1 * ({}))", format_calc_locking_lengths(inner, calc)),
        CalcExpr::Add(a, b) => format!(
            "({} + {})",
            format_calc_locking_lengths(a, calc),
            format_calc_locking_lengths(b, calc)
        ),
        CalcExpr::Sub(a, b) => format!(
            "({} - {})",
            format_calc_locking_lengths(a, calc),
            format_calc_locking_lengths(b, calc)
        ),
        CalcExpr::Mul(a, b) => format!(
            "({} * {})",
            format_calc_locking_lengths(a, calc),
            format_calc_locking_lengths(b, calc)
        ),
        CalcExpr::Div(a, b) => format!(
            "({} / {})",
            format_calc_locking_lengths(a, calc),
            format_calc_locking_lengths(b, calc)
        ),
        CalcExpr::Min(items) => format!(
            "min({})",
            items
                .iter()
                .map(|i| format_calc_locking_lengths(i, calc))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        CalcExpr::Max(items) => format!(
            "max({})",
            items
                .iter()
                .map(|i| format_calc_locking_lengths(i, calc))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        CalcExpr::Clamp(a, b, c) => format!(
            "clamp({}, {}, {})",
            format_calc_locking_lengths(a, calc),
            format_calc_locking_lengths(b, calc),
            format_calc_locking_lengths(c, calc)
        ),
        CalcExpr::MathFn { name, args } => {
            let parts: Vec<String> = args
                .iter()
                .map(|arg| match arg {
                    CalcMathArg::Expr(e) => format_calc_locking_lengths(e, calc),
                    CalcMathArg::Keyword(k) => k.to_ascii_lowercase(),
                })
                .collect();
            format!("{}({})", name.to_ascii_lowercase(), parts.join(", "))
        }
        CalcExpr::SizeKeyword => "size".to_owned(),
        CalcExpr::Var { .. } => String::new(),
    }
}

fn format_rel_channel_locking_lengths(v: &CssValue, calc: &CalcContext) -> String {
    match v {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items
            .iter()
            .map(|i| format_rel_channel_locking_lengths(i, calc))
            .collect::<Vec<_>>()
            .join(" "),
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => items
            .iter()
            .map(|i| format_rel_channel_locking_lengths(i, calc))
            .collect::<Vec<_>>()
            .join(", "),
        CssValue::Dimension { value, unit } => {
            format_dim_locking_lengths(*value, unit, calc, false)
        }
        CssValue::Calc(expr) => format!("calc({})", format_calc_locking_lengths(expr, calc)),
        CssValue::ParenBlock(inner) => {
            format!("({})", format_rel_channel_locking_lengths(inner, calc))
        }
        CssValue::Function { name, args } => {
            let parts: Vec<String> = args
                .iter()
                .map(|a| format_rel_channel_locking_lengths(a, calc))
                .collect();
            format!("{}({})", name.to_ascii_lowercase(), parts.join(", "))
        }
        CssValue::Delim(ch) => ch.to_string(),
        CssValue::Ident(s) => s.to_ascii_lowercase(),
        CssValue::Number(n) => format_exact_f64_for_calc(*n),
        CssValue::Percentage(p) => {
            if p.is_finite() {
                format!("{}%", format_exact_f64_for_calc(*p))
            } else {
                format!("calc({} * 1%)", format_calc_number(*p))
            }
        }
        other => serialize_css_value_raw(other),
    }
}

/// 为单个 `<color>` 表达式构造保留 `currentColor` 的继承模板；若不依赖 `currentColor` 则返回 `None`（零堆分配）。
pub(crate) fn single_color_current_color_template(
    val: &CssValue,
    color_ctx: &ColorEvalCtx,
) -> Option<String> {
    if !css_value_contains_current_color(val) {
        return None;
    }
    let collapsed = collapse_light_dark_ast(val, color_ctx)?;
    if !css_value_contains_current_color(&collapsed) {
        return None;
    }
    format_color_preserving_current_color(&collapsed, color_ctx)
}

/// 为 `scrollbar-color: <thumb> <track>` 构造保留 `currentColor` 的继承模板。
pub(crate) fn scrollbar_color_template(
    thumb_val: &CssValue,
    track_val: &CssValue,
    thumb_eval: EvaluatedColor,
    track_eval: EvaluatedColor,
    color_ctx: &ColorEvalCtx,
) -> Option<String> {
    let t1 = single_color_current_color_template(thumb_val, color_ctx);
    let t2 = single_color_current_color_template(track_val, color_ctx);
    if t1.is_none() && t2.is_none() {
        return None;
    }
    Some(format!(
        "{} {}",
        t1.unwrap_or_else(|| thumb_eval.to_css_string()),
        t2.unwrap_or_else(|| track_eval.to_css_string())
    ))
}

/// 将继承链保存的符号 `currentColor` 复合属性模板重新解析为指定标准属性的 [`CssValue`]。
pub(crate) fn reparse_property_value(prop: StandardProperty, expr: &str) -> Option<CssValue> {
    let decl_text = format!("{}: {expr}", prop.css_name());
    let parsed = parse_inline_style(&decl_text).ok()?;
    let [decl] = parsed.as_slice() else {
        return None;
    };
    Some(decl.value.clone())
}

fn chan_val(v: Option<f64>) -> CssValue {
    match v {
        Some(n) => CssValue::Number(n),
        None => CssValue::Ident("none".to_owned()),
    }
}

fn evaluated_color_to_css_value(c: EvaluatedColor) -> CssValue {
    match c {
        EvaluatedColor::System(_, rgba) => CssValue::Color(CssColor::Hex(rgba.0)),
        EvaluatedColor::Color {
            space,
            channels: [c0, c1, c2],
            alpha,
        } => match space {
            EvalColorSpace::LegacySrgb => CssValue::Color(CssColor::Rgb {
                r: Box::new(chan_val(c0.map(|v| v * 255.0))),
                g: Box::new(chan_val(c1.map(|v| v * 255.0))),
                b: Box::new(chan_val(c2.map(|v| v * 255.0))),
                alpha: Some(Box::new(chan_val(alpha))),
            }),
            EvalColorSpace::Hsl => CssValue::Color(CssColor::Hsl {
                h: Box::new(chan_val(c0)),
                s: Box::new(chan_val(c1)),
                l: Box::new(chan_val(c2)),
                alpha: Some(Box::new(chan_val(alpha))),
                legacy_comma: false,
            }),
            EvalColorSpace::Oklch => CssValue::Color(CssColor::Oklch {
                l: Box::new(chan_val(c0)),
                c: Box::new(chan_val(c1)),
                h: Box::new(chan_val(c2)),
                alpha: Some(Box::new(chan_val(alpha))),
            }),
            EvalColorSpace::Oklab
            | EvalColorSpace::Lab
            | EvalColorSpace::Lch
            | EvalColorSpace::Hwb => {
                let fn_name = match space {
                    EvalColorSpace::Oklab => "oklab",
                    EvalColorSpace::Lab => "lab",
                    EvalColorSpace::Lch => "lch",
                    EvalColorSpace::Hwb => "hwb",
                    _ => unreachable!(),
                };
                CssValue::Function {
                    name: fn_name.to_owned(),
                    args: vec![CssValue::List {
                        separator: ListSeparator::Space,
                        items: vec![
                            chan_val(c0),
                            chan_val(c1),
                            chan_val(c2),
                            CssValue::Delim('/'),
                            chan_val(alpha),
                        ],
                    }],
                }
            }
            _ => {
                let sp_name = space.color_fn_name().unwrap_or("srgb");
                CssValue::Function {
                    name: "color".to_owned(),
                    args: vec![CssValue::List {
                        separator: ListSeparator::Space,
                        items: vec![
                            CssValue::Ident(sp_name.to_owned()),
                            chan_val(c0),
                            chan_val(c1),
                            chan_val(c2),
                            CssValue::Delim('/'),
                            chan_val(alpha),
                        ],
                    }],
                }
            }
        },
    }
}

fn freeze_calc_locking_lengths(expr: &CalcExpr, calc: &CalcContext) -> CalcExpr {
    match expr {
        CalcExpr::Dimension { value, unit } => {
            if let Some(EvalQty::Px(px)) = eval_css_qty(
                &CssValue::Dimension {
                    value: *value,
                    unit: unit.clone(),
                },
                calc,
            ) {
                CalcExpr::Dimension {
                    value: px,
                    unit: Unit::Px,
                }
            } else {
                expr.clone()
            }
        }
        CalcExpr::Neg(inner) => CalcExpr::Neg(Box::new(freeze_calc_locking_lengths(inner, calc))),
        CalcExpr::Add(a, b) => CalcExpr::Add(
            Box::new(freeze_calc_locking_lengths(a, calc)),
            Box::new(freeze_calc_locking_lengths(b, calc)),
        ),
        CalcExpr::Sub(a, b) => CalcExpr::Sub(
            Box::new(freeze_calc_locking_lengths(a, calc)),
            Box::new(freeze_calc_locking_lengths(b, calc)),
        ),
        CalcExpr::Mul(a, b) => CalcExpr::Mul(
            Box::new(freeze_calc_locking_lengths(a, calc)),
            Box::new(freeze_calc_locking_lengths(b, calc)),
        ),
        CalcExpr::Div(a, b) => CalcExpr::Div(
            Box::new(freeze_calc_locking_lengths(a, calc)),
            Box::new(freeze_calc_locking_lengths(b, calc)),
        ),
        CalcExpr::Min(items) => CalcExpr::Min(
            items
                .iter()
                .map(|i| freeze_calc_locking_lengths(i, calc))
                .collect(),
        ),
        CalcExpr::Max(items) => CalcExpr::Max(
            items
                .iter()
                .map(|i| freeze_calc_locking_lengths(i, calc))
                .collect(),
        ),
        CalcExpr::Clamp(a, b, c) => CalcExpr::Clamp(
            Box::new(freeze_calc_locking_lengths(a, calc)),
            Box::new(freeze_calc_locking_lengths(b, calc)),
            Box::new(freeze_calc_locking_lengths(c, calc)),
        ),
        CalcExpr::MathFn { name, args } => CalcExpr::MathFn {
            name: name.clone(),
            args: args
                .iter()
                .map(|arg| match arg {
                    CalcMathArg::Expr(e) => CalcMathArg::Expr(freeze_calc_locking_lengths(e, calc)),
                    CalcMathArg::Keyword(k) => CalcMathArg::Keyword(k.clone()),
                })
                .collect(),
        },
        _ => expr.clone(),
    }
}

fn freeze_value_locking_lengths(v: &CssValue, calc: &CalcContext) -> CssValue {
    match v {
        CssValue::Dimension { value, unit } => {
            if let Some(EvalQty::Px(px)) = eval_css_qty(v, calc) {
                CssValue::Dimension {
                    value: px,
                    unit: Unit::Px,
                }
            } else {
                CssValue::Dimension {
                    value: *value,
                    unit: unit.clone(),
                }
            }
        }
        CssValue::Calc(expr) => CssValue::Calc(freeze_calc_locking_lengths(expr, calc)),
        CssValue::List { separator, items } => CssValue::List {
            separator: *separator,
            items: items
                .iter()
                .map(|i| freeze_value_locking_lengths(i, calc))
                .collect(),
        },
        CssValue::ParenBlock(inner) => {
            CssValue::ParenBlock(Box::new(freeze_value_locking_lengths(inner, calc)))
        }
        CssValue::Function { name, args } => CssValue::Function {
            name: name.clone(),
            args: args
                .iter()
                .map(|a| freeze_value_locking_lengths(a, calc))
                .collect(),
        },
        other => other.clone(),
    }
}

fn freeze_current_color_ast(val: &CssValue, color_ctx: &ColorEvalCtx) -> Option<CssValue> {
    if !css_value_contains_current_color(val) {
        return Some(evaluated_color_to_css_value(eval_css_color(
            val, color_ctx,
        )?));
    }
    match val {
        CssValue::Color(CssColor::CurrentColor(_)) => {
            Some(CssValue::Color(CssColor::CurrentColor(None)))
        }
        CssValue::Ident(s) if s.eq_ignore_ascii_case("currentcolor") => {
            Some(CssValue::Color(CssColor::CurrentColor(None)))
        }
        CssValue::Color(CssColor::ColorMix {
            space,
            hue_method,
            left,
            right,
        }) => {
            let freeze_pct = |pct: &Option<CssValue>| -> Option<Option<CssValue>> {
                match pct.as_ref() {
                    None => Some(None),
                    Some(p) => Some(Some(CssValue::Percentage(eval_mix_percentage(
                        p, color_ctx,
                    )?))),
                }
            };
            Some(CssValue::Color(CssColor::ColorMix {
                space: *space,
                hue_method: *hue_method,
                left: Box::new(ColorMixStop {
                    color: freeze_current_color_ast(&left.color, color_ctx)?,
                    percentage: freeze_pct(&left.percentage)?,
                }),
                right: Box::new(ColorMixStop {
                    color: freeze_current_color_ast(&right.color, color_ctx)?,
                    percentage: freeze_pct(&right.percentage)?,
                }),
            }))
        }
        CssValue::Function { name, args } if args.len() == 1 => {
            let flat = flatten_space_values(args);
            if flat.len() >= 2
                && matches!(flat[0], CssValue::Ident(s) if s.eq_ignore_ascii_case("from"))
            {
                let mut items = Vec::with_capacity(flat.len());
                items.push(CssValue::Ident("from".to_owned()));
                items.push(freeze_current_color_ast(flat[1], color_ctx)?);
                for item in &flat[2..] {
                    items.push(freeze_value_locking_lengths(item, &color_ctx.calc));
                }
                return Some(CssValue::Function {
                    name: name.clone(),
                    args: vec![CssValue::List {
                        separator: ListSeparator::Space,
                        items,
                    }],
                });
            }
            Some(freeze_value_locking_lengths(val, &color_ctx.calc))
        }
        other => Some(freeze_value_locking_lengths(other, &color_ctx.calc)),
    }
}

/// 为单个 `<color>` 表达式构造预编译 `currentColor` 模板（冻结 `light-dark()`、系统色与相对长度）。
///
/// 不依赖 `currentColor` 时返回 `None`（热路径零堆分配）。
pub(crate) fn compile_current_color_template(
    val: &CssValue,
    color_ctx: &ColorEvalCtx,
) -> Option<CurrentColorTemplate> {
    if !css_value_contains_current_color(val) {
        return None;
    }
    let collapsed = collapse_light_dark_ast(val, color_ctx)?;
    if !css_value_contains_current_color(&collapsed) {
        return None;
    }
    let css_text = format_color_preserving_current_color(&collapsed, color_ctx)?;
    let ast = freeze_current_color_ast(&collapsed, color_ctx)?;
    Some(CurrentColorTemplate::CompiledColor(
        CompiledCurrentColorExpr {
            css_text: Arc::from(css_text),
            ast: Arc::new(ast),
        },
    ))
}
