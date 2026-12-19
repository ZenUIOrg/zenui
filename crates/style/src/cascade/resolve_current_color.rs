//! `currentColor` 符号继承模板构造与规范序列化辅助。
//!
//! 按 CSS Color 4 / Backgrounds 3 / Text Decoration 3：在非 `color` 属性及已注册 `<color>`
//! 自定义属性上，`currentColor`（含省略阴影色、`color-mix(..., currentColor, ...)`、
//! 相对色 `rgb(from currentColor ...)`、`light-dark()` 折叠后的 `currentColor` 分支、
//! 渐变色标与 `drop-shadow()`）在计算值层保留符号引用，直至后代元素消费时按其自身 `color` 求值；
//! 而长度单位（如 `em`）与 `light-dark()` 配色方案分支在声明元素处即已锁定。

use zenui_css::parser::parse_inline_style;
use zenui_css::value::{
    CalcExpr, CalcMathArg, ColorMixStop, CssColor, CssValue, HueInterpolationMethod, ListSeparator,
    Unit,
};

use super::calc_eval::{CalcContext, EvalQty, eval_css_qty, format_calc_number, format_css_number};
use super::color_eval::{ColorEvalCtx, EvaluatedColor, color_space_css_name, eval_css_color};
use super::property::StandardProperty;
use super::shorthand::serialize_css_value_raw;
use super::types::{ColorRgba, ColorSchemePref};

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

/// 将继承链保存的符号 `currentColor` 模板重新解析为指定标准属性的 [`CssValue`]。
pub(crate) fn reparse_property_value(prop: StandardProperty, expr: &str) -> Option<CssValue> {
    let decl_text = format!("{}: {expr}", prop.css_name());
    let parsed = parse_inline_style(&decl_text).ok()?;
    let [decl] = parsed.as_slice() else {
        return None;
    };
    Some(decl.value.clone())
}

/// 用给定的 `currentColor` RGBA 值重新求值 [`super::ComputedStyle::current_color_expr`] 保存的单个颜色模板。
///
/// 模板在声明元素处已完成 `light-dark()`、系统色与相对长度折叠，`currentcolor` 是唯一自由变量。
#[must_use]
pub fn eval_current_color_expr(expr: &str, current_color: ColorRgba) -> Option<ColorRgba> {
    if expr == "currentcolor" {
        return Some(current_color);
    }
    let val = reparse_property_value(StandardProperty::TextDecorationColor, expr)?;
    let ctx = ColorEvalCtx {
        current_color: EvaluatedColor::from_rgba8(current_color),
        system_colors: super::facts::SystemColorPalette::light(),
        used_color_scheme: ColorSchemePref::Light,
        calc: super::decl_validate::dummy_calc_ctx(),
    };
    Some(eval_css_color(&val, &ctx)?.to_rgba8())
}
