//! 类型化静态级联 IR（`ZCT1`）值与 `calc` 联合迭代水合器及公共前置预算器。
//!
//! 全部构建器严格执行**先计费后分配**：在任何 `Vec::with_capacity` 或子 AST `.clone()` 之前先检查
//! 累计节点预算（`MAX_HYDRATED_TREE_NODES`）、累计子树堆字节预算（`MAX_HYDRATED_BYTES`）与嵌套深度
//! （`MAX_HYDRATED_DEPTH` / `MAX_SINGLE_CALC_DEPTH` / `MAX_SINGLE_CALC_OPS`），
//! 并复用 `raw_ast_verify` 单一真值源校验 `var()` 回退原文与 `attr()` 原始记号，
//! 彻底阻断 DAG 字节放大 OOM 与原文/AST 伪造。

use zenui_css_ir::value::{
    CalcExpr, ColorMixStop, CssColor, CssValue, ListSeparator, MAX_CALC_OPS, MAX_VALUE_DEPTH,
    SystemColor, Unit,
};
use zenui_css_value_parse::value::{lookup_named_color, named_color_by_index, parse_hex_color};

#[path = "static_ir_hydrate_calc.rs"]
mod calc;
use calc::build_one_calc;

use super::property::{MAX_INTERNED_NAME_BYTES, PropertyId};
use super::raw_ast_verify::{
    DecodeByteBudget, validate_attr_raw_tokens, validate_var_fallback_raw,
};
use super::sheet::SheetParseError;
use super::static_ir::{NONE_U32, StaticCalc, StaticHueMethod, StaticUnit, StaticVal};
use super::value::{DeclInternError, MAX_INTERNED_VALUE_BYTES};

/// 静态 IR 水合展开的 `CssValue`/选择器/条件嵌套深度上限（阻断伪造超深树）。
pub(super) const MAX_HYDRATED_DEPTH: u16 = 64;
/// 单个连续 `calc()` 表达式允许的最大 AST 深度（对齐 `blob_codec::MAX_SINGLE_CALC_DEPTH`）。
const MAX_SINGLE_CALC_DEPTH: u16 = (MAX_VALUE_DEPTH + MAX_CALC_OPS) as u16;
/// 单个连续 `calc()` 表达式允许的最大运算符总数（对齐 `zenui-css-ir::MAX_CALC_OPS`）。
const MAX_SINGLE_CALC_OPS: usize = MAX_CALC_OPS;
/// `min()` / `max()` / `MathFn` 参数个数上限（与解析器保持一致）。
const MAX_MATH_FN_ARGS: usize = 64;
/// 联合 DFS 显式工作栈上限（覆盖 `Val` 与 `Calc` 合法交错最深路径）。
const MAX_DFS_STACK_DEPTH: usize = MAX_HYDRATED_DEPTH as usize + MAX_SINGLE_CALC_DEPTH as usize + 4;
/// 单张静态样式表/内联批水合展开后的累计 AST 节点预算（阻断 DAG 指数放大炸弹）。
pub(super) const MAX_HYDRATED_TREE_NODES: usize = 65_536;
/// 单张静态样式表/内联批水合展开后的累计堆字节预算（对齐 `BlobReader` 的 64 MiB 上限）。
pub(super) const MAX_HYDRATED_BYTES: usize = 64 * 1024 * 1024;

const CSS_VAL_SIZE: usize = std::mem::size_of::<CssValue>();
const COLOR_MIX_STOP_SIZE: usize = std::mem::size_of::<ColorMixStop>();

/// 静态 IR 水合期的节点与字节双维度前置预算器。
#[derive(Default)]
pub(super) struct HydrateBudget {
    nodes: usize,
    bytes: usize,
}

impl DecodeByteBudget for HydrateBudget {
    fn charge_bytes(&mut self, bytes: usize) -> Result<(), SheetParseError> {
        HydrateBudget::charge_bytes(self, bytes)
    }

    fn check_transient_bytes(&self, bytes: usize) -> Result<(), SheetParseError> {
        HydrateBudget::check_transient_bytes(self, bytes)
    }
}

impl HydrateBudget {
    pub(super) fn charge_nodes(&mut self, count: usize) -> Result<(), SheetParseError> {
        let next = self
            .nodes
            .checked_add(count)
            .ok_or_else(|| bad_static("static IR hydrated AST node budget overflow"))?;
        if next > MAX_HYDRATED_TREE_NODES {
            return Err(bad_static("static IR hydrated AST node budget exceeded"));
        }
        self.nodes = next;
        Ok(())
    }

    pub(super) fn charge_bytes(&mut self, count: usize) -> Result<(), SheetParseError> {
        let next = self
            .bytes
            .checked_add(count)
            .ok_or_else(|| bad_static("static IR hydrated byte budget overflow"))?;
        if next > MAX_HYDRATED_BYTES {
            return Err(bad_static("static IR hydrated byte budget exceeded"));
        }
        self.bytes = next;
        Ok(())
    }

    pub(super) fn check_transient_bytes(&self, extra: usize) -> Result<(), SheetParseError> {
        let peak = self
            .bytes
            .checked_add(extra)
            .ok_or_else(|| bad_static("static IR hydrated byte budget overflow"))?;
        if peak > MAX_HYDRATED_BYTES {
            return Err(bad_static("static IR hydrated byte budget exceeded"));
        }
        Ok(())
    }

    pub(super) const fn remaining_budget_bytes(&self) -> usize {
        MAX_HYDRATED_BYTES.saturating_sub(self.bytes)
    }

    pub(super) fn preview_nodes_fit(&self, extra: usize) -> Result<(), SheetParseError> {
        let next = self
            .nodes
            .checked_add(extra)
            .ok_or_else(|| bad_static("static IR hydrated AST node budget overflow"))?;
        if next > MAX_HYDRATED_TREE_NODES {
            return Err(bad_static("static IR hydrated AST node budget exceeded"));
        }
        Ok(())
    }

    pub(super) fn preview_bytes_fit(&self, extra: usize) -> Result<(), SheetParseError> {
        self.check_transient_bytes(extra)
    }

    /// 在向 Phase 1 哈希表/哈希集插入新键前按 `hashbrown` 翻倍扩容策略保守预扣桶内存。
    pub(super) fn charge_hash_growth<T>(
        &mut self,
        len: usize,
        cap: usize,
    ) -> Result<(), SheetParseError> {
        if len >= cap {
            let add_buckets = if cap == 0 { 8 } else { cap.saturating_mul(2) };
            let bytes = add_buckets.saturating_mul(std::mem::size_of::<T>().saturating_add(2));
            self.charge_bytes(bytes)?;
        }
        Ok(())
    }
}

pub(super) const fn bad_static(msg: &'static str) -> SheetParseError {
    SheetParseError::UnsupportedInput(msg)
}

pub(super) fn str_at<'a>(strings: &[&'a str], idx: u32) -> Result<&'a str, SheetParseError> {
    strings
        .get(idx as usize)
        .copied()
        .ok_or_else(|| bad_static("static IR string index out of bounds"))
}

pub(super) fn opt_str_at<'a>(
    strings: &[&'a str],
    idx: u32,
) -> Result<Option<&'a str>, SheetParseError> {
    if idx == NONE_U32 {
        Ok(None)
    } else {
        str_at(strings, idx).map(Some)
    }
}

fn f64_at(f64s: &[f64], idx: u32) -> Result<f64, SheetParseError> {
    let v = *f64s
        .get(idx as usize)
        .ok_or_else(|| bad_static("static IR f64 index out of bounds"))?;
    if !v.is_finite() {
        return Err(SheetParseError::Intern(DeclInternError::NonFiniteNumber));
    }
    Ok(v)
}

pub(super) fn u32_slice(u32s: &[u32], start: u32, len: u32) -> Result<&[u32], SheetParseError> {
    let s = start as usize;
    let end = s
        .checked_add(len as usize)
        .ok_or_else(|| bad_static("static IR u32 slice overflow"))?;
    u32s.get(s..end)
        .ok_or_else(|| bad_static("static IR u32 slice out of bounds"))
}

fn validate_unit_spec<'a>(
    unit: StaticUnit,
    strings: &[&'a str],
) -> Result<(Option<&'a str>, usize), SheetParseError> {
    match unit {
        StaticUnit::Other(idx) => {
            let s = str_at(strings, idx)?;
            if s.is_empty()
                || s.len() > MAX_INTERNED_NAME_BYTES
                || s.bytes().any(|b| b.is_ascii_uppercase())
                || (s.len() <= 16 && !matches!(Unit::from_css(s), Unit::Other(_)))
            {
                return Err(bad_static("invalid custom unit in static IR"));
            }
            Ok((Some(s), s.len()))
        }
        _ => Ok((None, 0)),
    }
}

fn materialize_unit(unit: StaticUnit, custom_str: Option<&str>) -> Unit {
    match unit {
        StaticUnit::Px => Unit::Px,
        StaticUnit::Pt => Unit::Pt,
        StaticUnit::Rem => Unit::Rem,
        StaticUnit::Em => Unit::Em,
        StaticUnit::Fr => Unit::Fr,
        StaticUnit::Deg => Unit::Deg,
        StaticUnit::Rad => Unit::Rad,
        StaticUnit::Turn => Unit::Turn,
        StaticUnit::Grad => Unit::Grad,
        StaticUnit::Ms => Unit::Ms,
        StaticUnit::S => Unit::S,
        StaticUnit::Vw => Unit::Vw,
        StaticUnit::Vh => Unit::Vh,
        StaticUnit::Dvw => Unit::Dvw,
        StaticUnit::Dvh => Unit::Dvh,
        StaticUnit::Svw => Unit::Svw,
        StaticUnit::Svh => Unit::Svh,
        StaticUnit::Lvw => Unit::Lvw,
        StaticUnit::Lvh => Unit::Lvh,
        StaticUnit::Ch => Unit::Ch,
        StaticUnit::Ex => Unit::Ex,
        StaticUnit::Cap => Unit::Cap,
        StaticUnit::Ic => Unit::Ic,
        StaticUnit::Lh => Unit::Lh,
        StaticUnit::Rlh => Unit::Rlh,
        StaticUnit::Cqw => Unit::Cqw,
        StaticUnit::Cqh => Unit::Cqh,
        StaticUnit::Cqi => Unit::Cqi,
        StaticUnit::Cqb => Unit::Cqb,
        StaticUnit::Cqmin => Unit::Cqmin,
        StaticUnit::Cqmax => Unit::Cqmax,
        StaticUnit::Other(_) => Unit::Other(custom_str.expect("validated").to_owned()),
    }
}

pub(super) struct HydratedValues {
    pub(super) vals: Vec<CssValue>,
    pub(super) sizes: Vec<usize>,
    pub(super) bytes: Vec<usize>,
    pub(super) has_unescaped_raw: Vec<bool>,
}

#[derive(Clone, Copy)]
enum NodeRef {
    Val(usize),
    Calc(usize),
}

enum DfsChildIter<'a> {
    None,
    One(Option<NodeRef>),
    Two([Option<NodeRef>; 2], u8),
    Three([Option<NodeRef>; 3], u8),
    ValSlice(&'a [u32], usize),
    OptValSlice(&'a [u32], usize),
    CalcSlice(&'a [u32], usize),
    MathPairs(&'a [u32], usize),
}

impl DfsChildIter<'_> {
    fn next_child(
        &mut self,
        val_len: usize,
        calc_len: usize,
    ) -> Result<Option<NodeRef>, SheetParseError> {
        match self {
            Self::None => Ok(None),
            Self::One(slot) => Ok(slot.take()),
            Self::Two(arr, pos) => {
                while (*pos as usize) < 2 {
                    let item = arr[*pos as usize].take();
                    *pos += 1;
                    if item.is_some() {
                        return Ok(item);
                    }
                }
                Ok(None)
            }
            Self::Three(arr, pos) => {
                while (*pos as usize) < 3 {
                    let item = arr[*pos as usize].take();
                    *pos += 1;
                    if item.is_some() {
                        return Ok(item);
                    }
                }
                Ok(None)
            }
            Self::ValSlice(slice, pos) => {
                if *pos >= slice.len() {
                    return Ok(None);
                }
                let ci = slice[*pos] as usize;
                *pos += 1;
                if ci >= val_len {
                    return Err(bad_static("static IR val index out of bounds"));
                }
                Ok(Some(NodeRef::Val(ci)))
            }
            Self::OptValSlice(slice, pos) => {
                while *pos < slice.len() {
                    let raw = slice[*pos];
                    *pos += 1;
                    if raw != NONE_U32 {
                        let ci = raw as usize;
                        if ci >= val_len {
                            return Err(bad_static("static IR val index out of bounds"));
                        }
                        return Ok(Some(NodeRef::Val(ci)));
                    }
                }
                Ok(None)
            }
            Self::CalcSlice(slice, pos) => {
                if *pos >= slice.len() {
                    return Ok(None);
                }
                let ci = slice[*pos] as usize;
                *pos += 1;
                if ci >= calc_len {
                    return Err(bad_static("static IR calc index out of bounds"));
                }
                Ok(Some(NodeRef::Calc(ci)))
            }
            Self::MathPairs(slice, pos) => {
                while *pos + 1 < slice.len() {
                    let tag = slice[*pos];
                    let payload = slice[*pos + 1];
                    *pos += 2;
                    if tag == 0 {
                        let ci = payload as usize;
                        if ci >= calc_len {
                            return Err(bad_static("static IR calc index out of bounds"));
                        }
                        return Ok(Some(NodeRef::Calc(ci)));
                    }
                }
                Ok(None)
            }
        }
    }
}

fn children_iter_for<'a>(
    node: NodeRef,
    val_nodes: &[StaticVal],
    calc_nodes: &[StaticCalc],
    u32s: &'a [u32],
) -> Result<DfsChildIter<'a>, SheetParseError> {
    let val_len = val_nodes.len();
    let calc_len = calc_nodes.len();
    let check_val = |idx: u32| -> Result<NodeRef, SheetParseError> {
        let ci = idx as usize;
        if ci >= val_len {
            return Err(bad_static("static IR val index out of bounds"));
        }
        Ok(NodeRef::Val(ci))
    };
    let check_calc = |idx: u32| -> Result<NodeRef, SheetParseError> {
        let ci = idx as usize;
        if ci >= calc_len {
            return Err(bad_static("static IR calc index out of bounds"));
        }
        Ok(NodeRef::Calc(ci))
    };
    match node {
        NodeRef::Val(vi) => Ok(match val_nodes[vi] {
            StaticVal::ColorRgb(s)
            | StaticVal::ColorHsl(s, _)
            | StaticVal::ColorOklch(s)
            | StaticVal::ColorMix(_, _, s) => DfsChildIter::OptValSlice(u32_slice(u32s, s, 4)?, 0),
            StaticVal::Var(_, fb, _) => {
                if fb == NONE_U32 {
                    DfsChildIter::None
                } else {
                    DfsChildIter::One(Some(check_val(fb)?))
                }
            }
            StaticVal::Calc(ci) => DfsChildIter::One(Some(check_calc(ci)?)),
            StaticVal::Func(_, s, len)
            | StaticVal::SpaceList(s, len)
            | StaticVal::CommaList(s, len) => DfsChildIter::ValSlice(u32_slice(u32s, s, len)?, 0),
            StaticVal::Paren(inner) | StaticVal::Bracket(inner) => {
                DfsChildIter::One(Some(check_val(inner)?))
            }
            _ => DfsChildIter::None,
        }),
        NodeRef::Calc(ci) => Ok(match calc_nodes[ci] {
            StaticCalc::Var(_, fb, _) => {
                if fb == NONE_U32 {
                    DfsChildIter::None
                } else {
                    DfsChildIter::One(Some(check_val(fb)?))
                }
            }
            StaticCalc::Neg(a) => DfsChildIter::One(Some(check_calc(a)?)),
            StaticCalc::Add(a, b)
            | StaticCalc::Sub(a, b)
            | StaticCalc::Mul(a, b)
            | StaticCalc::Div(a, b) => {
                DfsChildIter::Two([Some(check_calc(a)?), Some(check_calc(b)?)], 0)
            }
            StaticCalc::Min(s, len) | StaticCalc::Max(s, len) => {
                DfsChildIter::CalcSlice(u32_slice(u32s, s, len)?, 0)
            }
            StaticCalc::Clamp(a, b, c) => DfsChildIter::Three(
                [
                    Some(check_calc(a)?),
                    Some(check_calc(b)?),
                    Some(check_calc(c)?),
                ],
                0,
            ),
            StaticCalc::MathFn(_, s, len) => {
                let pair_len = len
                    .checked_mul(2)
                    .ok_or_else(|| bad_static("static IR math args overflow"))?;
                DfsChildIter::MathPairs(u32_slice(u32s, s, pair_len)?, 0)
            }
            _ => DfsChildIter::None,
        }),
    }
}

struct BuiltVal {
    val: CssValue,
    size: usize,
    bytes: usize,
    depth: u16,
    has_unescaped_raw: bool,
}

/// 联合水合平坦 `val_nodes` 与 `calc_nodes`（O(depth) 切片游标 DFS 检环 + 深度/运算符上限 +
/// 先计费后分配 DAG 节点与子树字节双预算 + 单源 `var()`/`attr()` 校验）。
pub(super) fn hydrate_values_and_calcs(
    strings: &[&str],
    f64s: &[f64],
    u32s: &[u32],
    calc_nodes: &[StaticCalc],
    val_nodes: &[StaticVal],
    budget: &mut HydrateBudget,
) -> Result<HydratedValues, SheetParseError> {
    if val_nodes.len().saturating_add(calc_nodes.len()) > MAX_HYDRATED_TREE_NODES {
        return Err(bad_static("static IR value/calc table exceeds node budget"));
    }
    let table_overhead = val_nodes
        .len()
        .saturating_mul(std::mem::size_of::<Option<CssValue>>())
        .saturating_add(
            calc_nodes
                .len()
                .saturating_mul(std::mem::size_of::<Option<CalcExpr>>()),
        );
    budget.charge_bytes(table_overhead)?;

    let mut vals: Vec<Option<CssValue>> = vec![None; val_nodes.len()];
    let mut calcs: Vec<Option<CalcExpr>> = vec![None; calc_nodes.len()];
    let mut val_sizes: Vec<usize> = vec![0; val_nodes.len()];
    let mut calc_sizes: Vec<usize> = vec![0; calc_nodes.len()];
    let mut val_bytes: Vec<usize> = vec![0; val_nodes.len()];
    let mut calc_bytes: Vec<usize> = vec![0; calc_nodes.len()];
    let mut val_depths: Vec<u16> = vec![0; val_nodes.len()];
    let mut calc_depths: Vec<u16> = vec![0; calc_nodes.len()];
    let mut calc_val_depths: Vec<u16> = vec![0; calc_nodes.len()];
    let mut calc_ops: Vec<usize> = vec![0; calc_nodes.len()];
    let mut val_has_raw: Vec<bool> = vec![false; val_nodes.len()];
    let mut calc_has_raw: Vec<bool> = vec![false; calc_nodes.len()];

    let mut val_state = vec![0u8; val_nodes.len()];
    let mut calc_state = vec![0u8; calc_nodes.len()];
    let mut stack: Vec<(NodeRef, DfsChildIter<'_>)> = Vec::new();

    for root_kind in 0..2 {
        let count = if root_kind == 0 {
            val_nodes.len()
        } else {
            calc_nodes.len()
        };
        for i in 0..count {
            let root = if root_kind == 0 {
                if val_state[i] != 0 {
                    continue;
                }
                val_state[i] = 1;
                NodeRef::Val(i)
            } else {
                if calc_state[i] != 0 {
                    continue;
                }
                calc_state[i] = 1;
                NodeRef::Calc(i)
            };
            let iter = children_iter_for(root, val_nodes, calc_nodes, u32s)?;
            stack.push((root, iter));

            while let Some((node, iter)) = stack.last_mut() {
                if let Some(child) = iter.next_child(val_nodes.len(), calc_nodes.len())? {
                    let st = match child {
                        NodeRef::Val(ci) => val_state[ci],
                        NodeRef::Calc(ci) => calc_state[ci],
                    };
                    if st == 1 {
                        return Err(bad_static("cyclic static IR value/calc reference"));
                    }
                    if st == 0 {
                        if stack.len() >= MAX_DFS_STACK_DEPTH {
                            return Err(bad_static("static IR value/calc depth exceeds limit"));
                        }
                        match child {
                            NodeRef::Val(ci) => val_state[ci] = 1,
                            NodeRef::Calc(ci) => calc_state[ci] = 1,
                        }
                        let child_iter = children_iter_for(child, val_nodes, calc_nodes, u32s)?;
                        stack.push((child, child_iter));
                    }
                } else {
                    let finished = *node;
                    stack.pop();
                    match finished {
                        NodeRef::Val(vi) => {
                            let built = build_one_val(
                                val_nodes[vi],
                                strings,
                                f64s,
                                u32s,
                                &vals,
                                &calcs,
                                &val_sizes,
                                &calc_sizes,
                                &val_bytes,
                                &calc_bytes,
                                &val_depths,
                                &calc_depths,
                                &calc_val_depths,
                                &calc_ops,
                                &val_has_raw,
                                &calc_has_raw,
                                budget,
                            )?;
                            vals[vi] = Some(built.val);
                            val_sizes[vi] = built.size;
                            val_bytes[vi] = built.bytes;
                            val_depths[vi] = built.depth;
                            val_has_raw[vi] = built.has_unescaped_raw;
                            val_state[vi] = 2;
                        }
                        NodeRef::Calc(ci) => {
                            let built = build_one_calc(
                                calc_nodes[ci],
                                strings,
                                f64s,
                                u32s,
                                &vals,
                                &calcs,
                                &val_sizes,
                                &calc_sizes,
                                &val_bytes,
                                &calc_bytes,
                                &val_depths,
                                &calc_depths,
                                &calc_val_depths,
                                &calc_ops,
                                &val_has_raw,
                                &calc_has_raw,
                                budget,
                            )?;
                            calcs[ci] = Some(built.calc);
                            calc_sizes[ci] = built.size;
                            calc_bytes[ci] = built.bytes;
                            calc_depths[ci] = built.calc_depth;
                            calc_val_depths[ci] = built.val_depth;
                            calc_ops[ci] = built.ops;
                            calc_has_raw[ci] = built.has_unescaped_raw;
                            calc_state[ci] = 2;
                        }
                    }
                }
            }
        }
    }

    let out_vals = vals
        .into_iter()
        .map(|v| v.ok_or_else(|| bad_static("unhydrated static IR value")))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(HydratedValues {
        vals: out_vals,
        sizes: val_sizes,
        bytes: val_bytes,
        has_unescaped_raw: val_has_raw,
    })
}

#[allow(clippy::too_many_arguments)]
fn precheck_val_children(
    ids: &[u32],
    allow_none: bool,
    base_bytes: usize,
    val_sizes: &[usize],
    val_bytes: &[usize],
    val_depths: &[u16],
    val_has_raw: &[bool],
    budget: &HydrateBudget,
) -> Result<(usize, usize, u16, bool), SheetParseError> {
    let mut size = 1usize;
    let mut bytes = base_bytes;
    budget.preview_nodes_fit(size)?;
    budget.preview_bytes_fit(bytes)?;
    let mut max_depth = 0u16;
    let mut has_raw = false;
    for &id in ids {
        if allow_none && id == NONE_U32 {
            continue;
        }
        let i = id as usize;
        if i >= val_sizes.len() {
            return Err(bad_static("missing child val in static IR"));
        }
        size = size
            .checked_add(val_sizes[i])
            .ok_or_else(|| bad_static("static IR hydrated AST node budget overflow"))?;
        bytes = bytes
            .checked_add(val_bytes[i])
            .ok_or_else(|| bad_static("static IR hydrated byte budget overflow"))?;
        budget.preview_nodes_fit(size)?;
        budget.preview_bytes_fit(bytes)?;
        max_depth = max_depth.max(val_depths[i]);
        has_raw |= val_has_raw[i];
    }
    let depth = max_depth.saturating_add(1);
    if depth > MAX_HYDRATED_DEPTH {
        return Err(bad_static("static IR value depth exceeds limit"));
    }
    Ok((size, bytes, depth, has_raw))
}

#[allow(clippy::too_many_arguments)]
fn build_one_val(
    node: StaticVal,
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
) -> Result<BuiltVal, SheetParseError> {
    let clone_val = |idx: u32| -> Result<CssValue, SheetParseError> {
        vals.get(idx as usize)
            .and_then(|v| v.clone())
            .ok_or_else(|| bad_static("missing child val in static IR"))
    };

    match node {
        StaticVal::Empty => {
            budget.charge_nodes(1)?;
            budget.charge_bytes(CSS_VAL_SIZE)?;
            Ok(BuiltVal {
                val: CssValue::Empty,
                size: 1,
                bytes: CSS_VAL_SIZE,
                depth: 1,
                has_unescaped_raw: false,
            })
        }
        StaticVal::Wide(kw) => {
            budget.charge_nodes(1)?;
            budget.charge_bytes(CSS_VAL_SIZE)?;
            Ok(BuiltVal {
                val: CssValue::Wide(kw.to_css()),
                size: 1,
                bytes: CSS_VAL_SIZE,
                depth: 1,
                has_unescaped_raw: false,
            })
        }
        StaticVal::Ident(s) => {
            let txt = str_at(strings, s)?;
            if txt.is_empty() {
                return Err(bad_static("empty Ident in static IR"));
            }
            if txt.len() <= 32 {
                let lower = txt.to_ascii_lowercase();
                if matches!(
                    lower.as_str(),
                    "initial"
                        | "inherit"
                        | "unset"
                        | "revert"
                        | "revert-layer"
                        | "currentcolor"
                        | "-webkit-link"
                        | "-webkit-activelink"
                ) || SystemColor::from_css(&lower).is_some()
                    || lookup_named_color(&lower).is_some()
                {
                    return Err(bad_static(
                        "non-canonical keyword or color encoded as Ident in static IR",
                    ));
                }
            }
            let bytes = CSS_VAL_SIZE.saturating_add(txt.len());
            budget.charge_nodes(1)?;
            budget.charge_bytes(bytes)?;
            Ok(BuiltVal {
                val: CssValue::Ident(txt.to_owned()),
                size: 1,
                bytes,
                depth: 1,
                has_unescaped_raw: false,
            })
        }
        StaticVal::Str(s) => {
            let txt = str_at(strings, s)?;
            let bytes = CSS_VAL_SIZE.saturating_add(txt.len());
            budget.charge_nodes(1)?;
            budget.charge_bytes(bytes)?;
            Ok(BuiltVal {
                val: CssValue::String(txt.to_owned()),
                size: 1,
                bytes,
                depth: 1,
                has_unescaped_raw: false,
            })
        }
        StaticVal::Num(fi) => {
            let v = f64_at(f64s, fi)?;
            budget.charge_nodes(1)?;
            budget.charge_bytes(CSS_VAL_SIZE)?;
            Ok(BuiltVal {
                val: CssValue::Number(v),
                size: 1,
                bytes: CSS_VAL_SIZE,
                depth: 1,
                has_unescaped_raw: false,
            })
        }
        StaticVal::Pct(fi) => {
            let v = f64_at(f64s, fi)?;
            budget.charge_nodes(1)?;
            budget.charge_bytes(CSS_VAL_SIZE)?;
            Ok(BuiltVal {
                val: CssValue::Percentage(v),
                size: 1,
                bytes: CSS_VAL_SIZE,
                depth: 1,
                has_unescaped_raw: false,
            })
        }
        StaticVal::Dim(fi, unit) => {
            let value = f64_at(f64s, fi)?;
            let (custom_str, unit_bytes) = validate_unit_spec(unit, strings)?;
            let bytes = CSS_VAL_SIZE.saturating_add(unit_bytes);
            budget.charge_nodes(1)?;
            budget.charge_bytes(bytes)?;
            Ok(BuiltVal {
                val: CssValue::Dimension {
                    value,
                    unit: materialize_unit(unit, custom_str),
                },
                size: 1,
                bytes,
                depth: 1,
                has_unescaped_raw: false,
            })
        }
        StaticVal::ColorHex(rgba) => {
            budget.charge_nodes(1)?;
            budget.charge_bytes(CSS_VAL_SIZE)?;
            Ok(BuiltVal {
                val: CssValue::Color(CssColor::Hex(rgba)),
                size: 1,
                bytes: CSS_VAL_SIZE,
                depth: 1,
                has_unescaped_raw: false,
            })
        }
        StaticVal::ColorNamed(idx, raw_idx) => {
            let (name, rgba) = named_color_by_index(idx)
                .ok_or_else(|| bad_static("invalid named color index in static IR"))?;
            let raw_opt = opt_str_at(strings, raw_idx)?;
            if let Some(r) = raw_opt
                && (!r.eq_ignore_ascii_case(name) || r == name)
            {
                return Err(bad_static("mismatched ColorNamed raw string in static IR"));
            }
            let bytes = CSS_VAL_SIZE.saturating_add(raw_opt.map_or(0, str::len));
            budget.charge_nodes(1)?;
            budget.charge_bytes(bytes)?;
            Ok(BuiltVal {
                val: CssValue::Color(CssColor::Named {
                    name,
                    rgba,
                    raw: raw_opt.map(Box::<str>::from),
                }),
                size: 1,
                bytes,
                depth: 1,
                has_unescaped_raw: false,
            })
        }
        StaticVal::ColorCurrent(raw_idx) => {
            let raw_opt = opt_str_at(strings, raw_idx)?;
            if let Some(r) = raw_opt
                && (!r.eq_ignore_ascii_case("currentcolor") || r == "currentcolor")
            {
                return Err(bad_static(
                    "mismatched ColorCurrent raw string in static IR",
                ));
            }
            let bytes = CSS_VAL_SIZE.saturating_add(raw_opt.map_or(0, str::len));
            budget.charge_nodes(1)?;
            budget.charge_bytes(bytes)?;
            Ok(BuiltVal {
                val: CssValue::Color(CssColor::CurrentColor(raw_opt.map(Box::<str>::from))),
                size: 1,
                bytes,
                depth: 1,
                has_unescaped_raw: false,
            })
        }
        StaticVal::ColorSystem(sys, raw_idx) => {
            let css_sys = sys.to_css();
            let raw_opt = opt_str_at(strings, raw_idx)?;
            if let Some(r) = raw_opt
                && (r.len() > 32
                    || r == css_sys.canonical_lower()
                    || SystemColor::from_css(&r.to_ascii_lowercase()) != Some(css_sys))
            {
                return Err(bad_static("mismatched ColorSystem raw string in static IR"));
            }
            let bytes = CSS_VAL_SIZE.saturating_add(raw_opt.map_or(0, str::len));
            budget.charge_nodes(1)?;
            budget.charge_bytes(bytes)?;
            Ok(BuiltVal {
                val: CssValue::Color(CssColor::System {
                    color: css_sys,
                    raw: raw_opt.map(Box::<str>::from),
                }),
                size: 1,
                bytes,
                depth: 1,
                has_unescaped_raw: false,
            })
        }
        StaticVal::ColorRgb(s) => {
            let p = u32_slice(u32s, s, 4)?;
            if p[0] == NONE_U32 || p[1] == NONE_U32 || p[2] == NONE_U32 {
                return Err(bad_static("missing rgb channel in static IR"));
            }
            let (size, bytes, depth, has_raw) = precheck_val_children(
                p,
                true,
                CSS_VAL_SIZE,
                val_sizes,
                val_bytes,
                val_depths,
                val_has_raw,
                budget,
            )?;
            budget.charge_nodes(size)?;
            budget.charge_bytes(bytes)?;
            let r = Box::new(clone_val(p[0])?);
            let g = Box::new(clone_val(p[1])?);
            let b = Box::new(clone_val(p[2])?);
            let alpha = if p[3] == NONE_U32 {
                None
            } else {
                Some(Box::new(clone_val(p[3])?))
            };
            Ok(BuiltVal {
                val: CssValue::Color(CssColor::Rgb { r, g, b, alpha }),
                size,
                bytes,
                depth,
                has_unescaped_raw: has_raw,
            })
        }
        StaticVal::ColorHsl(s, legacy_comma) => {
            let p = u32_slice(u32s, s, 4)?;
            if p[0] == NONE_U32 || p[1] == NONE_U32 || p[2] == NONE_U32 {
                return Err(bad_static("missing hsl channel in static IR"));
            }
            let (size, bytes, depth, has_raw) = precheck_val_children(
                p,
                true,
                CSS_VAL_SIZE,
                val_sizes,
                val_bytes,
                val_depths,
                val_has_raw,
                budget,
            )?;
            budget.charge_nodes(size)?;
            budget.charge_bytes(bytes)?;
            let h = Box::new(clone_val(p[0])?);
            let sat = Box::new(clone_val(p[1])?);
            let l = Box::new(clone_val(p[2])?);
            let alpha = if p[3] == NONE_U32 {
                None
            } else {
                Some(Box::new(clone_val(p[3])?))
            };
            Ok(BuiltVal {
                val: CssValue::Color(CssColor::Hsl {
                    h,
                    s: sat,
                    l,
                    alpha,
                    legacy_comma,
                }),
                size,
                bytes,
                depth,
                has_unescaped_raw: has_raw,
            })
        }
        StaticVal::ColorOklch(s) => {
            let p = u32_slice(u32s, s, 4)?;
            if p[0] == NONE_U32 || p[1] == NONE_U32 || p[2] == NONE_U32 {
                return Err(bad_static("missing oklch channel in static IR"));
            }
            let (size, bytes, depth, has_raw) = precheck_val_children(
                p,
                true,
                CSS_VAL_SIZE,
                val_sizes,
                val_bytes,
                val_depths,
                val_has_raw,
                budget,
            )?;
            budget.charge_nodes(size)?;
            budget.charge_bytes(bytes)?;
            let l = Box::new(clone_val(p[0])?);
            let c = Box::new(clone_val(p[1])?);
            let h = Box::new(clone_val(p[2])?);
            let alpha = if p[3] == NONE_U32 {
                None
            } else {
                Some(Box::new(clone_val(p[3])?))
            };
            Ok(BuiltVal {
                val: CssValue::Color(CssColor::Oklch { l, c, h, alpha }),
                size,
                bytes,
                depth,
                has_unescaped_raw: has_raw,
            })
        }
        StaticVal::ColorMix(space, hue_method, s) => {
            let css_space = space.to_css();
            if hue_method.is_some() && !css_space.is_polar() {
                return Err(bad_static(
                    "ColorMix hue interpolation method requires a polar color space",
                ));
            }
            let p = u32_slice(u32s, s, 4)?;
            if p[0] == NONE_U32 || p[2] == NONE_U32 {
                return Err(bad_static("missing color-mix stop color in static IR"));
            }
            let base = CSS_VAL_SIZE.saturating_add(COLOR_MIX_STOP_SIZE.saturating_mul(2));
            let (size, bytes, depth, has_raw) = precheck_val_children(
                p,
                true,
                base,
                val_sizes,
                val_bytes,
                val_depths,
                val_has_raw,
                budget,
            )?;
            budget.charge_nodes(size)?;
            budget.charge_bytes(bytes)?;
            let lc = clone_val(p[0])?;
            let lp = if p[1] == NONE_U32 {
                None
            } else {
                Some(clone_val(p[1])?)
            };
            let rc = clone_val(p[2])?;
            let rp = if p[3] == NONE_U32 {
                None
            } else {
                Some(clone_val(p[3])?)
            };
            Ok(BuiltVal {
                val: CssValue::Color(CssColor::ColorMix {
                    space: css_space,
                    hue_method: hue_method.map(StaticHueMethod::to_css),
                    left: Box::new(ColorMixStop {
                        color: lc,
                        percentage: lp,
                    }),
                    right: Box::new(ColorMixStop {
                        color: rc,
                        percentage: rp,
                    }),
                }),
                size,
                bytes,
                depth,
                has_unescaped_raw: has_raw,
            })
        }
        StaticVal::Var(name_idx, fb_idx, fb_raw_idx) => {
            let name = str_at(strings, name_idx)?;
            if !PropertyId::is_valid_custom_name(name) || name.len() > MAX_INTERNED_NAME_BYTES {
                return Err(bad_static(
                    "invalid var() custom property name in static IR",
                ));
            }
            if (fb_idx == NONE_U32) != (fb_raw_idx == NONE_U32) {
                return Err(bad_static(
                    "var() fallback AST and fallback_raw must either both be present or both be NONE in static IR",
                ));
            }
            let fb_raw_opt = opt_str_at(strings, fb_raw_idx)?;
            let base = CSS_VAL_SIZE
                .saturating_add(name.len())
                .saturating_add(fb_raw_opt.map_or(0, str::len));
            let (size, bytes, depth) = if fb_idx == NONE_U32 {
                budget.preview_nodes_fit(1)?;
                budget.preview_bytes_fit(base)?;
                (1, base, 1)
            } else {
                let fb_ref = vals
                    .get(fb_idx as usize)
                    .and_then(Option::as_ref)
                    .ok_or_else(|| bad_static("missing child val in static IR"))?;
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
                Some(Box::new(clone_val(fb_idx)?))
            };
            Ok(BuiltVal {
                val: CssValue::Var {
                    name: name.to_owned(),
                    fallback,
                    fallback_raw: fb_raw_opt.map(str::to_owned),
                },
                size,
                bytes,
                depth,
                // 回退分支已通过 `validate_var_fallback_raw` 单源核验，内部合法 `RawTokens` 不再向外污染。
                has_unescaped_raw: false,
            })
        }
        StaticVal::Calc(ci_u) => {
            let ci = ci_u as usize;
            if ci >= calc_sizes.len() {
                return Err(bad_static("missing calc child in static IR"));
            }
            if calc_ops[ci] > MAX_SINGLE_CALC_OPS {
                return Err(bad_static("static IR calc operator count exceeds limit"));
            }
            if calc_depths[ci] > MAX_SINGLE_CALC_DEPTH {
                return Err(bad_static("static IR calc depth exceeds limit"));
            }
            let depth = calc_val_depths[ci].saturating_add(1);
            if depth > MAX_HYDRATED_DEPTH {
                return Err(bad_static("static IR value depth exceeds limit"));
            }
            let size = 1usize
                .checked_add(calc_sizes[ci])
                .ok_or_else(|| bad_static("static IR hydrated AST node budget overflow"))?;
            let bytes = CSS_VAL_SIZE
                .checked_add(calc_bytes[ci])
                .ok_or_else(|| bad_static("static IR hydrated byte budget overflow"))?;
            budget.charge_nodes(size)?;
            budget.charge_bytes(bytes)?;
            let expr = calcs
                .get(ci)
                .and_then(|c| c.clone())
                .ok_or_else(|| bad_static("missing calc child in static IR"))?;
            Ok(BuiltVal {
                val: CssValue::Calc(expr),
                size,
                bytes,
                depth,
                has_unescaped_raw: calc_has_raw[ci],
            })
        }
        StaticVal::Ratio(n, d) => {
            let num = f64_at(f64s, n)?;
            let den = f64_at(f64s, d)?;
            budget.charge_nodes(1)?;
            budget.charge_bytes(CSS_VAL_SIZE)?;
            Ok(BuiltVal {
                val: CssValue::Ratio {
                    numerator: num,
                    denominator: den,
                },
                size: 1,
                bytes: CSS_VAL_SIZE,
                depth: 1,
                has_unescaped_raw: false,
            })
        }
        StaticVal::Func(name_idx, s, len) => {
            let name = str_at(strings, name_idx)?;
            if name.is_empty() || name.bytes().any(|b| b.is_ascii_uppercase()) || name == "var" {
                return Err(bad_static("invalid CssValue::Function name in static IR"));
            }
            let ids = u32_slice(u32s, s, len)?;
            let base = CSS_VAL_SIZE.saturating_add(name.len());
            let mut size = 1usize;
            let mut bytes = base;
            budget.preview_nodes_fit(size)?;
            budget.preview_bytes_fit(bytes)?;
            let mut max_depth = 0u16;
            let mut has_raw = false;
            let is_attr = name == "attr";
            for &id in ids {
                let i = id as usize;
                if i >= val_sizes.len() {
                    return Err(bad_static("missing child val in static IR"));
                }
                size = size
                    .checked_add(val_sizes[i])
                    .ok_or_else(|| bad_static("static IR hydrated AST node budget overflow"))?;
                bytes = bytes
                    .checked_add(val_bytes[i])
                    .ok_or_else(|| bad_static("static IR hydrated byte budget overflow"))?;
                budget.preview_nodes_fit(size)?;
                budget.preview_bytes_fit(bytes)?;
                max_depth = max_depth.max(val_depths[i]);
                if is_attr && let Some(CssValue::RawTokens(raw_s)) = vals[i].as_ref() {
                    validate_attr_raw_tokens(budget, raw_s)?;
                } else {
                    has_raw |= val_has_raw[i];
                }
            }
            let depth = max_depth.saturating_add(1);
            if depth > MAX_HYDRATED_DEPTH {
                return Err(bad_static("static IR value depth exceeds limit"));
            }
            budget.charge_nodes(size)?;
            budget.charge_bytes(bytes)?;
            let mut args = Vec::with_capacity(ids.len());
            for &id in ids {
                args.push(clone_val(id)?);
            }
            Ok(BuiltVal {
                val: CssValue::Function {
                    name: name.to_owned(),
                    args,
                },
                size,
                bytes,
                depth,
                has_unescaped_raw: has_raw,
            })
        }
        StaticVal::SpaceList(s, len) | StaticVal::CommaList(s, len) => {
            let ids = u32_slice(u32s, s, len)?;
            if ids.len() < 2 {
                return Err(bad_static(
                    "CssValue::List requires at least two items in static IR",
                ));
            }
            let separator = if matches!(node, StaticVal::SpaceList(..)) {
                ListSeparator::Space
            } else {
                ListSeparator::Comma
            };
            for &id in ids {
                let Some(child) = vals.get(id as usize).and_then(Option::as_ref) else {
                    return Err(bad_static("missing child val in static IR"));
                };
                let bad_nested = matches!(
                    (separator, child),
                    (ListSeparator::Space, CssValue::List { .. })
                        | (
                            ListSeparator::Comma,
                            CssValue::List {
                                separator: ListSeparator::Comma,
                                ..
                            },
                        )
                );
                if bad_nested {
                    return Err(bad_static(
                        "invalid nested CssValue::List shape in static IR",
                    ));
                }
            }
            let (size, bytes, depth, has_raw) = precheck_val_children(
                ids,
                false,
                CSS_VAL_SIZE,
                val_sizes,
                val_bytes,
                val_depths,
                val_has_raw,
                budget,
            )?;
            budget.charge_nodes(size)?;
            budget.charge_bytes(bytes)?;
            let mut items = Vec::with_capacity(ids.len());
            for &id in ids {
                items.push(clone_val(id)?);
            }
            Ok(BuiltVal {
                val: CssValue::List { separator, items },
                size,
                bytes,
                depth,
                has_unescaped_raw: has_raw,
            })
        }
        StaticVal::Delim(ch) => {
            budget.charge_nodes(1)?;
            budget.charge_bytes(CSS_VAL_SIZE)?;
            Ok(BuiltVal {
                val: CssValue::Delim(ch),
                size: 1,
                bytes: CSS_VAL_SIZE,
                depth: 1,
                has_unescaped_raw: false,
            })
        }
        StaticVal::Hash(s) => {
            let txt = str_at(strings, s)?;
            if txt.is_empty() || parse_hex_color(txt).is_some() {
                return Err(bad_static("invalid CssValue::Hash in static IR"));
            }
            let bytes = CSS_VAL_SIZE.saturating_add(txt.len());
            budget.charge_nodes(1)?;
            budget.charge_bytes(bytes)?;
            Ok(BuiltVal {
                val: CssValue::Hash(txt.to_owned()),
                size: 1,
                bytes,
                depth: 1,
                has_unescaped_raw: false,
            })
        }
        StaticVal::Paren(inner) => {
            let (size, bytes, depth, has_raw) = precheck_val_children(
                &[inner],
                false,
                CSS_VAL_SIZE,
                val_sizes,
                val_bytes,
                val_depths,
                val_has_raw,
                budget,
            )?;
            budget.charge_nodes(size)?;
            budget.charge_bytes(bytes)?;
            Ok(BuiltVal {
                val: CssValue::ParenBlock(Box::new(clone_val(inner)?)),
                size,
                bytes,
                depth,
                has_unescaped_raw: has_raw,
            })
        }
        StaticVal::Bracket(inner) => {
            let (size, bytes, depth, has_raw) = precheck_val_children(
                &[inner],
                false,
                CSS_VAL_SIZE,
                val_sizes,
                val_bytes,
                val_depths,
                val_has_raw,
                budget,
            )?;
            budget.charge_nodes(size)?;
            budget.charge_bytes(bytes)?;
            Ok(BuiltVal {
                val: CssValue::BracketBlock(Box::new(clone_val(inner)?)),
                size,
                bytes,
                depth,
                has_unescaped_raw: has_raw,
            })
        }
        StaticVal::RawTokens(s) => {
            let txt = str_at(strings, s)?;
            if txt.len() > MAX_INTERNED_VALUE_BYTES {
                return Err(SheetParseError::Intern(DeclInternError::ValueCapacity));
            }
            let bytes = CSS_VAL_SIZE.saturating_add(txt.len());
            budget.charge_nodes(1)?;
            budget.charge_bytes(bytes)?;
            Ok(BuiltVal {
                val: CssValue::RawTokens(txt.to_owned()),
                size: 1,
                bytes,
                depth: 1,
                has_unescaped_raw: true,
            })
        }
    }
}
