//! 互递归 CSS 值 AST（[`CssValue`]、[`CalcExpr`]、[`CssColor`]）的迭代式标准 trait 实现。
//!
//! 三个类型均为公开可构造递归枚举且彼此交叉引用（如 `CssValue::Calc` -> `CalcExpr::Var` ->
//! `CssValue::Color` -> `CssColor::ColorMix` -> `CssValue`）；通过统一堆工作栈实现
//! `Drop`/`Clone`/`PartialEq`/`Debug`，避免深层手工构造树触发调用栈溢出。

use std::fmt;

use crate::value::{
    CalcExpr, CalcMathArg, ColorMixStop, ColorSpace, CssColor, CssValue, HueInterpolationMethod,
    ListSeparator,
};

enum DropItem {
    Val(CssValue),
    Calc(CalcExpr),
    Color(CssColor),
}

fn push_drop_value(stack: &mut Vec<DropItem>, val: &mut CssValue) {
    match val {
        CssValue::Color(c) => {
            let owned = std::mem::replace(c, CssColor::Hex([0, 0, 0, 0]));
            stack.push(DropItem::Color(owned));
        }
        CssValue::Var { fallback, .. } => {
            if let Some(fb) = fallback.take() {
                stack.push(DropItem::Val(*fb));
            }
        }
        CssValue::Calc(expr) => {
            let owned = std::mem::replace(expr, CalcExpr::Number(0.0));
            stack.push(DropItem::Calc(owned));
        }
        CssValue::Function { args, .. } => {
            for a in args.drain(..) {
                stack.push(DropItem::Val(a));
            }
        }
        CssValue::List { items, .. } => {
            for it in items.drain(..) {
                stack.push(DropItem::Val(it));
            }
        }
        CssValue::ParenBlock(inner) | CssValue::BracketBlock(inner) => {
            let owned = std::mem::replace(inner.as_mut(), CssValue::Empty);
            stack.push(DropItem::Val(owned));
        }
        _ => {}
    }
}

fn push_drop_calc(stack: &mut Vec<DropItem>, expr: &mut CalcExpr) {
    match expr {
        CalcExpr::Var { fallback, .. } => {
            if let Some(fb) = fallback.take() {
                stack.push(DropItem::Val(*fb));
            }
        }
        CalcExpr::Neg(inner) => {
            let owned = std::mem::replace(inner.as_mut(), CalcExpr::Number(0.0));
            stack.push(DropItem::Calc(owned));
        }
        CalcExpr::Add(a, b) | CalcExpr::Sub(a, b) | CalcExpr::Mul(a, b) | CalcExpr::Div(a, b) => {
            let oa = std::mem::replace(a.as_mut(), CalcExpr::Number(0.0));
            let ob = std::mem::replace(b.as_mut(), CalcExpr::Number(0.0));
            stack.push(DropItem::Calc(oa));
            stack.push(DropItem::Calc(ob));
        }
        CalcExpr::Min(xs) | CalcExpr::Max(xs) => {
            for x in xs.drain(..) {
                stack.push(DropItem::Calc(x));
            }
        }
        CalcExpr::Clamp(a, b, c) => {
            let oa = std::mem::replace(a.as_mut(), CalcExpr::Number(0.0));
            let ob = std::mem::replace(b.as_mut(), CalcExpr::Number(0.0));
            let oc = std::mem::replace(c.as_mut(), CalcExpr::Number(0.0));
            stack.push(DropItem::Calc(oa));
            stack.push(DropItem::Calc(ob));
            stack.push(DropItem::Calc(oc));
        }
        CalcExpr::MathFn { args, .. } => {
            for arg in args.drain(..) {
                if let CalcMathArg::Expr(e) = arg {
                    stack.push(DropItem::Calc(e));
                }
            }
        }
        _ => {}
    }
}

fn push_drop_color(stack: &mut Vec<DropItem>, color: &mut CssColor) {
    match color {
        CssColor::Rgb {
            r: a,
            g: b,
            b: c,
            alpha,
        }
        | CssColor::Hsl {
            h: a,
            s: b,
            l: c,
            alpha,
            ..
        }
        | CssColor::Oklch {
            l: a,
            c: b,
            h: c,
            alpha,
        } => {
            stack.push(DropItem::Val(std::mem::replace(
                a.as_mut(),
                CssValue::Empty,
            )));
            stack.push(DropItem::Val(std::mem::replace(
                b.as_mut(),
                CssValue::Empty,
            )));
            stack.push(DropItem::Val(std::mem::replace(
                c.as_mut(),
                CssValue::Empty,
            )));
            if let Some(al) = alpha.take() {
                stack.push(DropItem::Val(*al));
            }
        }
        CssColor::ColorMix { left, right, .. } => {
            stack.push(DropItem::Val(std::mem::replace(
                &mut left.color,
                CssValue::Empty,
            )));
            if let Some(p) = left.percentage.take() {
                stack.push(DropItem::Val(p));
            }
            stack.push(DropItem::Val(std::mem::replace(
                &mut right.color,
                CssValue::Empty,
            )));
            if let Some(p) = right.percentage.take() {
                stack.push(DropItem::Val(p));
            }
        }
        _ => {}
    }
}

fn drain_drop_stack(mut stack: Vec<DropItem>) {
    while let Some(mut item) = stack.pop() {
        match &mut item {
            DropItem::Val(v) => push_drop_value(&mut stack, v),
            DropItem::Calc(e) => push_drop_calc(&mut stack, e),
            DropItem::Color(c) => push_drop_color(&mut stack, c),
        }
    }
}

impl Drop for CssValue {
    fn drop(&mut self) {
        match self {
            Self::Color(
                CssColor::Hex(_)
                | CssColor::Named { .. }
                | CssColor::CurrentColor(_)
                | CssColor::System { .. }
                | CssColor::WebkitLink { .. },
            )
            | Self::Calc(
                CalcExpr::Number(_)
                | CalcExpr::Const(_)
                | CalcExpr::Percentage(_)
                | CalcExpr::Dimension { .. }
                | CalcExpr::SizeKeyword,
            )
            | Self::Var { fallback: None, .. }
            | Self::Empty
            | Self::Wide(_)
            | Self::Ident(_)
            | Self::String(_)
            | Self::Number(_)
            | Self::Percentage(_)
            | Self::Dimension { .. }
            | Self::Ratio { .. }
            | Self::Delim(_)
            | Self::Hash(_)
            | Self::RawTokens(_) => {}
            _ => {
                let mut stack = Vec::new();
                push_drop_value(&mut stack, self);
                drain_drop_stack(stack);
            }
        }
    }
}

impl Drop for CalcExpr {
    fn drop(&mut self) {
        match self {
            Self::Number(_)
            | Self::Const(_)
            | Self::Percentage(_)
            | Self::Dimension { .. }
            | Self::SizeKeyword
            | Self::Var { fallback: None, .. } => {}
            _ => {
                let mut stack = Vec::new();
                push_drop_calc(&mut stack, self);
                drain_drop_stack(stack);
            }
        }
    }
}

impl Drop for CssColor {
    fn drop(&mut self) {
        match self {
            Self::Hex(_)
            | Self::Named { .. }
            | Self::CurrentColor(_)
            | Self::System { .. }
            | Self::WebkitLink { .. } => {}
            _ => {
                let mut stack = Vec::new();
                push_drop_color(&mut stack, self);
                drain_drop_stack(stack);
            }
        }
    }
}

enum CloneFrame<'a> {
    Val(&'a CssValue),
    Calc(&'a CalcExpr),
    Color(&'a CssColor),
    BuildValColor,
    BuildValCalc,
    BuildValVar {
        name: String,
        fallback_raw: Option<String>,
    },
    BuildValFn {
        name: String,
        len: usize,
    },
    BuildValList {
        sep: ListSeparator,
        len: usize,
    },
    BuildValParen,
    BuildValBracket,
    BuildCalcVar {
        name: String,
        fallback_raw: Option<String>,
    },
    BuildCalcNeg,
    BuildCalcBin(u8),
    BuildCalcMin(usize),
    BuildCalcMax(usize),
    BuildCalcClamp,
    BuildCalcMathFn {
        name: String,
        slots: Vec<Option<String>>,
    },
    BuildColorTri {
        kind: u8,
        has_alpha: bool,
    },
    BuildColorMix {
        space: ColorSpace,
        hue_method: Option<HueInterpolationMethod>,
        left_pct: bool,
        right_pct: bool,
    },
}

fn run_clone(initial: CloneFrame<'_>) -> (Vec<CssValue>, Vec<CalcExpr>, Vec<CssColor>) {
    let mut frames = vec![initial];
    let mut vals: Vec<CssValue> = Vec::new();
    let mut calcs: Vec<CalcExpr> = Vec::new();
    let mut colors: Vec<CssColor> = Vec::new();
    while let Some(frame) = frames.pop() {
        match frame {
            CloneFrame::Val(v) => match v {
                CssValue::Empty => vals.push(CssValue::Empty),
                CssValue::Wide(w) => vals.push(CssValue::Wide(*w)),
                CssValue::Ident(s) => vals.push(CssValue::Ident(s.clone())),
                CssValue::String(s) => vals.push(CssValue::String(s.clone())),
                CssValue::Number(n) => vals.push(CssValue::Number(*n)),
                CssValue::Percentage(p) => vals.push(CssValue::Percentage(*p)),
                CssValue::Dimension { value, unit } => vals.push(CssValue::Dimension {
                    value: *value,
                    unit: unit.clone(),
                }),
                CssValue::Ratio {
                    numerator,
                    denominator,
                } => vals.push(CssValue::Ratio {
                    numerator: *numerator,
                    denominator: *denominator,
                }),
                CssValue::Delim(ch) => vals.push(CssValue::Delim(*ch)),
                CssValue::Hash(s) => vals.push(CssValue::Hash(s.clone())),
                CssValue::RawTokens(s) => vals.push(CssValue::RawTokens(s.clone())),
                CssValue::Color(c) => {
                    frames.push(CloneFrame::BuildValColor);
                    frames.push(CloneFrame::Color(c));
                }
                CssValue::Calc(e) => {
                    frames.push(CloneFrame::BuildValCalc);
                    frames.push(CloneFrame::Calc(e));
                }
                CssValue::Var {
                    name,
                    fallback,
                    fallback_raw,
                } => {
                    if let Some(fb) = fallback {
                        frames.push(CloneFrame::BuildValVar {
                            name: name.clone(),
                            fallback_raw: fallback_raw.clone(),
                        });
                        frames.push(CloneFrame::Val(fb));
                    } else {
                        vals.push(CssValue::Var {
                            name: name.clone(),
                            fallback: None,
                            fallback_raw: fallback_raw.clone(),
                        });
                    }
                }
                CssValue::Function { name, args } => {
                    frames.push(CloneFrame::BuildValFn {
                        name: name.clone(),
                        len: args.len(),
                    });
                    for a in args.iter().rev() {
                        frames.push(CloneFrame::Val(a));
                    }
                }
                CssValue::List { separator, items } => {
                    frames.push(CloneFrame::BuildValList {
                        sep: *separator,
                        len: items.len(),
                    });
                    for it in items.iter().rev() {
                        frames.push(CloneFrame::Val(it));
                    }
                }
                CssValue::ParenBlock(inner) => {
                    frames.push(CloneFrame::BuildValParen);
                    frames.push(CloneFrame::Val(inner));
                }
                CssValue::BracketBlock(inner) => {
                    frames.push(CloneFrame::BuildValBracket);
                    frames.push(CloneFrame::Val(inner));
                }
            },
            CloneFrame::Calc(e) => match e {
                CalcExpr::Number(n) => calcs.push(CalcExpr::Number(*n)),
                CalcExpr::Const(c) => calcs.push(CalcExpr::Const(*c)),
                CalcExpr::Percentage(p) => calcs.push(CalcExpr::Percentage(*p)),
                CalcExpr::Dimension { value, unit } => calcs.push(CalcExpr::Dimension {
                    value: *value,
                    unit: unit.clone(),
                }),
                CalcExpr::SizeKeyword => calcs.push(CalcExpr::SizeKeyword),
                CalcExpr::Var {
                    name,
                    fallback,
                    fallback_raw,
                } => {
                    if let Some(fb) = fallback {
                        frames.push(CloneFrame::BuildCalcVar {
                            name: name.clone(),
                            fallback_raw: fallback_raw.clone(),
                        });
                        frames.push(CloneFrame::Val(fb));
                    } else {
                        calcs.push(CalcExpr::Var {
                            name: name.clone(),
                            fallback: None,
                            fallback_raw: fallback_raw.clone(),
                        });
                    }
                }
                CalcExpr::Neg(inner) => {
                    frames.push(CloneFrame::BuildCalcNeg);
                    frames.push(CloneFrame::Calc(inner));
                }
                CalcExpr::Add(a, b) => {
                    frames.push(CloneFrame::BuildCalcBin(0));
                    frames.push(CloneFrame::Calc(b));
                    frames.push(CloneFrame::Calc(a));
                }
                CalcExpr::Sub(a, b) => {
                    frames.push(CloneFrame::BuildCalcBin(1));
                    frames.push(CloneFrame::Calc(b));
                    frames.push(CloneFrame::Calc(a));
                }
                CalcExpr::Mul(a, b) => {
                    frames.push(CloneFrame::BuildCalcBin(2));
                    frames.push(CloneFrame::Calc(b));
                    frames.push(CloneFrame::Calc(a));
                }
                CalcExpr::Div(a, b) => {
                    frames.push(CloneFrame::BuildCalcBin(3));
                    frames.push(CloneFrame::Calc(b));
                    frames.push(CloneFrame::Calc(a));
                }
                CalcExpr::Min(xs) => {
                    frames.push(CloneFrame::BuildCalcMin(xs.len()));
                    for x in xs.iter().rev() {
                        frames.push(CloneFrame::Calc(x));
                    }
                }
                CalcExpr::Max(xs) => {
                    frames.push(CloneFrame::BuildCalcMax(xs.len()));
                    for x in xs.iter().rev() {
                        frames.push(CloneFrame::Calc(x));
                    }
                }
                CalcExpr::Clamp(a, b, c) => {
                    frames.push(CloneFrame::BuildCalcClamp);
                    frames.push(CloneFrame::Calc(c));
                    frames.push(CloneFrame::Calc(b));
                    frames.push(CloneFrame::Calc(a));
                }
                CalcExpr::MathFn { name, args } => {
                    let slots: Vec<Option<String>> = args
                        .iter()
                        .map(|arg| match arg {
                            CalcMathArg::Keyword(k) => Some(k.clone()),
                            CalcMathArg::Expr(_) => None,
                        })
                        .collect();
                    frames.push(CloneFrame::BuildCalcMathFn {
                        name: name.clone(),
                        slots,
                    });
                    for arg in args.iter().rev() {
                        if let CalcMathArg::Expr(sub) = arg {
                            frames.push(CloneFrame::Calc(sub));
                        }
                    }
                }
            },
            CloneFrame::Color(c) => match c {
                CssColor::Hex(rgba) => colors.push(CssColor::Hex(*rgba)),
                CssColor::Named { name, rgba, raw } => colors.push(CssColor::Named {
                    name,
                    rgba: *rgba,
                    raw: raw.clone(),
                }),
                CssColor::CurrentColor(raw) => colors.push(CssColor::CurrentColor(raw.clone())),
                CssColor::System { color, raw } => colors.push(CssColor::System {
                    color: *color,
                    raw: raw.clone(),
                }),
                CssColor::WebkitLink { active, raw } => colors.push(CssColor::WebkitLink {
                    active: *active,
                    raw: raw.clone(),
                }),
                CssColor::Rgb { r, g, b, alpha } => {
                    frames.push(CloneFrame::BuildColorTri {
                        kind: 0,
                        has_alpha: alpha.is_some(),
                    });
                    if let Some(a) = alpha {
                        frames.push(CloneFrame::Val(a));
                    }
                    frames.push(CloneFrame::Val(b));
                    frames.push(CloneFrame::Val(g));
                    frames.push(CloneFrame::Val(r));
                }
                CssColor::Hsl {
                    h,
                    s,
                    l,
                    alpha,
                    legacy_comma,
                } => {
                    frames.push(CloneFrame::BuildColorTri {
                        kind: if *legacy_comma { 2 } else { 1 },
                        has_alpha: alpha.is_some(),
                    });
                    if let Some(a) = alpha {
                        frames.push(CloneFrame::Val(a));
                    }
                    frames.push(CloneFrame::Val(l));
                    frames.push(CloneFrame::Val(s));
                    frames.push(CloneFrame::Val(h));
                }
                CssColor::Oklch { l, c, h, alpha } => {
                    frames.push(CloneFrame::BuildColorTri {
                        kind: 3,
                        has_alpha: alpha.is_some(),
                    });
                    if let Some(a) = alpha {
                        frames.push(CloneFrame::Val(a));
                    }
                    frames.push(CloneFrame::Val(h));
                    frames.push(CloneFrame::Val(c));
                    frames.push(CloneFrame::Val(l));
                }
                CssColor::ColorMix {
                    space,
                    hue_method,
                    left,
                    right,
                } => {
                    frames.push(CloneFrame::BuildColorMix {
                        space: *space,
                        hue_method: *hue_method,
                        left_pct: left.percentage.is_some(),
                        right_pct: right.percentage.is_some(),
                    });
                    if let Some(p) = &right.percentage {
                        frames.push(CloneFrame::Val(p));
                    }
                    frames.push(CloneFrame::Val(&right.color));
                    if let Some(p) = &left.percentage {
                        frames.push(CloneFrame::Val(p));
                    }
                    frames.push(CloneFrame::Val(&left.color));
                }
            },
            CloneFrame::BuildValColor => {
                let c = colors.pop().unwrap_or(CssColor::Hex([0, 0, 0, 0]));
                vals.push(CssValue::Color(c));
            }
            CloneFrame::BuildValCalc => {
                let e = calcs.pop().unwrap_or(CalcExpr::Number(0.0));
                vals.push(CssValue::Calc(e));
            }
            CloneFrame::BuildValVar { name, fallback_raw } => {
                let fb = vals.pop().unwrap_or(CssValue::Empty);
                vals.push(CssValue::Var {
                    name,
                    fallback: Some(Box::new(fb)),
                    fallback_raw,
                });
            }
            CloneFrame::BuildValFn { name, len } => {
                let start = vals.len().saturating_sub(len);
                let args = vals.split_off(start);
                vals.push(CssValue::Function { name, args });
            }
            CloneFrame::BuildValList { sep, len } => {
                let start = vals.len().saturating_sub(len);
                let items = vals.split_off(start);
                vals.push(CssValue::List {
                    separator: sep,
                    items,
                });
            }
            CloneFrame::BuildValParen => {
                let inner = vals.pop().unwrap_or(CssValue::Empty);
                vals.push(CssValue::ParenBlock(Box::new(inner)));
            }
            CloneFrame::BuildValBracket => {
                let inner = vals.pop().unwrap_or(CssValue::Empty);
                vals.push(CssValue::BracketBlock(Box::new(inner)));
            }
            CloneFrame::BuildCalcVar { name, fallback_raw } => {
                let fb = vals.pop().unwrap_or(CssValue::Empty);
                calcs.push(CalcExpr::Var {
                    name,
                    fallback: Some(Box::new(fb)),
                    fallback_raw,
                });
            }
            CloneFrame::BuildCalcNeg => {
                let inner = calcs.pop().unwrap_or(CalcExpr::Number(0.0));
                calcs.push(CalcExpr::Neg(Box::new(inner)));
            }
            CloneFrame::BuildCalcBin(op) => {
                let b = calcs.pop().unwrap_or(CalcExpr::Number(0.0));
                let a = calcs.pop().unwrap_or(CalcExpr::Number(0.0));
                calcs.push(match op {
                    0 => CalcExpr::Add(Box::new(a), Box::new(b)),
                    1 => CalcExpr::Sub(Box::new(a), Box::new(b)),
                    2 => CalcExpr::Mul(Box::new(a), Box::new(b)),
                    _ => CalcExpr::Div(Box::new(a), Box::new(b)),
                });
            }
            CloneFrame::BuildCalcMin(len) => {
                let start = calcs.len().saturating_sub(len);
                let items = calcs.split_off(start);
                calcs.push(CalcExpr::Min(items));
            }
            CloneFrame::BuildCalcMax(len) => {
                let start = calcs.len().saturating_sub(len);
                let items = calcs.split_off(start);
                calcs.push(CalcExpr::Max(items));
            }
            CloneFrame::BuildCalcClamp => {
                let c = calcs.pop().unwrap_or(CalcExpr::Number(0.0));
                let b = calcs.pop().unwrap_or(CalcExpr::Number(0.0));
                let a = calcs.pop().unwrap_or(CalcExpr::Number(0.0));
                calcs.push(CalcExpr::Clamp(Box::new(a), Box::new(b), Box::new(c)));
            }
            CloneFrame::BuildCalcMathFn { name, slots } => {
                let expr_count = slots.iter().filter(|s| s.is_none()).count();
                let start = calcs.len().saturating_sub(expr_count);
                let mut expr_iter = calcs.split_off(start).into_iter();
                let args = slots
                    .into_iter()
                    .map(|slot| match slot {
                        Some(k) => CalcMathArg::Keyword(k),
                        None => {
                            CalcMathArg::Expr(expr_iter.next().unwrap_or(CalcExpr::Number(0.0)))
                        }
                    })
                    .collect();
                calcs.push(CalcExpr::MathFn { name, args });
            }
            CloneFrame::BuildColorTri { kind, has_alpha } => {
                let alpha = has_alpha.then(|| Box::new(vals.pop().unwrap_or(CssValue::Empty)));
                let c = vals.pop().unwrap_or(CssValue::Empty);
                let b = vals.pop().unwrap_or(CssValue::Empty);
                let a = vals.pop().unwrap_or(CssValue::Empty);
                colors.push(match kind {
                    0 => CssColor::Rgb {
                        r: Box::new(a),
                        g: Box::new(b),
                        b: Box::new(c),
                        alpha,
                    },
                    1 | 2 => CssColor::Hsl {
                        h: Box::new(a),
                        s: Box::new(b),
                        l: Box::new(c),
                        alpha,
                        legacy_comma: kind == 2,
                    },
                    _ => CssColor::Oklch {
                        l: Box::new(a),
                        c: Box::new(b),
                        h: Box::new(c),
                        alpha,
                    },
                });
            }
            CloneFrame::BuildColorMix {
                space,
                hue_method,
                left_pct,
                right_pct,
            } => {
                let rp = right_pct.then(|| vals.pop().unwrap_or(CssValue::Empty));
                let rc = vals.pop().unwrap_or(CssValue::Empty);
                let lp = left_pct.then(|| vals.pop().unwrap_or(CssValue::Empty));
                let lc = vals.pop().unwrap_or(CssValue::Empty);
                colors.push(CssColor::ColorMix {
                    space,
                    hue_method,
                    left: Box::new(ColorMixStop {
                        color: lc,
                        percentage: lp,
                    }),
                    right: Box::new(ColorMixStop {
                        color: rc,
                        percentage: rp,
                    }),
                });
            }
        }
    }
    (vals, calcs, colors)
}

impl Clone for CssValue {
    fn clone(&self) -> Self {
        match self {
            Self::Empty => Self::Empty,
            Self::Wide(w) => Self::Wide(*w),
            Self::Ident(s) => Self::Ident(s.clone()),
            Self::String(s) => Self::String(s.clone()),
            Self::Number(n) => Self::Number(*n),
            Self::Percentage(p) => Self::Percentage(*p),
            Self::Dimension { value, unit } => Self::Dimension {
                value: *value,
                unit: unit.clone(),
            },
            Self::Ratio {
                numerator,
                denominator,
            } => Self::Ratio {
                numerator: *numerator,
                denominator: *denominator,
            },
            Self::Delim(ch) => Self::Delim(*ch),
            Self::Hash(s) => Self::Hash(s.clone()),
            Self::RawTokens(s) => Self::RawTokens(s.clone()),
            Self::Color(
                c @ (CssColor::Hex(_)
                | CssColor::Named { .. }
                | CssColor::CurrentColor(_)
                | CssColor::System { .. }
                | CssColor::WebkitLink { .. }),
            ) => Self::Color(c.clone()),
            Self::Calc(
                e @ (CalcExpr::Number(_)
                | CalcExpr::Const(_)
                | CalcExpr::Percentage(_)
                | CalcExpr::Dimension { .. }
                | CalcExpr::SizeKeyword
                | CalcExpr::Var { fallback: None, .. }),
            ) => Self::Calc(e.clone()),
            Self::Var {
                name,
                fallback: None,
                fallback_raw,
            } => Self::Var {
                name: name.clone(),
                fallback: None,
                fallback_raw: fallback_raw.clone(),
            },
            _ => run_clone(CloneFrame::Val(self))
                .0
                .pop()
                .unwrap_or(CssValue::Empty),
        }
    }
}

impl Clone for CalcExpr {
    fn clone(&self) -> Self {
        match self {
            Self::Number(n) => Self::Number(*n),
            Self::Const(c) => Self::Const(*c),
            Self::Percentage(p) => Self::Percentage(*p),
            Self::Dimension { value, unit } => Self::Dimension {
                value: *value,
                unit: unit.clone(),
            },
            Self::SizeKeyword => Self::SizeKeyword,
            Self::Var {
                name,
                fallback: None,
                fallback_raw,
            } => Self::Var {
                name: name.clone(),
                fallback: None,
                fallback_raw: fallback_raw.clone(),
            },
            _ => run_clone(CloneFrame::Calc(self))
                .1
                .pop()
                .unwrap_or(CalcExpr::Number(0.0)),
        }
    }
}

impl Clone for CssColor {
    fn clone(&self) -> Self {
        match self {
            Self::Hex(rgba) => Self::Hex(*rgba),
            Self::Named { name, rgba, raw } => Self::Named {
                name,
                rgba: *rgba,
                raw: raw.clone(),
            },
            Self::CurrentColor(raw) => Self::CurrentColor(raw.clone()),
            Self::System { color, raw } => Self::System {
                color: *color,
                raw: raw.clone(),
            },
            Self::WebkitLink { active, raw } => Self::WebkitLink {
                active: *active,
                raw: raw.clone(),
            },
            _ => run_clone(CloneFrame::Color(self))
                .2
                .pop()
                .unwrap_or(CssColor::Hex([0, 0, 0, 0])),
        }
    }
}

enum EqPair<'a> {
    Val(&'a CssValue, &'a CssValue),
    Calc(&'a CalcExpr, &'a CalcExpr),
    Color(&'a CssColor, &'a CssColor),
}

fn run_eq(initial: EqPair<'_>) -> bool {
    let mut stack = vec![initial];
    while let Some(pair) = stack.pop() {
        match pair {
            EqPair::Val(a, b) => match (a, b) {
                (CssValue::Empty, CssValue::Empty) => {}
                (CssValue::Wide(wa), CssValue::Wide(wb)) => {
                    if wa != wb {
                        return false;
                    }
                }
                (CssValue::Ident(sa), CssValue::Ident(sb))
                | (CssValue::String(sa), CssValue::String(sb))
                | (CssValue::Hash(sa), CssValue::Hash(sb))
                | (CssValue::RawTokens(sa), CssValue::RawTokens(sb)) => {
                    if sa != sb {
                        return false;
                    }
                }
                (CssValue::Number(na), CssValue::Number(nb))
                | (CssValue::Percentage(na), CssValue::Percentage(nb)) => {
                    if na != nb {
                        return false;
                    }
                }
                (
                    CssValue::Dimension {
                        value: va,
                        unit: ua,
                    },
                    CssValue::Dimension {
                        value: vb,
                        unit: ub,
                    },
                ) => {
                    if va != vb || ua != ub {
                        return false;
                    }
                }
                (
                    CssValue::Ratio {
                        numerator: na,
                        denominator: da,
                    },
                    CssValue::Ratio {
                        numerator: nb,
                        denominator: db,
                    },
                ) => {
                    if na != nb || da != db {
                        return false;
                    }
                }
                (CssValue::Delim(ca), CssValue::Delim(cb)) => {
                    if ca != cb {
                        return false;
                    }
                }
                (CssValue::Color(ca), CssValue::Color(cb)) => stack.push(EqPair::Color(ca, cb)),
                (CssValue::Calc(ea), CssValue::Calc(eb)) => stack.push(EqPair::Calc(ea, eb)),
                (
                    CssValue::Var {
                        name: na,
                        fallback: fa,
                        fallback_raw: ra,
                    },
                    CssValue::Var {
                        name: nb,
                        fallback: fb,
                        fallback_raw: rb,
                    },
                ) => {
                    if na != nb || ra != rb {
                        return false;
                    }
                    match (fa, fb) {
                        (Some(va), Some(vb)) => stack.push(EqPair::Val(va, vb)),
                        (None, None) => {}
                        _ => return false,
                    }
                }
                (
                    CssValue::Function { name: na, args: aa },
                    CssValue::Function { name: nb, args: ab },
                ) => {
                    if na != nb || aa.len() != ab.len() {
                        return false;
                    }
                    for (xa, xb) in aa.iter().zip(ab.iter()).rev() {
                        stack.push(EqPair::Val(xa, xb));
                    }
                }
                (
                    CssValue::List {
                        separator: sa,
                        items: ia,
                    },
                    CssValue::List {
                        separator: sb,
                        items: ib,
                    },
                ) => {
                    if sa != sb || ia.len() != ib.len() {
                        return false;
                    }
                    for (xa, xb) in ia.iter().zip(ib.iter()).rev() {
                        stack.push(EqPair::Val(xa, xb));
                    }
                }
                (CssValue::ParenBlock(ia), CssValue::ParenBlock(ib))
                | (CssValue::BracketBlock(ia), CssValue::BracketBlock(ib)) => {
                    stack.push(EqPair::Val(ia, ib));
                }
                _ => return false,
            },
            EqPair::Calc(a, b) => match (a, b) {
                (CalcExpr::Number(na), CalcExpr::Number(nb))
                | (CalcExpr::Percentage(na), CalcExpr::Percentage(nb)) => {
                    if na != nb {
                        return false;
                    }
                }
                (CalcExpr::Const(ca), CalcExpr::Const(cb)) => {
                    if ca != cb {
                        return false;
                    }
                }
                (CalcExpr::SizeKeyword, CalcExpr::SizeKeyword) => {}
                (
                    CalcExpr::Dimension {
                        value: va,
                        unit: ua,
                    },
                    CalcExpr::Dimension {
                        value: vb,
                        unit: ub,
                    },
                ) => {
                    if va != vb || ua != ub {
                        return false;
                    }
                }
                (
                    CalcExpr::Var {
                        name: na,
                        fallback: fa,
                        fallback_raw: ra,
                    },
                    CalcExpr::Var {
                        name: nb,
                        fallback: fb,
                        fallback_raw: rb,
                    },
                ) => {
                    if na != nb || ra != rb {
                        return false;
                    }
                    match (fa, fb) {
                        (Some(va), Some(vb)) => stack.push(EqPair::Val(va, vb)),
                        (None, None) => {}
                        _ => return false,
                    }
                }
                (CalcExpr::Neg(ia), CalcExpr::Neg(ib)) => stack.push(EqPair::Calc(ia, ib)),
                (CalcExpr::Add(la, ra), CalcExpr::Add(lb, rb))
                | (CalcExpr::Sub(la, ra), CalcExpr::Sub(lb, rb))
                | (CalcExpr::Mul(la, ra), CalcExpr::Mul(lb, rb))
                | (CalcExpr::Div(la, ra), CalcExpr::Div(lb, rb)) => {
                    stack.push(EqPair::Calc(ra, rb));
                    stack.push(EqPair::Calc(la, lb));
                }
                (CalcExpr::Min(va), CalcExpr::Min(vb)) | (CalcExpr::Max(va), CalcExpr::Max(vb)) => {
                    if va.len() != vb.len() {
                        return false;
                    }
                    for (xa, xb) in va.iter().zip(vb.iter()).rev() {
                        stack.push(EqPair::Calc(xa, xb));
                    }
                }
                (CalcExpr::Clamp(a1, a2, a3), CalcExpr::Clamp(b1, b2, b3)) => {
                    stack.push(EqPair::Calc(a3, b3));
                    stack.push(EqPair::Calc(a2, b2));
                    stack.push(EqPair::Calc(a1, b1));
                }
                (
                    CalcExpr::MathFn { name: na, args: aa },
                    CalcExpr::MathFn { name: nb, args: ab },
                ) => {
                    if na != nb || aa.len() != ab.len() {
                        return false;
                    }
                    for (xa, xb) in aa.iter().zip(ab.iter()).rev() {
                        match (xa, xb) {
                            (CalcMathArg::Keyword(ka), CalcMathArg::Keyword(kb)) => {
                                if ka != kb {
                                    return false;
                                }
                            }
                            (CalcMathArg::Expr(ea), CalcMathArg::Expr(eb)) => {
                                stack.push(EqPair::Calc(ea, eb));
                            }
                            _ => return false,
                        }
                    }
                }
                _ => return false,
            },
            EqPair::Color(a, b) => match (a, b) {
                (CssColor::Hex(ha), CssColor::Hex(hb)) => {
                    if ha != hb {
                        return false;
                    }
                }
                (
                    CssColor::Named {
                        name: na,
                        rgba: ra,
                        raw: wa,
                    },
                    CssColor::Named {
                        name: nb,
                        rgba: rb,
                        raw: wb,
                    },
                ) => {
                    if na != nb || ra != rb || wa != wb {
                        return false;
                    }
                }
                (CssColor::CurrentColor(wa), CssColor::CurrentColor(wb)) => {
                    if wa != wb {
                        return false;
                    }
                }
                (
                    CssColor::System { color: ca, raw: wa },
                    CssColor::System { color: cb, raw: wb },
                ) => {
                    if ca != cb || wa != wb {
                        return false;
                    }
                }
                (
                    CssColor::WebkitLink {
                        active: aa,
                        raw: wa,
                    },
                    CssColor::WebkitLink {
                        active: ab,
                        raw: wb,
                    },
                ) => {
                    if aa != ab || wa != wb {
                        return false;
                    }
                }
                (
                    CssColor::Hsl {
                        h: a1,
                        s: a2,
                        l: a3,
                        alpha: aa,
                        legacy_comma: la,
                    },
                    CssColor::Hsl {
                        h: b1,
                        s: b2,
                        l: b3,
                        alpha: ab,
                        legacy_comma: lb,
                    },
                ) => {
                    if la != lb {
                        return false;
                    }
                    match (aa, ab) {
                        (Some(xa), Some(xb)) => stack.push(EqPair::Val(xa, xb)),
                        (None, None) => {}
                        _ => return false,
                    }
                    stack.push(EqPair::Val(a3, b3));
                    stack.push(EqPair::Val(a2, b2));
                    stack.push(EqPair::Val(a1, b1));
                }
                (
                    CssColor::Rgb {
                        r: a1,
                        g: a2,
                        b: a3,
                        alpha: aa,
                    },
                    CssColor::Rgb {
                        r: b1,
                        g: b2,
                        b: b3,
                        alpha: ab,
                    },
                )
                | (
                    CssColor::Oklch {
                        l: a1,
                        c: a2,
                        h: a3,
                        alpha: aa,
                    },
                    CssColor::Oklch {
                        l: b1,
                        c: b2,
                        h: b3,
                        alpha: ab,
                    },
                ) => {
                    match (aa, ab) {
                        (Some(xa), Some(xb)) => stack.push(EqPair::Val(xa, xb)),
                        (None, None) => {}
                        _ => return false,
                    }
                    stack.push(EqPair::Val(a3, b3));
                    stack.push(EqPair::Val(a2, b2));
                    stack.push(EqPair::Val(a1, b1));
                }
                (
                    CssColor::ColorMix {
                        space: sa,
                        hue_method: ha,
                        left: la,
                        right: ra,
                    },
                    CssColor::ColorMix {
                        space: sb,
                        hue_method: hb,
                        left: lb,
                        right: rb,
                    },
                ) => {
                    if sa != sb || ha != hb {
                        return false;
                    }
                    match (&ra.percentage, &rb.percentage) {
                        (Some(pa), Some(pb)) => stack.push(EqPair::Val(pa, pb)),
                        (None, None) => {}
                        _ => return false,
                    }
                    stack.push(EqPair::Val(&ra.color, &rb.color));
                    match (&la.percentage, &lb.percentage) {
                        (Some(pa), Some(pb)) => stack.push(EqPair::Val(pa, pb)),
                        (None, None) => {}
                        _ => return false,
                    }
                    stack.push(EqPair::Val(&la.color, &lb.color));
                }
                _ => return false,
            },
        }
    }
    true
}

impl PartialEq for CssValue {
    fn eq(&self, other: &Self) -> bool {
        run_eq(EqPair::Val(self, other))
    }
}

impl PartialEq for CalcExpr {
    fn eq(&self, other: &Self) -> bool {
        run_eq(EqPair::Calc(self, other))
    }
}

impl PartialEq for CssColor {
    fn eq(&self, other: &Self) -> bool {
        run_eq(EqPair::Color(self, other))
    }
}

enum DbgOp<'a> {
    Val(&'a CssValue),
    Calc(&'a CalcExpr),
    Color(&'a CssColor),
    Text(&'static str),
    Owned(String),
}

fn push_dbg_stop<'a>(stack: &mut Vec<DbgOp<'a>>, stop: &'a ColorMixStop) {
    stack.push(DbgOp::Text(" }"));
    if let Some(p) = &stop.percentage {
        stack.push(DbgOp::Text(")"));
        stack.push(DbgOp::Val(p));
        stack.push(DbgOp::Text(", percentage: Some("));
    } else {
        stack.push(DbgOp::Text(", percentage: None"));
    }
    stack.push(DbgOp::Val(&stop.color));
    stack.push(DbgOp::Text("ColorMixStop { color: "));
}

fn run_dbg(initial: DbgOp<'_>, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    let mut stack = vec![initial];
    while let Some(op) = stack.pop() {
        match op {
            DbgOp::Text(s) => f.write_str(s)?,
            DbgOp::Owned(s) => f.write_str(&s)?,
            DbgOp::Val(v) => match v {
                CssValue::Empty => f.write_str("Empty")?,
                CssValue::Wide(w) => write!(f, "Wide({w:?})")?,
                CssValue::Ident(s) => write!(f, "Ident({s:?})")?,
                CssValue::String(s) => write!(f, "String({s:?})")?,
                CssValue::Number(n) => write!(f, "Number({n:?})")?,
                CssValue::Percentage(p) => write!(f, "Percentage({p:?})")?,
                CssValue::Dimension { value, unit } => {
                    write!(f, "Dimension {{ value: {value:?}, unit: {unit:?} }}")?
                }
                CssValue::Ratio {
                    numerator,
                    denominator,
                } => write!(
                    f,
                    "Ratio {{ numerator: {numerator:?}, denominator: {denominator:?} }}"
                )?,
                CssValue::Delim(ch) => write!(f, "Delim({ch:?})")?,
                CssValue::Hash(s) => write!(f, "Hash({s:?})")?,
                CssValue::RawTokens(s) => write!(f, "RawTokens({s:?})")?,
                CssValue::Color(c) => {
                    f.write_str("Color(")?;
                    stack.push(DbgOp::Text(")"));
                    stack.push(DbgOp::Color(c));
                }
                CssValue::Calc(e) => {
                    f.write_str("Calc(")?;
                    stack.push(DbgOp::Text(")"));
                    stack.push(DbgOp::Calc(e));
                }
                CssValue::Var {
                    name,
                    fallback,
                    fallback_raw,
                } => {
                    write!(f, "Var {{ name: {name:?}, fallback: ")?;
                    stack.push(DbgOp::Owned(format!(", fallback_raw: {fallback_raw:?} }}")));
                    if let Some(fb) = fallback {
                        stack.push(DbgOp::Text(")"));
                        stack.push(DbgOp::Val(fb));
                        stack.push(DbgOp::Text("Some("));
                    } else {
                        stack.push(DbgOp::Text("None"));
                    }
                }
                CssValue::Function { name, args } => {
                    write!(f, "Function {{ name: {name:?}, args: [")?;
                    stack.push(DbgOp::Text("] }"));
                    for (idx, a) in args.iter().enumerate().rev() {
                        stack.push(DbgOp::Val(a));
                        if idx > 0 {
                            stack.push(DbgOp::Text(", "));
                        }
                    }
                }
                CssValue::List { separator, items } => {
                    write!(f, "List {{ separator: {separator:?}, items: [")?;
                    stack.push(DbgOp::Text("] }"));
                    for (idx, it) in items.iter().enumerate().rev() {
                        stack.push(DbgOp::Val(it));
                        if idx > 0 {
                            stack.push(DbgOp::Text(", "));
                        }
                    }
                }
                CssValue::ParenBlock(inner) => {
                    f.write_str("ParenBlock(")?;
                    stack.push(DbgOp::Text(")"));
                    stack.push(DbgOp::Val(inner));
                }
                CssValue::BracketBlock(inner) => {
                    f.write_str("BracketBlock(")?;
                    stack.push(DbgOp::Text(")"));
                    stack.push(DbgOp::Val(inner));
                }
            },
            DbgOp::Calc(e) => match e {
                CalcExpr::Number(n) => write!(f, "Number({n:?})")?,
                CalcExpr::Const(c) => write!(f, "Const({c:?})")?,
                CalcExpr::Percentage(p) => write!(f, "Percentage({p:?})")?,
                CalcExpr::Dimension { value, unit } => {
                    write!(f, "Dimension {{ value: {value:?}, unit: {unit:?} }}")?
                }
                CalcExpr::SizeKeyword => write!(f, "SizeKeyword")?,
                CalcExpr::Var {
                    name,
                    fallback,
                    fallback_raw,
                } => {
                    write!(f, "Var {{ name: {name:?}, fallback: ")?;
                    stack.push(DbgOp::Owned(format!(", fallback_raw: {fallback_raw:?} }}")));
                    if let Some(fb) = fallback {
                        stack.push(DbgOp::Text(")"));
                        stack.push(DbgOp::Val(fb));
                        stack.push(DbgOp::Text("Some("));
                    } else {
                        stack.push(DbgOp::Text("None"));
                    }
                }
                CalcExpr::Neg(inner) => {
                    f.write_str("Neg(")?;
                    stack.push(DbgOp::Text(")"));
                    stack.push(DbgOp::Calc(inner));
                }
                CalcExpr::Add(a, b) => {
                    f.write_str("Add(")?;
                    stack.push(DbgOp::Text(")"));
                    stack.push(DbgOp::Calc(b));
                    stack.push(DbgOp::Text(", "));
                    stack.push(DbgOp::Calc(a));
                }
                CalcExpr::Sub(a, b) => {
                    f.write_str("Sub(")?;
                    stack.push(DbgOp::Text(")"));
                    stack.push(DbgOp::Calc(b));
                    stack.push(DbgOp::Text(", "));
                    stack.push(DbgOp::Calc(a));
                }
                CalcExpr::Mul(a, b) => {
                    f.write_str("Mul(")?;
                    stack.push(DbgOp::Text(")"));
                    stack.push(DbgOp::Calc(b));
                    stack.push(DbgOp::Text(", "));
                    stack.push(DbgOp::Calc(a));
                }
                CalcExpr::Div(a, b) => {
                    f.write_str("Div(")?;
                    stack.push(DbgOp::Text(")"));
                    stack.push(DbgOp::Calc(b));
                    stack.push(DbgOp::Text(", "));
                    stack.push(DbgOp::Calc(a));
                }
                CalcExpr::Min(xs) => {
                    f.write_str("Min([")?;
                    stack.push(DbgOp::Text("])"));
                    for (idx, x) in xs.iter().enumerate().rev() {
                        stack.push(DbgOp::Calc(x));
                        if idx > 0 {
                            stack.push(DbgOp::Text(", "));
                        }
                    }
                }
                CalcExpr::Max(xs) => {
                    f.write_str("Max([")?;
                    stack.push(DbgOp::Text("])"));
                    for (idx, x) in xs.iter().enumerate().rev() {
                        stack.push(DbgOp::Calc(x));
                        if idx > 0 {
                            stack.push(DbgOp::Text(", "));
                        }
                    }
                }
                CalcExpr::Clamp(a, b, c) => {
                    f.write_str("Clamp(")?;
                    stack.push(DbgOp::Text(")"));
                    stack.push(DbgOp::Calc(c));
                    stack.push(DbgOp::Text(", "));
                    stack.push(DbgOp::Calc(b));
                    stack.push(DbgOp::Text(", "));
                    stack.push(DbgOp::Calc(a));
                }
                CalcExpr::MathFn { name, args } => {
                    write!(f, "MathFn {{ name: {name:?}, args: [")?;
                    stack.push(DbgOp::Text("] }"));
                    for (idx, arg) in args.iter().enumerate().rev() {
                        match arg {
                            CalcMathArg::Keyword(k) => {
                                stack.push(DbgOp::Owned(format!("Keyword({k:?})")));
                            }
                            CalcMathArg::Expr(sub) => {
                                stack.push(DbgOp::Text(")"));
                                stack.push(DbgOp::Calc(sub));
                                stack.push(DbgOp::Text("Expr("));
                            }
                        }
                        if idx > 0 {
                            stack.push(DbgOp::Text(", "));
                        }
                    }
                }
            },
            DbgOp::Color(c) => match c {
                CssColor::Hex(rgba) => write!(f, "Hex({rgba:?})")?,
                CssColor::Named { name, rgba, raw } => write!(
                    f,
                    "Named {{ name: {name:?}, rgba: {rgba:?}, raw: {raw:?} }}"
                )?,
                CssColor::CurrentColor(raw) => write!(f, "CurrentColor({raw:?})")?,
                CssColor::System { color, raw } => {
                    write!(f, "System {{ color: {color:?}, raw: {raw:?} }}")?
                }
                CssColor::WebkitLink { active, raw } => {
                    write!(f, "WebkitLink {{ active: {active:?}, raw: {raw:?} }}")?
                }
                CssColor::Rgb { r, g, b, alpha } => {
                    f.write_str("Rgb { r: ")?;
                    stack.push(DbgOp::Text(" }"));
                    if let Some(a) = alpha {
                        stack.push(DbgOp::Text(")"));
                        stack.push(DbgOp::Val(a));
                        stack.push(DbgOp::Text(", alpha: Some("));
                    } else {
                        stack.push(DbgOp::Text(", alpha: None"));
                    }
                    stack.push(DbgOp::Val(b));
                    stack.push(DbgOp::Text(", b: "));
                    stack.push(DbgOp::Val(g));
                    stack.push(DbgOp::Text(", g: "));
                    stack.push(DbgOp::Val(r));
                }
                CssColor::Hsl {
                    h,
                    s,
                    l,
                    alpha,
                    legacy_comma,
                } => {
                    f.write_str("Hsl { h: ")?;
                    stack.push(DbgOp::Text(if *legacy_comma {
                        ", legacy_comma: true }"
                    } else {
                        ", legacy_comma: false }"
                    }));
                    if let Some(a) = alpha {
                        stack.push(DbgOp::Text(")"));
                        stack.push(DbgOp::Val(a));
                        stack.push(DbgOp::Text(", alpha: Some("));
                    } else {
                        stack.push(DbgOp::Text(", alpha: None"));
                    }
                    stack.push(DbgOp::Val(l));
                    stack.push(DbgOp::Text(", l: "));
                    stack.push(DbgOp::Val(s));
                    stack.push(DbgOp::Text(", s: "));
                    stack.push(DbgOp::Val(h));
                }
                CssColor::Oklch { l, c, h, alpha } => {
                    f.write_str("Oklch { l: ")?;
                    stack.push(DbgOp::Text(" }"));
                    if let Some(a) = alpha {
                        stack.push(DbgOp::Text(")"));
                        stack.push(DbgOp::Val(a));
                        stack.push(DbgOp::Text(", alpha: Some("));
                    } else {
                        stack.push(DbgOp::Text(", alpha: None"));
                    }
                    stack.push(DbgOp::Val(h));
                    stack.push(DbgOp::Text(", h: "));
                    stack.push(DbgOp::Val(c));
                    stack.push(DbgOp::Text(", c: "));
                    stack.push(DbgOp::Val(l));
                }
                CssColor::ColorMix {
                    space,
                    hue_method,
                    left,
                    right,
                } => {
                    write!(
                        f,
                        "ColorMix {{ space: {space:?}, hue_method: {hue_method:?}, left: "
                    )?;
                    stack.push(DbgOp::Text(" }"));
                    push_dbg_stop(&mut stack, right);
                    stack.push(DbgOp::Text(", right: "));
                    push_dbg_stop(&mut stack, left);
                }
            },
        }
    }
    Ok(())
}

impl fmt::Debug for CssValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        run_dbg(DbgOp::Val(self), f)
    }
}

impl fmt::Debug for CalcExpr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        run_dbg(DbgOp::Calc(self), f)
    }
}

impl fmt::Debug for CssColor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        run_dbg(DbgOp::Color(self), f)
    }
}
