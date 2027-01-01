//! 类型化静态级联 IR（`ZCT1`）各 AST 表（值、`calc`、选择器、`@media`、`@container`、`@property` 语法）迭代水合器。
//!
//! 从 [`super::static_ir_hydrate`] 拆出以控制单文件体积；全部节点水合器共享深度与 DAG 展开预算。

use zenui_css_ir::at_rule::{
    ContainerCondition, ContainerFeature, ContainerQuery, MediaCondition, MediaFeature, MediaQuery,
    MediaQueryList,
};
use zenui_css_ir::selector::{
    AnPlusB, AttrMatcher, AttrNamespace, AttributeSelector, ComplexSelector, CompoundSelector,
    ElementSelector, MAX_COMBINATOR_CHAIN, PseudoClass, RelativeSelector, SelectorList,
    SimpleSelector,
};
use zenui_css_ir::value::{
    CalcExpr, CalcMathArg, ColorMixStop, CssColor, CssValue, ListSeparator, Unit,
    named_color_by_index,
};

use super::property::{MAX_INTERNED_NAME_BYTES, PropertyId};
use super::sheet::{PropertySyntax, SheetParseError};
use super::static_ir::{
    NONE_U32, StaticAttrMatcher, StaticCalc, StaticCombinator, StaticContainerNode, StaticElement,
    StaticHueMethod, StaticMediaNode, StaticMediaType, StaticPseudoElement, StaticSelNode,
    StaticSyntaxNode, StaticUnit, StaticVal,
};
use super::value::DeclInternError;

/// 静态 IR 水合展开的 AST 嵌套深度上限（阻断伪造超深树）。
const MAX_HYDRATED_DEPTH: u16 = 64;
/// 单张静态样式表/内联批水合展开后的累计 AST 节点预算（阻断 DAG 指数放大炸弹）。
const MAX_HYDRATED_TREE_NODES: usize = 65_536;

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

pub(super) fn charge_tree_nodes(budget: &mut usize, count: usize) -> Result<(), SheetParseError> {
    let next = budget.saturating_add(count);
    if next > MAX_HYDRATED_TREE_NODES {
        return Err(bad_static("static IR hydrated AST node budget exceeded"));
    }
    *budget = next;
    Ok(())
}

fn hydrate_unit(unit: StaticUnit, strings: &[&str]) -> Result<Unit, SheetParseError> {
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
                || s.bytes().any(|b| b.is_ascii_uppercase())
                || (s.len() <= 16 && !matches!(Unit::from_css(s), Unit::Other(_)))
            {
                return Err(bad_static("invalid custom unit in static IR"));
            }
            Unit::Other(s.to_owned())
        }
    })
}

pub(super) struct HydratedValues {
    pub(super) vals: Vec<CssValue>,
    pub(super) sizes: Vec<usize>,
    pub(super) has_raw: Vec<bool>,
}

/// 联合水合平坦后序 `val_nodes` 与 `calc_nodes`（显式 DFS 检环 + 深度上限 + DAG 展开节点预算 + 深层 `RawTokens` 传播）。
pub(super) fn hydrate_values_and_calcs(
    strings: &[&str],
    f64s: &[f64],
    u32s: &[u32],
    calc_nodes: &[StaticCalc],
    val_nodes: &[StaticVal],
    budget: &mut usize,
) -> Result<HydratedValues, SheetParseError> {
    let mut vals: Vec<Option<CssValue>> = vec![None; val_nodes.len()];
    let mut calcs: Vec<Option<CalcExpr>> = vec![None; calc_nodes.len()];
    let mut val_sizes: Vec<usize> = vec![0; val_nodes.len()];
    let mut calc_sizes: Vec<usize> = vec![0; calc_nodes.len()];
    let mut val_depths: Vec<u16> = vec![0; val_nodes.len()];
    let mut calc_depths: Vec<u16> = vec![0; calc_nodes.len()];
    let mut val_has_raw: Vec<bool> = vec![false; val_nodes.len()];
    let mut calc_has_raw: Vec<bool> = vec![false; calc_nodes.len()];

    #[derive(Clone, Copy)]
    enum NodeRef {
        Val(usize),
        Calc(usize),
    }

    let mut val_state = vec![0u8; val_nodes.len()];
    let mut calc_state = vec![0u8; calc_nodes.len()];
    let mut work: Vec<(NodeRef, bool)> = Vec::new();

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
                NodeRef::Val(i)
            } else {
                if calc_state[i] != 0 {
                    continue;
                }
                NodeRef::Calc(i)
            };
            work.push((root, false));
            while let Some((node, expanded)) = work.pop() {
                if work.len() > 2048 {
                    return Err(bad_static("static IR value nesting exceeds limit"));
                }
                match node {
                    NodeRef::Val(vi) => {
                        if val_state[vi] == 2 {
                            continue;
                        }
                        if !expanded {
                            if val_state[vi] == 1 {
                                return Err(bad_static("cyclic static IR value reference"));
                            }
                            val_state[vi] = 1;
                            work.push((NodeRef::Val(vi), true));
                            let mut push_val = |idx: u32| -> Result<(), SheetParseError> {
                                let ci = idx as usize;
                                if ci >= val_nodes.len() {
                                    return Err(bad_static("static IR val index out of bounds"));
                                }
                                if val_state[ci] == 1 {
                                    return Err(bad_static("cyclic static IR val edge"));
                                }
                                if val_state[ci] == 0 {
                                    work.push((NodeRef::Val(ci), false));
                                }
                                Ok(())
                            };
                            match val_nodes[vi] {
                                StaticVal::ColorRgb(s)
                                | StaticVal::ColorHsl(s, _)
                                | StaticVal::ColorOklch(s)
                                | StaticVal::ColorMix(_, _, s) => {
                                    for &p in u32_slice(u32s, s, 4)? {
                                        if p != NONE_U32 {
                                            push_val(p)?;
                                        }
                                    }
                                }
                                StaticVal::Var(_, fb, _) => {
                                    if fb != NONE_U32 {
                                        push_val(fb)?;
                                    }
                                }
                                StaticVal::Calc(ci_u) => {
                                    let ci = ci_u as usize;
                                    if ci >= calc_nodes.len() {
                                        return Err(bad_static(
                                            "static IR calc index out of bounds",
                                        ));
                                    }
                                    if calc_state[ci] == 1 {
                                        return Err(bad_static("cyclic static IR calc edge"));
                                    }
                                    if calc_state[ci] == 0 {
                                        work.push((NodeRef::Calc(ci), false));
                                    }
                                }
                                StaticVal::Func(_, s, len)
                                | StaticVal::SpaceList(s, len)
                                | StaticVal::CommaList(s, len) => {
                                    for &p in u32_slice(u32s, s, len)? {
                                        push_val(p)?;
                                    }
                                }
                                StaticVal::Paren(inner) | StaticVal::Bracket(inner) => {
                                    push_val(inner)?;
                                }
                                _ => {}
                            }
                        } else {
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
                            )?;
                            if depth > MAX_HYDRATED_DEPTH {
                                return Err(bad_static("static IR value depth exceeds limit"));
                            }
                            charge_tree_nodes(budget, size)?;
                            vals[vi] = Some(built);
                            val_sizes[vi] = size;
                            val_depths[vi] = depth;
                            val_has_raw[vi] = has_raw;
                            val_state[vi] = 2;
                        }
                    }
                    NodeRef::Calc(ci) => {
                        if calc_state[ci] == 2 {
                            continue;
                        }
                        if !expanded {
                            if calc_state[ci] == 1 {
                                return Err(bad_static("cyclic static IR calc reference"));
                            }
                            calc_state[ci] = 1;
                            work.push((NodeRef::Calc(ci), true));
                            let mut push_calc = |idx: u32| -> Result<(), SheetParseError> {
                                let ni = idx as usize;
                                if ni >= calc_nodes.len() {
                                    return Err(bad_static("static IR calc index out of bounds"));
                                }
                                if calc_state[ni] == 1 {
                                    return Err(bad_static("cyclic static IR calc edge"));
                                }
                                if calc_state[ni] == 0 {
                                    work.push((NodeRef::Calc(ni), false));
                                }
                                Ok(())
                            };
                            match calc_nodes[ci] {
                                StaticCalc::Var(_, fb, _) => {
                                    if fb != NONE_U32 {
                                        let fi = fb as usize;
                                        if fi >= val_nodes.len() {
                                            return Err(bad_static(
                                                "static IR val index out of bounds",
                                            ));
                                        }
                                        if val_state[fi] == 1 {
                                            return Err(bad_static("cyclic static IR val edge"));
                                        }
                                        if val_state[fi] == 0 {
                                            work.push((NodeRef::Val(fi), false));
                                        }
                                    }
                                }
                                StaticCalc::Neg(a) => push_calc(a)?,
                                StaticCalc::Add(a, b)
                                | StaticCalc::Sub(a, b)
                                | StaticCalc::Mul(a, b)
                                | StaticCalc::Div(a, b) => {
                                    push_calc(a)?;
                                    push_calc(b)?;
                                }
                                StaticCalc::Min(s, len) | StaticCalc::Max(s, len) => {
                                    for &p in u32_slice(u32s, s, len)? {
                                        push_calc(p)?;
                                    }
                                }
                                StaticCalc::Clamp(a, b, c) => {
                                    push_calc(a)?;
                                    push_calc(b)?;
                                    push_calc(c)?;
                                }
                                StaticCalc::MathFn(_, s, len) => {
                                    let pair_len = len.checked_mul(2).ok_or_else(|| {
                                        bad_static("static IR math args overflow")
                                    })?;
                                    for chunk in u32_slice(u32s, s, pair_len)?.as_chunks::<2>().0 {
                                        if chunk[0] == 0 {
                                            push_calc(chunk[1])?;
                                        }
                                    }
                                }
                                _ => {}
                            }
                        } else {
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
                            )?;
                            if depth > MAX_HYDRATED_DEPTH {
                                return Err(bad_static("static IR calc depth exceeds limit"));
                            }
                            charge_tree_nodes(budget, size)?;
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
) -> Result<(CssValue, usize, u16, bool), SheetParseError> {
    let mut size = 1usize;
    let mut max_child_depth = 0u16;
    let mut has_raw = false;
    let mut take_val = |idx: u32| -> Result<CssValue, SheetParseError> {
        let i = idx as usize;
        let v = vals
            .get(i)
            .and_then(|v| v.clone())
            .ok_or_else(|| bad_static("missing child val in static IR"))?;
        size = size.saturating_add(val_sizes[i]);
        max_child_depth = max_child_depth.max(val_depths[i]);
        has_raw |= val_has_raw[i];
        Ok(v)
    };
    let built = match node {
        StaticVal::Empty => CssValue::Empty,
        StaticVal::Wide(kw) => CssValue::Wide(kw.to_css()),
        StaticVal::Ident(s) => CssValue::Ident(str_at(strings, s)?.to_owned()),
        StaticVal::Str(s) => CssValue::String(str_at(strings, s)?.to_owned()),
        StaticVal::Num(fi) => CssValue::Number(f64_at(f64s, fi)?),
        StaticVal::Pct(fi) => CssValue::Percentage(f64_at(f64s, fi)?),
        StaticVal::Dim(fi, unit) => CssValue::Dimension {
            value: f64_at(f64s, fi)?,
            unit: hydrate_unit(unit, strings)?,
        },
        StaticVal::ColorHex(rgba) => CssValue::Color(CssColor::Hex(rgba)),
        StaticVal::ColorNamed(idx, raw_idx) => {
            let (name, rgba) = named_color_by_index(idx)
                .ok_or_else(|| bad_static("invalid named color index in static IR"))?;
            let raw = opt_str_at(strings, raw_idx)?.map(Box::<str>::from);
            CssValue::Color(CssColor::Named { name, rgba, raw })
        }
        StaticVal::ColorCurrent(raw_idx) => {
            let raw = opt_str_at(strings, raw_idx)?.map(Box::<str>::from);
            CssValue::Color(CssColor::CurrentColor(raw))
        }
        StaticVal::ColorSystem(sys, raw_idx) => {
            let raw = opt_str_at(strings, raw_idx)?.map(Box::<str>::from);
            CssValue::Color(CssColor::System {
                color: sys.to_css(),
                raw,
            })
        }
        StaticVal::ColorRgb(s) => {
            let p = u32_slice(u32s, s, 4)?;
            let r = Box::new(take_val(p[0])?);
            let g = Box::new(take_val(p[1])?);
            let b = Box::new(take_val(p[2])?);
            let alpha = if p[3] == NONE_U32 {
                None
            } else {
                Some(Box::new(take_val(p[3])?))
            };
            CssValue::Color(CssColor::Rgb { r, g, b, alpha })
        }
        StaticVal::ColorHsl(s, legacy_comma) => {
            let p = u32_slice(u32s, s, 4)?;
            let h = Box::new(take_val(p[0])?);
            let sat = Box::new(take_val(p[1])?);
            let l = Box::new(take_val(p[2])?);
            let alpha = if p[3] == NONE_U32 {
                None
            } else {
                Some(Box::new(take_val(p[3])?))
            };
            CssValue::Color(CssColor::Hsl {
                h,
                s: sat,
                l,
                alpha,
                legacy_comma,
            })
        }
        StaticVal::ColorOklch(s) => {
            let p = u32_slice(u32s, s, 4)?;
            let l = Box::new(take_val(p[0])?);
            let c = Box::new(take_val(p[1])?);
            let h = Box::new(take_val(p[2])?);
            let alpha = if p[3] == NONE_U32 {
                None
            } else {
                Some(Box::new(take_val(p[3])?))
            };
            CssValue::Color(CssColor::Oklch { l, c, h, alpha })
        }
        StaticVal::ColorMix(space, hue_method, s) => {
            let p = u32_slice(u32s, s, 4)?;
            let lc = take_val(p[0])?;
            let lp = if p[1] == NONE_U32 {
                None
            } else {
                Some(take_val(p[1])?)
            };
            let rc = take_val(p[2])?;
            let rp = if p[3] == NONE_U32 {
                None
            } else {
                Some(take_val(p[3])?)
            };
            CssValue::Color(CssColor::ColorMix {
                space: space.to_css(),
                hue_method: hue_method.map(StaticHueMethod::to_css),
                left: Box::new(ColorMixStop {
                    color: lc,
                    percentage: lp,
                }),
                right: Box::new(ColorMixStop {
                    color: rc,
                    percentage: rp,
                }),
            })
        }
        StaticVal::Var(name_idx, fb_idx, fb_raw_idx) => {
            let name = str_at(strings, name_idx)?;
            if !PropertyId::is_valid_custom_name(name) || name.len() > MAX_INTERNED_NAME_BYTES {
                return Err(bad_static(
                    "invalid var() custom property name in static IR",
                ));
            }
            let fallback = if fb_idx == NONE_U32 {
                None
            } else {
                Some(Box::new(take_val(fb_idx)?))
            };
            CssValue::Var {
                name: name.to_owned(),
                fallback,
                fallback_raw: opt_str_at(strings, fb_raw_idx)?.map(str::to_owned),
            }
        }
        StaticVal::Calc(ci_u) => {
            let ci = ci_u as usize;
            let expr = calcs
                .get(ci)
                .and_then(|c| c.clone())
                .ok_or_else(|| bad_static("missing calc child in static IR"))?;
            size = size.saturating_add(calc_sizes[ci]);
            max_child_depth = max_child_depth.max(calc_depths[ci]);
            has_raw |= calc_has_raw[ci];
            CssValue::Calc(expr)
        }
        StaticVal::Ratio(n, d) => CssValue::Ratio {
            numerator: f64_at(f64s, n)?,
            denominator: f64_at(f64s, d)?,
        },
        StaticVal::Func(name_idx, s, len) => {
            let name = str_at(strings, name_idx)?;
            let ids = u32_slice(u32s, s, len)?;
            let mut args = Vec::with_capacity(ids.len());
            for &id in ids {
                args.push(take_val(id)?);
            }
            CssValue::Function {
                name: name.to_owned(),
                args,
            }
        }
        StaticVal::SpaceList(s, len) => {
            let ids = u32_slice(u32s, s, len)?;
            let mut items = Vec::with_capacity(ids.len());
            for &id in ids {
                items.push(take_val(id)?);
            }
            CssValue::List {
                separator: ListSeparator::Space,
                items,
            }
        }
        StaticVal::CommaList(s, len) => {
            let ids = u32_slice(u32s, s, len)?;
            let mut items = Vec::with_capacity(ids.len());
            for &id in ids {
                items.push(take_val(id)?);
            }
            CssValue::List {
                separator: ListSeparator::Comma,
                items,
            }
        }
        StaticVal::Delim(ch) => CssValue::Delim(ch),
        StaticVal::Hash(s) => CssValue::Hash(str_at(strings, s)?.to_owned()),
        StaticVal::Paren(inner) => CssValue::ParenBlock(Box::new(take_val(inner)?)),
        StaticVal::Bracket(inner) => CssValue::BracketBlock(Box::new(take_val(inner)?)),
        StaticVal::RawTokens(s) => {
            has_raw = true;
            CssValue::RawTokens(str_at(strings, s)?.to_owned())
        }
    };
    Ok((built, size, max_child_depth.saturating_add(1), has_raw))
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
) -> Result<(CalcExpr, usize, u16, bool), SheetParseError> {
    let mut size = 1usize;
    let mut max_child_depth = 0u16;
    let mut has_raw = false;
    let mut take_calc = |idx: u32| -> Result<CalcExpr, SheetParseError> {
        let i = idx as usize;
        let c = calcs
            .get(i)
            .and_then(|c| c.clone())
            .ok_or_else(|| bad_static("missing calc child in static IR"))?;
        size = size.saturating_add(calc_sizes[i]);
        max_child_depth = max_child_depth.max(calc_depths[i]);
        has_raw |= calc_has_raw[i];
        Ok(c)
    };
    let built = match node {
        StaticCalc::Num(fi) => CalcExpr::Number(f64_at(f64s, fi)?),
        StaticCalc::Const(c) => CalcExpr::Const(c.to_css()),
        StaticCalc::Pct(fi) => CalcExpr::Percentage(f64_at(f64s, fi)?),
        StaticCalc::Dim(fi, unit) => CalcExpr::Dimension {
            value: f64_at(f64s, fi)?,
            unit: hydrate_unit(unit, strings)?,
        },
        StaticCalc::SizeKeyword => CalcExpr::SizeKeyword,
        StaticCalc::Var(name_idx, fb_idx, fb_raw_idx) => {
            let name = str_at(strings, name_idx)?;
            if !PropertyId::is_valid_custom_name(name) || name.len() > MAX_INTERNED_NAME_BYTES {
                return Err(bad_static("invalid calc var() name in static IR"));
            }
            let fallback = if fb_idx == NONE_U32 {
                None
            } else {
                let fi = fb_idx as usize;
                let v = vals
                    .get(fi)
                    .and_then(|v| v.clone())
                    .ok_or_else(|| bad_static("missing calc var fallback in static IR"))?;
                size = size.saturating_add(val_sizes[fi]);
                max_child_depth = max_child_depth.max(val_depths[fi]);
                has_raw |= val_has_raw[fi];
                Some(Box::new(v))
            };
            CalcExpr::Var {
                name: name.to_owned(),
                fallback,
                fallback_raw: opt_str_at(strings, fb_raw_idx)?.map(str::to_owned),
            }
        }
        StaticCalc::Neg(a) => CalcExpr::Neg(Box::new(take_calc(a)?)),
        StaticCalc::Add(a, b) => CalcExpr::Add(Box::new(take_calc(a)?), Box::new(take_calc(b)?)),
        StaticCalc::Sub(a, b) => CalcExpr::Sub(Box::new(take_calc(a)?), Box::new(take_calc(b)?)),
        StaticCalc::Mul(a, b) => CalcExpr::Mul(Box::new(take_calc(a)?), Box::new(take_calc(b)?)),
        StaticCalc::Div(a, b) => CalcExpr::Div(Box::new(take_calc(a)?), Box::new(take_calc(b)?)),
        StaticCalc::Min(s, len) => {
            let ids = u32_slice(u32s, s, len)?;
            let mut items = Vec::with_capacity(ids.len());
            for &id in ids {
                items.push(take_calc(id)?);
            }
            CalcExpr::Min(items)
        }
        StaticCalc::Max(s, len) => {
            let ids = u32_slice(u32s, s, len)?;
            let mut items = Vec::with_capacity(ids.len());
            for &id in ids {
                items.push(take_calc(id)?);
            }
            CalcExpr::Max(items)
        }
        StaticCalc::Clamp(a, b, c) => CalcExpr::Clamp(
            Box::new(take_calc(a)?),
            Box::new(take_calc(b)?),
            Box::new(take_calc(c)?),
        ),
        StaticCalc::MathFn(name_idx, s, len) => {
            let name = str_at(strings, name_idx)?;
            let pair_len = len
                .checked_mul(2)
                .ok_or_else(|| bad_static("static IR math fn args overflow"))?;
            let raw = u32_slice(u32s, s, pair_len)?;
            let mut args = Vec::with_capacity(len as usize);
            for chunk in raw.as_chunks::<2>().0 {
                match chunk[0] {
                    0 => args.push(CalcMathArg::Expr(take_calc(chunk[1])?)),
                    1 => args.push(CalcMathArg::Keyword(str_at(strings, chunk[1])?.to_owned())),
                    _ => return Err(bad_static("invalid math fn arg tag in static IR")),
                }
            }
            CalcExpr::MathFn {
                name: name.to_owned(),
                args,
            }
        }
    };
    Ok((built, size, max_child_depth.saturating_add(1), has_raw))
}

pub(super) enum HydratedSel {
    Simple(SimpleSelector),
    Compound(CompoundSelector),
    Complex(ComplexSelector),
    RelSel(RelativeSelector),
    List(SelectorList),
}

pub(super) fn hydrate_selectors(
    strings: &[&str],
    u32s: &[u32],
    nodes: &[StaticSelNode],
    budget: &mut usize,
) -> Result<Vec<HydratedSel>, SheetParseError> {
    let mut out: Vec<HydratedSel> = Vec::with_capacity(nodes.len());
    let mut sizes: Vec<usize> = Vec::with_capacity(nodes.len());
    let mut depths: Vec<u16> = Vec::with_capacity(nodes.len());

    for (cur_idx, &node) in nodes.iter().enumerate() {
        let mut size = 1usize;
        let mut max_depth = 0u16;
        let built = match node {
            StaticSelNode::Class(s) => {
                let name = str_at(strings, s)?;
                if name.is_empty() {
                    return Err(bad_static("empty class selector in static IR"));
                }
                HydratedSel::Simple(SimpleSelector::Class(name.to_owned()))
            }
            StaticSelNode::Id(s) => {
                let name = str_at(strings, s)?;
                if name.is_empty() {
                    return Err(bad_static("empty id selector in static IR"));
                }
                HydratedSel::Simple(SimpleSelector::Id(name.to_owned()))
            }
            StaticSelNode::Attr {
                name,
                matcher,
                case,
            } => {
                let attr_name = str_at(strings, name)?;
                if attr_name.is_empty() {
                    return Err(bad_static("empty attribute selector name in static IR"));
                }
                let css_matcher = match matcher {
                    StaticAttrMatcher::Exists => None,
                    StaticAttrMatcher::Exact(v) => {
                        Some(AttrMatcher::Exact(str_at(strings, v)?.to_owned()))
                    }
                    StaticAttrMatcher::Includes(v) => {
                        Some(AttrMatcher::Includes(str_at(strings, v)?.to_owned()))
                    }
                    StaticAttrMatcher::Prefix(v) => {
                        Some(AttrMatcher::Prefix(str_at(strings, v)?.to_owned()))
                    }
                    StaticAttrMatcher::Suffix(v) => {
                        Some(AttrMatcher::Suffix(str_at(strings, v)?.to_owned()))
                    }
                    StaticAttrMatcher::Substring(v) => {
                        Some(AttrMatcher::Substring(str_at(strings, v)?.to_owned()))
                    }
                };
                HydratedSel::Simple(SimpleSelector::Attribute(AttributeSelector {
                    namespace: AttrNamespace::Default,
                    name: attr_name.to_owned(),
                    matcher: css_matcher,
                    case_sensitivity: case.to_css(),
                }))
            }
            StaticSelNode::Pseudo(p) => {
                HydratedSel::Simple(SimpleSelector::PseudoClass(p.to_css()))
            }
            StaticSelNode::NthChild(a, b) => HydratedSel::Simple(SimpleSelector::PseudoClass(
                PseudoClass::NthChild(AnPlusB { a, b }),
            )),
            StaticSelNode::NthLastChild(a, b) => HydratedSel::Simple(SimpleSelector::PseudoClass(
                PseudoClass::NthLastChild(AnPlusB { a, b }),
            )),
            StaticSelNode::NthOfType(a, b) => HydratedSel::Simple(SimpleSelector::PseudoClass(
                PseudoClass::NthOfType(AnPlusB { a, b }),
            )),
            StaticSelNode::NthLastOfType(a, b) => HydratedSel::Simple(SimpleSelector::PseudoClass(
                PseudoClass::NthLastOfType(AnPlusB { a, b }),
            )),
            StaticSelNode::Not(s, len)
            | StaticSelNode::Is(s, len)
            | StaticSelNode::Where(s, len) => {
                let ids = u32_slice(u32s, s, len)?;
                if ids.is_empty() {
                    return Err(bad_static("empty functional pseudo-class in static IR"));
                }
                let mut list = Vec::with_capacity(ids.len());
                for &id in ids {
                    let i = id as usize;
                    if i >= cur_idx {
                        return Err(bad_static("non-post-order selector edge in static IR"));
                    }
                    let HydratedSel::Complex(c) = &out[i] else {
                        return Err(bad_static("expected complex selector child in static IR"));
                    };
                    size = size.saturating_add(sizes[i]);
                    max_depth = max_depth.max(depths[i]);
                    list.push(c.clone());
                }
                let pc = match node {
                    StaticSelNode::Not(..) => PseudoClass::Not(list),
                    StaticSelNode::Is(..) => PseudoClass::Is(list),
                    StaticSelNode::Where(..) => PseudoClass::Where(list),
                    _ => unreachable!(),
                };
                HydratedSel::Simple(SimpleSelector::PseudoClass(pc))
            }
            StaticSelNode::Has(s, len) => {
                let ids = u32_slice(u32s, s, len)?;
                if ids.is_empty() {
                    return Err(bad_static("empty :has() in static IR"));
                }
                let mut rels = Vec::with_capacity(ids.len());
                for &id in ids {
                    let i = id as usize;
                    if i >= cur_idx {
                        return Err(bad_static("non-post-order :has() edge in static IR"));
                    }
                    let HydratedSel::RelSel(r) = &out[i] else {
                        return Err(bad_static("expected RelSel child in static IR"));
                    };
                    size = size.saturating_add(sizes[i]);
                    max_depth = max_depth.max(depths[i]);
                    rels.push(r.clone());
                }
                HydratedSel::Simple(SimpleSelector::PseudoClass(PseudoClass::Has(rels)))
            }
            StaticSelNode::Compound {
                element,
                simples_start,
                simples_len,
                pseudo_element,
            } => {
                let ids = u32_slice(u32s, simples_start, simples_len)?;
                let mut simples = Vec::with_capacity(ids.len());
                for &id in ids {
                    let i = id as usize;
                    if i >= cur_idx {
                        return Err(bad_static("non-post-order compound edge in static IR"));
                    }
                    let HydratedSel::Simple(sim) = &out[i] else {
                        return Err(bad_static("expected SimpleSelector child in static IR"));
                    };
                    size = size.saturating_add(sizes[i]);
                    max_depth = max_depth.max(depths[i]);
                    simples.push(sim.clone());
                }
                let el = element.map(|e| match e {
                    StaticElement::Universal => ElementSelector::Universal,
                    StaticElement::Tag(t) => ElementSelector::Tag(t.as_str().to_owned()),
                });
                HydratedSel::Compound(CompoundSelector {
                    element: el,
                    simples,
                    pseudo_element: pseudo_element.map(StaticPseudoElement::to_css),
                })
            }
            StaticSelNode::Complex {
                head,
                tail_start,
                tail_len,
            } => {
                if (tail_len as usize) > MAX_COMBINATOR_CHAIN {
                    return Err(bad_static("combinator chain exceeds CURRENT bound"));
                }
                let hi = head as usize;
                if hi >= cur_idx {
                    return Err(bad_static("non-post-order complex head in static IR"));
                }
                let HydratedSel::Compound(head_comp) = &out[hi] else {
                    return Err(bad_static("expected CompoundSelector head in static IR"));
                };
                size = size.saturating_add(sizes[hi]);
                max_depth = max_depth.max(depths[hi]);
                let pair_len = tail_len
                    .checked_mul(2)
                    .ok_or_else(|| bad_static("complex tail overflow in static IR"))?;
                let pairs = u32_slice(u32s, tail_start, pair_len)?;
                let mut tail = Vec::with_capacity(tail_len as usize);
                for chunk in pairs.as_chunks::<2>().0 {
                    let comb = StaticCombinator::from_u32(chunk[0])
                        .ok_or_else(|| bad_static("invalid combinator tag in static IR"))?
                        .to_css();
                    let ci = chunk[1] as usize;
                    if ci >= cur_idx {
                        return Err(bad_static("non-post-order complex tail in static IR"));
                    }
                    let HydratedSel::Compound(comp) = &out[ci] else {
                        return Err(bad_static("expected CompoundSelector tail in static IR"));
                    };
                    size = size.saturating_add(sizes[ci]);
                    max_depth = max_depth.max(depths[ci]);
                    tail.push((comb, comp.clone()));
                }
                HydratedSel::Complex(ComplexSelector {
                    head: head_comp.clone(),
                    tail,
                })
            }
            StaticSelNode::RelSel { leading, selector } => {
                if matches!(leading, Some(StaticCombinator::SubsequentSibling)) {
                    return Err(bad_static(":has(~ ...) rejected in CURRENT static IR"));
                }
                let si = selector as usize;
                if si >= cur_idx {
                    return Err(bad_static("non-post-order RelSel edge in static IR"));
                }
                let HydratedSel::Complex(c) = &out[si] else {
                    return Err(bad_static("expected ComplexSelector in RelSel"));
                };
                size = size.saturating_add(sizes[si]);
                max_depth = max_depth.max(depths[si]);
                HydratedSel::RelSel(RelativeSelector {
                    leading: leading.map(StaticCombinator::to_css),
                    selector: c.clone(),
                })
            }
            StaticSelNode::List(s, len) => {
                let ids = u32_slice(u32s, s, len)?;
                if ids.is_empty() {
                    return Err(bad_static("empty selector list in static IR"));
                }
                let mut selectors = Vec::with_capacity(ids.len());
                for &id in ids {
                    let i = id as usize;
                    if i >= cur_idx {
                        return Err(bad_static("non-post-order list edge in static IR"));
                    }
                    let HydratedSel::Complex(c) = &out[i] else {
                        return Err(bad_static("expected ComplexSelector in selector list"));
                    };
                    size = size.saturating_add(sizes[i]);
                    max_depth = max_depth.max(depths[i]);
                    selectors.push(c.clone());
                }
                HydratedSel::List(SelectorList { selectors })
            }
        };
        let depth = max_depth.saturating_add(1);
        if depth > MAX_HYDRATED_DEPTH {
            return Err(bad_static("static IR selector depth exceeds limit"));
        }
        charge_tree_nodes(budget, size)?;
        out.push(built);
        sizes.push(size);
        depths.push(depth);
    }
    Ok(out)
}

pub(super) enum HydratedMedia {
    Cond(MediaCondition, Vec<MediaFeature>),
    Query(MediaQuery),
    List(MediaQueryList),
}

pub(super) fn hydrate_media_nodes(
    strings: &[&str],
    u32s: &[u32],
    vals: &[CssValue],
    nodes: &[StaticMediaNode],
    budget: &mut usize,
) -> Result<Vec<HydratedMedia>, SheetParseError> {
    let get_val = |idx: u32| -> Result<CssValue, SheetParseError> {
        let v = vals
            .get(idx as usize)
            .cloned()
            .ok_or_else(|| bad_static("media val index out of bounds in static IR"))?;
        if !super::capability_calc::is_static_length_value(&v) {
            return Err(bad_static("@media width/height requires a static length"));
        }
        Ok(v)
    };
    let mut out: Vec<HydratedMedia> = Vec::with_capacity(nodes.len());
    let mut sizes: Vec<usize> = Vec::with_capacity(nodes.len());
    let mut depths: Vec<u16> = Vec::with_capacity(nodes.len());

    for (cur_idx, &node) in nodes.iter().enumerate() {
        let mut size = 1usize;
        let mut max_depth = 0u16;
        let built = match node {
            StaticMediaNode::Width(op, vi) => {
                let f = MediaFeature::Width {
                    op: op.to_css(),
                    value: get_val(vi)?,
                };
                HydratedMedia::Cond(MediaCondition::Feature(f.clone()), vec![f])
            }
            StaticMediaNode::Height(op, vi) => {
                let f = MediaFeature::Height {
                    op: op.to_css(),
                    value: get_val(vi)?,
                };
                HydratedMedia::Cond(MediaCondition::Feature(f.clone()), vec![f])
            }
            StaticMediaNode::Orientation(s) => {
                let v = str_at(strings, s)?;
                if !v.eq_ignore_ascii_case("portrait") && !v.eq_ignore_ascii_case("landscape") {
                    return Err(bad_static("invalid @media orientation in static IR"));
                }
                let f = MediaFeature::Orientation(v.to_owned());
                HydratedMedia::Cond(MediaCondition::Feature(f.clone()), vec![f])
            }
            StaticMediaNode::PrefersColorScheme(s) => {
                let v = str_at(strings, s)?;
                if !v.eq_ignore_ascii_case("light") && !v.eq_ignore_ascii_case("dark") {
                    return Err(bad_static("invalid prefers-color-scheme in static IR"));
                }
                let f = MediaFeature::PrefersColorScheme(v.to_owned());
                HydratedMedia::Cond(MediaCondition::Feature(f.clone()), vec![f])
            }
            StaticMediaNode::PrefersReducedMotion(s) => {
                let v = str_at(strings, s)?;
                if !v.eq_ignore_ascii_case("no-preference") && !v.eq_ignore_ascii_case("reduce") {
                    return Err(bad_static("invalid prefers-reduced-motion in static IR"));
                }
                let f = MediaFeature::PrefersReducedMotion(v.to_owned());
                HydratedMedia::Cond(MediaCondition::Feature(f.clone()), vec![f])
            }
            StaticMediaNode::PrefersContrast(s) => {
                let v = str_at(strings, s)?;
                if !["no-preference", "more", "less", "custom"]
                    .iter()
                    .any(|k| v.eq_ignore_ascii_case(k))
                {
                    return Err(bad_static("invalid prefers-contrast in static IR"));
                }
                let f = MediaFeature::PrefersContrast(v.to_owned());
                HydratedMedia::Cond(MediaCondition::Feature(f.clone()), vec![f])
            }
            StaticMediaNode::ForcedColors(s) => {
                let v = str_at(strings, s)?;
                if !v.eq_ignore_ascii_case("none") && !v.eq_ignore_ascii_case("active") {
                    return Err(bad_static("invalid forced-colors in static IR"));
                }
                let f = MediaFeature::ForcedColors(v.to_owned());
                HydratedMedia::Cond(MediaCondition::Feature(f.clone()), vec![f])
            }
            StaticMediaNode::Pointer(s) | StaticMediaNode::AnyPointer(s) => {
                let v = str_at(strings, s)?;
                if !["none", "coarse", "fine"]
                    .iter()
                    .any(|k| v.eq_ignore_ascii_case(k))
                {
                    return Err(bad_static("invalid pointer media feature in static IR"));
                }
                let f = if matches!(node, StaticMediaNode::Pointer(_)) {
                    MediaFeature::Pointer(v.to_owned())
                } else {
                    MediaFeature::AnyPointer(v.to_owned())
                };
                HydratedMedia::Cond(MediaCondition::Feature(f.clone()), vec![f])
            }
            StaticMediaNode::Hover(s) | StaticMediaNode::AnyHover(s) => {
                let v = str_at(strings, s)?;
                if !v.eq_ignore_ascii_case("none") && !v.eq_ignore_ascii_case("hover") {
                    return Err(bad_static("invalid hover media feature in static IR"));
                }
                let f = if matches!(node, StaticMediaNode::Hover(_)) {
                    MediaFeature::Hover(v.to_owned())
                } else {
                    MediaFeature::AnyHover(v.to_owned())
                };
                HydratedMedia::Cond(MediaCondition::Feature(f.clone()), vec![f])
            }
            StaticMediaNode::Not(child) => {
                let ci = child as usize;
                if ci >= cur_idx {
                    return Err(bad_static("non-post-order media Not in static IR"));
                }
                let HydratedMedia::Cond(c, feats) = &out[ci] else {
                    return Err(bad_static("expected media condition in Not"));
                };
                size = size.saturating_add(sizes[ci]);
                max_depth = max_depth.max(depths[ci]);
                HydratedMedia::Cond(MediaCondition::Not(Box::new(c.clone())), feats.clone())
            }
            StaticMediaNode::And(s, len) | StaticMediaNode::Or(s, len) => {
                let ids = u32_slice(u32s, s, len)?;
                let mut children = Vec::with_capacity(ids.len());
                let mut feats = Vec::new();
                for &id in ids {
                    let ci = id as usize;
                    if ci >= cur_idx {
                        return Err(bad_static("non-post-order media combinator in static IR"));
                    }
                    let HydratedMedia::Cond(c, f) = &out[ci] else {
                        return Err(bad_static("expected media condition in And/Or"));
                    };
                    size = size.saturating_add(sizes[ci]);
                    max_depth = max_depth.max(depths[ci]);
                    children.push(c.clone());
                    feats.extend(f.iter().cloned());
                }
                let cond = if matches!(node, StaticMediaNode::And(..)) {
                    MediaCondition::And(children)
                } else {
                    MediaCondition::Or(children)
                };
                HydratedMedia::Cond(cond, feats)
            }
            StaticMediaNode::Query {
                negated,
                media_type,
                condition,
            } => {
                let (cond_opt, feats) = if condition == NONE_U32 {
                    (None, Vec::new())
                } else {
                    let ci = condition as usize;
                    if ci >= cur_idx {
                        return Err(bad_static("non-post-order media query cond in static IR"));
                    }
                    let HydratedMedia::Cond(c, f) = &out[ci] else {
                        return Err(bad_static("expected media condition in Query"));
                    };
                    size = size.saturating_add(sizes[ci]);
                    max_depth = max_depth.max(depths[ci]);
                    (Some(c.clone()), f.clone())
                };
                if media_type.is_none() && cond_opt.is_none() {
                    return Err(bad_static("empty media query in static IR"));
                }
                HydratedMedia::Query(MediaQuery {
                    negated,
                    media_type: media_type.map(StaticMediaType::to_css),
                    features: feats,
                    condition: cond_opt,
                })
            }
            StaticMediaNode::List(s, len) => {
                let ids = u32_slice(u32s, s, len)?;
                if ids.is_empty() {
                    return Err(bad_static("empty media query list in static IR"));
                }
                let mut queries = Vec::with_capacity(ids.len());
                for &id in ids {
                    let qi = id as usize;
                    if qi >= cur_idx {
                        return Err(bad_static("non-post-order media list edge in static IR"));
                    }
                    let HydratedMedia::Query(q) = &out[qi] else {
                        return Err(bad_static("expected media Query in List"));
                    };
                    size = size.saturating_add(sizes[qi]);
                    max_depth = max_depth.max(depths[qi]);
                    queries.push(q.clone());
                }
                HydratedMedia::List(MediaQueryList { queries })
            }
        };
        let depth = max_depth.saturating_add(1);
        if depth > MAX_HYDRATED_DEPTH {
            return Err(bad_static("static IR media depth exceeds limit"));
        }
        charge_tree_nodes(budget, size)?;
        out.push(built);
        sizes.push(size);
        depths.push(depth);
    }
    Ok(out)
}

pub(super) enum HydratedContainer {
    Cond(ContainerCondition, Vec<ContainerFeature>),
    Query(ContainerQuery),
}

pub(super) fn hydrate_container_nodes(
    strings: &[&str],
    u32s: &[u32],
    vals: &[CssValue],
    nodes: &[StaticContainerNode],
    budget: &mut usize,
) -> Result<Vec<HydratedContainer>, SheetParseError> {
    let get_val = |idx: u32| -> Result<CssValue, SheetParseError> {
        let v = vals
            .get(idx as usize)
            .cloned()
            .ok_or_else(|| bad_static("container val index out of bounds in static IR"))?;
        if !super::capability_calc::is_static_length_value(&v) {
            return Err(bad_static(
                "@container size condition requires a static length",
            ));
        }
        Ok(v)
    };
    let mut out: Vec<HydratedContainer> = Vec::with_capacity(nodes.len());
    let mut sizes: Vec<usize> = Vec::with_capacity(nodes.len());
    let mut depths: Vec<u16> = Vec::with_capacity(nodes.len());

    for (cur_idx, &node) in nodes.iter().enumerate() {
        let mut size = 1usize;
        let mut max_depth = 0u16;
        let built = match node {
            StaticContainerNode::InlineSize(op, vi) => {
                let f = ContainerFeature::InlineSize {
                    op: op.to_css(),
                    value: get_val(vi)?,
                };
                HydratedContainer::Cond(ContainerCondition::Feature(f.clone()), vec![f])
            }
            StaticContainerNode::BlockSize(op, vi) => {
                let f = ContainerFeature::BlockSize {
                    op: op.to_css(),
                    value: get_val(vi)?,
                };
                HydratedContainer::Cond(ContainerCondition::Feature(f.clone()), vec![f])
            }
            StaticContainerNode::Not(child) => {
                let ci = child as usize;
                if ci >= cur_idx {
                    return Err(bad_static("non-post-order container Not in static IR"));
                }
                let HydratedContainer::Cond(c, f) = &out[ci] else {
                    return Err(bad_static("expected container cond in Not"));
                };
                size = size.saturating_add(sizes[ci]);
                max_depth = max_depth.max(depths[ci]);
                HydratedContainer::Cond(ContainerCondition::Not(Box::new(c.clone())), f.clone())
            }
            StaticContainerNode::And(s, len) | StaticContainerNode::Or(s, len) => {
                let ids = u32_slice(u32s, s, len)?;
                let mut children = Vec::with_capacity(ids.len());
                let mut feats = Vec::new();
                for &id in ids {
                    let ci = id as usize;
                    if ci >= cur_idx {
                        return Err(bad_static("non-post-order container comb in static IR"));
                    }
                    let HydratedContainer::Cond(c, f) = &out[ci] else {
                        return Err(bad_static("expected container cond in And/Or"));
                    };
                    size = size.saturating_add(sizes[ci]);
                    max_depth = max_depth.max(depths[ci]);
                    children.push(c.clone());
                    feats.extend(f.iter().cloned());
                }
                let cond = if matches!(node, StaticContainerNode::And(..)) {
                    ContainerCondition::And(children)
                } else {
                    ContainerCondition::Or(children)
                };
                HydratedContainer::Cond(cond, feats)
            }
            StaticContainerNode::Query {
                name,
                negated,
                condition,
            } => {
                let ci = condition as usize;
                if ci >= cur_idx {
                    return Err(bad_static("non-post-order container query cond"));
                }
                let HydratedContainer::Cond(c, f) = &out[ci] else {
                    return Err(bad_static("expected container cond in Query"));
                };
                size = size.saturating_add(sizes[ci]);
                max_depth = max_depth.max(depths[ci]);
                let cname = opt_str_at(strings, name)?;
                if let Some(n) = cname
                    && [
                        "none",
                        "and",
                        "or",
                        "not",
                        "default",
                        "initial",
                        "inherit",
                        "unset",
                        "revert",
                        "revert-layer",
                    ]
                    .iter()
                    .any(|k| n.eq_ignore_ascii_case(k))
                {
                    return Err(bad_static("reserved @container query name in static IR"));
                }
                HydratedContainer::Query(ContainerQuery {
                    name: cname.map(str::to_owned),
                    negated,
                    features: f.clone(),
                    condition: Some(c.clone()),
                })
            }
        };
        let depth = max_depth.saturating_add(1);
        if depth > MAX_HYDRATED_DEPTH {
            return Err(bad_static("static IR container depth exceeds limit"));
        }
        charge_tree_nodes(budget, size)?;
        out.push(built);
        sizes.push(size);
        depths.push(depth);
    }
    Ok(out)
}

pub(super) fn hydrate_syntax_nodes(
    strings: &[&str],
    u32s: &[u32],
    nodes: &[StaticSyntaxNode],
    budget: &mut usize,
) -> Result<Vec<PropertySyntax>, SheetParseError> {
    let mut out: Vec<PropertySyntax> = Vec::with_capacity(nodes.len());
    let mut sizes: Vec<usize> = Vec::with_capacity(nodes.len());
    let mut depths: Vec<u16> = Vec::with_capacity(nodes.len());

    for (cur_idx, &node) in nodes.iter().enumerate() {
        let mut size = 1usize;
        let mut max_depth = 0u16;
        let built = match node {
            StaticSyntaxNode::Universal => PropertySyntax::Universal,
            StaticSyntaxNode::Length => PropertySyntax::Length,
            StaticSyntaxNode::Percentage => PropertySyntax::Percentage,
            StaticSyntaxNode::LengthPercentage => PropertySyntax::LengthPercentage,
            StaticSyntaxNode::Color => PropertySyntax::Color,
            StaticSyntaxNode::Number => PropertySyntax::Number,
            StaticSyntaxNode::Integer => PropertySyntax::Integer,
            StaticSyntaxNode::Angle => PropertySyntax::Angle,
            StaticSyntaxNode::Time => PropertySyntax::Time,
            StaticSyntaxNode::Resolution => PropertySyntax::Resolution,
            StaticSyntaxNode::CustomIdent => PropertySyntax::CustomIdent,
            StaticSyntaxNode::StringVal => PropertySyntax::StringVal,
            StaticSyntaxNode::Url => PropertySyntax::Url,
            StaticSyntaxNode::Image => PropertySyntax::Image,
            StaticSyntaxNode::TransformFunction => PropertySyntax::TransformFunction,
            StaticSyntaxNode::TransformList => PropertySyntax::TransformList,
            StaticSyntaxNode::Ident(s) => PropertySyntax::Ident(str_at(strings, s)?.to_owned()),
            StaticSyntaxNode::Union(s, len) => {
                let ids = u32_slice(u32s, s, len)?;
                let mut items = Vec::with_capacity(ids.len());
                for &id in ids {
                    let i = id as usize;
                    if i >= cur_idx {
                        return Err(bad_static("non-post-order syntax union in static IR"));
                    }
                    size = size.saturating_add(sizes[i]);
                    max_depth = max_depth.max(depths[i]);
                    items.push(out[i].clone());
                }
                PropertySyntax::Union(items)
            }
            StaticSyntaxNode::Multiplier(child, is_comma) => {
                let i = child as usize;
                if i >= cur_idx {
                    return Err(bad_static("non-post-order syntax multiplier in static IR"));
                }
                size = size.saturating_add(sizes[i]);
                max_depth = max_depth.max(depths[i]);
                PropertySyntax::Multiplier(
                    Box::new(out[i].clone()),
                    if is_comma { '#' } else { '+' },
                )
            }
        };
        let depth = max_depth.saturating_add(1);
        if depth > MAX_HYDRATED_DEPTH {
            return Err(bad_static("static IR syntax depth exceeds limit"));
        }
        charge_tree_nodes(budget, size)?;
        out.push(built);
        sizes.push(size);
        depths.push(depth);
    }
    Ok(out)
}
