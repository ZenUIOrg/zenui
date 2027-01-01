//! 类型化静态级联 IR（`ZCT1`）的 `CalcExpr` 单节点水合子模块（拆离自 `static_ir_hydrate_nodes.rs`）。
//!
//! 执行单个连续 `calc()` 段的深度/运算符上限、`MathFn` 白名单与参数元数/关键字约束、
//! `var()` 回退原文单源校验以及节点+子树堆字节先计费后分配预算。

use zenui_css_ir::value::{CalcExpr, CalcMathArg, CssValue};

use super::super::property::{MAX_INTERNED_NAME_BYTES, PropertyId};
use super::super::raw_ast_verify::validate_var_fallback_raw;
use super::super::sheet::SheetParseError;
use super::super::static_ir::{NONE_U32, StaticCalc};
use super::{
    HydrateBudget, MAX_MATH_FN_ARGS, MAX_SINGLE_CALC_DEPTH, MAX_SINGLE_CALC_OPS, bad_static,
    f64_at, materialize_unit, opt_str_at, precheck_val_children, str_at, u32_slice,
    validate_unit_spec,
};

const CALC_EXPR_SIZE: usize = std::mem::size_of::<CalcExpr>();
const CALC_MATH_ARG_SIZE: usize = std::mem::size_of::<CalcMathArg>();

pub(super) struct BuiltCalc {
    pub(super) calc: CalcExpr,
    pub(super) size: usize,
    pub(super) bytes: usize,
    pub(super) calc_depth: u16,
    pub(super) val_depth: u16,
    pub(super) ops: usize,
    pub(super) has_unescaped_raw: bool,
}

fn is_valid_calc_math_fn_name(name: &str) -> bool {
    matches!(
        name,
        "clamp"
            | "round"
            | "mod"
            | "rem"
            | "atan2"
            | "pow"
            | "sin"
            | "cos"
            | "tan"
            | "asin"
            | "acos"
            | "atan"
            | "sqrt"
            | "exp"
            | "abs"
            | "sign"
            | "log"
            | "hypot"
    )
}

#[allow(clippy::too_many_arguments)]
fn precheck_calc_children(
    ids: &[u32],
    base_bytes: usize,
    op_cost: usize,
    calc_sizes: &[usize],
    calc_bytes: &[usize],
    calc_depths: &[u16],
    calc_val_depths: &[u16],
    calc_ops: &[usize],
    calc_has_raw: &[bool],
    budget: &HydrateBudget,
) -> Result<(usize, usize, u16, u16, usize, bool), SheetParseError> {
    let mut size = 1usize;
    let mut bytes = base_bytes;
    let mut ops = op_cost;
    budget.preview_nodes_fit(size)?;
    budget.preview_bytes_fit(bytes)?;
    if ops > MAX_SINGLE_CALC_OPS {
        return Err(bad_static("static IR calc operator count exceeds limit"));
    }
    let mut max_calc_depth = 0u16;
    let mut max_val_depth = 0u16;
    let mut has_raw = false;
    for &id in ids {
        let i = id as usize;
        if i >= calc_sizes.len() {
            return Err(bad_static("missing calc child in static IR"));
        }
        size = size
            .checked_add(calc_sizes[i])
            .ok_or_else(|| bad_static("static IR hydrated AST node budget overflow"))?;
        bytes = bytes
            .checked_add(calc_bytes[i])
            .ok_or_else(|| bad_static("static IR hydrated byte budget overflow"))?;
        ops = ops.saturating_add(calc_ops[i]);
        if ops > MAX_SINGLE_CALC_OPS {
            return Err(bad_static("static IR calc operator count exceeds limit"));
        }
        budget.preview_nodes_fit(size)?;
        budget.preview_bytes_fit(bytes)?;
        max_calc_depth = max_calc_depth.max(calc_depths[i]);
        max_val_depth = max_val_depth.max(calc_val_depths[i]);
        has_raw |= calc_has_raw[i];
    }
    let calc_depth = max_calc_depth.saturating_add(1);
    if calc_depth > MAX_SINGLE_CALC_DEPTH {
        return Err(bad_static("static IR calc depth exceeds limit"));
    }
    Ok((size, bytes, calc_depth, max_val_depth, ops, has_raw))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_one_calc(
    node: StaticCalc,
    strings: &[&str],
    f64s: &[f64],
    u32s: &[u32],
    vals: &[Option<CssValue>],
    calcs: &[Option<CalcExpr>],
    val_sizes: &[usize],
    calc_sizes: &[usize],
    val_bytes: &[usize],
    calc_bytes: &[usize],
    val_depths: &[u16],
    calc_depths: &[u16],
    calc_val_depths: &[u16],
    calc_ops: &[usize],
    val_has_raw: &[bool],
    calc_has_raw: &[bool],
    budget: &mut HydrateBudget,
) -> Result<BuiltCalc, SheetParseError> {
    let clone_calc = |idx: u32| -> Result<CalcExpr, SheetParseError> {
        calcs
            .get(idx as usize)
            .and_then(|c| c.clone())
            .ok_or_else(|| bad_static("missing calc child in static IR"))
    };
    match node {
        StaticCalc::Num(fi) => {
            let v = f64_at(f64s, fi)?;
            budget.charge_nodes(1)?;
            budget.charge_bytes(CALC_EXPR_SIZE)?;
            Ok(BuiltCalc {
                calc: CalcExpr::Number(v),
                size: 1,
                bytes: CALC_EXPR_SIZE,
                calc_depth: 1,
                val_depth: 0,
                ops: 0,
                has_unescaped_raw: false,
            })
        }
        StaticCalc::Const(c) => {
            budget.charge_nodes(1)?;
            budget.charge_bytes(CALC_EXPR_SIZE)?;
            Ok(BuiltCalc {
                calc: CalcExpr::Const(c.to_css()),
                size: 1,
                bytes: CALC_EXPR_SIZE,
                calc_depth: 1,
                val_depth: 0,
                ops: 0,
                has_unescaped_raw: false,
            })
        }
        StaticCalc::Pct(fi) => {
            let v = f64_at(f64s, fi)?;
            budget.charge_nodes(1)?;
            budget.charge_bytes(CALC_EXPR_SIZE)?;
            Ok(BuiltCalc {
                calc: CalcExpr::Percentage(v),
                size: 1,
                bytes: CALC_EXPR_SIZE,
                calc_depth: 1,
                val_depth: 0,
                ops: 0,
                has_unescaped_raw: false,
            })
        }
        StaticCalc::Dim(fi, unit) => {
            let value = f64_at(f64s, fi)?;
            let (custom_str, unit_bytes) = validate_unit_spec(unit, strings)?;
            let bytes = CALC_EXPR_SIZE.saturating_add(unit_bytes);
            budget.charge_nodes(1)?;
            budget.charge_bytes(bytes)?;
            Ok(BuiltCalc {
                calc: CalcExpr::Dimension {
                    value,
                    unit: materialize_unit(unit, custom_str),
                },
                size: 1,
                bytes,
                calc_depth: 1,
                val_depth: 0,
                ops: 0,
                has_unescaped_raw: false,
            })
        }
        StaticCalc::SizeKeyword => {
            budget.charge_nodes(1)?;
            budget.charge_bytes(CALC_EXPR_SIZE)?;
            Ok(BuiltCalc {
                calc: CalcExpr::SizeKeyword,
                size: 1,
                bytes: CALC_EXPR_SIZE,
                calc_depth: 1,
                val_depth: 0,
                ops: 0,
                has_unescaped_raw: false,
            })
        }
        StaticCalc::Var(name_idx, fb_idx, fb_raw_idx) => {
            let name = str_at(strings, name_idx)?;
            if !PropertyId::is_valid_custom_name(name) || name.len() > MAX_INTERNED_NAME_BYTES {
                return Err(bad_static("invalid calc var() name in static IR"));
            }
            if (fb_idx == NONE_U32) != (fb_raw_idx == NONE_U32) {
                return Err(bad_static(
                    "calc var() fallback AST and fallback_raw must either both be present or both be NONE in static IR",
                ));
            }
            let fb_raw_opt = opt_str_at(strings, fb_raw_idx)?;
            let base = CALC_EXPR_SIZE
                .saturating_add(name.len())
                .saturating_add(fb_raw_opt.map_or(0, str::len));
            let (size, bytes, val_depth) = if fb_idx == NONE_U32 {
                budget.preview_nodes_fit(1)?;
                budget.preview_bytes_fit(base)?;
                (1, base, 0)
            } else {
                let fb_ref = vals
                    .get(fb_idx as usize)
                    .and_then(Option::as_ref)
                    .ok_or_else(|| bad_static("missing calc var fallback in static IR"))?;
                let fb_raw = fb_raw_opt.expect("bi-implication checked");
                validate_var_fallback_raw(budget, fb_raw, fb_ref)?;
                let (s, b, d, _) = precheck_val_children(
                    &[fb_idx],
                    false,
                    base,
                    val_sizes,
                    val_bytes,
                    val_depths,
                    val_has_raw,
                    budget,
                )?;
                (s, b, d)
            };
            budget.charge_nodes(size)?;
            budget.charge_bytes(bytes)?;
            let fallback = if fb_idx == NONE_U32 {
                None
            } else {
                let v = vals
                    .get(fb_idx as usize)
                    .and_then(|v| v.clone())
                    .ok_or_else(|| bad_static("missing calc var fallback in static IR"))?;
                Some(Box::new(v))
            };
            Ok(BuiltCalc {
                calc: CalcExpr::Var {
                    name: name.to_owned(),
                    fallback,
                    fallback_raw: fb_raw_opt.map(str::to_owned),
                },
                size,
                bytes,
                calc_depth: 1,
                val_depth,
                ops: 0,
                has_unescaped_raw: false,
            })
        }
        StaticCalc::Neg(a) => {
            let (size, bytes, calc_depth, val_depth, ops, has_raw) = precheck_calc_children(
                &[a],
                CALC_EXPR_SIZE,
                0,
                calc_sizes,
                calc_bytes,
                calc_depths,
                calc_val_depths,
                calc_ops,
                calc_has_raw,
                budget,
            )?;
            budget.charge_nodes(size)?;
            budget.charge_bytes(bytes)?;
            Ok(BuiltCalc {
                calc: CalcExpr::Neg(Box::new(clone_calc(a)?)),
                size,
                bytes,
                calc_depth,
                val_depth,
                ops,
                has_unescaped_raw: has_raw,
            })
        }
        StaticCalc::Add(a, b)
        | StaticCalc::Sub(a, b)
        | StaticCalc::Mul(a, b)
        | StaticCalc::Div(a, b) => {
            let (size, bytes, calc_depth, val_depth, ops, has_raw) = precheck_calc_children(
                &[a, b],
                CALC_EXPR_SIZE,
                1,
                calc_sizes,
                calc_bytes,
                calc_depths,
                calc_val_depths,
                calc_ops,
                calc_has_raw,
                budget,
            )?;
            budget.charge_nodes(size)?;
            budget.charge_bytes(bytes)?;
            let ca = Box::new(clone_calc(a)?);
            let cb = Box::new(clone_calc(b)?);
            let built = match node {
                StaticCalc::Add(..) => CalcExpr::Add(ca, cb),
                StaticCalc::Sub(..) => CalcExpr::Sub(ca, cb),
                StaticCalc::Mul(..) => CalcExpr::Mul(ca, cb),
                StaticCalc::Div(..) => CalcExpr::Div(ca, cb),
                _ => unreachable!(),
            };
            Ok(BuiltCalc {
                calc: built,
                size,
                bytes,
                calc_depth,
                val_depth,
                ops,
                has_unescaped_raw: has_raw,
            })
        }
        StaticCalc::Min(s, len) | StaticCalc::Max(s, len) => {
            let ids = u32_slice(u32s, s, len)?;
            if ids.is_empty() || ids.len() > MAX_MATH_FN_ARGS {
                return Err(bad_static(
                    "CalcExpr::Min/Max arg count out of range in static IR",
                ));
            }
            let op_cost = if ids.len() <= 2 { 1 } else { ids.len() };
            let (size, bytes, calc_depth, val_depth, ops, has_raw) = precheck_calc_children(
                ids,
                CALC_EXPR_SIZE,
                op_cost,
                calc_sizes,
                calc_bytes,
                calc_depths,
                calc_val_depths,
                calc_ops,
                calc_has_raw,
                budget,
            )?;
            budget.charge_nodes(size)?;
            budget.charge_bytes(bytes)?;
            let mut items = Vec::with_capacity(ids.len());
            for &id in ids {
                items.push(clone_calc(id)?);
            }
            let built = if matches!(node, StaticCalc::Min(..)) {
                CalcExpr::Min(items)
            } else {
                CalcExpr::Max(items)
            };
            Ok(BuiltCalc {
                calc: built,
                size,
                bytes,
                calc_depth,
                val_depth,
                ops,
                has_unescaped_raw: has_raw,
            })
        }
        StaticCalc::Clamp(a, b, c) => {
            let (size, bytes, calc_depth, val_depth, ops, has_raw) = precheck_calc_children(
                &[a, b, c],
                CALC_EXPR_SIZE,
                1,
                calc_sizes,
                calc_bytes,
                calc_depths,
                calc_val_depths,
                calc_ops,
                calc_has_raw,
                budget,
            )?;
            budget.charge_nodes(size)?;
            budget.charge_bytes(bytes)?;
            Ok(BuiltCalc {
                calc: CalcExpr::Clamp(
                    Box::new(clone_calc(a)?),
                    Box::new(clone_calc(b)?),
                    Box::new(clone_calc(c)?),
                ),
                size,
                bytes,
                calc_depth,
                val_depth,
                ops,
                has_unescaped_raw: has_raw,
            })
        }
        StaticCalc::MathFn(name_idx, s, len) => {
            let name = str_at(strings, name_idx)?;
            if !is_valid_calc_math_fn_name(name) {
                return Err(bad_static("invalid CalcExpr::MathFn name in static IR"));
            }
            let total_args = len as usize;
            let (min_arity, max_arity, op_cost) = match name {
                "clamp" => (1, 2, 1),
                "round" => (1, 3, 1),
                "mod" | "rem" | "atan2" | "pow" | "log" => (1, 2, total_args),
                "hypot" => (1, MAX_MATH_FN_ARGS, total_args),
                _ => (1, 1, total_args),
            };
            if total_args < min_arity || total_args > max_arity {
                return Err(bad_static(
                    "CalcExpr::MathFn argument count out of range in static IR",
                ));
            }
            let pair_len = len
                .checked_mul(2)
                .ok_or_else(|| bad_static("static IR math fn args overflow"))?;
            let raw = u32_slice(u32s, s, pair_len)?;
            let mut size = 1usize;
            let mut bytes = CALC_EXPR_SIZE.saturating_add(name.len());
            let mut ops = op_cost;
            budget.preview_nodes_fit(size)?;
            budget.preview_bytes_fit(bytes)?;
            if ops > MAX_SINGLE_CALC_OPS {
                return Err(bad_static("static IR calc operator count exceeds limit"));
            }
            let mut max_calc_depth = 0u16;
            let mut max_val_depth = 0u16;
            let mut has_raw = false;
            let mut seen_kw = false;
            let arg_extra = CALC_MATH_ARG_SIZE.saturating_sub(CALC_EXPR_SIZE);
            for (arg_idx, chunk) in raw.as_chunks::<2>().0.iter().enumerate() {
                match chunk[0] {
                    0 => {
                        let i = chunk[1] as usize;
                        if i >= calc_sizes.len() {
                            return Err(bad_static("missing calc child in static IR"));
                        }
                        size = size.checked_add(calc_sizes[i]).ok_or_else(|| {
                            bad_static("static IR hydrated AST node budget overflow")
                        })?;
                        bytes = bytes
                            .checked_add(calc_bytes[i].saturating_add(arg_extra))
                            .ok_or_else(|| bad_static("static IR hydrated byte budget overflow"))?;
                        ops = ops.saturating_add(calc_ops[i]);
                        if ops > MAX_SINGLE_CALC_OPS {
                            return Err(bad_static("static IR calc operator count exceeds limit"));
                        }
                        budget.preview_nodes_fit(size)?;
                        budget.preview_bytes_fit(bytes)?;
                        max_calc_depth = max_calc_depth.max(calc_depths[i]);
                        max_val_depth = max_val_depth.max(calc_val_depths[i]);
                        has_raw |= calc_has_raw[i];
                    }
                    1 => {
                        let kw = str_at(strings, chunk[1])?;
                        let valid_kw = match name {
                            "clamp" => total_args == 2 && kw == "none" && !seen_kw,
                            "round" => {
                                arg_idx == 0
                                    && (2..=3).contains(&total_args)
                                    && matches!(kw, "nearest" | "up" | "down" | "to-zero")
                            }
                            _ => false,
                        };
                        if !valid_kw {
                            return Err(bad_static("invalid CalcMathArg::Keyword in static IR"));
                        }
                        seen_kw = true;
                        size = size.checked_add(1).ok_or_else(|| {
                            bad_static("static IR hydrated AST node budget overflow")
                        })?;
                        bytes = bytes
                            .checked_add(CALC_MATH_ARG_SIZE.saturating_add(kw.len()))
                            .ok_or_else(|| bad_static("static IR hydrated byte budget overflow"))?;
                        budget.preview_nodes_fit(size)?;
                        budget.preview_bytes_fit(bytes)?;
                    }
                    _ => return Err(bad_static("invalid math fn arg tag in static IR")),
                }
            }
            let calc_depth = max_calc_depth.saturating_add(1);
            if calc_depth > MAX_SINGLE_CALC_DEPTH {
                return Err(bad_static("static IR calc depth exceeds limit"));
            }
            budget.charge_nodes(size)?;
            budget.charge_bytes(bytes)?;
            let mut args = Vec::with_capacity(total_args);
            for chunk in raw.as_chunks::<2>().0 {
                match chunk[0] {
                    0 => args.push(CalcMathArg::Expr(clone_calc(chunk[1])?)),
                    1 => {
                        let kw = str_at(strings, chunk[1])?;
                        args.push(CalcMathArg::Keyword(kw.to_owned()));
                    }
                    _ => unreachable!(),
                }
            }
            Ok(BuiltCalc {
                calc: CalcExpr::MathFn {
                    name: name.to_owned(),
                    args,
                },
                size,
                bytes,
                calc_depth,
                val_depth: max_val_depth,
                ops,
                has_unescaped_raw: has_raw,
            })
        }
    }
}
