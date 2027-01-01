//! 纯 AST 级 CSS Color 5 相对颜色数学函数量纲与槽位校验器（零词法/解析器依赖）。
//!
//! 供 `zenui-css-value-parse` 与 `zenui-style`（无论是否启用 `runtime-css`）共享单一权威实现，
//! 直接复用 [`crate::value_calc_type`] 的 CSS Values 4 量纲指数向量代数与 `MAX_VALUE_DEPTH` / 节点预算，
//! 彻底消除静态与动态模式间的影子校验器分叉与字符串往返开销。

use crate::value::{
    CalcExpr, CalcMathArg, ColorChannelSlot, CssValue, ListSeparator, MAX_VALUE_DEPTH,
};
use crate::value_calc_type::{
    BaseDim, CalcDimType, DimVec, InferOp, add_types, apply_infer_op, combine_final_results,
    div_types, infer_calc_dim_type, mul_types,
};

/// 单次相对颜色数学函数校验允许访问的最大多子节点数，阻断恶意宽 AST DoS。
const MAX_REL_MATH_NODES: usize = 16_384;

/// 判定函数名（已转 ASCII 小写）是否为 CSS Values 4 数学函数。
#[doc(hidden)]
#[must_use]
pub fn is_css_math_fn_name(lower: &str) -> bool {
    matches!(
        lower,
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

fn charge_node(nodes: &mut usize, count: usize) -> Option<()> {
    *nodes = nodes.saturating_add(count);
    (*nodes <= MAX_REL_MATH_NODES).then_some(())
}

/// 迭代校验 `CalcExpr` 嵌套深度（单目 `Neg` 不计入深度，与解析期及 DoS 单测口径一致）。
fn check_calc_expr_depth(root: &CalcExpr, base_depth: usize, nodes: &mut usize) -> Option<()> {
    let mut stack = vec![(root, base_depth)];
    while let Some((cur, depth)) = stack.pop() {
        match cur {
            CalcExpr::Neg(inner) => {
                // 一元取反链不增加结构嵌套深度，仅迭代解包防止栈溢出。
                stack.push((inner, depth));
            }
            CalcExpr::Number(_)
            | CalcExpr::Const(_)
            | CalcExpr::Percentage(_)
            | CalcExpr::Dimension { .. }
            | CalcExpr::SizeKeyword
            | CalcExpr::Var { .. } => {
                charge_node(nodes, 1)?;
            }
            CalcExpr::Add(a, b)
            | CalcExpr::Sub(a, b)
            | CalcExpr::Mul(a, b)
            | CalcExpr::Div(a, b) => {
                if depth >= MAX_VALUE_DEPTH {
                    return None;
                }
                charge_node(nodes, 1)?;
                stack.push((b, depth + 1));
                stack.push((a, depth + 1));
            }
            CalcExpr::Min(xs) | CalcExpr::Max(xs) => {
                if depth >= MAX_VALUE_DEPTH || xs.is_empty() {
                    return None;
                }
                charge_node(nodes, xs.len())?;
                for x in xs {
                    stack.push((x, depth + 1));
                }
            }
            CalcExpr::Clamp(a, b, c) => {
                if depth >= MAX_VALUE_DEPTH {
                    return None;
                }
                charge_node(nodes, 1)?;
                stack.push((c, depth + 1));
                stack.push((b, depth + 1));
                stack.push((a, depth + 1));
            }
            CalcExpr::MathFn { args, .. } => {
                if depth >= MAX_VALUE_DEPTH {
                    return None;
                }
                charge_node(nodes, args.len().max(1))?;
                for arg in args {
                    if let CalcMathArg::Expr(e) = arg {
                        stack.push((e, depth + 1));
                    }
                }
            }
        }
    }
    Some(())
}

/// 迭代展平空白分隔 `List`（单元素 `List` 包装链按零深度/零宽节点迭代解包，多元素计入预算）。
fn flatten_space_list<'a>(root: &'a CssValue, nodes: &mut usize) -> Option<Vec<&'a CssValue>> {
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(mut cur) = stack.pop() {
        while let CssValue::List {
            separator: ListSeparator::Space,
            items,
        } = cur
        {
            match items.as_slice() {
                [] => return None,
                [only] => {
                    cur = only;
                }
                many => {
                    charge_node(nodes, many.len())?;
                    for it in many.iter().rev() {
                        stack.push(it);
                    }
                    cur = stack.pop()?;
                }
            }
        }
        if matches!(
            cur,
            CssValue::List {
                separator: ListSeparator::Comma,
                ..
            } | CssValue::Empty
        ) {
            return None;
        }
        charge_node(nodes, 1)?;
        out.push(cur);
    }
    (!out.is_empty()).then_some(out)
}

fn eval_rel_math_expr(
    val: &CssValue,
    rel_keywords: &[&str],
    depth: usize,
    nodes: &mut usize,
) -> Option<CalcDimType> {
    if depth > MAX_VALUE_DEPTH {
        return None;
    }
    let toks = flatten_space_list(val, nodes)?;
    let mut pos = 0usize;
    let ty = parse_rel_sum(&toks, &mut pos, rel_keywords, depth, nodes)?;
    (pos == toks.len()).then_some(ty)
}

fn parse_rel_sum(
    toks: &[&CssValue],
    pos: &mut usize,
    rel_keywords: &[&str],
    depth: usize,
    nodes: &mut usize,
) -> Option<CalcDimType> {
    let mut lhs = parse_rel_product(toks, pos, rel_keywords, depth, nodes)?;
    while let Some(CssValue::Delim('+' | '-')) = toks.get(*pos).copied() {
        *pos += 1;
        let rhs = parse_rel_product(toks, pos, rel_keywords, depth, nodes)?;
        lhs = add_types(lhs, rhs)?;
    }
    Some(lhs)
}

fn parse_rel_product(
    toks: &[&CssValue],
    pos: &mut usize,
    rel_keywords: &[&str],
    depth: usize,
    nodes: &mut usize,
) -> Option<CalcDimType> {
    let mut lhs = parse_rel_atom(toks, pos, rel_keywords, depth, nodes)?;
    while let Some(CssValue::Delim(op @ ('*' | '/'))) = toks.get(*pos).copied() {
        *pos += 1;
        let rhs = parse_rel_atom(toks, pos, rel_keywords, depth, nodes)?;
        lhs = if *op == '*' {
            mul_types(lhs, rhs)?
        } else {
            div_types(lhs, rhs)?
        };
    }
    Some(lhs)
}

fn parse_rel_atom(
    toks: &[&CssValue],
    pos: &mut usize,
    rel_keywords: &[&str],
    depth: usize,
    nodes: &mut usize,
) -> Option<CalcDimType> {
    let tok = *toks.get(*pos)?;
    *pos += 1;
    match tok {
        CssValue::Number(n) if n.is_finite() => Some(CalcDimType::Concrete(DimVec::number())),
        CssValue::Percentage(p) if p.is_finite() => {
            Some(CalcDimType::Concrete(DimVec::unit(BaseDim::Percent)))
        }
        CssValue::Dimension { value, unit } if value.is_finite() => {
            let dim = BaseDim::from_unit(unit)?;
            Some(CalcDimType::Concrete(DimVec::unit(dim)))
        }
        CssValue::Ident(id) => {
            let lower = id.to_ascii_lowercase();
            if rel_keywords.iter().any(|k| lower == *k)
                || matches!(
                    lower.as_str(),
                    "pi" | "e" | "infinity" | "-infinity" | "nan"
                )
            {
                Some(CalcDimType::Concrete(DimVec::number()))
            } else {
                None
            }
        }
        CssValue::Var { .. } => Some(CalcDimType::Dynamic),
        CssValue::Calc(expr) => {
            if depth >= MAX_VALUE_DEPTH {
                return None;
            }
            check_calc_expr_depth(expr, depth + 1, nodes)?;
            infer_calc_dim_type(expr)
        }
        CssValue::ParenBlock(inner) => {
            // 迭代剥离连续括号层，防止恶意深层 `ParenBlock` 栈溢出。
            let mut cur = inner.as_ref();
            let mut next_depth = depth + 1;
            if next_depth > MAX_VALUE_DEPTH {
                return None;
            }
            while let CssValue::ParenBlock(nested) = cur {
                next_depth += 1;
                if next_depth > MAX_VALUE_DEPTH {
                    return None;
                }
                cur = nested.as_ref();
            }
            eval_rel_math_expr(cur, rel_keywords, next_depth, nodes)
        }
        CssValue::Function { name, args } => {
            let lower = name.to_ascii_lowercase();
            if !is_css_math_fn_name(&lower) || depth >= MAX_VALUE_DEPTH {
                return None;
            }
            eval_rel_math_fn(&lower, args, rel_keywords, depth + 1, nodes)
        }
        _ => None,
    }
}

fn is_single_ident_keyword<'a>(v: &'a CssValue, nodes: &mut usize) -> Option<&'a str> {
    let mut cur = v;
    while let CssValue::List {
        separator: ListSeparator::Space,
        items,
    } = cur
    {
        if items.len() != 1 {
            return None;
        }
        cur = &items[0];
    }
    if let CssValue::Ident(id) = cur {
        charge_node(nodes, 1)?;
        Some(id.as_str())
    } else {
        None
    }
}

fn eval_rel_math_fn(
    lower: &str,
    args: &[CssValue],
    rel_keywords: &[&str],
    depth: usize,
    nodes: &mut usize,
) -> Option<CalcDimType> {
    if depth > MAX_VALUE_DEPTH || args.is_empty() {
        return None;
    }
    charge_node(nodes, 1)?;
    match lower {
        "calc" => {
            let [only] = args else {
                return None;
            };
            eval_rel_math_expr(only, rel_keywords, depth, nodes)
        }
        "min" | "max" => {
            let mut arg_types = Vec::with_capacity(args.len());
            for arg in args {
                arg_types.push(eval_rel_math_expr(arg, rel_keywords, depth, nodes)?);
            }
            combine_final_results(&arg_types)
        }
        "clamp" => {
            if args.len() == 3 {
                let mut arg_types = Vec::with_capacity(3);
                if !is_single_ident_keyword(&args[0], nodes)
                    .is_some_and(|kw| kw.eq_ignore_ascii_case("none"))
                {
                    arg_types.push(eval_rel_math_expr(&args[0], rel_keywords, depth, nodes)?);
                }
                arg_types.push(eval_rel_math_expr(&args[1], rel_keywords, depth, nodes)?);
                if !is_single_ident_keyword(&args[2], nodes)
                    .is_some_and(|kw| kw.eq_ignore_ascii_case("none"))
                {
                    arg_types.push(eval_rel_math_expr(&args[2], rel_keywords, depth, nodes)?);
                }
                if arg_types.len() == 1 {
                    arg_types.pop()
                } else {
                    combine_final_results(&arg_types)
                }
            } else if (1..3).contains(&args.len()) {
                let mut has_dynamic = false;
                for arg in args {
                    if args.len() == 2
                        && is_single_ident_keyword(arg, nodes)
                            .is_some_and(|kw| kw.eq_ignore_ascii_case("none"))
                    {
                        continue;
                    }
                    let ty = eval_rel_math_expr(arg, rel_keywords, depth, nodes)?;
                    has_dynamic |= matches!(ty, CalcDimType::Dynamic);
                }
                has_dynamic.then_some(CalcDimType::Dynamic)
            } else {
                None
            }
        }
        "round" => {
            let first_is_strategy = is_single_ident_keyword(&args[0], nodes).is_some_and(|kw| {
                matches!(
                    kw.to_ascii_lowercase().as_str(),
                    "nearest" | "up" | "down" | "to-zero"
                )
            });
            let expr_args = if first_is_strategy { &args[1..] } else { args };
            match expr_args {
                [a] => {
                    let mut res = vec![eval_rel_math_expr(a, rel_keywords, depth, nodes)?];
                    apply_infer_op(InferOp::RoundSingle, &mut res)?;
                    res.pop()
                }
                [a, b] => {
                    let ta = eval_rel_math_expr(a, rel_keywords, depth, nodes)?;
                    let tb = eval_rel_math_expr(b, rel_keywords, depth, nodes)?;
                    combine_final_results(&[ta, tb])
                }
                [strategy, b, c] if !first_is_strategy => {
                    // 仅当首参为纯动态 `var(--strategy)` 时允许 3 参数 `round(var(--s), b, c)`。
                    let mut cur = strategy;
                    while let CssValue::List {
                        separator: ListSeparator::Space,
                        items,
                    } = cur
                    {
                        if items.len() != 1 {
                            return None;
                        }
                        cur = &items[0];
                    }
                    if !matches!(cur, CssValue::Var { .. }) {
                        return None;
                    }
                    let tb = eval_rel_math_expr(b, rel_keywords, depth, nodes)?;
                    let tc = eval_rel_math_expr(c, rel_keywords, depth, nodes)?;
                    combine_final_results(&[tb, tc])
                }
                _ => None,
            }
        }
        "mod" | "rem" => match args {
            [a] => {
                let ta = eval_rel_math_expr(a, rel_keywords, depth, nodes)?;
                matches!(ta, CalcDimType::Dynamic).then_some(CalcDimType::Dynamic)
            }
            [a, b] => {
                let ta = eval_rel_math_expr(a, rel_keywords, depth, nodes)?;
                let tb = eval_rel_math_expr(b, rel_keywords, depth, nodes)?;
                combine_final_results(&[ta, tb])
            }
            _ => None,
        },
        "hypot" => {
            let mut arg_types = Vec::with_capacity(args.len());
            for arg in args {
                arg_types.push(eval_rel_math_expr(arg, rel_keywords, depth, nodes)?);
            }
            combine_final_results(&arg_types)
        }
        "abs" => {
            let [a] = args else {
                return None;
            };
            let mut res = vec![eval_rel_math_expr(a, rel_keywords, depth, nodes)?];
            apply_infer_op(InferOp::Abs, &mut res)?;
            res.pop()
        }
        "sign" => {
            let [a] = args else {
                return None;
            };
            let mut res = vec![eval_rel_math_expr(a, rel_keywords, depth, nodes)?];
            apply_infer_op(InferOp::Sign, &mut res)?;
            res.pop()
        }
        "sin" | "cos" | "tan" => {
            let [a] = args else {
                return None;
            };
            let mut res = vec![eval_rel_math_expr(a, rel_keywords, depth, nodes)?];
            apply_infer_op(InferOp::Trig, &mut res)?;
            res.pop()
        }
        "asin" | "acos" | "atan" => {
            let [a] = args else {
                return None;
            };
            let mut res = vec![eval_rel_math_expr(a, rel_keywords, depth, nodes)?];
            apply_infer_op(InferOp::InvTrig, &mut res)?;
            res.pop()
        }
        "atan2" => match args {
            [a] => {
                let ta = eval_rel_math_expr(a, rel_keywords, depth, nodes)?;
                matches!(ta, CalcDimType::Dynamic).then_some(CalcDimType::Dynamic)
            }
            [a, b] => {
                let mut res = vec![
                    eval_rel_math_expr(a, rel_keywords, depth, nodes)?,
                    eval_rel_math_expr(b, rel_keywords, depth, nodes)?,
                ];
                apply_infer_op(InferOp::Atan2, &mut res)?;
                res.pop()
            }
            _ => None,
        },
        "pow" => match args {
            [a] => {
                let ta = eval_rel_math_expr(a, rel_keywords, depth, nodes)?;
                matches!(ta, CalcDimType::Dynamic).then_some(CalcDimType::Dynamic)
            }
            [a, b] => {
                let mut res = vec![
                    eval_rel_math_expr(a, rel_keywords, depth, nodes)?,
                    eval_rel_math_expr(b, rel_keywords, depth, nodes)?,
                ];
                apply_infer_op(InferOp::Pow, &mut res)?;
                res.pop()
            }
            _ => None,
        },
        "log" => {
            if !(1..=2).contains(&args.len()) {
                return None;
            }
            let mut res = Vec::with_capacity(args.len());
            for arg in args {
                res.push(eval_rel_math_expr(arg, rel_keywords, depth, nodes)?);
            }
            apply_infer_op(InferOp::Log(args.len()), &mut res)?;
            res.pop()
        }
        "sqrt" | "exp" => {
            let [a] = args else {
                return None;
            };
            let mut res = vec![eval_rel_math_expr(a, rel_keywords, depth, nodes)?];
            apply_infer_op(InferOp::NumberOnly, &mut res)?;
            res.pop()
        }
        _ => None,
    }
}

/// 校验 CSS Color 5 相对颜色中含通道关键字的数学函数表达式（如 `calc(h + 120)`、`min(c, 0.2)`）
/// 在给定通道槽位与允许通道关键字集下是否满足 CSS Values 4 量纲代数与槽位约束。
#[must_use]
pub fn check_relative_color_math_fn(
    name: &str,
    args: &[CssValue],
    slot: ColorChannelSlot,
    rel_keywords: &[&str],
) -> bool {
    let lower = name.to_ascii_lowercase();
    if !is_css_math_fn_name(&lower) || args.is_empty() {
        return false;
    }
    let mut nodes = 0usize;
    let Some(ty) = eval_rel_math_fn(&lower, args, rel_keywords, 0, &mut nodes) else {
        return false;
    };
    match (slot, ty) {
        (_, CalcDimType::Dynamic) => true,
        (ColorChannelSlot::NumPct, CalcDimType::Concrete(v)) => v.is_number() || v.is_percentage(),
        (ColorChannelSlot::AngleNum, CalcDimType::Concrete(v)) => {
            v.is_number() || (v.is_angle() && v.percent_hint.is_none())
        }
        (ColorChannelSlot::NumOnly, CalcDimType::Concrete(v)) => v.is_number(),
        (ColorChannelSlot::PctOnly, CalcDimType::Concrete(v)) => v.is_percentage(),
    }
}
