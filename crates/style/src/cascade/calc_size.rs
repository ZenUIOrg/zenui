//! CSS Values 5 `calc-size(<calc-size-basis>, <calc-sum>)` 校验、求值与规范序列化。
//!
//! 计算值阶段绝不将 `calc-size(...)` 坍缩为裸长度或百分比：即使基值为 `any` 或表达式为常量
//! `100px`，仍保留规范化 `calc-size(<basis>, <expr>)` 文本并通过 `computed_text_overrides`
//! 参与 `ComputedStyle::Eq`、`inherit` 与 `ResolveTrace::computed_value`。

use zenui_css_value_parse::value::{CalcExpr, CalcMathArg, CssValue, Unit};

use super::calc_eval::{CalcContext, EvalQty, eval_calc_expr};
use super::math_canonical::{CanonMathNode, MAX_CANON_MATH_DEPTH};
use super::types::SizeValue;

/// 嵌套 `calc-size(calc-size(...), ...)` 基值链的最大嵌套深度。
const MAX_CALC_SIZE_NESTING: usize = 32;

fn dummy_calc_ctx() -> CalcContext {
    CalcContext {
        root_font_size_px: 16.0,
        elem_font_size_px: 16.0,
        root_line_height_px: 19.2,
        elem_line_height_px: 19.2,
        viewport_width_px: 1280.0,
        viewport_height_px: 720.0,
        container_width_px: None,
        container_height_px: None,
        cq_w_is_viewport_fallback: false,
        cq_h_is_viewport_fallback: false,
        track_viewport_use: false,
        text_scale: 1.0,
        scale_absolute_lengths: false,
        percent_basis_px: None,
    }
}

/// 迭代检查 `CalcExpr` 子树是否包含 `size` 关键字或 `var()`。
fn scan_calc_expr(expr: &CalcExpr) -> (bool, bool) {
    let mut has_size = false;
    let mut has_var = false;
    let mut stack = vec![expr];
    while let Some(node) = stack.pop() {
        match node {
            CalcExpr::SizeKeyword => has_size = true,
            CalcExpr::Var { .. } => has_var = true,
            CalcExpr::Neg(inner) => stack.push(inner),
            CalcExpr::Add(a, b)
            | CalcExpr::Sub(a, b)
            | CalcExpr::Mul(a, b)
            | CalcExpr::Div(a, b) => {
                stack.push(b);
                stack.push(a);
            }
            CalcExpr::Min(xs) | CalcExpr::Max(xs) => stack.extend(xs.iter().rev()),
            CalcExpr::Clamp(a, b, c) => {
                stack.push(c);
                stack.push(b);
                stack.push(a);
            }
            CalcExpr::MathFn { args, .. } => {
                for arg in args.iter().rev() {
                    if let CalcMathArg::Expr(e) = arg {
                        stack.push(e);
                    }
                }
            }
            CalcExpr::Number(_)
            | CalcExpr::Const(_)
            | CalcExpr::Percentage(_)
            | CalcExpr::Dimension { .. } => {}
        }
    }
    (has_size, has_var)
}

/// 将 `size` 关键字临时替换为探测长度 `100px`，复用 `eval_calc_expr` 校验最终量纲是否为 `<length-percentage>`。
fn replace_size_with_probe_px(expr: &CalcExpr, depth: usize) -> Option<CalcExpr> {
    if depth > MAX_CANON_MATH_DEPTH {
        return None;
    }
    let next = depth + 1;
    Some(match expr {
        CalcExpr::SizeKeyword => CalcExpr::Dimension {
            value: 100.0,
            unit: Unit::Px,
        },
        CalcExpr::Number(n) => CalcExpr::Number(*n),
        CalcExpr::Const(c) => CalcExpr::Const(*c),
        CalcExpr::Percentage(p) => CalcExpr::Percentage(*p),
        CalcExpr::Dimension { value, unit } => CalcExpr::Dimension {
            value: *value,
            unit: unit.clone(),
        },
        CalcExpr::Var { .. } => return None,
        CalcExpr::Neg(inner) => CalcExpr::Neg(Box::new(replace_size_with_probe_px(inner, next)?)),
        CalcExpr::Add(a, b) => CalcExpr::Add(
            Box::new(replace_size_with_probe_px(a, next)?),
            Box::new(replace_size_with_probe_px(b, next)?),
        ),
        CalcExpr::Sub(a, b) => CalcExpr::Sub(
            Box::new(replace_size_with_probe_px(a, next)?),
            Box::new(replace_size_with_probe_px(b, next)?),
        ),
        CalcExpr::Mul(a, b) => CalcExpr::Mul(
            Box::new(replace_size_with_probe_px(a, next)?),
            Box::new(replace_size_with_probe_px(b, next)?),
        ),
        CalcExpr::Div(a, b) => CalcExpr::Div(
            Box::new(replace_size_with_probe_px(a, next)?),
            Box::new(replace_size_with_probe_px(b, next)?),
        ),
        CalcExpr::Min(xs) => CalcExpr::Min(
            xs.iter()
                .map(|x| replace_size_with_probe_px(x, next))
                .collect::<Option<Vec<_>>>()?,
        ),
        CalcExpr::Max(xs) => CalcExpr::Max(
            xs.iter()
                .map(|x| replace_size_with_probe_px(x, next))
                .collect::<Option<Vec<_>>>()?,
        ),
        CalcExpr::Clamp(a, b, c) => CalcExpr::Clamp(
            Box::new(replace_size_with_probe_px(a, next)?),
            Box::new(replace_size_with_probe_px(b, next)?),
            Box::new(replace_size_with_probe_px(c, next)?),
        ),
        CalcExpr::MathFn { name, args } => {
            let mut out = Vec::with_capacity(args.len());
            for arg in args {
                match arg {
                    CalcMathArg::Keyword(kw) => out.push(CalcMathArg::Keyword(kw.clone())),
                    CalcMathArg::Expr(e) => {
                        out.push(CalcMathArg::Expr(replace_size_with_probe_px(e, next)?));
                    }
                }
            }
            CalcExpr::MathFn {
                name: name.clone(),
                args: out,
            }
        }
    })
}

fn is_valid_calc_size_expr(expr: &CalcExpr, allow_size: bool) -> bool {
    let (has_size, has_var) = scan_calc_expr(expr);
    if has_var || (has_size && !allow_size) {
        return false;
    }
    let ctx = dummy_calc_ctx();
    let Some(probed) = replace_size_with_probe_px(expr, 0) else {
        return false;
    };
    eval_calc_expr(&probed, &ctx).is_some_and(|q| q.is_length_percentage())
}

fn is_valid_basis_keyword(
    lower: &str,
    allow_auto: bool,
    allow_content: bool,
    allow_webkit_fill_available: bool,
) -> bool {
    match lower {
        "any" | "min-content" | "max-content" | "fit-content" | "stretch" => true,
        "auto" => allow_auto,
        "content" => allow_content,
        "-webkit-fill-available" => allow_webkit_fill_available,
        _ => false,
    }
}

/// 按属性族规则校验 `calc-size()`（支持递归校验嵌套 `calc-size()` 基值）。
pub(crate) fn is_valid_calc_size_for_prop(
    value: &CssValue,
    allow_auto: bool,
    allow_content: bool,
    allow_webkit_fill_available: bool,
) -> bool {
    let mut current = value;
    for _ in 0..=MAX_CALC_SIZE_NESTING {
        let CssValue::Function { name, args } = current else {
            return false;
        };
        if !name.eq_ignore_ascii_case("calc-size") || args.len() != 2 {
            return false;
        }
        let CssValue::Calc(expr) = &args[1] else {
            return false;
        };
        let is_any = matches!(&args[0], CssValue::Ident(s) if s.eq_ignore_ascii_case("any"));
        if !is_valid_calc_size_expr(expr, !is_any) {
            return false;
        }
        match &args[0] {
            CssValue::Ident(s) => {
                return is_valid_basis_keyword(
                    &s.to_ascii_lowercase(),
                    allow_auto,
                    allow_content,
                    allow_webkit_fill_available,
                );
            }
            CssValue::Calc(basis_expr) => {
                return is_valid_calc_size_expr(basis_expr, false);
            }
            nested @ CssValue::Function { name, .. } if name.eq_ignore_ascii_case("calc-size") => {
                current = nested;
            }
            _ => return false,
        }
    }
    false
}

fn qty_to_canon(qty: EvalQty) -> Option<CanonMathNode> {
    match qty {
        EvalQty::Number(n) => Some(CanonMathNode::num(n)),
        EvalQty::Px(px) => Some(CanonMathNode::px(px)),
        EvalQty::Percent(pct) => Some(CanonMathNode::pct(pct)),
        EvalQty::PxPercent { px, pct } => Some(CanonMathNode::sum(vec![
            (false, CanonMathNode::pct(pct)),
            (false, CanonMathNode::px(px)),
        ])),
        EvalQty::DeferredMath(node) | EvalQty::DeferredNumber(node) => {
            CanonMathNode::from_deferred(&node)
        }
        EvalQty::Deg(d) => Some(CanonMathNode::unit_val(d, "deg")),
        EvalQty::Ms(m) => Some(CanonMathNode::unit_val(m, "ms")),
        EvalQty::Hz(h) => Some(CanonMathNode::unit_val(h, "hz")),
        EvalQty::Dppx(r) => Some(CanonMathNode::unit_val(r, "dppx")),
        EvalQty::Compound { .. }
        | EvalQty::LinearCompound { .. }
        | EvalQty::DeferredCompound { .. } => None,
    }
}

fn reduce_expr(expr: &CalcExpr, ctx: &CalcContext, depth: usize) -> Option<CanonMathNode> {
    if depth > MAX_CANON_MATH_DEPTH {
        return None;
    }
    let (has_size, has_var) = scan_calc_expr(expr);
    if has_var {
        return None;
    }
    if !has_size
        && let Some(qty) = eval_calc_expr(expr, ctx)
        && let Some(canon) = qty_to_canon(qty)
    {
        return Some(canon);
    }
    let next = depth + 1;
    match expr {
        CalcExpr::SizeKeyword => Some(CanonMathNode::Size),
        CalcExpr::Number(n) => Some(CanonMathNode::num(*n)),
        CalcExpr::Const(c) => Some(CanonMathNode::num(c.value())),
        CalcExpr::Percentage(p) => Some(CanonMathNode::pct(*p)),
        CalcExpr::Dimension { .. } => qty_to_canon(eval_calc_expr(expr, ctx)?),
        CalcExpr::Var { .. } => None,
        CalcExpr::Neg(inner) => Some(reduce_expr(inner, ctx, next)?.negate()),
        CalcExpr::Add(a, b) => Some(CanonMathNode::sum(vec![
            (false, reduce_expr(a, ctx, next)?),
            (false, reduce_expr(b, ctx, next)?),
        ])),
        CalcExpr::Sub(a, b) => Some(CanonMathNode::sum(vec![
            (false, reduce_expr(a, ctx, next)?),
            (true, reduce_expr(b, ctx, next)?),
        ])),
        CalcExpr::Mul(a, b) => Some(CanonMathNode::prod(
            reduce_expr(a, ctx, next)?,
            reduce_expr(b, ctx, next)?,
        )),
        CalcExpr::Div(a, b) => Some(CanonMathNode::div(
            reduce_expr(a, ctx, next)?,
            reduce_expr(b, ctx, next)?,
        )),
        CalcExpr::Min(items) => Some(CanonMathNode::FnCall {
            name: "min".to_owned(),
            keyword: None,
            args: items
                .iter()
                .map(|x| reduce_expr(x, ctx, next))
                .collect::<Option<Vec<_>>>()?,
        }),
        CalcExpr::Max(items) => Some(CanonMathNode::FnCall {
            name: "max".to_owned(),
            keyword: None,
            args: items
                .iter()
                .map(|x| reduce_expr(x, ctx, next))
                .collect::<Option<Vec<_>>>()?,
        }),
        CalcExpr::Clamp(a, b, c) => Some(CanonMathNode::FnCall {
            name: "clamp".to_owned(),
            keyword: None,
            args: vec![
                reduce_expr(a, ctx, next)?,
                reduce_expr(b, ctx, next)?,
                reduce_expr(c, ctx, next)?,
            ],
        }),
        CalcExpr::MathFn { name, args } => {
            let mut keyword = None;
            let mut out = Vec::with_capacity(args.len());
            for arg in args {
                match arg {
                    CalcMathArg::Keyword(kw) => keyword = Some(kw.clone()),
                    CalcMathArg::Expr(e) => out.push(reduce_expr(e, ctx, next)?),
                }
            }
            if name.eq_ignore_ascii_case("round") {
                let mut iter = out.into_iter();
                let val = iter.next()?;
                let step = iter.next();
                return Some(CanonMathNode::round(keyword, val, step));
            }
            Some(CanonMathNode::FnCall {
                name: name.clone(),
                keyword,
                args: out,
            })
        }
    }
}

fn format_calc_size_inner(
    value: &CssValue,
    ctx: &CalcContext,
    allow_auto: bool,
    allow_content: bool,
    allow_webkit_fill_available: bool,
    depth: usize,
) -> Option<String> {
    if depth > MAX_CALC_SIZE_NESTING {
        return None;
    }
    let CssValue::Function { name, args } = value else {
        return None;
    };
    if !name.eq_ignore_ascii_case("calc-size") || args.len() != 2 {
        return None;
    }
    let CssValue::Calc(expr) = &args[1] else {
        return None;
    };
    let (basis_txt, is_any) = match &args[0] {
        CssValue::Ident(s) => {
            let lower = s.to_ascii_lowercase();
            if !is_valid_basis_keyword(
                &lower,
                allow_auto,
                allow_content,
                allow_webkit_fill_available,
            ) {
                return None;
            }
            let any = lower == "any";
            (lower, any)
        }
        CssValue::Calc(basis_expr) => {
            if !is_valid_calc_size_expr(basis_expr, false) {
                return None;
            }
            let canon = reduce_expr(basis_expr, ctx, 0)?;
            (canon.format_inner(), false)
        }
        nested @ CssValue::Function { name, .. } if name.eq_ignore_ascii_case("calc-size") => {
            let txt = format_calc_size_inner(
                nested,
                ctx,
                allow_auto,
                allow_content,
                allow_webkit_fill_available,
                depth + 1,
            )?;
            (txt, false)
        }
        _ => return None,
    };
    if !is_valid_calc_size_expr(expr, !is_any) {
        return None;
    }
    let canon = reduce_expr(expr, ctx, 0)?;
    let expr_txt = canon.format_inner();
    Some(format!("calc-size({basis_txt}, {expr_txt})"))
}

/// 求值 `calc-size()`：解析相对长度并按 Blink 规范序列化，同时返回布局占位（`max-*` 用 `None`，其余用 `Auto`）。
pub(crate) fn eval_calc_size(
    value: &CssValue,
    ctx: &CalcContext,
    allow_auto: bool,
    allow_content: bool,
    allow_webkit_fill_available: bool,
) -> Option<(SizeValue, String)> {
    let txt = format_calc_size_inner(
        value,
        ctx,
        allow_auto,
        allow_content,
        allow_webkit_fill_available,
        0,
    )?;
    let fallback = if allow_auto {
        SizeValue::Auto
    } else {
        SizeValue::None
    };
    Some((fallback, txt))
}
