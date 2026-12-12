//! `EvalQty` 六维量纲指数向量代数与四则运算（支持中间复合量纲、逆量纲与线性/延迟 `% + px` 化简）。

use super::calc_eval::EvalQty;
use super::types::{DeferredMathNode, FixedPercent, FixedPx, MathF64};

const EXP_ZERO: [i16; 6] = [0, 0, 0, 0, 0, 0];
const EXP_PX: [i16; 6] = [1, 0, 0, 0, 0, 0];
const EXP_DEG: [i16; 6] = [0, 1, 0, 0, 0, 0];
const EXP_MS: [i16; 6] = [0, 0, 1, 0, 0, 0];
const EXP_HZ: [i16; 6] = [0, 0, 0, 1, 0, 0];
const EXP_DPPX: [i16; 6] = [0, 0, 0, 0, 1, 0];
const EXP_PCT: [i16; 6] = [0, 0, 0, 0, 0, 1];

fn add_exps(a: [i16; 6], b: [i16; 6]) -> Option<[i16; 6]> {
    let mut out = [0i16; 6];
    for ((slot, &ea), &eb) in out.iter_mut().zip(a.iter()).zip(b.iter()) {
        *slot = ea.checked_add(eb)?;
    }
    Some(out)
}

fn sub_exps(a: [i16; 6], b: [i16; 6]) -> Option<[i16; 6]> {
    let mut out = [0i16; 6];
    for ((slot, &ea), &eb) in out.iter_mut().zip(a.iter()).zip(b.iter()) {
        *slot = ea.checked_sub(eb)?;
    }
    Some(out)
}

fn pct_promoted_matches_px(pct_exps: [i16; 6], px_exps: [i16; 6]) -> bool {
    pct_exps[5] == 1
        && px_exps[5] == 0
        && pct_exps[0].checked_add(1) == Some(px_exps[0])
        && pct_exps[1..5] == px_exps[1..5]
}

impl EvalQty {
    fn as_scalar_compound(&self) -> Option<(f64, [i16; 6])> {
        match *self {
            Self::Number(v) => Some((v, EXP_ZERO)),
            Self::Px(v) => Some((v, EXP_PX)),
            Self::Deg(v) => Some((v, EXP_DEG)),
            Self::Ms(v) => Some((v, EXP_MS)),
            Self::Hz(v) => Some((v, EXP_HZ)),
            Self::Dppx(v) => Some((v, EXP_DPPX)),
            Self::Percent(v) => Some((v, EXP_PCT)),
            Self::Compound { value, exps } => Some((value, exps)),
            Self::DeferredNumber(_)
            | Self::PxPercent { .. }
            | Self::DeferredMath(_)
            | Self::LinearCompound { .. }
            | Self::DeferredCompound { .. } => None,
        }
    }

    fn from_scalar_compound(value: f64, exps: [i16; 6]) -> Self {
        match exps {
            EXP_ZERO => Self::Number(value),
            EXP_PX => Self::Px(value),
            EXP_DEG => Self::Deg(value),
            EXP_MS => Self::Ms(value),
            EXP_HZ => Self::Hz(value),
            EXP_DPPX => Self::Dppx(value),
            EXP_PCT => Self::Percent(value),
            other => Self::Compound { value, exps: other },
        }
    }

    fn from_linear_compound(px: f64, pct: f64, exps: [i16; 6]) -> Self {
        if exps == EXP_PX {
            Self::PxPercent { px, pct }
        } else if exps == EXP_ZERO {
            let lin = DeferredMathNode::Linear {
                percent: FixedPercent::from_f64_percent(pct),
                px: FixedPx::from_f64_px(px),
            };
            Self::DeferredNumber(DeferredMathNode::Div(
                Box::new(lin),
                Box::new(DeferredMathNode::Px(FixedPx::from_f64_px(1.0))),
            ))
        } else {
            Self::LinearCompound { px, pct, exps }
        }
    }

    fn as_deferred_compound(&self) -> Option<(DeferredMathNode, [i16; 6])> {
        match self {
            Self::DeferredNumber(n) => Some((n.clone(), EXP_ZERO)),
            Self::PxPercent { .. } | Self::DeferredMath(_) => {
                Some((self.to_deferred_node()?, EXP_PX))
            }
            Self::LinearCompound { px, pct, exps } => Some((
                Self::PxPercent { px: *px, pct: *pct }.to_deferred_node()?,
                *exps,
            )),
            Self::DeferredCompound { node, exps } => Some((node.clone(), *exps)),
            _ => None,
        }
    }

    fn from_deferred_compound(node: DeferredMathNode, exps: [i16; 6]) -> Self {
        if exps == EXP_ZERO {
            Self::DeferredNumber(node)
        } else if exps == EXP_PX {
            Self::DeferredMath(node)
        } else {
            Self::DeferredCompound { node, exps }
        }
    }
}

pub(super) fn neg_qty(q: EvalQty) -> EvalQty {
    match q {
        EvalQty::Number(v) => EvalQty::Number(-v),
        EvalQty::DeferredNumber(node) => EvalQty::DeferredNumber(DeferredMathNode::Scale(
            Box::new(node),
            MathF64::from_f64(-1.0),
        )),
        EvalQty::Px(v) => EvalQty::Px(-v),
        EvalQty::Percent(v) => EvalQty::Percent(-v),
        EvalQty::PxPercent { px, pct } => EvalQty::PxPercent { px: -px, pct: -pct },
        EvalQty::DeferredMath(node) => EvalQty::DeferredMath(DeferredMathNode::Scale(
            Box::new(node),
            MathF64::from_f64(-1.0),
        )),
        EvalQty::Deg(v) => EvalQty::Deg(-v),
        EvalQty::Ms(v) => EvalQty::Ms(-v),
        EvalQty::Dppx(v) => EvalQty::Dppx(-v),
        EvalQty::Hz(v) => EvalQty::Hz(-v),
        EvalQty::Compound { value, exps } => EvalQty::Compound {
            value: -value,
            exps,
        },
        EvalQty::LinearCompound { px, pct, exps } => EvalQty::LinearCompound {
            px: -px,
            pct: -pct,
            exps,
        },
        EvalQty::DeferredCompound { node, exps } => EvalQty::DeferredCompound {
            node: DeferredMathNode::Scale(Box::new(node), MathF64::from_f64(-1.0)),
            exps,
        },
    }
}

pub(super) fn add_qty(a: EvalQty, b: EvalQty) -> Option<EvalQty> {
    match (a, b) {
        (EvalQty::Number(x), EvalQty::Number(y)) => Some(EvalQty::Number(x + y)),
        (lhs, rhs) if lhs.is_number_like() && rhs.is_number_like() => {
            Some(EvalQty::DeferredNumber(DeferredMathNode::Add(
                Box::new(lhs.to_deferred_node()?),
                Box::new(rhs.to_deferred_node()?),
            )))
        }
        (EvalQty::Px(x), EvalQty::Px(y)) => Some(EvalQty::Px(x + y)),
        (EvalQty::Percent(x), EvalQty::Percent(y)) => Some(EvalQty::Percent(x + y)),
        (EvalQty::Px(px), EvalQty::Percent(pct)) | (EvalQty::Percent(pct), EvalQty::Px(px)) => {
            Some(EvalQty::PxPercent { px, pct })
        }
        (EvalQty::PxPercent { px, pct }, EvalQty::Px(d))
        | (EvalQty::Px(d), EvalQty::PxPercent { px, pct }) => {
            Some(EvalQty::PxPercent { px: px + d, pct })
        }
        (EvalQty::PxPercent { px, pct }, EvalQty::Percent(dp))
        | (EvalQty::Percent(dp), EvalQty::PxPercent { px, pct }) => {
            Some(EvalQty::PxPercent { px, pct: pct + dp })
        }
        (EvalQty::PxPercent { px: px1, pct: p1 }, EvalQty::PxPercent { px: px2, pct: p2 }) => {
            Some(EvalQty::PxPercent {
                px: px1 + px2,
                pct: p1 + p2,
            })
        }
        (lhs, rhs) if lhs.is_length_percentage_like() && rhs.is_length_percentage_like() => {
            let l = lhs.to_deferred_node()?;
            let r = rhs.to_deferred_node()?;
            Some(EvalQty::DeferredMath(DeferredMathNode::Add(
                Box::new(l),
                Box::new(r),
            )))
        }
        (EvalQty::Deg(x), EvalQty::Deg(y)) => Some(EvalQty::Deg(x + y)),
        (EvalQty::Ms(x), EvalQty::Ms(y)) => Some(EvalQty::Ms(x + y)),
        (EvalQty::Dppx(x), EvalQty::Dppx(y)) => Some(EvalQty::Dppx(x + y)),
        (EvalQty::Hz(x), EvalQty::Hz(y)) => Some(EvalQty::Hz(x + y)),
        (EvalQty::Compound { value: x, exps: e1 }, EvalQty::Compound { value: y, exps: e2 }) => {
            if e1 == e2 {
                Some(EvalQty::Compound {
                    value: x + y,
                    exps: e1,
                })
            } else if pct_promoted_matches_px(e2, e1) {
                Some(EvalQty::LinearCompound {
                    px: x,
                    pct: y,
                    exps: e1,
                })
            } else if pct_promoted_matches_px(e1, e2) {
                Some(EvalQty::LinearCompound {
                    px: y,
                    pct: x,
                    exps: e2,
                })
            } else {
                None
            }
        }
        (
            EvalQty::LinearCompound {
                px: px1,
                pct: p1,
                exps: e1,
            },
            EvalQty::LinearCompound {
                px: px2,
                pct: p2,
                exps: e2,
            },
        ) if e1 == e2 => Some(EvalQty::LinearCompound {
            px: px1 + px2,
            pct: p1 + p2,
            exps: e1,
        }),
        (
            EvalQty::LinearCompound { px, pct, exps: e1 },
            EvalQty::Compound { value: v, exps: e2 },
        )
        | (
            EvalQty::Compound { value: v, exps: e2 },
            EvalQty::LinearCompound { px, pct, exps: e1 },
        ) => {
            if e1 == e2 {
                Some(EvalQty::LinearCompound {
                    px: px + v,
                    pct,
                    exps: e1,
                })
            } else if pct_promoted_matches_px(e2, e1) {
                Some(EvalQty::LinearCompound {
                    px,
                    pct: pct + v,
                    exps: e1,
                })
            } else {
                None
            }
        }
        (lhs, rhs) => {
            let (na, ea) = lhs.as_deferred_compound()?;
            let (nb, eb) = rhs.as_deferred_compound()?;
            (ea == eb).then(|| {
                EvalQty::from_deferred_compound(
                    DeferredMathNode::Add(Box::new(na), Box::new(nb)),
                    ea,
                )
            })
        }
    }
}

pub(super) fn mul_qty(a: EvalQty, b: EvalQty) -> Option<EvalQty> {
    match (a, b) {
        (EvalQty::Number(x), EvalQty::Number(y)) => Some(EvalQty::Number(x * y)),
        (EvalQty::Number(s), other) | (other, EvalQty::Number(s)) => Some(scale_qty(other, s)),
        (EvalQty::DeferredNumber(s), other) | (other, EvalQty::DeferredNumber(s)) => {
            if other.is_length_percentage_like() {
                Some(EvalQty::DeferredMath(DeferredMathNode::Mul(
                    Box::new(other.to_deferred_node()?),
                    Box::new(s),
                )))
            } else if other.is_number_like() {
                Some(EvalQty::DeferredNumber(DeferredMathNode::Mul(
                    Box::new(other.to_deferred_node()?),
                    Box::new(s),
                )))
            } else if let Some((v, exps)) = other.as_scalar_compound() {
                Some(EvalQty::from_deferred_compound(
                    DeferredMathNode::Scale(Box::new(s), MathF64::from_f64(v)),
                    exps,
                ))
            } else if let Some((node, exps)) = other.as_deferred_compound() {
                Some(EvalQty::from_deferred_compound(
                    DeferredMathNode::Mul(Box::new(node), Box::new(s)),
                    exps,
                ))
            } else {
                None
            }
        }
        (lhs, rhs) => {
            if let (Some((va, ea)), Some((vb, eb))) =
                (lhs.as_scalar_compound(), rhs.as_scalar_compound())
            {
                return Some(EvalQty::from_scalar_compound(va * vb, add_exps(ea, eb)?));
            }
            if let Some((px, pct, el, s, es)) = match (&lhs, &rhs) {
                (EvalQty::PxPercent { px, pct }, other)
                | (other, EvalQty::PxPercent { px, pct }) => other
                    .as_scalar_compound()
                    .map(|(s, es)| (*px, *pct, EXP_PX, s, es)),
                (EvalQty::LinearCompound { px, pct, exps }, other)
                | (other, EvalQty::LinearCompound { px, pct, exps }) => other
                    .as_scalar_compound()
                    .map(|(s, es)| (*px, *pct, *exps, s, es)),
                _ => None,
            } {
                return Some(EvalQty::from_linear_compound(
                    px * s,
                    pct * s,
                    add_exps(el, es)?,
                ));
            }
            if let Some((node, ed, s, es)) =
                match (lhs.as_deferred_compound(), rhs.as_scalar_compound()) {
                    (Some((node, ed)), Some((s, es))) => Some((node, ed, s, es)),
                    _ => match (rhs.as_deferred_compound(), lhs.as_scalar_compound()) {
                        (Some((node, ed)), Some((s, es))) => Some((node, ed, s, es)),
                        _ => None,
                    },
                }
            {
                return Some(EvalQty::from_deferred_compound(
                    DeferredMathNode::Scale(Box::new(node), MathF64::from_f64(s)),
                    add_exps(ed, es)?,
                ));
            }
            if let (Some((na, ea)), Some((nb, eb))) =
                (lhs.as_deferred_compound(), rhs.as_deferred_compound())
            {
                return Some(EvalQty::from_deferred_compound(
                    DeferredMathNode::Mul(Box::new(na), Box::new(nb)),
                    add_exps(ea, eb)?,
                ));
            }
            None
        }
    }
}

fn scale_qty(q: EvalQty, s: f64) -> EvalQty {
    match q {
        EvalQty::Number(v) => EvalQty::Number(v * s),
        EvalQty::DeferredNumber(node) => EvalQty::DeferredNumber(DeferredMathNode::Scale(
            Box::new(node),
            MathF64::from_f64(s),
        )),
        EvalQty::Px(v) => EvalQty::Px(v * s),
        EvalQty::Percent(v) => EvalQty::Percent(v * s),
        EvalQty::PxPercent { px, pct } => EvalQty::PxPercent {
            px: px * s,
            pct: pct * s,
        },
        EvalQty::DeferredMath(node) => EvalQty::DeferredMath(DeferredMathNode::Scale(
            Box::new(node),
            MathF64::from_f64(s),
        )),
        EvalQty::Deg(v) => EvalQty::Deg(v * s),
        EvalQty::Ms(v) => EvalQty::Ms(v * s),
        EvalQty::Dppx(v) => EvalQty::Dppx(v * s),
        EvalQty::Hz(v) => EvalQty::Hz(v * s),
        EvalQty::Compound { value, exps } => EvalQty::Compound {
            value: value * s,
            exps,
        },
        EvalQty::LinearCompound { px, pct, exps } => EvalQty::LinearCompound {
            px: px * s,
            pct: pct * s,
            exps,
        },
        EvalQty::DeferredCompound { node, exps } => EvalQty::DeferredCompound {
            node: DeferredMathNode::Scale(Box::new(node), MathF64::from_f64(s)),
            exps,
        },
    }
}

pub(super) fn div_qty(a: EvalQty, b: EvalQty) -> Option<EvalQty> {
    match (a, b) {
        (EvalQty::Number(v), EvalQty::Number(d)) => Some(EvalQty::Number(v / d)),
        (EvalQty::Px(v), EvalQty::Number(d)) => Some(EvalQty::Px(v / d)),
        (EvalQty::Percent(v), EvalQty::Number(d)) => Some(EvalQty::Percent(v / d)),
        (EvalQty::PxPercent { px, pct }, EvalQty::Number(d)) => Some(EvalQty::PxPercent {
            px: px / d,
            pct: pct / d,
        }),
        (EvalQty::Deg(v), EvalQty::Number(d)) => Some(EvalQty::Deg(v / d)),
        (EvalQty::Ms(v), EvalQty::Number(d)) => Some(EvalQty::Ms(v / d)),
        (EvalQty::Dppx(v), EvalQty::Number(d)) => Some(EvalQty::Dppx(v / d)),
        (EvalQty::Hz(v), EvalQty::Number(d)) => Some(EvalQty::Hz(v / d)),
        (EvalQty::DeferredMath(node), EvalQty::Number(d)) => {
            Some(EvalQty::DeferredMath(DeferredMathNode::Div(
                Box::new(node),
                Box::new(DeferredMathNode::Number(MathF64::from_f64(d))),
            )))
        }
        (EvalQty::DeferredNumber(node), EvalQty::Number(d)) => {
            Some(EvalQty::DeferredNumber(DeferredMathNode::Div(
                Box::new(node),
                Box::new(DeferredMathNode::Number(MathF64::from_f64(d))),
            )))
        }
        (lhs, EvalQty::DeferredNumber(d)) => {
            if lhs.is_length_percentage_like() {
                Some(EvalQty::DeferredMath(DeferredMathNode::Div(
                    Box::new(lhs.to_deferred_node()?),
                    Box::new(d),
                )))
            } else if lhs.is_number_like() {
                Some(EvalQty::DeferredNumber(DeferredMathNode::Div(
                    Box::new(lhs.to_deferred_node()?),
                    Box::new(d),
                )))
            } else if let Some((v, exps)) = lhs.as_scalar_compound() {
                Some(EvalQty::from_deferred_compound(
                    DeferredMathNode::Div(
                        Box::new(DeferredMathNode::Number(MathF64::from_f64(v))),
                        Box::new(d),
                    ),
                    exps,
                ))
            } else if let Some((node, exps)) = lhs.as_deferred_compound() {
                Some(EvalQty::from_deferred_compound(
                    DeferredMathNode::Div(Box::new(node), Box::new(d)),
                    exps,
                ))
            } else {
                None
            }
        }
        (EvalQty::Px(x), EvalQty::Px(y))
        | (EvalQty::Deg(x), EvalQty::Deg(y))
        | (EvalQty::Ms(x), EvalQty::Ms(y))
        | (EvalQty::Dppx(x), EvalQty::Dppx(y))
        | (EvalQty::Hz(x), EvalQty::Hz(y))
        | (EvalQty::Percent(x), EvalQty::Percent(y)) => Some(EvalQty::Number(x / y)),
        (lhs, rhs) if lhs.is_length_percentage_like() && rhs.is_length_percentage_like() => {
            Some(EvalQty::DeferredNumber(DeferredMathNode::Div(
                Box::new(lhs.to_deferred_node()?),
                Box::new(rhs.to_deferred_node()?),
            )))
        }
        (lhs, rhs) => {
            if let (Some((va, ea)), Some((vb, eb))) =
                (lhs.as_scalar_compound(), rhs.as_scalar_compound())
            {
                return Some(EvalQty::from_scalar_compound(va / vb, sub_exps(ea, eb)?));
            }
            if let (EvalQty::PxPercent { px, pct }, Some((d, ed))) =
                (&lhs, rhs.as_scalar_compound())
            {
                return Some(EvalQty::from_linear_compound(
                    px / d,
                    pct / d,
                    sub_exps(EXP_PX, ed)?,
                ));
            }
            if let (EvalQty::LinearCompound { px, pct, exps }, Some((d, ed))) =
                (&lhs, rhs.as_scalar_compound())
            {
                return Some(EvalQty::from_linear_compound(
                    px / d,
                    pct / d,
                    sub_exps(*exps, ed)?,
                ));
            }
            if let (Some((node, ed)), Some((d, es))) =
                (lhs.as_deferred_compound(), rhs.as_scalar_compound())
            {
                return Some(EvalQty::from_deferred_compound(
                    DeferredMathNode::Div(
                        Box::new(node),
                        Box::new(DeferredMathNode::Number(MathF64::from_f64(d))),
                    ),
                    sub_exps(ed, es)?,
                ));
            }
            if let (Some((v, ea)), Some((nb, eb))) =
                (lhs.as_scalar_compound(), rhs.as_deferred_compound())
            {
                return Some(EvalQty::from_deferred_compound(
                    DeferredMathNode::Div(
                        Box::new(DeferredMathNode::Number(MathF64::from_f64(v))),
                        Box::new(nb),
                    ),
                    sub_exps(ea, eb)?,
                ));
            }
            if let (Some((na, ea)), Some((nb, eb))) =
                (lhs.as_deferred_compound(), rhs.as_deferred_compound())
            {
                return Some(EvalQty::from_deferred_compound(
                    DeferredMathNode::Div(Box::new(na), Box::new(nb)),
                    sub_exps(ea, eb)?,
                ));
            }
            None
        }
    }
}
