//! `currentColor` 符号继承模板构造与规范序列化辅助。
//!
//! 按 CSS Color 4 / Backgrounds 3 / Text Decoration 3：在非 `color` 属性及已注册 `<color>`
//! 自定义属性上，`currentColor`（含省略阴影色、`color-mix(..., currentColor, ...)`、
//! 相对色 `rgb(from currentColor ...)`、`light-dark()` 折叠后的 `currentColor` 分支、
//! 渐变色标与 `drop-shadow()`）在计算值层保留符号引用，直至后代元素消费时按其自身 `color` 求值；
//! 而长度单位（如 `em`）与 `light-dark()` 配色方案分支在声明元素处即已锁定。

use zenui_css::parser::parse_inline_style;
use zenui_css::value::{ColorMixStop, CssColor, CssValue, HueInterpolationMethod, ListSeparator};

use super::calc_eval::{EvalQty, eval_css_qty, format_css_number};
use super::color_eval::{ColorEvalCtx, EvaluatedColor, color_space_css_name, eval_css_color};
use super::property::StandardProperty;
use super::shorthand::serialize_css_value_raw;
use super::types::ColorSchemePref;

/// 检查 CSS 值 AST 中是否引用了 `currentColor`。
pub(crate) fn css_value_contains_current_color(val: &CssValue) -> bool {
    match val {
        CssValue::Color(CssColor::CurrentColor) => true,
        CssValue::Ident(s) => s.eq_ignore_ascii_case("currentcolor"),
        CssValue::Color(CssColor::Rgb { r, g, b, alpha }) => {
            css_value_contains_current_color(r)
                || css_value_contains_current_color(g)
                || css_value_contains_current_color(b)
                || alpha
                    .as_deref()
                    .is_some_and(css_value_contains_current_color)
        }
        CssValue::Color(CssColor::Hsl { h, s, l, alpha }) => {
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
        CssValue::Color(CssColor::CurrentColor) => Some("currentcolor".to_owned()),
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
            let format_stop = |stop: &ColorMixStop| -> Option<String> {
                let c = format_color_preserving_current_color(&stop.color, color_ctx)?;
                if let Some(ref pct) = stop.percentage {
                    let pct_str = match eval_css_qty(pct, &color_ctx.calc) {
                        Some(EvalQty::Percent(p)) if p.is_finite() => {
                            format!("{}%", format_css_number(p))
                        }
                        _ => serialize_css_value_raw(pct),
                    };
                    Some(format!("{c} {pct_str}"))
                } else {
                    Some(c)
                }
            };
            let l_str = format_stop(left)?;
            let r_str = format_stop(right)?;
            Some(format!(
                "color-mix(in {space_name}{hue_suffix}, {l_str}, {r_str})"
            ))
        }
        _ => Some(serialize_css_value_raw(val)),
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
