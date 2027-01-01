//! 类型化静态级联 IR（`ZCT1`）值与 `calc` 联合迭代水合器及公共前置预算器。
//!
//! 全部构建器严格执行**先计费后分配**：在任何 `Vec::with_capacity` 或子 AST `.clone()` 之前先检查
//! 累计节点预算（`MAX_HYDRATED_TREE_NODES`）、累计字节预算（`MAX_HYDRATED_BYTES`）与嵌套深度
//! （`MAX_HYDRATED_DEPTH`），并使用 O(depth) 切片游标栈阻断 DAG 指数放大与宽树误拒。

use zenui_css_ir::value::{
    CalcExpr, CalcMathArg, ColorMixStop, CssColor, CssValue, ListSeparator, SystemColor, Unit,
    named_color_by_index,
};

use super::property::{MAX_INTERNED_NAME_BYTES, PropertyId};
use super::sheet::SheetParseError;
use super::static_ir::{NONE_U32, StaticCalc, StaticHueMethod, StaticUnit, StaticVal};
use super::value::DeclInternError;

/// 静态 IR 水合展开的 AST 嵌套深度上限（阻断伪造超深树）。
pub(super) const MAX_HYDRATED_DEPTH: u16 = 64;
/// 单张静态样式表/内联批水合展开后的累计 AST 节点预算（阻断 DAG 指数放大炸弹）。
pub(super) const MAX_HYDRATED_TREE_NODES: usize = 65_536;
/// 单张静态样式表/内联批水合展开后的累计堆字节预算（对齐 `BlobReader` 的 64 MiB 上限）。
pub(super) const MAX_HYDRATED_BYTES: usize = 64 * 1024 * 1024;

/// 静态 IR 水合期的节点与字节双维度前置预算器。
#[derive(Default)]
pub(super) struct HydrateBudget {
    nodes: usize,
    bytes: usize,
}

impl HydrateBudget {
    pub(super) fn charge_nodes(&mut self, count: usize) -> Result<(), SheetParseError> {
        let next = self.nodes.saturating_add(count);
        if next > MAX_HYDRATED_TREE_NODES {
            return Err(bad_static("static IR hydrated AST node budget exceeded"));
        }
        self.nodes = next;
        Ok(())
    }

    pub(super) fn charge_bytes(&mut self, count: usize) -> Result<(), SheetParseError> {
        let next = self.bytes.saturating_add(count);
        if next > MAX_HYDRATED_BYTES {
            return Err(bad_static("static IR hydrated byte budget exceeded"));
        }
        self.bytes = next;
        Ok(())
    }

    pub(super) fn preview_nodes_fit(&self, extra: usize) -> Result<(), SheetParseError> {
        if self.nodes.saturating_add(extra) > MAX_HYDRATED_TREE_NODES {
            return Err(bad_static("static IR hydrated AST node budget exceeded"));
        }
        Ok(())
    }

    pub(super) fn charge_str(&mut self, s: &str) -> Result<String, SheetParseError> {
        self.charge_bytes(s.len())?;
        Ok(s.to_owned())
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

fn hydrate_unit(
    unit: StaticUnit,
    strings: &[&str],
    budget: &mut HydrateBudget,
) -> Result<Unit, SheetParseError> {
    Ok(match unit {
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
        StaticUnit::Other(idx) => {
            let s = str_at(strings, idx)?;
            if s.is_empty()
                || s.len() > MAX_INTERNED_NAME_BYTES
                || s.bytes().any(|b| b.is_ascii_uppercase())
                || (s.len() <= 16 && !matches!(Unit::from_css(s), Unit::Other(_)))
            {
                return Err(bad_static("invalid custom unit in static IR"));
            }
            budget.charge_bytes(s.len())?;
            Unit::Other(s.to_owned())
        }
    })
}

pub(super) struct HydratedValues {
    pub(super) vals: Vec<CssValue>,
    pub(super) sizes: Vec<usize>,
    pub(super) has_raw: Vec<bool>,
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

/// 联合水合平坦 `val_nodes` 与 `calc_nodes`（O(depth) 切片游标 DFS 检环 + 深度上限 + 先计费后分配 DAG 预算 + 深层 `RawTokens` 传播）。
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
    let mut vals: Vec<Option<CssValue>> = vec![None; val_nodes.len()];
    let mut calcs: Vec<Option<CalcExpr>> = vec![None; calc_nodes.len()];
    let mut val_sizes: Vec<usize> = vec![0; val_nodes.len()];
    let mut calc_sizes: Vec<usize> = vec![0; calc_nodes.len()];
    let mut val_depths: Vec<u16> = vec![0; val_nodes.len()];
    let mut calc_depths: Vec<u16> = vec![0; calc_nodes.len()];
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
                        if stack.len() >= usize::from(MAX_HYDRATED_DEPTH) {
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
                            let (built, size, depth, has_raw) = build_one_val(
                                val_nodes[vi],
                                strings,
                                f64s,
                                u32s,
                                &vals,
                                &calcs,
                                &val_sizes,
                                &calc_sizes,
                                &val_depths,
                                &calc_depths,
                                &val_has_raw,
                                &calc_has_raw,
                                budget,
                            )?;
                            vals[vi] = Some(built);
                            val_sizes[vi] = size;
                            val_depths[vi] = depth;
                            val_has_raw[vi] = has_raw;
                            val_state[vi] = 2;
                        }
                        NodeRef::Calc(ci) => {
                            let (built, size, depth, has_raw) = build_one_calc(
                                calc_nodes[ci],
                                strings,
                                f64s,
                                u32s,
                                &vals,
                                &calcs,
                                &val_sizes,
                                &calc_sizes,
                                &val_depths,
                                &calc_depths,
                                &val_has_raw,
                                &calc_has_raw,
                                budget,
                            )?;
                            calcs[ci] = Some(built);
                            calc_sizes[ci] = size;
                            calc_depths[ci] = depth;
                            calc_has_raw[ci] = has_raw;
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
        has_raw: val_has_raw,
    })
}

fn precheck_val_children(
    ids: &[u32],
    allow_none: bool,
    val_sizes: &[usize],
    val_depths: &[u16],
    val_has_raw: &[bool],
    budget: &HydrateBudget,
) -> Result<(usize, u16, bool), SheetParseError> {
    let mut size = 1usize;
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
        size = size.saturating_add(val_sizes[i]);
        budget.preview_nodes_fit(size)?;
        max_depth = max_depth.max(val_depths[i]);
        has_raw |= val_has_raw[i];
    }
    let depth = max_depth.saturating_add(1);
    if depth > MAX_HYDRATED_DEPTH {
        return Err(bad_static("static IR value depth exceeds limit"));
    }
    Ok((size, depth, has_raw))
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
    val_depths: &[u16],
    calc_depths: &[u16],
    val_has_raw: &[bool],
    calc_has_raw: &[bool],
    budget: &mut HydrateBudget,
) -> Result<(CssValue, usize, u16, bool), SheetParseError> {
    let clone_val = |idx: u32| -> Result<CssValue, SheetParseError> {
        vals.get(idx as usize)
            .and_then(|v| v.clone())
            .ok_or_else(|| bad_static("missing child val in static IR"))
    };

    match node {
        StaticVal::Empty => {
            budget.charge_nodes(1)?;
            Ok((CssValue::Empty, 1, 1, false))
        }
        StaticVal::Wide(kw) => {
            budget.charge_nodes(1)?;
            Ok((CssValue::Wide(kw.to_css()), 1, 1, false))
        }
        StaticVal::Ident(s) => {
            let txt = str_at(strings, s)?;
            if txt.is_empty() {
                return Err(bad_static("empty Ident in static IR"));
            }
            budget.charge_nodes(1)?;
            Ok((CssValue::Ident(budget.charge_str(txt)?), 1, 1, false))
        }
        StaticVal::Str(s) => {
            let txt = str_at(strings, s)?;
            budget.charge_nodes(1)?;
            Ok((CssValue::String(budget.charge_str(txt)?), 1, 1, false))
        }
        StaticVal::Num(fi) => {
            budget.charge_nodes(1)?;
            Ok((CssValue::Number(f64_at(f64s, fi)?), 1, 1, false))
        }
        StaticVal::Pct(fi) => {
            budget.charge_nodes(1)?;
            Ok((CssValue::Percentage(f64_at(f64s, fi)?), 1, 1, false))
        }
        StaticVal::Dim(fi, unit) => {
            budget.charge_nodes(1)?;
            let value = f64_at(f64s, fi)?;
            let unit = hydrate_unit(unit, strings, budget)?;
            Ok((CssValue::Dimension { value, unit }, 1, 1, false))
        }
        StaticVal::ColorHex(rgba) => {
            budget.charge_nodes(1)?;
            Ok((CssValue::Color(CssColor::Hex(rgba)), 1, 1, false))
        }
        StaticVal::ColorNamed(idx, raw_idx) => {
            let (name, rgba) = named_color_by_index(idx)
                .ok_or_else(|| bad_static("invalid named color index in static IR"))?;
            let raw = match opt_str_at(strings, raw_idx)? {
                None => None,
                Some(r) => {
                    if !r.eq_ignore_ascii_case(name) || r == name {
                        return Err(bad_static("mismatched ColorNamed raw string in static IR"));
                    }
                    budget.charge_bytes(r.len())?;
                    Some(Box::<str>::from(r))
                }
            };
            budget.charge_nodes(1)?;
            Ok((
                CssValue::Color(CssColor::Named { name, rgba, raw }),
                1,
                1,
                false,
            ))
        }
        StaticVal::ColorCurrent(raw_idx) => {
            let raw = match opt_str_at(strings, raw_idx)? {
                None => None,
                Some(r) => {
                    if !r.eq_ignore_ascii_case("currentcolor") || r == "currentcolor" {
                        return Err(bad_static(
                            "mismatched ColorCurrent raw string in static IR",
                        ));
                    }
                    budget.charge_bytes(r.len())?;
                    Some(Box::<str>::from(r))
                }
            };
            budget.charge_nodes(1)?;
            Ok((CssValue::Color(CssColor::CurrentColor(raw)), 1, 1, false))
        }
        StaticVal::ColorSystem(sys, raw_idx) => {
            let css_sys = sys.to_css();
            let raw = match opt_str_at(strings, raw_idx)? {
                None => None,
                Some(r) => {
                    if SystemColor::from_css(r) != Some(css_sys) || r == css_sys.canonical_lower() {
                        return Err(bad_static("mismatched ColorSystem raw string in static IR"));
                    }
                    budget.charge_bytes(r.len())?;
                    Some(Box::<str>::from(r))
                }
            };
            budget.charge_nodes(1)?;
            Ok((
                CssValue::Color(CssColor::System {
                    color: css_sys,
                    raw,
                }),
                1,
                1,
                false,
            ))
        }
        StaticVal::ColorRgb(s) => {
            let p = u32_slice(u32s, s, 4)?;
            if p[0] == NONE_U32 || p[1] == NONE_U32 || p[2] == NONE_U32 {
                return Err(bad_static("missing rgb channel in static IR"));
            }
            let (size, depth, has_raw) =
                precheck_val_children(p, true, val_sizes, val_depths, val_has_raw, budget)?;
            budget.charge_nodes(size)?;
            let r = Box::new(clone_val(p[0])?);
            let g = Box::new(clone_val(p[1])?);
            let b = Box::new(clone_val(p[2])?);
            let alpha = if p[3] == NONE_U32 {
                None
            } else {
                Some(Box::new(clone_val(p[3])?))
            };
            Ok((
                CssValue::Color(CssColor::Rgb { r, g, b, alpha }),
                size,
                depth,
                has_raw,
            ))
        }
        StaticVal::ColorHsl(s, legacy_comma) => {
            let p = u32_slice(u32s, s, 4)?;
            if p[0] == NONE_U32 || p[1] == NONE_U32 || p[2] == NONE_U32 {
                return Err(bad_static("missing hsl channel in static IR"));
            }
            let (size, depth, has_raw) =
                precheck_val_children(p, true, val_sizes, val_depths, val_has_raw, budget)?;
            budget.charge_nodes(size)?;
            let h = Box::new(clone_val(p[0])?);
            let sat = Box::new(clone_val(p[1])?);
            let l = Box::new(clone_val(p[2])?);
            let alpha = if p[3] == NONE_U32 {
                None
            } else {
                Some(Box::new(clone_val(p[3])?))
            };
            Ok((
                CssValue::Color(CssColor::Hsl {
                    h,
                    s: sat,
                    l,
                    alpha,
                    legacy_comma,
                }),
                size,
                depth,
                has_raw,
            ))
        }
        StaticVal::ColorOklch(s) => {
            let p = u32_slice(u32s, s, 4)?;
            if p[0] == NONE_U32 || p[1] == NONE_U32 || p[2] == NONE_U32 {
                return Err(bad_static("missing oklch channel in static IR"));
            }
            let (size, depth, has_raw) =
                precheck_val_children(p, true, val_sizes, val_depths, val_has_raw, budget)?;
            budget.charge_nodes(size)?;
            let l = Box::new(clone_val(p[0])?);
            let c = Box::new(clone_val(p[1])?);
            let h = Box::new(clone_val(p[2])?);
            let alpha = if p[3] == NONE_U32 {
                None
            } else {
                Some(Box::new(clone_val(p[3])?))
            };
            Ok((
                CssValue::Color(CssColor::Oklch { l, c, h, alpha }),
                size,
                depth,
                has_raw,
            ))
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
            let (size, depth, has_raw) =
                precheck_val_children(p, true, val_sizes, val_depths, val_has_raw, budget)?;
            budget.charge_nodes(size)?;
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
            Ok((
                CssValue::Color(CssColor::ColorMix {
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
                depth,
                has_raw,
            ))
        }
        StaticVal::Var(name_idx, fb_idx, fb_raw_idx) => {
            let name = str_at(strings, name_idx)?;
            if !PropertyId::is_valid_custom_name(name) || name.len() > MAX_INTERNED_NAME_BYTES {
                return Err(bad_static(
                    "invalid var() custom property name in static IR",
                ));
            }
            let (size, depth, has_raw) = if fb_idx == NONE_U32 {
                (1, 1, false)
            } else {
                precheck_val_children(&[fb_idx], false, val_sizes, val_depths, val_has_raw, budget)?
            };
            budget.charge_nodes(size)?;
            let name_owned = budget.charge_str(name)?;
            let fallback_raw = match opt_str_at(strings, fb_raw_idx)? {
                Some(r) => Some(budget.charge_str(r)?),
                None => None,
            };
            let fallback = if fb_idx == NONE_U32 {
                None
            } else {
                Some(Box::new(clone_val(fb_idx)?))
            };
            Ok((
                CssValue::Var {
                    name: name_owned,
                    fallback,
                    fallback_raw,
                },
                size,
                depth,
                has_raw,
            ))
        }
        StaticVal::Calc(ci_u) => {
            let ci = ci_u as usize;
            if ci >= calc_sizes.len() {
                return Err(bad_static("missing calc child in static IR"));
            }
            let size = 1usize.saturating_add(calc_sizes[ci]);
            let depth = calc_depths[ci].saturating_add(1);
            if depth > MAX_HYDRATED_DEPTH {
                return Err(bad_static("static IR value depth exceeds limit"));
            }
            budget.charge_nodes(size)?;
            let expr = calcs
                .get(ci)
                .and_then(|c| c.clone())
                .ok_or_else(|| bad_static("missing calc child in static IR"))?;
            Ok((CssValue::Calc(expr), size, depth, calc_has_raw[ci]))
        }
        StaticVal::Ratio(n, d) => {
            budget.charge_nodes(1)?;
            Ok((
                CssValue::Ratio {
                    numerator: f64_at(f64s, n)?,
                    denominator: f64_at(f64s, d)?,
                },
                1,
                1,
                false,
            ))
        }
        StaticVal::Func(name_idx, s, len) => {
            let name = str_at(strings, name_idx)?;
            if name.is_empty() {
                return Err(bad_static("empty function name in static IR"));
            }
            let ids = u32_slice(u32s, s, len)?;
            let (size, depth, has_raw) =
                precheck_val_children(ids, false, val_sizes, val_depths, val_has_raw, budget)?;
            budget.charge_nodes(size)?;
            let name_owned = budget.charge_str(name)?;
            let mut args = Vec::with_capacity(ids.len());
            for &id in ids {
                args.push(clone_val(id)?);
            }
            Ok((
                CssValue::Function {
                    name: name_owned,
                    args,
                },
                size,
                depth,
                has_raw,
            ))
        }
        StaticVal::SpaceList(s, len) | StaticVal::CommaList(s, len) => {
            let ids = u32_slice(u32s, s, len)?;
            let (size, depth, has_raw) =
                precheck_val_children(ids, false, val_sizes, val_depths, val_has_raw, budget)?;
            budget.charge_nodes(size)?;
            let mut items = Vec::with_capacity(ids.len());
            for &id in ids {
                items.push(clone_val(id)?);
            }
            let separator = if matches!(node, StaticVal::SpaceList(..)) {
                ListSeparator::Space
            } else {
                ListSeparator::Comma
            };
            Ok((CssValue::List { separator, items }, size, depth, has_raw))
        }
        StaticVal::Delim(ch) => {
            budget.charge_nodes(1)?;
            Ok((CssValue::Delim(ch), 1, 1, false))
        }
        StaticVal::Hash(s) => {
            let txt = str_at(strings, s)?;
            budget.charge_nodes(1)?;
            Ok((CssValue::Hash(budget.charge_str(txt)?), 1, 1, false))
        }
        StaticVal::Paren(inner) => {
            let (size, depth, has_raw) =
                precheck_val_children(&[inner], false, val_sizes, val_depths, val_has_raw, budget)?;
            budget.charge_nodes(size)?;
            Ok((
                CssValue::ParenBlock(Box::new(clone_val(inner)?)),
                size,
                depth,
                has_raw,
            ))
        }
        StaticVal::Bracket(inner) => {
            let (size, depth, has_raw) =
                precheck_val_children(&[inner], false, val_sizes, val_depths, val_has_raw, budget)?;
            budget.charge_nodes(size)?;
            Ok((
                CssValue::BracketBlock(Box::new(clone_val(inner)?)),
                size,
                depth,
                has_raw,
            ))
        }
        StaticVal::RawTokens(s) => {
            let txt = str_at(strings, s)?;
            budget.charge_nodes(1)?;
            Ok((CssValue::RawTokens(budget.charge_str(txt)?), 1, 1, true))
        }
    }
}

fn precheck_calc_children(
    ids: &[u32],
    calc_sizes: &[usize],
    calc_depths: &[u16],
    calc_has_raw: &[bool],
    budget: &HydrateBudget,
) -> Result<(usize, u16, bool), SheetParseError> {
    let mut size = 1usize;
    let mut max_depth = 0u16;
    let mut has_raw = false;
    for &id in ids {
        let i = id as usize;
        if i >= calc_sizes.len() {
            return Err(bad_static("missing calc child in static IR"));
        }
        size = size.saturating_add(calc_sizes[i]);
        budget.preview_nodes_fit(size)?;
        max_depth = max_depth.max(calc_depths[i]);
        has_raw |= calc_has_raw[i];
    }
    let depth = max_depth.saturating_add(1);
    if depth > MAX_HYDRATED_DEPTH {
        return Err(bad_static("static IR calc depth exceeds limit"));
    }
    Ok((size, depth, has_raw))
}

#[allow(clippy::too_many_arguments)]
fn build_one_calc(
    node: StaticCalc,
    strings: &[&str],
    f64s: &[f64],
    u32s: &[u32],
    vals: &[Option<CssValue>],
    calcs: &[Option<CalcExpr>],
    val_sizes: &[usize],
    calc_sizes: &[usize],
    val_depths: &[u16],
    calc_depths: &[u16],
    val_has_raw: &[bool],
    calc_has_raw: &[bool],
    budget: &mut HydrateBudget,
) -> Result<(CalcExpr, usize, u16, bool), SheetParseError> {
    let clone_calc = |idx: u32| -> Result<CalcExpr, SheetParseError> {
        calcs
            .get(idx as usize)
            .and_then(|c| c.clone())
            .ok_or_else(|| bad_static("missing calc child in static IR"))
    };
    match node {
        StaticCalc::Num(fi) => {
            budget.charge_nodes(1)?;
            Ok((CalcExpr::Number(f64_at(f64s, fi)?), 1, 1, false))
        }
        StaticCalc::Const(c) => {
            budget.charge_nodes(1)?;
            Ok((CalcExpr::Const(c.to_css()), 1, 1, false))
        }
        StaticCalc::Pct(fi) => {
            budget.charge_nodes(1)?;
            Ok((CalcExpr::Percentage(f64_at(f64s, fi)?), 1, 1, false))
        }
        StaticCalc::Dim(fi, unit) => {
            budget.charge_nodes(1)?;
            let value = f64_at(f64s, fi)?;
            let unit = hydrate_unit(unit, strings, budget)?;
            Ok((CalcExpr::Dimension { value, unit }, 1, 1, false))
        }
        StaticCalc::SizeKeyword => {
            budget.charge_nodes(1)?;
            Ok((CalcExpr::SizeKeyword, 1, 1, false))
        }
        StaticCalc::Var(name_idx, fb_idx, fb_raw_idx) => {
            let name = str_at(strings, name_idx)?;
            if !PropertyId::is_valid_custom_name(name) || name.len() > MAX_INTERNED_NAME_BYTES {
                return Err(bad_static("invalid calc var() name in static IR"));
            }
            let (size, depth, has_raw) = if fb_idx == NONE_U32 {
                (1, 1, false)
            } else {
                precheck_val_children(&[fb_idx], false, val_sizes, val_depths, val_has_raw, budget)?
            };
            budget.charge_nodes(size)?;
            budget.charge_bytes(name.len())?;
            let fb_raw = match opt_str_at(strings, fb_raw_idx)? {
                Some(r) => {
                    budget.charge_bytes(r.len())?;
                    Some(r.to_owned())
                }
                None => None,
            };
            let fallback = if fb_idx == NONE_U32 {
                None
            } else {
                let v = vals
                    .get(fb_idx as usize)
                    .and_then(|v| v.clone())
                    .ok_or_else(|| bad_static("missing calc var fallback in static IR"))?;
                Some(Box::new(v))
            };
            Ok((
                CalcExpr::Var {
                    name: name.to_owned(),
                    fallback,
                    fallback_raw: fb_raw,
                },
                size,
                depth,
                has_raw,
            ))
        }
        StaticCalc::Neg(a) => {
            let (size, depth, has_raw) =
                precheck_calc_children(&[a], calc_sizes, calc_depths, calc_has_raw, budget)?;
            budget.charge_nodes(size)?;
            Ok((
                CalcExpr::Neg(Box::new(clone_calc(a)?)),
                size,
                depth,
                has_raw,
            ))
        }
        StaticCalc::Add(a, b)
        | StaticCalc::Sub(a, b)
        | StaticCalc::Mul(a, b)
        | StaticCalc::Div(a, b) => {
            let (size, depth, has_raw) =
                precheck_calc_children(&[a, b], calc_sizes, calc_depths, calc_has_raw, budget)?;
            budget.charge_nodes(size)?;
            let ca = Box::new(clone_calc(a)?);
            let cb = Box::new(clone_calc(b)?);
            let built = match node {
                StaticCalc::Add(..) => CalcExpr::Add(ca, cb),
                StaticCalc::Sub(..) => CalcExpr::Sub(ca, cb),
                StaticCalc::Mul(..) => CalcExpr::Mul(ca, cb),
                StaticCalc::Div(..) => CalcExpr::Div(ca, cb),
                _ => unreachable!(),
            };
            Ok((built, size, depth, has_raw))
        }
        StaticCalc::Min(s, len) | StaticCalc::Max(s, len) => {
            let ids = u32_slice(u32s, s, len)?;
            let (size, depth, has_raw) =
                precheck_calc_children(ids, calc_sizes, calc_depths, calc_has_raw, budget)?;
            budget.charge_nodes(size)?;
            let mut items = Vec::with_capacity(ids.len());
            for &id in ids {
                items.push(clone_calc(id)?);
            }
            let built = if matches!(node, StaticCalc::Min(..)) {
                CalcExpr::Min(items)
            } else {
                CalcExpr::Max(items)
            };
            Ok((built, size, depth, has_raw))
        }
        StaticCalc::Clamp(a, b, c) => {
            let (size, depth, has_raw) =
                precheck_calc_children(&[a, b, c], calc_sizes, calc_depths, calc_has_raw, budget)?;
            budget.charge_nodes(size)?;
            Ok((
                CalcExpr::Clamp(
                    Box::new(clone_calc(a)?),
                    Box::new(clone_calc(b)?),
                    Box::new(clone_calc(c)?),
                ),
                size,
                depth,
                has_raw,
            ))
        }
        StaticCalc::MathFn(name_idx, s, len) => {
            let name = str_at(strings, name_idx)?;
            if name.is_empty() {
                return Err(bad_static("empty math fn name in static IR"));
            }
            let pair_len = len
                .checked_mul(2)
                .ok_or_else(|| bad_static("static IR math fn args overflow"))?;
            let raw = u32_slice(u32s, s, pair_len)?;
            let mut size = 1usize;
            let mut max_depth = 0u16;
            let mut has_raw = false;
            for chunk in raw.as_chunks::<2>().0 {
                match chunk[0] {
                    0 => {
                        let i = chunk[1] as usize;
                        if i >= calc_sizes.len() {
                            return Err(bad_static("missing calc child in static IR"));
                        }
                        size = size.saturating_add(calc_sizes[i]);
                        budget.preview_nodes_fit(size)?;
                        max_depth = max_depth.max(calc_depths[i]);
                        has_raw |= calc_has_raw[i];
                    }
                    1 => {
                        let kw = str_at(strings, chunk[1])?;
                        if kw.is_empty() {
                            return Err(bad_static("empty math fn keyword in static IR"));
                        }
                        size = size.saturating_add(1);
                        budget.preview_nodes_fit(size)?;
                    }
                    _ => return Err(bad_static("invalid math fn arg tag in static IR")),
                }
            }
            let depth = max_depth.saturating_add(1);
            if depth > MAX_HYDRATED_DEPTH {
                return Err(bad_static("static IR calc depth exceeds limit"));
            }
            budget.charge_nodes(size)?;
            budget.charge_bytes(name.len())?;
            let mut args = Vec::with_capacity(len as usize);
            for chunk in raw.as_chunks::<2>().0 {
                match chunk[0] {
                    0 => args.push(CalcMathArg::Expr(clone_calc(chunk[1])?)),
                    1 => {
                        let kw = str_at(strings, chunk[1])?;
                        budget.charge_bytes(kw.len())?;
                        args.push(CalcMathArg::Keyword(kw.to_owned()));
                    }
                    _ => unreachable!(),
                }
            }
            Ok((
                CalcExpr::MathFn {
                    name: name.to_owned(),
                    args,
                },
                size,
                depth,
                has_raw,
            ))
        }
    }
}
