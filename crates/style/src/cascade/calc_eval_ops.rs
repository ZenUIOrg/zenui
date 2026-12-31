//! `EvalQty` 六维量纲指数向量代数与四则运算（对齐 CSS Values 4 `percent_hint` 规则，
//! 支持中间复合量纲、逆量纲、线性快路径与单位保真的延迟数学表达式）。

use super::calc_eval::EvalQty;
use super::types::{DeferredMathNode, FixedPercent, FixedPx, MathF64};

pub(super) const EXP_ZERO: [i16; 6] = [0, 0, 0, 0, 0, 0];
pub(super) const EXP_PX: [i16; 6] = [1, 0, 0, 0, 0, 0];
pub(super) const EXP_DEG: [i16; 6] = [0, 1, 0, 0, 0, 0];
const EXP_MS: [i16; 6] = [0, 0, 1, 0, 0, 0];
const EXP_HZ: [i16; 6] = [0, 0, 0, 1, 0, 0];
const EXP_DPPX: [i16; 6] = [0, 0, 0, 0, 1, 0];
const EXP_PCT: [i16; 6] = [0, 0, 0, 0, 0, 1];
pub(super) const HINT_PX: Option<u8> = Some(0);

/// 延迟标量复合节点允许展开的最高 `|px_exp| + |pct_exp|` 幂次上限，防止恶意高次幂构造超大 AST。
const MAX_DEFERRED_COMPOUND_POWER: u16 = 16;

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

/// CSS Values 4 节点类别合法性：`percent_hint` 存在时不允许归约到 `<time>`/`<frequency>`/`<resolution>` 的 +1 次幂。
pub(super) fn is_valid_category(exps: [i16; 6], percent_hint: Option<u8>) -> bool {
    if percent_hint.is_none() {
        return true;
    }
    !matches!(
        exps,
        [0, 0, 1, 0, 0, 0] | [0, 0, 0, 1, 0, 0] | [0, 0, 0, 0, 1, 0]
    )
}

fn apply_percent_hint(
    mut exps: [i16; 6],
    existing: Option<u8>,
    hint: u8,
) -> Option<([i16; 6], Option<u8>)> {
    if existing.is_some_and(|e| e != hint) {
        return None;
    }
    let pct_exp = exps[5];
    exps[5] = 0;
    exps[usize::from(hint)] = exps[usize::from(hint)].checked_add(pct_exp)?;
    Some((exps, Some(hint)))
}

fn align_percent_hints(
    a: ([i16; 6], Option<u8>),
    b: ([i16; 6], Option<u8>),
) -> Option<([i16; 6], [i16; 6], Option<u8>)> {
    match (a.1, b.1) {
        (Some(h1), Some(h2)) if h1 == h2 => Some((a.0, b.0, Some(h1))),
        (Some(_), Some(_)) => None,
        (Some(h), None) => {
            let (eb, _) = apply_percent_hint(b.0, None, h)?;
            Some((a.0, eb, Some(h)))
        }
        (None, Some(h)) => {
            let (ea, _) = apply_percent_hint(a.0, None, h)?;
            Some((ea, b.0, Some(h)))
        }
        (None, None) => Some((a.0, b.0, None)),
    }
}

/// CSS Values 4 加法量纲归约的唯一百分比提示维度推导（与 `zenui_css_value_parse::value_calc_type` 对齐）。
fn synthesize_percent_hint(a: [i16; 6], b: [i16; 6]) -> Option<u8> {
    if a[5] == b[5] {
        return None;
    }
    let mut diff_dim: Option<u8> = None;
    for dim in 0u8..5 {
        let idx = usize::from(dim);
        if a[idx] != b[idx] {
            if diff_dim.is_some() {
                return None;
            }
            diff_dim = Some(dim);
        }
    }
    let h = diff_dim?;
    let hi = usize::from(h);
    (a[hi].checked_add(a[5])? == b[hi].checked_add(b[5])?).then_some(h)
}

/// 检查六维指数向量是否为合法的 CSS Values 4 最终类型（无量纲或单一基础量纲的 `+1` 次幂）。
pub(super) fn is_valid_final_exps(exps: [i16; 6]) -> bool {
    let mut non_zero = 0u8;
    for &exp in &exps {
        if exp == 0 {
            continue;
        }
        if exp != 1 {
            return false;
        }
        non_zero += 1;
    }
    non_zero <= 1
}

pub(super) fn px_unit_node(v: f64) -> DeferredMathNode {
    if v.is_finite()
        && v.abs() <= 1_000_000.0
        && (FixedPx::from_f64_px(v).to_f64_px() - v).abs() <= 1e-6
    {
        DeferredMathNode::Px(FixedPx::from_f64_px(v))
    } else {
        DeferredMathNode::PxExact(MathF64::from_f64(v))
    }
}

pub(super) fn pct_unit_node(v: f64) -> DeferredMathNode {
    if v.is_finite()
        && v.abs() <= 214_748.0
        && (FixedPercent::from_f64_percent(v).to_f64_percent() - v).abs() <= 1e-6
    {
        DeferredMathNode::Percent(FixedPercent::from_f64_percent(v))
    } else {
        DeferredMathNode::PercentExact(MathF64::from_f64(v))
    }
}

/// 将线性 `px + pct` 无损转换为 `DeferredMathNode`（始终保留 `+ 0px` 以维持 `percent_hint = Length`，
/// 超出定点范围时退化为高精度 `Add`，避免静默截断或破坏 `atan2(...)` 重解析）。
pub(super) fn linear_to_deferred(px: f64, pct: f64) -> DeferredMathNode {
    if px.is_finite()
        && pct.is_finite()
        && px.abs() <= 1_000_000.0
        && pct.abs() <= 214_748.0
        && (FixedPx::from_f64_px(px).to_f64_px() - px).abs() <= 1e-6
        && (FixedPercent::from_f64_percent(pct).to_f64_percent() - pct).abs() <= 1e-6
    {
        DeferredMathNode::Linear {
            percent: FixedPercent::from_f64_percent(pct),
            px: FixedPx::from_f64_px(px),
        }
    } else {
        DeferredMathNode::Add(Box::new(pct_unit_node(pct)), Box::new(px_unit_node(px)))
    }
}

/// 将 `EvalQty::LinearCompound { px, pct, exps }` 转为保留精确 `px^px_exp` 维度的 `DeferredMathNode`。
///
/// `linear_to_deferred(px, pct)` 自带 `px^1` 量纲；当目标 `px` 指数不为 `1` 时，按差值
/// `delta = px_exp - 1` 补乘或补除 `1px^|delta|`，确保序列化出的 `calc(...)` 维持完整量纲代数。
pub(super) fn linear_compound_to_deferred(
    px: f64,
    pct: f64,
    px_exp: i16,
) -> Option<DeferredMathNode> {
    let delta = px_exp.checked_sub(1)?;
    if delta.unsigned_abs() > MAX_DEFERRED_COMPOUND_POWER {
        return None;
    }
    let mut node = linear_to_deferred(px, pct);
    if delta == 0 {
        return Some(node);
    }
    let one_px = || DeferredMathNode::Px(FixedPx::from_px_i32(1));
    if delta > 0 {
        for _ in 0..delta {
            node = DeferredMathNode::Mul(Box::new(node), Box::new(one_px()));
        }
        Some(node)
    } else {
        let neg = (-delta) as usize;
        let mut denom = one_px();
        for _ in 1..neg {
            denom = DeferredMathNode::Mul(Box::new(denom), Box::new(one_px()));
        }
        Some(DeferredMathNode::Div(Box::new(node), Box::new(denom)))
    }
}

/// 将标量复合量纲 `value * px^px_exp * %^pct_exp` 转为单位保真的合法 CSS `DeferredMathNode`。
///
/// 其余中间维度（如 `ms`）由调用方在最终归约中抵消，节点自身仅编码 `px` 与 `%` 幂次，
/// 确保 `to_css_string()` 始终产出合法的 CSS `calc(...)` 表达式且不丢弃 `px²` / `%²` 单位。
pub(super) fn scalar_compound_to_deferred(
    value: f64,
    px_exp: i16,
    pct_exp: i16,
) -> Option<DeferredMathNode> {
    let total_pow = px_exp.unsigned_abs().checked_add(pct_exp.unsigned_abs())?;
    if total_pow > MAX_DEFERRED_COMPOUND_POWER {
        return None;
    }
    let pos_px = px_exp.max(0) as usize;
    let pos_pct = pct_exp.max(0) as usize;
    let neg_px = (-px_exp).max(0) as usize;
    let neg_pct = (-pct_exp).max(0) as usize;
    if pos_px == 0 && pos_pct == 0 && neg_px == 0 && neg_pct == 0 {
        return Some(DeferredMathNode::Number(MathF64::from_f64(value)));
    }
    let one_px = || DeferredMathNode::Px(FixedPx::from_px_i32(1));
    let one_pct = || DeferredMathNode::Percent(FixedPercent::from_f64_percent(1.0));
    let numerator = if pos_px + pos_pct == 0 {
        DeferredMathNode::Number(MathF64::from_f64(value))
    } else {
        let mut rem_px = pos_px;
        let mut rem_pct = pos_pct;
        let mut acc = if rem_px > 0 {
            rem_px -= 1;
            px_unit_node(value)
        } else {
            rem_pct -= 1;
            pct_unit_node(value)
        };
        for _ in 0..rem_px {
            acc = DeferredMathNode::Mul(Box::new(acc), Box::new(one_px()));
        }
        for _ in 0..rem_pct {
            acc = DeferredMathNode::Mul(Box::new(acc), Box::new(one_pct()));
        }
        acc
    };
    if neg_px + neg_pct == 0 {
        return Some(numerator);
    }
    let mut rem_px = neg_px;
    let mut rem_pct = neg_pct;
    let mut denom = if rem_px > 0 {
        rem_px -= 1;
        one_px()
    } else {
        rem_pct -= 1;
        one_pct()
    };
    for _ in 0..rem_px {
        denom = DeferredMathNode::Mul(Box::new(denom), Box::new(one_px()));
    }
    for _ in 0..rem_pct {
        denom = DeferredMathNode::Mul(Box::new(denom), Box::new(one_pct()));
    }
    Some(DeferredMathNode::Div(Box::new(numerator), Box::new(denom)))
}

/// 顶层 `calc()` 归约：将净维度为 `<length-percentage>` 的标量复合量纲（如 `50%*50%/100px`、`10px*10px/50%`）
/// 以及纯延迟 `<length>`/`<percentage>` 节点（如 `50% * sign(10% - 5px)`）转为 `EvalQty::DeferredMath`，
/// 统一支撑 `@supports`、`<length-percentage>` 校验与布局期求值。
pub(super) fn normalize_final_qty(qty: EvalQty) -> Option<EvalQty> {
    match qty {
        EvalQty::Compound { value, exps }
            if exps[1..5] == [0; 4]
                && exps[0] != 0
                && exps[5] != 0
                && exps[0].checked_add(exps[5]) == Some(1) =>
        {
            Some(EvalQty::DeferredMath(scalar_compound_to_deferred(
                value, exps[0], exps[5],
            )?))
        }
        EvalQty::DeferredCompound {
            node,
            exps,
            percent_hint,
        } if exps[1..5] == [0; 4]
            && exps[0].checked_add(exps[5]) == Some(1)
            && matches!(percent_hint, None | Some(0)) =>
        {
            Some(EvalQty::DeferredMath(node))
        }
        other => Some(other),
    }
}

impl EvalQty {
    pub(super) fn as_scalar_compound(&self) -> Option<(f64, [i16; 6])> {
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

    fn from_linear_compound(px: f64, pct: f64, exps: [i16; 6]) -> Option<Self> {
        if !is_valid_category(exps, HINT_PX) {
            return None;
        }
        if exps == EXP_PX {
            Some(Self::PxPercent { px, pct })
        } else if exps == EXP_ZERO {
            let lin = linear_to_deferred(px, pct);
            Some(Self::DeferredCompound {
                node: DeferredMathNode::Div(
                    Box::new(lin),
                    Box::new(DeferredMathNode::Px(FixedPx::from_px_i32(1))),
                ),
                exps: EXP_ZERO,
                percent_hint: HINT_PX,
            })
        } else {
            Some(Self::LinearCompound { px, pct, exps })
        }
    }

    pub(super) fn to_deferred_with_dims(&self) -> Option<(DeferredMathNode, [i16; 6], Option<u8>)> {
        match self {
            Self::DeferredNumber(n) => Some((n.clone(), EXP_ZERO, None)),
            Self::PxPercent { px, pct } => Some((linear_to_deferred(*px, *pct), EXP_PX, HINT_PX)),
            Self::DeferredMath(n) => Some((n.clone(), EXP_PX, HINT_PX)),
            Self::LinearCompound { px, pct, exps } => Some((
                linear_compound_to_deferred(*px, *pct, exps[0])?,
                *exps,
                HINT_PX,
            )),
            Self::DeferredCompound {
                node,
                exps,
                percent_hint,
            } => Some((node.clone(), *exps, *percent_hint)),
            _ => {
                let (v, exps) = self.as_scalar_compound()?;
                let node = scalar_compound_to_deferred(v, exps[0], exps[5])?;
                Some((node, exps, None))
            }
        }
    }

    pub(super) fn from_deferred_compound(
        node: DeferredMathNode,
        exps: [i16; 6],
        percent_hint: Option<u8>,
    ) -> Option<Self> {
        if !is_valid_category(exps, percent_hint) {
            return None;
        }
        if exps == EXP_ZERO && percent_hint.is_none() {
            return Some(Self::DeferredNumber(node));
        }
        if exps[1..5] == [0; 4]
            && exps[0].checked_add(exps[5]) == Some(1)
            && (percent_hint == HINT_PX || (exps[0] != 0 && exps[5] != 0))
        {
            return Some(Self::DeferredMath(node));
        }
        Some(Self::DeferredCompound {
            node,
            exps,
            percent_hint,
        })
    }

    pub(super) fn preserves_length_hint(&self) -> bool {
        match self {
            Self::DeferredCompound { percent_hint, .. } => *percent_hint == HINT_PX,
            Self::Compound { exps, .. } => {
                exps[1..5] == [0; 4] && exps[0] != 0 && exps[5] != 0 && exps[0] + exps[5] == 0
            }
            _ => false,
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
        EvalQty::DeferredCompound {
            node,
            exps,
            percent_hint,
        } => EvalQty::DeferredCompound {
            node: DeferredMathNode::Scale(Box::new(node), MathF64::from_f64(-1.0)),
            exps,
            percent_hint,
        },
    }
}

pub(super) fn add_qty(a: EvalQty, b: EvalQty) -> Option<EvalQty> {
    match (a, b) {
        (EvalQty::Number(x), EvalQty::Number(y)) => Some(EvalQty::Number(x + y)),
        (lhs, rhs) if lhs.is_number_like() && rhs.is_number_like() => {
            let hint = (lhs.preserves_length_hint() || rhs.preserves_length_hint()).then_some(0);
            EvalQty::from_deferred_compound(
                DeferredMathNode::Add(
                    Box::new(lhs.to_deferred_node()?),
                    Box::new(rhs.to_deferred_node()?),
                ),
                EXP_ZERO,
                hint,
            )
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
                EvalQty::from_linear_compound(x, y, e1)
            } else if pct_promoted_matches_px(e1, e2) {
                EvalQty::from_linear_compound(y, x, e2)
            } else if synthesize_percent_hint(e1, e2) == Some(0) {
                let (ea, _) = apply_percent_hint(e1, None, 0)?;
                let (eb, _) = apply_percent_hint(e2, None, 0)?;
                if ea != eb {
                    return None;
                }
                let na = scalar_compound_to_deferred(x, e1[0], e1[5])?;
                let nb = scalar_compound_to_deferred(y, e2[0], e2[5])?;
                EvalQty::from_deferred_compound(
                    DeferredMathNode::Add(Box::new(na), Box::new(nb)),
                    ea,
                    HINT_PX,
                )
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
        ) if e1 == e2 || pct_promoted_matches_px(e2, e1) => {
            if e1 == e2 {
                Some(EvalQty::LinearCompound {
                    px: px + v,
                    pct,
                    exps: e1,
                })
            } else {
                Some(EvalQty::LinearCompound {
                    px,
                    pct: pct + v,
                    exps: e1,
                })
            }
        }
        (lhs, rhs) => {
            let (na, ea, ha) = lhs.to_deferred_with_dims()?;
            let (nb, eb, hb) = rhs.to_deferred_with_dims()?;
            let (mut ea, mut eb, mut hint) = align_percent_hints((ea, ha), (eb, hb))?;
            if ea != eb && hint.is_none() && synthesize_percent_hint(ea, eb) == Some(0) {
                (ea, _) = apply_percent_hint(ea, None, 0)?;
                (eb, _) = apply_percent_hint(eb, None, 0)?;
                hint = HINT_PX;
            }
            if ea != eb || !matches!(hint, None | Some(0)) {
                return None;
            }
            EvalQty::from_deferred_compound(
                DeferredMathNode::Add(Box::new(na), Box::new(nb)),
                ea,
                hint,
            )
        }
    }
}

pub(super) fn sub_qty(a: EvalQty, b: EvalQty) -> Option<EvalQty> {
    if !matches!(
        b,
        EvalQty::DeferredMath(_) | EvalQty::DeferredNumber(_) | EvalQty::DeferredCompound { .. }
    ) {
        return add_qty(a, neg_qty(b));
    }
    if a.is_number_like() && b.is_number_like() {
        let hint = (a.preserves_length_hint() || b.preserves_length_hint()).then_some(0);
        return EvalQty::from_deferred_compound(
            DeferredMathNode::Sub(
                Box::new(a.to_deferred_node()?),
                Box::new(b.to_deferred_node()?),
            ),
            EXP_ZERO,
            hint,
        );
    }
    let (na, ea, ha) = a.to_deferred_with_dims()?;
    let (nb, eb, hb) = b.to_deferred_with_dims()?;
    let (mut ea, mut eb, mut hint) = align_percent_hints((ea, ha), (eb, hb))?;
    if ea != eb && hint.is_none() && synthesize_percent_hint(ea, eb) == Some(0) {
        (ea, _) = apply_percent_hint(ea, None, 0)?;
        (eb, _) = apply_percent_hint(eb, None, 0)?;
        hint = HINT_PX;
    }
    if ea != eb || !matches!(hint, None | Some(0)) {
        return None;
    }
    EvalQty::from_deferred_compound(DeferredMathNode::Sub(Box::new(na), Box::new(nb)), ea, hint)
}

pub(super) fn mul_qty(a: EvalQty, b: EvalQty) -> Option<EvalQty> {
    match (a, b) {
        (EvalQty::Number(x), EvalQty::Number(y)) => Some(EvalQty::Number(x * y)),
        (EvalQty::Number(s), other) | (other, EvalQty::Number(s)) => Some(scale_qty(other, s)),
        (lhs, rhs) => {
            if let (Some((va, ea)), Some((vb, eb))) =
                (lhs.as_scalar_compound(), rhs.as_scalar_compound())
            {
                return Some(EvalQty::from_scalar_compound(va * vb, add_exps(ea, eb)?));
            }
            // 仅当标量因子不含百分比（`es[5] == 0`）时走线性快路径；含百分比的乘积（如 `(10px + 50%) * 50%`）
            // 必须进入统一的延迟复合量纲路径，避免二次百分比项被误缩放为线性项。
            if let Some((px, pct, el, s, es)) = match (&lhs, &rhs) {
                (EvalQty::PxPercent { px, pct }, other)
                | (other, EvalQty::PxPercent { px, pct }) => other
                    .as_scalar_compound()
                    .filter(|(_, es)| es[5] == 0)
                    .map(|(s, es)| (*px, *pct, EXP_PX, s, es)),
                (EvalQty::LinearCompound { px, pct, exps }, other)
                | (other, EvalQty::LinearCompound { px, pct, exps }) => other
                    .as_scalar_compound()
                    .filter(|(_, es)| es[5] == 0)
                    .map(|(s, es)| (*px, *pct, *exps, s, es)),
                _ => None,
            } {
                return EvalQty::from_linear_compound(px * s, pct * s, add_exps(el, es)?);
            }
            let (na, ea, ha) = lhs.to_deferred_with_dims()?;
            let (nb, eb, hb) = rhs.to_deferred_with_dims()?;
            let (ea, eb, hint) = align_percent_hints((ea, ha), (eb, hb))?;
            if !matches!(hint, None | Some(0)) {
                return None;
            }
            let out_exps = add_exps(ea, eb)?;
            EvalQty::from_deferred_compound(
                DeferredMathNode::Mul(Box::new(na), Box::new(nb)),
                out_exps,
                hint,
            )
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
        EvalQty::DeferredCompound {
            node,
            exps,
            percent_hint,
        } => EvalQty::DeferredCompound {
            node: DeferredMathNode::Scale(Box::new(node), MathF64::from_f64(s)),
            exps,
            percent_hint,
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
        (EvalQty::Px(x), EvalQty::Px(y))
        | (EvalQty::Deg(x), EvalQty::Deg(y))
        | (EvalQty::Ms(x), EvalQty::Ms(y))
        | (EvalQty::Dppx(x), EvalQty::Dppx(y))
        | (EvalQty::Hz(x), EvalQty::Hz(y))
        | (EvalQty::Percent(x), EvalQty::Percent(y)) => Some(EvalQty::Number(x / y)),
        (lhs, rhs) => {
            if let (Some((va, ea)), Some((vb, eb))) =
                (lhs.as_scalar_compound(), rhs.as_scalar_compound())
            {
                return Some(EvalQty::from_scalar_compound(va / vb, sub_exps(ea, eb)?));
            }
            if let (EvalQty::PxPercent { px, pct }, Some((d, ed))) =
                (&lhs, rhs.as_scalar_compound())
                && ed[5] == 0
            {
                return EvalQty::from_linear_compound(px / d, pct / d, sub_exps(EXP_PX, ed)?);
            }
            if let (EvalQty::LinearCompound { px, pct, exps }, Some((d, ed))) =
                (&lhs, rhs.as_scalar_compound())
                && ed[5] == 0
            {
                return EvalQty::from_linear_compound(px / d, pct / d, sub_exps(*exps, ed)?);
            }
            let (na, ea, ha) = lhs.to_deferred_with_dims()?;
            let (nb, eb, hb) = rhs.to_deferred_with_dims()?;
            let (ea, eb, hint) = align_percent_hints((ea, ha), (eb, hb))?;
            if !matches!(hint, None | Some(0)) {
                return None;
            }
            let out_exps = sub_exps(ea, eb)?;
            EvalQty::from_deferred_compound(
                DeferredMathNode::Div(Box::new(na), Box::new(nb)),
                out_exps,
                hint,
            )
        }
    }
}

/// 将 `Compound` 含双维度 `px + %` 的指数归约到 `percent_hint = HINT_PX`，对齐 `zenui_css_value_parse::value_calc_type`。
pub(super) fn normalize_deferred_dims(
    exps: [i16; 6],
    hint: Option<u8>,
) -> Option<([i16; 6], Option<u8>)> {
    if hint.is_none() && exps[0] != 0 && exps[5] != 0 {
        apply_percent_hint(exps, None, 0)
    } else {
        Some((exps, hint))
    }
}

/// 统一归约多参数学函数（`min`/`max`/`clamp`/`hypot`/`mod`/`rem`/`round`）的延迟非长度/百分比参数列表：
/// 要求所有参数归约到同一合法最终量纲，按 CSS Values 4 校验 `percent_hint` 类别，
/// 并在结果为无量纲 `<number>` 时清空 `percent_hint` 为 `None`。
pub(super) fn combine_deferred_final_args(
    vals: &[EvalQty],
) -> Option<(Vec<DeferredMathNode>, [i16; 6], Option<u8>)> {
    if vals.is_empty() {
        return None;
    }
    let mut nodes = Vec::with_capacity(vals.len());
    let (n0, e0_raw, h0_raw) = vals[0].to_deferred_with_dims()?;
    let (mut acc_exps, mut acc_hint) = normalize_deferred_dims(e0_raw, h0_raw)?;
    if !is_valid_final_exps(acc_exps) || !is_valid_category(acc_exps, acc_hint) {
        return None;
    }
    nodes.push(n0);

    for v in &vals[1..] {
        let (n, e_raw, h_raw) = v.to_deferred_with_dims()?;
        let (e, h) = normalize_deferred_dims(e_raw, h_raw)?;
        if !is_valid_final_exps(e) || !is_valid_category(e, h) {
            return None;
        }
        let (mut ea, mut eb, mut hint) = align_percent_hints((acc_exps, acc_hint), (e, h))?;
        if ea != eb && hint.is_none() && synthesize_percent_hint(ea, eb) == Some(0) {
            (ea, _) = apply_percent_hint(ea, None, 0)?;
            (eb, _) = apply_percent_hint(eb, None, 0)?;
            hint = HINT_PX;
        }
        if ea != eb
            || !matches!(hint, None | Some(0))
            || !is_valid_final_exps(ea)
            || !is_valid_category(ea, hint)
        {
            return None;
        }
        acc_exps = ea;
        acc_hint = hint;
        nodes.push(n);
    }

    if acc_exps == EXP_ZERO {
        acc_hint = None;
    }
    Some((nodes, acc_exps, acc_hint))
}

/// 统一求值 `atan2(y, x)` 的延迟参数分支（覆盖延迟 `<number>`、延迟非长度最终量纲与延迟复合量纲）：
/// - 两侧均为最终量纲时，非纯数要求精确匹配 `(exps, percent_hint)`，禁止跨参数合成提示；
/// - 任一侧为中间复合量纲时按 CSS Values 4 加法归约对齐，并在剥离非 `px`/`%` 维度后仅剩 `px`/`%` 一次幂时
///   同步补乘 `1px` 以保持重解析合法性（`atan2(y * 1, x * 1) == atan2(y, x)`）。
pub(super) fn eval_atan2_deferred(lhs: EvalQty, rhs: EvalQty) -> Option<EvalQty> {
    let (mut na, ea_raw, ha_raw) = lhs.to_deferred_with_dims()?;
    let (mut nb, eb_raw, hb_raw) = rhs.to_deferred_with_dims()?;
    let (ea_norm, ha_norm) = normalize_deferred_dims(ea_raw, ha_raw)?;
    let (eb_norm, hb_norm) = normalize_deferred_dims(eb_raw, hb_raw)?;

    if is_valid_final_exps(ea_norm) && is_valid_final_exps(eb_norm) {
        if ea_norm == EXP_ZERO && eb_norm == EXP_ZERO {
            let (_, _, hint) = align_percent_hints((ea_norm, ha_norm), (eb_norm, hb_norm))?;
            if !matches!(hint, None | Some(0)) {
                return None;
            }
        } else if ea_norm != eb_norm || ha_norm != hb_norm || !matches!(ha_norm, None | Some(0)) {
            return None;
        }
    } else {
        let (mut ea, mut eb, mut hint) =
            align_percent_hints((ea_norm, ha_norm), (eb_norm, hb_norm))?;
        if ea != eb && hint.is_none() && synthesize_percent_hint(ea, eb) == Some(0) {
            (ea, _) = apply_percent_hint(ea, None, 0)?;
            (eb, _) = apply_percent_hint(eb, None, 0)?;
            hint = HINT_PX;
        }
        if ea != eb || !matches!(hint, None | Some(0)) || !is_valid_category(ea, hint) {
            return None;
        }
        // `DeferredMathNode` 不显式携带 `deg`/`ms`/`hz`/`dppx` 单位；当复合维度剥离后净 `px`/`%` 次数为 1
        // （如 `(10px + 20%) * 1deg` 与 `50px * 1deg`）时，两侧同乘正标量 `1px` 升至二次复合量纲，
        // 既不改变 `atan2(y, x)` 数值，又保证 `to_css_string()` 重解析通过 `atan2` 复合分支。
        if ea[1..5] != [0; 4] && ea[0].checked_add(ea[5]) == Some(1) {
            na = DeferredMathNode::Mul(Box::new(na), Box::new(px_unit_node(1.0)));
            nb = DeferredMathNode::Mul(Box::new(nb), Box::new(px_unit_node(1.0)));
        }
    }

    Some(EvalQty::DeferredCompound {
        node: DeferredMathNode::Atan2(Box::new(na), Box::new(nb)),
        exps: EXP_DEG,
        percent_hint: None,
    })
}
