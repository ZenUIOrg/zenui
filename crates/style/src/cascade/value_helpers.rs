//! `CssValue` 替换函数检测（`var()`/`attr()`）与 `<custom-ident>` 提取辅助。

use std::borrow::Cow;

use zenui_css::lexer::{CssToken, tokenize};
use zenui_css::value::{CalcExpr, CalcMathArg, CssColor, CssValue};

use super::property::StandardProperty;

pub(crate) fn css_value_contains_var(val: &CssValue) -> bool {
    match val {
        CssValue::Var { .. } => true,
        CssValue::Calc(expr) => calc_expr_contains_var(expr),
        CssValue::Color(c) => match c {
            CssColor::Rgb { r, g, b, alpha } => {
                css_value_contains_var(r)
                    || css_value_contains_var(g)
                    || css_value_contains_var(b)
                    || alpha.as_deref().is_some_and(css_value_contains_var)
            }
            CssColor::Hsl { h, s, l, alpha, .. } => {
                css_value_contains_var(h)
                    || css_value_contains_var(s)
                    || css_value_contains_var(l)
                    || alpha.as_deref().is_some_and(css_value_contains_var)
            }
            CssColor::Oklch { l, c, h, alpha } => {
                css_value_contains_var(l)
                    || css_value_contains_var(c)
                    || css_value_contains_var(h)
                    || alpha.as_deref().is_some_and(css_value_contains_var)
            }
            CssColor::ColorMix { left, right, .. } => {
                css_value_contains_var(&left.color)
                    || left.percentage.as_ref().is_some_and(css_value_contains_var)
                    || css_value_contains_var(&right.color)
                    || right
                        .percentage
                        .as_ref()
                        .is_some_and(css_value_contains_var)
            }
            _ => false,
        },
        CssValue::Function { args, .. } | CssValue::List { items: args, .. } => {
            args.iter().any(css_value_contains_var)
        }
        CssValue::ParenBlock(inner) | CssValue::BracketBlock(inner) => {
            css_value_contains_var(inner)
        }
        CssValue::RawTokens(raw) => super::resolve_var::has_real_var_token(raw),
        _ => false,
    }
}

/// 递归检测解析后的 [`CssValue`] 是否包含 `attr(...)` 函数调用。
pub(crate) fn css_value_contains_attr(val: &CssValue) -> bool {
    match val {
        CssValue::Function { name, args } => {
            name.eq_ignore_ascii_case("attr") || args.iter().any(css_value_contains_attr)
        }
        CssValue::Var {
            fallback,
            fallback_raw,
            ..
        } => {
            fallback.as_deref().is_some_and(css_value_contains_attr)
                || fallback_raw
                    .as_deref()
                    .is_some_and(super::resolve_var::has_real_attr_token)
        }
        CssValue::Calc(expr) => calc_expr_contains_attr(expr),
        CssValue::Color(c) => match c {
            CssColor::Rgb { r, g, b, alpha } => {
                css_value_contains_attr(r)
                    || css_value_contains_attr(g)
                    || css_value_contains_attr(b)
                    || alpha.as_deref().is_some_and(css_value_contains_attr)
            }
            CssColor::Hsl { h, s, l, alpha, .. } => {
                css_value_contains_attr(h)
                    || css_value_contains_attr(s)
                    || css_value_contains_attr(l)
                    || alpha.as_deref().is_some_and(css_value_contains_attr)
            }
            CssColor::Oklch { l, c, h, alpha } => {
                css_value_contains_attr(l)
                    || css_value_contains_attr(c)
                    || css_value_contains_attr(h)
                    || alpha.as_deref().is_some_and(css_value_contains_attr)
            }
            CssColor::ColorMix { left, right, .. } => {
                css_value_contains_attr(&left.color)
                    || left
                        .percentage
                        .as_ref()
                        .is_some_and(css_value_contains_attr)
                    || css_value_contains_attr(&right.color)
                    || right
                        .percentage
                        .as_ref()
                        .is_some_and(css_value_contains_attr)
            }
            _ => false,
        },
        CssValue::List { items, .. } => items.iter().any(css_value_contains_attr),
        CssValue::ParenBlock(inner) | CssValue::BracketBlock(inner) => {
            css_value_contains_attr(inner)
        }
        CssValue::RawTokens(raw) => super::resolve_var::has_real_attr_token(raw),
        _ => false,
    }
}

fn calc_expr_contains_var(expr: &CalcExpr) -> bool {
    let mut stack = vec![expr];
    while let Some(node) = stack.pop() {
        match node {
            CalcExpr::Var { .. } => return true,
            CalcExpr::Neg(a) => stack.push(a),
            CalcExpr::Add(a, b)
            | CalcExpr::Sub(a, b)
            | CalcExpr::Mul(a, b)
            | CalcExpr::Div(a, b) => {
                stack.push(a);
                stack.push(b);
            }
            CalcExpr::Min(xs) | CalcExpr::Max(xs) => stack.extend(xs.iter()),
            CalcExpr::Clamp(a, b, c) => {
                stack.push(a);
                stack.push(b);
                stack.push(c);
            }
            CalcExpr::MathFn { args, .. } => {
                for arg in args {
                    if let CalcMathArg::Expr(e) = arg {
                        stack.push(e);
                    }
                }
            }
            _ => {}
        }
    }
    false
}

fn calc_expr_contains_attr(expr: &CalcExpr) -> bool {
    let mut stack = vec![expr];
    while let Some(node) = stack.pop() {
        match node {
            CalcExpr::Var {
                fallback,
                fallback_raw,
                ..
            } => {
                if fallback.as_deref().is_some_and(css_value_contains_attr)
                    || fallback_raw
                        .as_deref()
                        .is_some_and(super::resolve_var::has_real_attr_token)
                {
                    return true;
                }
            }
            CalcExpr::Neg(a) => stack.push(a),
            CalcExpr::Add(a, b)
            | CalcExpr::Sub(a, b)
            | CalcExpr::Mul(a, b)
            | CalcExpr::Div(a, b) => {
                stack.push(a);
                stack.push(b);
            }
            CalcExpr::Min(xs) | CalcExpr::Max(xs) => stack.extend(xs.iter()),
            CalcExpr::Clamp(a, b, c) => {
                stack.push(a);
                stack.push(b);
                stack.push(c);
            }
            CalcExpr::MathFn { args, .. } => {
                for arg in args {
                    if let CalcMathArg::Expr(e) = arg {
                        stack.push(e);
                    }
                }
            }
            _ => {}
        }
    }
    false
}

/// 从属性无关值解析器产出的 [`CssValue`] 提取保留原始 ASCII 大小写的标识符文本（还原被提前归类为命名色、
/// 系统色或 `currentcolor` 的合法标识符，如 `Field`、`Canvas`、`Mark`、`Red`、`currentColor`）。
pub(crate) fn extract_ident_text(v: &CssValue) -> Option<Cow<'_, str>> {
    match v {
        CssValue::Ident(s) => Some(Cow::Borrowed(s.as_str())),
        CssValue::Color(c) => c.ident_text().map(Cow::Borrowed),
        _ => None,
    }
}

/// 提取合法的 CSS `<custom-ident>`（拒绝 CSS 全局关键字、`default` 及属性特定保留字）。
pub(crate) fn extract_custom_ident_excluding<'a>(
    v: &'a CssValue,
    extra_forbidden: &[&str],
) -> Option<Cow<'a, str>> {
    let text = extract_ident_text(v)?;
    let lower = text.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "initial" | "inherit" | "unset" | "revert" | "revert-layer" | "default"
    ) || extra_forbidden.contains(&lower.as_str())
    {
        return None;
    }
    Some(text)
}

/// 判断标准属性是否对原始 `<integer>` 词法敏感且当前原文包含非整数数字记号（如 `2.0`、`1e2`）。
///
/// 正常整数与普通属性命中字节快路径零分词开销；仅当上述 21 个严格整数敏感属性出现非整数数字词素时
/// 跳过紧凑 `Value` 压缩并保留原始文本，防止回序列化把 `2.0` 抹平为 `2` 绕过整数校验。
pub(crate) fn needs_raw_lexeme_preservation(prop: StandardProperty, raw: &str) -> bool {
    use StandardProperty as P;
    let integer_sensitive = matches!(
        prop,
        P::ZIndex
            | P::Order
            | P::ColumnCount
            | P::Columns
            | P::WebkitLineClamp
            | P::GridColumn
            | P::GridRow
            | P::GridArea
            | P::GridColumnStart
            | P::GridColumnEnd
            | P::GridRowStart
            | P::GridRowEnd
            | P::GridTemplateColumns
            | P::GridTemplateRows
            | P::GridTemplate
            | P::Grid
            | P::TransitionTimingFunction
            | P::Transition
            | P::AnimationTimingFunction
            | P::Animation
            | P::FontFeatureSettings
    );
    if !integer_sensitive || !raw.bytes().any(|b| matches!(b, b'.' | b'e' | b'E')) {
        return false;
    }
    tokenize(raw).is_ok_and(|tokens| {
        tokens
            .iter()
            .any(|t| matches!(t.token, CssToken::Number { is_int: false, .. }))
    })
}
