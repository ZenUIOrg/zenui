//! CSS Values 5 `calc-size(<calc-size-basis>, <calc-sum>)` 校验、求值与规范序列化。
//!
//! 计算值阶段绝不将 `calc-size(...)` 坍缩为裸长度或百分比：即使基值为 `any` 或表达式为常量
//! `100px`，仍保留规范化 `calc-size(<basis>, <expr>)` 文本并通过 `computed_text_overrides`
//! 参与 `ComputedStyle::Eq`、`inherit` 与 `ResolveTrace::computed_value`。

use zenui_css::value::{CalcExpr, CalcMathArg, CssValue, Unit};

use super::calc_eval::{
    CalcContext, EvalQty, eval_calc_expr, format_calc_number, format_css_number,
};
use super::types::SizeValue;

/// 允许的最大嵌套 `calc-size()` 与表达式求值深度。
const MAX_CALC_SIZE_DEPTH: usize = 32;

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
    if depth > MAX_CALC_SIZE_DEPTH {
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
    for _ in 0..=MAX_CALC_SIZE_DEPTH {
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

/// 符号化规约树，用于 `calc-size()` 相对单位求值、常量折叠与规范序列化。
#[derive(Clone, Debug)]
enum SymNode {
    Num(f64),
    Px(f64),
    Pct(f64),
    UnitVal(f64, &'static str),
    Size,
    /// `(negated, term)` 规范化求和，按 `%` -> `px` -> 其它项保序排列。
    Sum(Vec<(bool, SymNode)>),
    /// 规范化乘积：`scalar` 在 `has_scalar` 为真时置于最左（保留 `0 * size`、消除 `1 * x`）。
    Prod {
        scalar: f64,
        has_scalar: bool,
        factors: Vec<SymNode>,
    },
    Div(Box<SymNode>, Box<SymNode>),
    FnCall {
        name: String,
        keyword: Option<String>,
        args: Vec<SymNode>,
    },
    Deferred(String),
}

fn strip_outer_calc(css: &str) -> String {
    if let Some(inner) = css.strip_prefix("calc(").and_then(|s| s.strip_suffix(')')) {
        inner.to_owned()
    } else {
        css.to_owned()
    }
}

fn negate_sym(node: SymNode) -> SymNode {
    match node {
        SymNode::Num(n) => SymNode::Num(-n),
        SymNode::Px(v) => SymNode::Px(-v),
        SymNode::Pct(v) => SymNode::Pct(-v),
        SymNode::UnitVal(v, u) => SymNode::UnitVal(-v, u),
        SymNode::Sum(terms) => make_sum(terms.into_iter().map(|(neg, t)| (!neg, t)).collect()),
        SymNode::Prod {
            scalar,
            has_scalar,
            factors,
        } => {
            if has_scalar {
                SymNode::Prod {
                    scalar: -scalar,
                    has_scalar: true,
                    factors,
                }
            } else {
                make_prod(
                    SymNode::Num(-1.0),
                    SymNode::Prod {
                        scalar,
                        has_scalar,
                        factors,
                    },
                )
            }
        }
        other => SymNode::Prod {
            scalar: -1.0,
            has_scalar: true,
            factors: vec![other],
        },
    }
}

fn push_sum_term(
    pct_sum: &mut Option<f64>,
    px_sum: &mut Option<f64>,
    num_sum: &mut Option<f64>,
    others: &mut Vec<(bool, SymNode)>,
    negated: bool,
    node: SymNode,
) {
    match node {
        SymNode::Sum(inner) => {
            for (inner_neg, inner_node) in inner {
                push_sum_term(
                    pct_sum,
                    px_sum,
                    num_sum,
                    others,
                    negated ^ inner_neg,
                    inner_node,
                );
            }
        }
        SymNode::Pct(v) => {
            let signed = if negated { -v } else { v };
            *pct_sum = Some(pct_sum.map_or(signed, |acc| acc + signed));
        }
        SymNode::Px(v) => {
            let signed = if negated { -v } else { v };
            *px_sum = Some(px_sum.map_or(signed, |acc| acc + signed));
        }
        SymNode::Num(v) => {
            let signed = if negated { -v } else { v };
            *num_sum = Some(num_sum.map_or(signed, |acc| acc + signed));
        }
        other => others.push((negated, other)),
    }
}

fn make_sum(raw_terms: Vec<(bool, SymNode)>) -> SymNode {
    let mut pct_sum: Option<f64> = None;
    let mut px_sum: Option<f64> = None;
    let mut num_sum: Option<f64> = None;
    let mut others: Vec<(bool, SymNode)> = Vec::new();
    for (neg, node) in raw_terms {
        push_sum_term(
            &mut pct_sum,
            &mut px_sum,
            &mut num_sum,
            &mut others,
            neg,
            node,
        );
    }
    let mut out = Vec::with_capacity(
        usize::from(pct_sum.is_some())
            + usize::from(px_sum.is_some())
            + usize::from(num_sum.is_some())
            + others.len(),
    );
    if let Some(p) = pct_sum {
        out.push((false, SymNode::Pct(p)));
    }
    if let Some(px) = px_sum {
        out.push((false, SymNode::Px(px)));
    }
    if let Some(n) = num_sum {
        out.push((false, SymNode::Num(n)));
    }
    out.extend(others);
    if out.len() == 1 {
        let (neg, single) = out.pop().expect("len checked");
        return if neg { negate_sym(single) } else { single };
    }
    SymNode::Sum(out)
}

fn push_prod_factor(
    scalar: &mut f64,
    has_scalar: &mut bool,
    factors: &mut Vec<SymNode>,
    node: SymNode,
) {
    match node {
        SymNode::Num(n) => {
            *scalar = if *has_scalar { *scalar * n } else { n };
            *has_scalar = true;
        }
        SymNode::Prod {
            scalar: s,
            has_scalar: hs,
            factors: inner,
        } => {
            if hs {
                *scalar = if *has_scalar { *scalar * s } else { s };
                *has_scalar = true;
            }
            for f in inner {
                push_prod_factor(scalar, has_scalar, factors, f);
            }
        }
        other => factors.push(other),
    }
}

fn factor_sort_rank(node: &SymNode) -> u8 {
    match node {
        SymNode::Num(_) => 0,
        SymNode::Pct(_) => 1,
        SymNode::Px(_) | SymNode::UnitVal(_, _) => 2,
        _ => 3,
    }
}

fn make_prod(a: SymNode, b: SymNode) -> SymNode {
    let mut scalar = 1.0;
    let mut has_scalar = false;
    let mut factors = Vec::new();
    push_prod_factor(&mut scalar, &mut has_scalar, &mut factors, a);
    push_prod_factor(&mut scalar, &mut has_scalar, &mut factors, b);
    if factors.is_empty() {
        return SymNode::Num(scalar);
    }
    if has_scalar
        && let Some(idx) = factors
            .iter()
            .position(|f| matches!(f, SymNode::Px(_) | SymNode::Pct(_) | SymNode::UnitVal(_, _)))
    {
        match &mut factors[idx] {
            SymNode::Px(v) | SymNode::Pct(v) | SymNode::UnitVal(v, _) => *v *= scalar,
            _ => {}
        }
        has_scalar = false;
        scalar = 1.0;
    }
    factors.sort_by_key(factor_sort_rank);
    if factors.len() == 1 && (!has_scalar || (scalar == 1.0 && !scalar.is_sign_negative())) {
        return factors.pop().expect("len checked");
    }
    SymNode::Prod {
        scalar,
        has_scalar,
        factors,
    }
}

fn qty_to_sym(qty: EvalQty) -> Option<SymNode> {
    match qty {
        EvalQty::Number(n) => Some(SymNode::Num(n)),
        EvalQty::Px(px) => Some(SymNode::Px(px)),
        EvalQty::Percent(pct) => Some(SymNode::Pct(pct)),
        EvalQty::PxPercent { px, pct } => Some(make_sum(vec![
            (false, SymNode::Pct(pct)),
            (false, SymNode::Px(px)),
        ])),
        EvalQty::DeferredMath(node) | EvalQty::DeferredNumber(node) => {
            Some(SymNode::Deferred(strip_outer_calc(&node.to_css_string())))
        }
        EvalQty::Deg(d) => Some(SymNode::UnitVal(d, "deg")),
        EvalQty::Ms(m) => Some(SymNode::UnitVal(m, "ms")),
        EvalQty::Hz(h) => Some(SymNode::UnitVal(h, "hz")),
        EvalQty::Dppx(r) => Some(SymNode::UnitVal(r, "dppx")),
        EvalQty::Compound { .. }
        | EvalQty::LinearCompound { .. }
        | EvalQty::DeferredCompound { .. } => None,
    }
}

fn reduce_expr(expr: &CalcExpr, ctx: &CalcContext, depth: usize) -> Option<SymNode> {
    if depth > MAX_CALC_SIZE_DEPTH {
        return None;
    }
    let (has_size, has_var) = scan_calc_expr(expr);
    if has_var {
        return None;
    }
    if !has_size
        && let Some(qty) = eval_calc_expr(expr, ctx)
        && let Some(sym) = qty_to_sym(qty)
    {
        return Some(sym);
    }
    let next = depth + 1;
    match expr {
        CalcExpr::SizeKeyword => Some(SymNode::Size),
        CalcExpr::Number(n) => Some(SymNode::Num(*n)),
        CalcExpr::Const(c) => Some(SymNode::Num(c.value())),
        CalcExpr::Percentage(p) => Some(SymNode::Pct(*p)),
        CalcExpr::Dimension { .. } => qty_to_sym(eval_calc_expr(expr, ctx)?),
        CalcExpr::Var { .. } => None,
        CalcExpr::Neg(inner) => Some(negate_sym(reduce_expr(inner, ctx, next)?)),
        CalcExpr::Add(a, b) => Some(make_sum(vec![
            (false, reduce_expr(a, ctx, next)?),
            (false, reduce_expr(b, ctx, next)?),
        ])),
        CalcExpr::Sub(a, b) => Some(make_sum(vec![
            (false, reduce_expr(a, ctx, next)?),
            (true, reduce_expr(b, ctx, next)?),
        ])),
        CalcExpr::Mul(a, b) => Some(make_prod(
            reduce_expr(a, ctx, next)?,
            reduce_expr(b, ctx, next)?,
        )),
        CalcExpr::Div(a, b) => {
            let lhs = reduce_expr(a, ctx, next)?;
            let rhs = reduce_expr(b, ctx, next)?;
            match rhs {
                SymNode::Num(d) => Some(make_prod(lhs, SymNode::Num(1.0 / d))),
                other => Some(SymNode::Div(Box::new(lhs), Box::new(other))),
            }
        }
        CalcExpr::Min(items) => Some(SymNode::FnCall {
            name: "min".to_owned(),
            keyword: None,
            args: items
                .iter()
                .map(|x| reduce_expr(x, ctx, next))
                .collect::<Option<Vec<_>>>()?,
        }),
        CalcExpr::Max(items) => Some(SymNode::FnCall {
            name: "max".to_owned(),
            keyword: None,
            args: items
                .iter()
                .map(|x| reduce_expr(x, ctx, next))
                .collect::<Option<Vec<_>>>()?,
        }),
        CalcExpr::Clamp(a, b, c) => Some(SymNode::FnCall {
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
            Some(SymNode::FnCall {
                name: name.clone(),
                keyword,
                args: out,
            })
        }
    }
}

fn needs_parens_in_sum(node: &SymNode) -> bool {
    match node {
        SymNode::Prod { .. } | SymNode::Div(_, _) => true,
        SymNode::Px(v) | SymNode::Pct(v) | SymNode::UnitVal(v, _) => !v.is_finite(),
        _ => false,
    }
}

fn needs_parens_in_prod(node: &SymNode) -> bool {
    match node {
        SymNode::Sum(_) | SymNode::Prod { .. } | SymNode::Div(_, _) => true,
        SymNode::Px(v) | SymNode::Pct(v) | SymNode::UnitVal(v, _) => !v.is_finite(),
        _ => false,
    }
}

fn format_unit_val(v: f64, unit: &str) -> String {
    if !v.is_finite() {
        format!("{} * 1{unit}", format_calc_number(v))
    } else {
        format!("{}{unit}", format_css_number(v))
    }
}

fn format_sym(node: &SymNode, in_sum: bool, in_prod: bool) -> String {
    let wrap = (in_sum && needs_parens_in_sum(node)) || (in_prod && needs_parens_in_prod(node));
    let inner = match node {
        SymNode::Num(n) => format_calc_number(*n),
        SymNode::Px(v) => format_unit_val(*v, "px"),
        SymNode::Pct(v) => format_unit_val(*v, "%"),
        SymNode::UnitVal(v, u) => format_unit_val(*v, u),
        SymNode::Size => "size".to_owned(),
        SymNode::Deferred(s) => s.clone(),
        SymNode::Sum(terms) => {
            let mut out = String::new();
            for (idx, (neg, term)) in terms.iter().enumerate() {
                if idx == 0 {
                    if *neg {
                        out.push_str(&format_sym(&negate_sym(term.clone()), true, false));
                    } else {
                        out.push_str(&format_sym(term, true, false));
                    }
                    continue;
                }
                if *neg {
                    out.push_str(" - ");
                    out.push_str(&format_sym(term, true, false));
                } else {
                    match term {
                        SymNode::Px(v) if v.is_finite() && *v < 0.0 => {
                            out.push_str(" - ");
                            out.push_str(&format_unit_val(-*v, "px"));
                        }
                        SymNode::Pct(v) if v.is_finite() && *v < 0.0 => {
                            out.push_str(" - ");
                            out.push_str(&format_unit_val(-*v, "%"));
                        }
                        SymNode::Num(v) if v.is_finite() && *v < 0.0 => {
                            out.push_str(" - ");
                            out.push_str(&format_css_number(-*v));
                        }
                        _ => {
                            out.push_str(" + ");
                            out.push_str(&format_sym(term, true, false));
                        }
                    }
                }
            }
            out
        }
        SymNode::Prod {
            scalar,
            has_scalar,
            factors,
        } => {
            let mut parts = Vec::with_capacity(factors.len() + usize::from(*has_scalar));
            if *has_scalar && !(*scalar == 1.0 && !scalar.is_sign_negative()) {
                parts.push(format_calc_number(*scalar));
            }
            for factor in factors {
                parts.push(format_sym(factor, false, true));
            }
            parts.join(" * ")
        }
        SymNode::Div(a, b) => format!(
            "{} / {}",
            format_sym(a, false, true),
            format_sym(b, false, true)
        ),
        SymNode::FnCall {
            name,
            keyword,
            args,
        } => {
            let mut rendered = Vec::with_capacity(args.len() + usize::from(keyword.is_some()));
            if let Some(kw) = keyword {
                rendered.push(kw.clone());
            }
            for arg in args {
                rendered.push(format_sym(arg, false, false));
            }
            format!("{name}({})", rendered.join(", "))
        }
    };
    if wrap { format!("({inner})") } else { inner }
}

fn format_calc_size_inner(
    value: &CssValue,
    ctx: &CalcContext,
    allow_auto: bool,
    allow_content: bool,
    allow_webkit_fill_available: bool,
    depth: usize,
) -> Option<String> {
    if depth > MAX_CALC_SIZE_DEPTH {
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
            let sym = reduce_expr(basis_expr, ctx, 0)?;
            (format_sym(&sym, false, false), false)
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
    let sym = reduce_expr(expr, ctx, 0)?;
    let expr_txt = format_sym(&sym, false, false);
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
